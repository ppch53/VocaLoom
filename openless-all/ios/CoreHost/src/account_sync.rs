//! Marketplace sign-in and scoped encrypted sync with default or custom authentication.

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use openless_core::{
    cloud_sync_e2ee::{RestoreMode, SyncConflictChoice, CONSENT_VERSION},
    credentials::{CredentialKey, CredentialNamespace, SecretValue},
    domains::{MarketplaceApi, OAuthPollResult},
    BackendError, BackendErrorCode, CredentialStore, OpenLessBackend,
    MARKETPLACE_GITHUB_TOKEN_ACCOUNT,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(
    tag = "command",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum AccountSyncCommand {
    Status {},
    BeginSignIn {},
    PollSignIn {
        #[serde(rename = "authorizationSessionID")]
        authorization_session_id: String,
    },
    CancelSignIn {
        #[serde(rename = "authorizationSessionID")]
        authorization_session_id: String,
    },
    SignOut {},
    ProbeServer {
        origin: String,
    },
    ConfigureServer {
        origin: String,
        token: String,
    },
    UseDefaultServer {},
    Initialize {
        #[serde(default)]
        password: String,
        #[serde(default)]
        confirmation: String,
        #[serde(default)]
        observed_revision: String,
    },
    PrepareEnable {},
    Lock {},
    Unlock {
        #[serde(default)]
        password: String,
    },
    Recover {
        #[serde(default)]
        password: String,
    },
    SyncNow {},
    PreviewRestore {
        #[serde(default)]
        observed_revision: String,
    },
    ApplyRestore {
        #[serde(default)]
        preview_id: String,
        #[serde(default)]
        choices: Vec<SyncConflictChoice>,
    },
    ChangePassword {
        #[serde(default)]
        current_password: String,
        #[serde(default)]
        new_password: String,
        #[serde(default)]
        confirmation: String,
    },
    DeleteRemote {
        #[serde(default)]
        expected_vault_id: String,
        #[serde(default)]
        observed_revision: String,
        #[serde(default)]
        confirmed: bool,
    },
    SetEnabled {
        #[serde(default)]
        enabled: bool,
    },
    SetKeyboardHistorySync { enabled: bool },
}

struct ActiveFlow {
    id: String,
    expires_at: Instant,
}
#[derive(Deserialize, Serialize)]
struct VerifiedLogin {
    login: String,
    token_digest: String,
}
#[derive(Default)]
struct State {
    flow: Option<ActiveFlow>,
}

pub(crate) struct AccountSync {
    marketplace: Arc<dyn MarketplaceApi>,
    credentials: Arc<dyn CredentialStore>,
    // Serialize begin/poll/cancel/logout through credential persistence. A late
    // poll cannot publish or re-save a token after a successful sign-out.
    state: Mutex<State>,
    identity_check: Mutex<()>,
    backend: Option<Arc<OpenLessBackend>>,
    github_client_id: String,
    github_user_url: String,
    sync_directory: Option<PathBuf>,
}

fn failure(code: BackendErrorCode, reason: &'static str) -> BackendError {
    BackendError::new(code, reason)
}
fn auth_failed(_: BackendError) -> BackendError {
    failure(BackendErrorCode::InvalidState, "account_auth_failed")
}
fn invalid() -> BackendError {
    failure(
        BackendErrorCode::InvalidArgument,
        "invalid_account_sync_request",
    )
}
fn token_key() -> Result<CredentialKey, BackendError> {
    CredentialKey::new(
        CredentialNamespace::Marketplace,
        None,
        MARKETPLACE_GITHUB_TOKEN_ACCOUNT,
    )
}
fn login_key() -> Result<CredentialKey, BackendError> {
    CredentialKey::new(CredentialNamespace::Marketplace, None, "github.verified_login.v1")
}

fn token_digest(token: &SecretValue) -> String {
    format!("{:x}", Sha256::digest(token.expose_secret().as_bytes()))
}
fn session_id(value: &str) -> Result<(), BackendError> {
    let parsed = Uuid::parse_str(value).map_err(|_| invalid())?;
    if parsed.get_version_num() != 4 || parsed.to_string() != value {
        return Err(invalid());
    }
    Ok(())
}
fn valid_login(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 39
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

impl AccountSync {
    pub(crate) fn new(
        marketplace: Arc<dyn MarketplaceApi>,
        credentials: Arc<dyn CredentialStore>,
    ) -> Self {
        Self {
            marketplace,
            credentials,
            state: Mutex::new(State::default()),
            identity_check: Mutex::new(()),
            backend: None,
            github_client_id: String::new(),
            github_user_url: "https://api.github.com/user".into(),
            sync_directory: None,
        }
    }

    pub(crate) fn with_scoped_backend(
        mut self,
        backend: Arc<OpenLessBackend>,
        github_client_id: String,
        github_user_url: String,
        sync_directory: PathBuf,
    ) -> Self {
        self.backend = Some(backend);
        self.github_client_id = github_client_id;
        self.github_user_url = github_user_url;
        self.sync_directory = Some(sync_directory);
        self
    }

    async fn scoped_execute(&self, command: AccountSyncCommand) -> Result<Value, BackendError> {
        if let AccountSyncCommand::ProbeServer { origin } = command {
            let origin =
                OpenLessBackend::ios_probe_sync_server(&origin, &self.github_client_id, None)
                    .await?;
            return Ok(json!({"origin":origin, "verified":true}));
        }
        let backend = self
            .backend.as_deref()
            .ok_or_else(|| failure(BackendErrorCode::Unsupported, "sync_scope_unavailable"))?;
        if let AccountSyncCommand::ConfigureServer { origin, token } = command {
            if token.trim().is_empty() {
                return Err(invalid());
            }
            let origin = OpenLessBackend::ios_probe_sync_server(
                &origin,
                &self.github_client_id,
                Some(token.trim()),
            )
            .await?;
            backend
                .cloud_sync_e2ee_configure_server(Some(origin), token)
                .await?;
            let status = backend.cloud_sync_e2ee_sign_in_with_token().await?;
            return serde_json::to_value(status).map_err(|_| invalid());
        }
        if !matches!(command, AccountSyncCommand::UseDefaultServer {})
            && backend.get_preferences().sync_custom_server_origin.is_none()
            && !self.marketplace.auth_status().await.map_err(auth_failed)?.signed_in
        {
            return Err(failure(BackendErrorCode::InvalidState, "sign_in_required"));
        }
        let status = match command {
            AccountSyncCommand::UseDefaultServer {} => {
                backend.cloud_sync_e2ee_configure_server(None, String::new()).await?
            }
            AccountSyncCommand::PrepareEnable {} => {
                return serde_json::to_value(
                    backend
                        .cloud_sync_e2ee_prepare_enable(CONSENT_VERSION.into())
                        .await?,
                )
                .map_err(|_| invalid());
            }
            AccountSyncCommand::Initialize {
                password,
                confirmation,
                observed_revision,
            } => {
                backend
                    .cloud_sync_e2ee_create(
                        password,
                        confirmation,
                        false,
                        CONSENT_VERSION.into(),
                        observed_revision,
                    )
                    .await?
            }
            AccountSyncCommand::Unlock { password } | AccountSyncCommand::Recover { password } => {
                backend.cloud_sync_e2ee_unlock(password, false).await?
            }
            AccountSyncCommand::Lock {} => backend.cloud_sync_e2ee_lock().await?,
            AccountSyncCommand::SyncNow {} => backend.cloud_sync_e2ee_sync_now().await?,
            AccountSyncCommand::PreviewRestore { observed_revision } => {
                return serde_json::to_value(
                    backend
                        .cloud_sync_e2ee_preview_restore(observed_revision)
                        .await?,
                )
                .map_err(|_| invalid())
            }
            AccountSyncCommand::ApplyRestore {
                preview_id,
                choices,
            } => {
                backend
                    .cloud_sync_e2ee_apply_restore(preview_id, RestoreMode::Merge, choices)
                    .await?
            }
            AccountSyncCommand::ChangePassword {
                current_password,
                new_password,
                confirmation,
            } => {
                backend
                    .cloud_sync_e2ee_change_password(
                        current_password,
                        new_password,
                        confirmation,
                        false,
                    )
                    .await?
            }
            AccountSyncCommand::DeleteRemote {
                expected_vault_id,
                observed_revision,
                confirmed,
            } => {
                backend
                    .cloud_sync_e2ee_delete_remote(expected_vault_id, observed_revision, confirmed)
                    .await?
            }
            AccountSyncCommand::SetEnabled { enabled } => {
                backend.cloud_sync_e2ee_set_enabled(enabled).await?
            }
            AccountSyncCommand::SetKeyboardHistorySync { enabled } => {
                let directory = self.sync_directory.as_deref().ok_or_else(invalid)?;
                let status = backend.cloud_sync_e2ee_status()?;
                crate::mobile_sync_intent::set_keyboard_history(directory, &status, enabled)?;
                status
            }
            _ => return Err(invalid()),
        };
        serde_json::to_value(status).map_err(|_| invalid())
    }

    async fn local_token(&self) -> Result<Option<SecretValue>, BackendError> {
        let present = self
            .marketplace
            .auth_status()
            .await
            .map_err(auth_failed)?
            .signed_in;
        if present {
            self.credentials
                .read(token_key()?)
                .await
                .map(|token| token.filter(|value| !value.expose_secret().trim().is_empty()))
                .map_err(auth_failed)
        } else {
            Ok(None)
        }
    }

    async fn stored_login(&self, token: &SecretValue) -> Result<Option<String>, BackendError> {
        let stored = self.credentials.read(login_key()?).await.map_err(auth_failed)?;
        Ok(stored
            .and_then(|value| serde_json::from_str::<VerifiedLogin>(value.expose_secret()).ok())
            .filter(|value| valid_login(&value.login) && value.token_digest == token_digest(token))
            .map(|value| value.login))
    }

    async fn save_login(&self, token: &SecretValue, login: String) -> Result<(), BackendError> {
        let value = VerifiedLogin { login, token_digest: token_digest(token) };
        let encoded = serde_json::to_string(&value).map_err(|_| invalid())?;
        self.credentials.write(login_key()?, SecretValue::new(encoded)).await.map_err(auth_failed)
    }

    /// An offline, rate-limited or unavailable GitHub response never invalidates
    /// the local display identity. Compare the token again after the network wait.
    pub(crate) async fn revalidate(&self) -> Result<bool, BackendError> {
        self.revalidate_at(&self.github_user_url).await
    }

    pub(super) async fn revalidate_at(&self, endpoint: &str) -> Result<bool, BackendError> {
        let Ok(_check) = self.identity_check.try_lock() else { return Ok(false) };
        let token = {
            let state = self.state.lock().await;
            if state.flow.is_some() { return Ok(false) }
            let Some(token) = self.local_token().await? else { return Ok(false) };
            token
        };
        let Ok(response) = openless_core::net::credential_http_for_url(endpoint)
            .get(endpoint)
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "VocaLoom-iOS")
            .timeout(Duration::from_secs(8))
            .bearer_auth(token.expose_secret())
            .send().await else { return Ok(false) };
        let revoked = response.status().as_u16() == 401;
        let login = if revoked {
            None
        } else {
            if !response.status().is_success() { return Ok(false) }
            let mut stream = response.bytes_stream();
            let mut bytes = Vec::new();
            while let Some(chunk) = stream.next().await {
                let Ok(chunk) = chunk else { return Ok(false) };
                if bytes.len() + chunk.len() > 16 * 1024 { return Ok(false) }
                bytes.extend_from_slice(&chunk);
            }
            #[derive(Deserialize)]
            struct Profile { login: String }
            let Ok(profile) = serde_json::from_slice::<Profile>(&bytes) else { return Ok(false) };
            if !valid_login(&profile.login) { return Ok(false) }
            Some(profile.login)
        };
        let state = self.state.lock().await;
        if state.flow.is_some() || self.local_token().await?.as_ref() != Some(&token) {
            return Ok(false);
        }
        if let Some(login) = login {
            if self.stored_login(&token).await?.as_ref() == Some(&login) { return Ok(false) }
            self.save_login(&token, login).await?;
        } else {
            self.marketplace.logout().await.map_err(auth_failed)?;
            self.credentials.remove(login_key()?).await.map_err(auth_failed)?;
        }
        Ok(true)
    }

    async fn status(&self) -> Result<Value, BackendError> {
        let token = self.local_token().await?;
        let login = match &token {
            Some(token) => self.stored_login(token).await?,
            None => None,
        };
        let (auth, account, identity) = match login {
            Some(login) => (
                "signed_in",
                json!({"githubID":null,"login":login}),
                "verified_login_only",
            ),
            None if token.is_some() => ("unverified", Value::Null, "unresolved"),
            None => ("signed_out", Value::Null, "unresolved"),
        };
        let backend = self.backend.as_deref();
        let sync_status = backend.and_then(|backend| backend.cloud_sync_e2ee_status().ok());
        let origin = backend.and_then(|backend| backend.get_preferences().sync_custom_server_origin);
        let available = sync_status.is_some() && (origin.is_some() || token.is_some());
        let reason = if sync_status.is_none() { Some("sync_scope_unavailable") }
            else if !available { Some("sign_in_required") } else { None };
        let mut allowed_documents = vec!["confirmedVocabulary", "modeStyleReferences"];
        if let (Some(directory), Some(status)) = (self.sync_directory.as_deref(), sync_status.as_ref()) {
            if crate::mobile_sync_intent::keyboard_history_enabled(directory, status) {
                allowed_documents.push("keyboardHistory");
            }
        }
        Ok(json!({
            "schemaVersion":1,"authState":auth,"account":account,"identityState":identity,
            "capabilities":null,
            "sync":{"available":available,"reason":reason,
                "allowedDocuments":allowed_documents,
                "origin":origin,"status":sync_status}
        }))
    }

    pub(crate) async fn execute(&self, request: Value) -> Result<Value, BackendError> {
        let command: AccountSyncCommand = serde_json::from_value(request).map_err(|_| invalid())?;
        // Sync operations use the scoped Core service. Marketplace status is local.
        if !matches!(
            command,
            AccountSyncCommand::Status { .. }
                | AccountSyncCommand::BeginSignIn { .. }
                | AccountSyncCommand::PollSignIn { .. }
                | AccountSyncCommand::CancelSignIn { .. }
                | AccountSyncCommand::SignOut { .. }
        ) {
            return self.scoped_execute(command).await;
        }
        let mut state = self.state.lock().await;
        match command {
            AccountSyncCommand::Status {} => self.status().await,
            AccountSyncCommand::BeginSignIn {} => {
                state.flow = None;
                self.marketplace
                    .cancel_device_flow(None)
                    .await
                    .map_err(auth_failed)?;
                let flow = self
                    .marketplace
                    .start_device_flow()
                    .await
                    .map_err(auth_failed)?;
                // Core only guarantees HTTPS. Do not let server-supplied URLs
                // turn the native browser action into an arbitrary navigation.
                if session_id(&flow.flow_id).is_err()
                    || flow.verification_uri != "https://github.com/login/device"
                    || flow.user_code.is_empty()
                    || flow.user_code.len() > 64
                    || !flow
                        .user_code
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    || flow.expires_in_secs == 0
                    || flow.expires_in_secs > 3600
                    || flow.interval_secs == 0
                    || flow.interval_secs > flow.expires_in_secs
                {
                    let _ = self.marketplace.cancel_device_flow(None).await;
                    return Err(failure(
                        BackendErrorCode::InvalidState,
                        "invalid_account_auth_response",
                    ));
                }
                state.flow = Some(ActiveFlow {
                    id: flow.flow_id.clone(),
                    expires_at: Instant::now() + Duration::from_secs(flow.expires_in_secs),
                });
                Ok(
                    json!({"authorizationSessionID":flow.flow_id,"userCode":flow.user_code,
                    "verificationURL":flow.verification_uri,"expiresIn":flow.expires_in_secs,"interval":flow.interval_secs}),
                )
            }
            AccountSyncCommand::PollSignIn {
                authorization_session_id: id,
            } => {
                session_id(&id)?;
                let flow = state
                    .flow
                    .as_ref()
                    .filter(|flow| flow.id == id)
                    .ok_or_else(|| {
                        failure(BackendErrorCode::Cancelled, "account_auth_session_stale")
                    })?;
                if Instant::now() >= flow.expires_at {
                    state.flow = None;
                    self.marketplace
                        .cancel_device_flow(Some(id))
                        .await
                        .map_err(auth_failed)?;
                    return Ok(json!({"status":"expired"}));
                }
                match self
                    .marketplace
                    .poll_device_flow(id)
                    .await
                    .map_err(auth_failed)?
                {
                    OAuthPollResult::Pending => Ok(json!({"status":"pending","slowDown":false})),
                    OAuthPollResult::SlowDown => Ok(json!({"status":"pending","slowDown":true})),
                    OAuthPollResult::Authorized { login } => {
                        state.flow = None;
                        if !valid_login(&login) {
                            self.marketplace.logout().await.map_err(auth_failed)?;
                            return Err(failure(
                                BackendErrorCode::InvalidState,
                                "invalid_account_auth_response",
                            ));
                        }
                        let token = self
                            .credentials
                            .read(token_key()?)
                            .await
                            .map_err(auth_failed)?
                            .ok_or_else(|| {
                                failure(BackendErrorCode::InvalidState, "account_auth_failed")
                            })?;
                        self.save_login(&token, login).await?;
                        Ok(json!({"status":"signed_in","state":self.status().await?}))
                    }
                    // Core's Error message may contain an OAuth server body.
                    // Never expose or classify by free-form upstream text.
                    OAuthPollResult::Error { .. } => {
                        state.flow = None;
                        Err(failure(
                            BackendErrorCode::InvalidState,
                            "account_authorization_failed",
                        ))
                    }
                }
            }
            AccountSyncCommand::CancelSignIn {
                authorization_session_id: id,
            } => {
                session_id(&id)?;
                if state.flow.as_ref().is_some_and(|flow| flow.id == id) {
                    state.flow = None;
                    self.marketplace
                        .cancel_device_flow(Some(id))
                        .await
                        .map_err(auth_failed)?;
                }
                Ok(json!({"cancelled":true}))
            }
            AccountSyncCommand::SignOut {} => {
                state.flow = None;
                // Attempt both even if cancellation fails. Never clear domain data.
                let cancelled = self.marketplace.cancel_device_flow(None).await;
                let logged_out = if let Some(backend) = self.backend.as_deref()
                    .filter(|backend| backend.get_preferences().sync_custom_server_origin.is_none()) {
                    backend.cloud_sync_e2ee_sign_out().await.map(|_| ())
                } else {
                    self.marketplace.logout().await
                };
                logged_out.map_err(auth_failed)?;
                self.credentials.remove(login_key()?).await.map_err(auth_failed)?;
                cancelled.map_err(auth_failed)?;
                self.status().await
            }
            _ => unreachable!("sync operations rejected before I/O"),
        }
    }
}
