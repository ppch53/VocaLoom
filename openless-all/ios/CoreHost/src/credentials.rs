//! iOS generic-password vault. The entire document (including directory metadata)
//! lives in SecItem, never in the preferences/data directory.
use super::*;
use openless_core::credentials::*;
use openless_core::provider_rules::{self, CredentialConfiguration};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

pub(crate) trait VaultStorage: Send + Sync {
    fn load(&self) -> Result<Option<Vec<u8>>, BackendError>;
    fn save(&self, bytes: &[u8]) -> Result<(), BackendError>;
}

#[cfg(not(test))]
struct KeychainStorage {
    account: String,
}
#[cfg(not(test))]
impl VaultStorage for KeychainStorage {
    fn load(&self) -> Result<Option<Vec<u8>>, BackendError> {
        match security_framework::passwords::get_generic_password(
            "app.openless.ios.corehost.credentials.v1",
            &self.account,
        ) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.code() == -25300 => Ok(None), // errSecItemNotFound only
            Err(_) => Err(error(
                BackendErrorCode::Platform,
                "credential Keychain read failed",
            )),
        }
    }
    fn save(&self, bytes: &[u8]) -> Result<(), BackendError> {
        security_framework::passwords::set_generic_password(
            "app.openless.ios.corehost.credentials.v1",
            &self.account,
            bytes,
        )
        .map_err(|_| {
            error(
                BackendErrorCode::Platform,
                "credential Keychain write failed",
            )
        })
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct VaultDocument {
    metadata: CredentialMetadata,
    values: Vec<(CredentialKey, String)>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    sync_secrets: BTreeMap<String, String>,
}
impl Drop for VaultDocument {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        for (_, value) in &mut self.values {
            value.zeroize();
        }
        for value in self.sync_secrets.values_mut() {
            value.zeroize();
        }
    }
}
struct Vault {
    storage: Arc<dyn VaultStorage>,
    document: Mutex<VaultDocument>,
    sync_gate: OnceLock<Arc<SyncWriteGate>>,
}
fn sync_error(reason: impl ToString) -> BackendError {
    error(BackendErrorCode::InvalidState, &reason.to_string())
}

fn credential_namespace(namespace: SyncNamespace) -> CredentialNamespace {
    match namespace {
        SyncNamespace::Asr => CredentialNamespace::Asr,
        SyncNamespace::Llm => CredentialNamespace::Llm,
        SyncNamespace::Omni => CredentialNamespace::Omni,
        SyncNamespace::Decision => CredentialNamespace::Application,
    }
}

impl VaultDocument {
    fn sync_credentials(&self) -> SyncCredentials {
        let mut snapshot = SyncCredentials { channels: Vec::new(), credentials: Vec::new() };
        for (kind, slot, namespace) in [
            (ChannelKind::Asr, ProviderSlot::Asr, SyncNamespace::Asr),
            (ChannelKind::Llm, ProviderSlot::Llm, SyncNamespace::Llm),
        ] {
            let active = self.metadata.active_provider(slot);
            for channel in self.metadata.list_channels(kind) {
                snapshot.channels.push(SyncChannel {
                    active: channel.enabled && channel.id == active,
                    id: channel.id.clone(),
                    namespace,
                    provider_type: channel.provider_type,
                    name: channel.name,
                    enabled: channel.enabled,
                    order: channel.order,
                    configuration: BTreeMap::new(),
                });
                snapshot.credentials.push(self.sync_accounts(namespace, channel.id));
            }
        }
        let active_omni = self.metadata.active_provider(ProviderSlot::Omni);
        let mut omni_ids: BTreeSet<_> = self.values.iter()
            .filter(|(key, _)| key.namespace == CredentialNamespace::Omni)
            .filter_map(|(key, _)| key.provider_id.clone()).collect();
        if !active_omni.is_empty() { omni_ids.insert(active_omni.clone()); }
        for (order, id) in omni_ids.into_iter().enumerate() {
            snapshot.channels.push(SyncChannel {
                id: id.clone(), namespace: SyncNamespace::Omni, provider_type: id.clone(),
                name: id.clone(), enabled: true, active: id == active_omni,
                order: order as u32, configuration: BTreeMap::new(),
            });
            snapshot.credentials.push(self.sync_accounts(SyncNamespace::Omni, id));
        }
        let key = self.values.iter().find(|(key, _)| {
            key.namespace == CredentialNamespace::Application && key.provider_id.is_none()
                && key.account == DECISION_API_KEY_ACCOUNT
        }).map(|(_, value)| value.as_str());
        snapshot.include_decision_key(key);
        snapshot
    }

    fn sync_accounts(&self, namespace: SyncNamespace, id: String) -> SyncCredentialRecord {
        let allowed = openless_core::cloud_sync_e2ee_documents::registry::credential_accounts(namespace);
        let accounts = self.values.iter().filter(|(key, _)| {
            key.namespace == credential_namespace(namespace)
                && key.provider_id.as_deref() == Some(id.as_str()) && allowed.contains(&key.account.as_str())
        }).map(|(key, value)| (key.account.clone(), value.clone())).collect();
        SyncCredentialRecord { channel_id: id, namespace, accounts }
    }

    fn restore_sync_credentials(&mut self, snapshot: SyncCredentials) -> Result<(), BackendError> {
        snapshot.validate()?;
        let has_decision = snapshot.channels.iter().any(|channel| channel.namespace == SyncNamespace::Decision);
        self.values.retain_mut(|(key, value)| {
            let namespace = match key.namespace {
                CredentialNamespace::Asr => Some(SyncNamespace::Asr),
                CredentialNamespace::Llm => Some(SyncNamespace::Llm),
                CredentialNamespace::Omni => Some(SyncNamespace::Omni),
                CredentialNamespace::Application if has_decision && key.provider_id.is_none() => Some(SyncNamespace::Decision),
                _ => None,
            };
            let replaced = namespace.is_some_and(|namespace| {
                openless_core::cloud_sync_e2ee_documents::registry::credential_accounts(namespace)
                    .contains(&key.account.as_str())
            });
            if replaced { zeroize::Zeroize::zeroize(value); }
            !replaced
        });
        for record in &snapshot.credentials {
            for (account, value) in &record.accounts {
                let provider = (record.namespace != SyncNamespace::Decision).then(|| record.channel_id.clone());
                self.values.push((CredentialKey::new(credential_namespace(record.namespace), provider, account)?, value.clone()));
            }
        }
        let channels = |namespace: SyncNamespace| snapshot.channels.iter().filter(move |channel| channel.namespace == namespace);
        let active = |namespace| channels(namespace).find(|channel| channel.active)
            .map(|channel| channel.id.clone()).unwrap_or_default();
        let summaries = |namespace| {
            let mut rows: Vec<_> = channels(namespace).map(|channel| ChannelSummary {
                id: channel.id.clone(), name: channel.name.clone(), enabled: channel.enabled,
                provider_type: channel.provider_type.clone(), order: channel.order, last_test: None,
            }).collect();
            rows.sort_by(|a, b| (a.order, &a.id).cmp(&(b.order, &b.id)));
            rows
        };
        self.metadata = CredentialMetadata::from_parts(
            summaries(SyncNamespace::Asr), summaries(SyncNamespace::Llm),
            active(SyncNamespace::Asr), active(SyncNamespace::Llm), active(SyncNamespace::Omni),
            self.metadata.revision().saturating_add(1),
        );
        Ok(())
    }
}

impl Vault {
    fn mutation(&self) -> Result<Option<MutationPermit>, BackendError> {
        self.sync_gate.get().map(|gate| gate.begin_mutation().map_err(sync_error)).transpose()
    }

    fn user_update<T>(&self, change: impl FnOnce(&mut VaultDocument) -> Result<T, BackendError>) -> Result<T, BackendError> {
        let permit = self.mutation()?;
        finish_mutation(permit, self.update(change))
    }
    fn update<T>(
        &self,
        change: impl FnOnce(&mut VaultDocument) -> Result<T, BackendError>,
    ) -> Result<T, BackendError> {
        let mut document = self.document.lock().unwrap();
        let mut next = document.clone();
        let result = change(&mut next)?;
        let bytes = zeroize::Zeroizing::new(
            serde_json::to_vec(&next)
                .map_err(|_| error(BackendErrorCode::Internal, "invalid vault document"))?,
        );
        self.storage.save(&bytes)?;
        *document = next;
        Ok(result)
    }
}

fn finish_mutation<T>(permit: Option<MutationPermit>, result: Result<T, BackendError>) -> Result<T, BackendError> {
    if let Some(permit) = permit {
        if result.is_ok() {
            permit.commit(ChangeOrigin::User).map_err(sync_error)?;
        } else {
            permit.abort_unmodified().map_err(sync_error)?;
        }
    }
    result
}
impl CredentialMetadataStore for Vault {
    fn load_metadata(&self) -> BoxFuture<'static, Result<CredentialMetadata, BackendError>> {
        let metadata = self.document.lock().unwrap().metadata.clone();
        Box::pin(async move { Ok(metadata) })
    }
    fn save_metadata(
        &self,
        metadata: CredentialMetadata,
    ) -> BoxFuture<'static, Result<(), BackendError>> {
        let result = self.update(|doc| {
            doc.metadata = metadata;
            Ok(())
        });
        Box::pin(async move { result })
    }
    fn channel_has_secrets(
        &self,
        _kind: ChannelKind,
        id: String,
    ) -> BoxFuture<'static, Result<bool, BackendError>> {
        let found = self
            .document
            .lock()
            .unwrap()
            .values
            .iter()
            .any(|(key, _)| key.provider_id.as_deref() == Some(&id));
        Box::pin(async move { Ok(found) })
    }
}

pub(crate) struct IosCredentialStore {
    vault: Arc<Vault>,
    directory: CredentialDirectory,
}
impl IosCredentialStore {
    #[cfg(not(test))]
    pub fn keychain(developer_mode: bool) -> Result<Self, BackendError> {
        // App sandbox paths can change on reinstall. The OS already scopes
        // this item to the app; mode names are stable across app reloads.
        let account = if developer_mode { "developer" } else { "standard" }.into();
        Self::open(Arc::new(KeychainStorage { account }))
    }
    pub(crate) fn open(storage: Arc<dyn VaultStorage>) -> Result<Self, BackendError> {
        let bytes = zeroize::Zeroizing::new(storage.load()?.unwrap_or_default());
        let document = if bytes.is_empty() {
            VaultDocument::default()
        } else {
            serde_json::from_slice(&bytes)
                .map_err(|_| error(BackendErrorCode::Platform, "credential vault is corrupt"))?
        };
        let vault = Arc::new(Vault {
            storage,
            document: Mutex::new(document),
            sync_gate: OnceLock::new(),
        });
        Ok(Self {
            directory: CredentialDirectory::new(vault.clone()),
            vault,
        })
    }
}
impl CredentialStore for IosCredentialStore {
    fn bind_sync_gate(&self, gate: Arc<SyncWriteGate>) -> Result<(), BackendError> {
        self.vault.sync_gate.set(gate).or_else(|gate| {
            if self.vault.sync_gate.get().is_some_and(|current| Arc::ptr_eq(current, &gate)) { Ok(()) }
            else { Err(error(BackendErrorCode::InvalidState, "credential sync gate already bound")) }
        })
    }

    fn export_sync_credentials_readonly(
        &self,
    ) -> BoxFuture<'static, Result<SyncCredentials, BackendError>> {
        let snapshot = self.vault.document.lock().unwrap().sync_credentials();
        Box::pin(async { snapshot.validate()?; Ok(snapshot) })
    }

    fn export_sync_credentials(
        &self,
        permit: &ExclusivePermit,
    ) -> BoxFuture<'static, Result<SyncCredentials, BackendError>> {
        if !self.vault.sync_gate.get().is_some_and(|gate| permit.belongs_to(gate)) {
            return Box::pin(async { Err(error(BackendErrorCode::InvalidState, "credential capture requires the sync gate")) });
        }
        self.export_sync_credentials_readonly()
    }

    fn replace_sync_credentials(
        &self,
        snapshot: SyncCredentials,
        permit: &ExclusivePermit,
    ) -> BoxFuture<'static, Result<(), BackendError>> {
        let result = if self.vault.sync_gate.get().is_some_and(|gate| permit.belongs_to(gate)) {
            self.vault.update(|document| document.restore_sync_credentials(snapshot))
        } else { Err(error(BackendErrorCode::InvalidState, "credential restore requires the sync gate")) };
        Box::pin(async move { result })
    }

    fn read_sync_secret(
        &self,
        account: SyncSecretAccount,
    ) -> BoxFuture<'static, Result<Option<SecretValue>, BackendError>> {
        let value = self
            .vault
            .document
            .lock()
            .unwrap()
            .sync_secrets
            .get(account.as_str())
            .map(|value| SecretValue::new(value.clone()));
        Box::pin(async move { Ok(value) })
    }

    fn write_sync_secret(
        &self,
        account: SyncSecretAccount,
        value: SecretValue,
    ) -> BoxFuture<'static, Result<(), BackendError>> {
        let result = self.vault.update(|doc| {
            let previous = doc
                .sync_secrets
                .insert(account.as_str().into(), value.expose_secret().into());
            if let Some(mut previous) = previous {
                zeroize::Zeroize::zeroize(&mut previous);
            }
            Ok(())
        });
        Box::pin(async move { result })
    }

    fn remove_sync_secret(
        &self,
        account: SyncSecretAccount,
    ) -> BoxFuture<'static, Result<(), BackendError>> {
        let result = self.vault.update(|doc| {
            if let Some(mut previous) = doc.sync_secrets.remove(account.as_str()) {
                zeroize::Zeroize::zeroize(&mut previous);
            }
            Ok(())
        });
        Box::pin(async move { result })
    }

    fn status(
        &self,
        preferences: UserPreferences,
    ) -> BoxFuture<'static, Result<CredentialsStatus, BackendError>> {
        let doc = self.vault.document.lock().unwrap();
        let asr = doc.metadata.active_provider(ProviderSlot::Asr);
        let llm = doc.metadata.active_provider(ProviderSlot::Llm);
        let omni = doc.metadata.active_provider(ProviderSlot::Omni);
        let provider_type = |kind, id: &str| {
            doc.metadata
                .list_channels(kind)
                .into_iter()
                .find(|c| c.id == id)
                .map(|c| c.provider_type)
                .unwrap_or_else(|| id.into())
        };
        let asr_type = provider_type(ChannelKind::Asr, &asr);
        let llm_type = provider_type(ChannelKind::Llm, &llm);
        let read = |ns, id: &str, account: &str| {
            doc.values
                .iter()
                .find(|(k, _)| {
                    k.namespace == ns
                        && k.provider_id.as_deref() == Some(id)
                        && k.account == account
                })
                .map(|(_, v)| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let has = |ns, id: &str, account: &str| read(ns, id, account).is_some();
        let a = CredentialNamespace::Asr;
        let l = CredentialNamespace::Llm;
        let o = CredentialNamespace::Omni;
        let configuration = CredentialConfiguration {
            asr_api_key: has(a, &asr, ASR_API_KEY_ACCOUNT),
            asr_endpoint: has(a, &asr, ASR_ENDPOINT_ACCOUNT),
            asr_model: has(a, &asr, ASR_MODEL_ACCOUNT),
            volcengine_service: read(a, &asr, VOLCENGINE_SERVICE_ACCOUNT),
            volcengine_auth_mode: read(a, &asr, VOLCENGINE_AUTH_MODE_ACCOUNT),
            volcengine_app_key: has(a, &asr, VOLCENGINE_APP_KEY_ACCOUNT),
            volcengine_access_key: has(a, &asr, VOLCENGINE_ACCESS_KEY_ACCOUNT),
            volcengine_api_key: has(a, &asr, VOLCENGINE_API_KEY_ACCOUNT),
            volcengine_resource_id: has(a, &asr, VOLCENGINE_RESOURCE_ID_ACCOUNT),
            xfyun_app_id: has(a, &asr, XFYUN_APP_ID_ACCOUNT),
            xfyun_api_key: has(a, &asr, XFYUN_API_KEY_ACCOUNT),
            tencent_cloud_app_id: has(a, &asr, TENCENT_CLOUD_APP_ID_ACCOUNT),
            tencent_cloud_secret_id: has(a, &asr, TENCENT_CLOUD_SECRET_ID_ACCOUNT),
            tencent_cloud_secret_key: has(a, &asr, TENCENT_CLOUD_SECRET_KEY_ACCOUNT),
            llm_api_key: has(l, &llm, LLM_API_KEY_ACCOUNT),
            llm_endpoint: has(l, &llm, LLM_ENDPOINT_ACCOUNT),
            llm_model: has(l, &llm, LLM_MODEL_ACCOUNT),
            llm_api_key_required: provider_rules::api_key_required(
                openless_core::domains::ProviderKind::Llm,
                &llm_type,
                read(l, &llm, LLM_ENDPOINT_ACCOUNT).as_deref(),
            ),
            omni_api_key: has(o, &omni, OMNI_API_KEY_ACCOUNT),
            omni_endpoint: has(o, &omni, OMNI_ENDPOINT_ACCOUNT),
            omni_model: has(o, &omni, OMNI_MODEL_ACCOUNT),
            ..Default::default()
        };
        let pipeline_mode = openless_core::shared_types::effective_pipeline_mode(
            preferences.multimodal_pipeline_enabled,
            preferences.pipeline_mode,
        );
        let asr_configured = crate::control::supported(openless_core::domains::ProviderKind::Asr, &asr_type)
            && provider_rules::asr_configured(&asr_type, &configuration, None);
        #[cfg(test)]
        let asr_configured = asr_configured || asr_type == crate::FIXTURE_ASR;
        let status = CredentialsStatus {
            active_asr_provider: asr,
            active_llm_provider: llm,
            asr_configured,
            llm_configured: provider_rules::llm_configured(&llm_type, &configuration),
            omni_configured: pipeline_mode == openless_core::shared_types::PipelineMode::Multimodal
                && provider_rules::omni_configured(&omni, &configuration),
            pipeline_mode,
            ..Default::default()
        };
        Box::pin(async move { Ok(status) })
    }
    fn read(
        &self,
        mut key: CredentialKey,
    ) -> BoxFuture<'static, Result<Option<SecretValue>, BackendError>> {
        let doc = self.vault.document.lock().unwrap();
        // Core's Omni context asks for an unscoped model; engines/services ask
        // for a provider-scoped key. Resolve both through the same active slot.
        if key.provider_id.is_none() {
            let slot = match key.namespace {
                CredentialNamespace::Asr => Some(ProviderSlot::Asr),
                CredentialNamespace::Llm => Some(ProviderSlot::Llm),
                CredentialNamespace::Omni => Some(ProviderSlot::Omni),
                _ => None,
            };
            if let Some(slot) = slot {
                key.provider_id = Some(doc.metadata.active_provider(slot));
            }
        }
        let value = doc
            .values
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| SecretValue::new(v.clone()));
        Box::pin(async move { Ok(value) })
    }
    fn write(
        &self,
        key: CredentialKey,
        value: SecretValue,
    ) -> BoxFuture<'static, Result<(), BackendError>> {
        let result = self.vault.user_update(|doc| {
            doc.values.retain(|(k, _)| *k != key);
            doc.values.push((key, value.into_exposed()));
            Ok(())
        });
        Box::pin(async move { result })
    }
    fn remove(&self, key: CredentialKey) -> BoxFuture<'static, Result<(), BackendError>> {
        let result = self.vault.user_update(|doc| {
            doc.values.retain(|(k, _)| *k != key);
            Ok(())
        });
        Box::pin(async move { result })
    }
    fn list_channels(
        &self,
        kind: ChannelKind,
    ) -> BoxFuture<'static, Result<Vec<ChannelSummary>, BackendError>> {
        let directory = self.directory.clone();
        Box::pin(async move { directory.list_channels(kind).await })
    }
    fn mutate_channel(
        &self,
        mutation: ChannelMutation,
    ) -> BoxFuture<'static, Result<ChannelMutationResult, BackendError>> {
        let directory = self.directory.clone();
        let vault = Arc::clone(&self.vault);
        Box::pin(async move {
            let permit = vault.mutation()?;
            finish_mutation(permit, directory.mutate_channel(mutation).await)
        })
    }
    fn active_provider(
        &self,
        slot: ProviderSlot,
    ) -> BoxFuture<'static, Result<String, BackendError>> {
        let directory = self.directory.clone();
        Box::pin(async move { directory.active_provider(slot).await })
    }
    fn set_active_provider(
        &self,
        slot: ProviderSlot,
        id: String,
    ) -> BoxFuture<'static, Result<(), BackendError>> {
        let directory = self.directory.clone();
        let vault = Arc::clone(&self.vault);
        Box::pin(async move {
            let permit = vault.mutation()?;
            finish_mutation(permit, directory.set_active_provider(slot, id).await)
        })
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct MemoryVault(pub Mutex<Option<Vec<u8>>>);
#[cfg(test)]
impl VaultStorage for MemoryVault {
    fn load(&self) -> Result<Option<Vec<u8>>, BackendError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, bytes: &[u8]) -> Result<(), BackendError> {
        *self.0.lock().unwrap() = Some(bytes.to_vec());
        Ok(())
    }
}

#[cfg(test)]
#[tokio::test]
async fn sync_unlock_material_stays_separate_from_provider_credentials() {
    let storage = Arc::new(MemoryVault::default());
    let store = IosCredentialStore::open(storage.clone()).unwrap();
    let provider = CredentialKey::new(
        CredentialNamespace::Llm,
        Some("fixture".into()),
        LLM_API_KEY_ACCOUNT,
    )
    .unwrap();
    store
        .write(
            provider.clone(),
            SecretValue::new("fixture-provider-secret"),
        )
        .await
        .unwrap();
    let account =
        SyncSecretAccount::new(format!("cloud-sync.e2ee.local.{}", "a".repeat(64))).unwrap();
    store
        .write_sync_secret(
            account.clone(),
            SecretValue::new("fixture-local-encryption-key"),
        )
        .await
        .unwrap();

    let reopened = IosCredentialStore::open(storage).unwrap();
    let snapshot = reopened.export_sync_credentials_readonly().await.unwrap();
    assert_eq!(snapshot.channels.len(), 1);
    assert_eq!(snapshot.channels[0].namespace, SyncNamespace::Decision);
    assert!(snapshot.credentials[0].accounts.is_empty());
    assert_eq!(
        reopened
            .read_sync_secret(account.clone())
            .await
            .unwrap()
            .unwrap()
            .expose_secret(),
        "fixture-local-encryption-key"
    );
    reopened.remove_sync_secret(account.clone()).await.unwrap();
    assert!(reopened.read_sync_secret(account).await.unwrap().is_none());
    assert_eq!(
        reopened
            .read(provider)
            .await
            .unwrap()
            .unwrap()
            .expose_secret(),
        "fixture-provider-secret"
    );
}

#[tokio::test]
async fn restores_channel_selection_and_decision_key_atomically() {
    let storage = Arc::new(MemoryVault::default());
    let store = IosCredentialStore::open(storage.clone()).unwrap();
    let path = std::env::temp_dir().join(format!("ios-sync-gate-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&path).unwrap();
    let gate = SyncWriteGate::open(path.join("generation.json")).unwrap();
    store.bind_sync_gate(gate.clone()).unwrap();
    let mut snapshot = SyncCredentials { channels: Vec::new(), credentials: Vec::new() };
    snapshot.include_decision_key(Some("decision-fixture"));
    for (namespace, provider, account) in [
        (SyncNamespace::Asr, "whisper", ASR_API_KEY_ACCOUNT),
        (SyncNamespace::Llm, "openai", LLM_API_KEY_ACCOUNT),
    ] {
        snapshot.channels.push(SyncChannel {
            id: "fixture".into(), namespace, provider_type: provider.into(), name: provider.into(),
            enabled: true, order: 0, active: true, configuration: BTreeMap::new(),
        });
        snapshot.credentials.push(SyncCredentialRecord {
            channel_id: "fixture".into(), namespace, accounts: BTreeMap::from([(account.into(), "fixture".into())]),
        });
    }
    let permit = gate.try_exclusive().unwrap();
    store.replace_sync_credentials(snapshot, &permit).await.unwrap();
    drop(permit);
    let reopened = IosCredentialStore::open(storage).unwrap();
    assert_eq!(reopened.active_provider(ProviderSlot::Asr).await.unwrap(), "fixture");
    assert_eq!(reopened.active_provider(ProviderSlot::Llm).await.unwrap(), "fixture");
    let key = CredentialKey::new(CredentialNamespace::Application, None, DECISION_API_KEY_ACCOUNT).unwrap();
    assert_eq!(reopened.read(key).await.unwrap().unwrap().expose_secret(), "decision-fixture");
    std::fs::remove_dir_all(path).unwrap();
}
