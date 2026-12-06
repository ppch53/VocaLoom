//! Durable user intent, consisting exclusively of approved field names and row IDs.
use crate::{error, BackendError, BackendErrorCode};
use openless_core::cloud_sync_e2ee::EncryptedSyncStatus;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::Path,
};

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Intent {
    preferences: BTreeSet<String>,
    style_values: BTreeMap<String, serde_json::Value>,
    deleted: BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    keyboard_history_scope: Option<[String; 3]>,
}

fn read(directory: &Path) -> Result<Intent, BackendError> {
    let path = directory.join("ios-scoped-sync-intent.json");
    let unavailable = |_| {
        error(
            BackendErrorCode::Persistence,
            "mobile_sync_intent_unavailable",
        )
    };
    match std::fs::read(&path) {
        Ok(bytes) if bytes.len() <= 64 * 1024 => {
            serde_json::from_slice(&bytes).map_err(|_| unavailable(()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Intent::default()),
        _ => Err(unavailable(())),
    }
}

fn modify(directory: &Path, edit: impl FnOnce(&mut Intent)) -> Result<(), BackendError> {
    let path = directory.join("ios-scoped-sync-intent.json");
    let unavailable = |_| {
        error(
            BackendErrorCode::Persistence,
            "mobile_sync_intent_unavailable",
        )
    };
    let mut intent = read(directory)?;
    edit(&mut intent);
    let bytes = serde_json::to_vec(&intent).map_err(|_| unavailable(()))?;
    if bytes.len() > 64 * 1024 {
        return Err(unavailable(()));
    }
    let mut temporary = tempfile::NamedTempFile::new_in(directory).map_err(|_| unavailable(()))?;
    temporary.write_all(&bytes).map_err(|_| unavailable(()))?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|_| unavailable(()))?;
    temporary.persist(&path).map_err(|_| unavailable(()))?;
    Ok(())
}

fn scope_for_history(status: &EncryptedSyncStatus) -> Option<[String; 3]> {
    Some([
        status.service_origin.clone(),
        status.account.as_ref()?.github_id.clone(),
        status.vault_id.clone()?,
    ])
}

pub(super) fn keyboard_history_enabled(directory: &Path, status: &EncryptedSyncStatus) -> bool {
    scope_for_history(status).is_some_and(|scope| {
        read(directory).is_ok_and(|intent| intent.keyboard_history_scope.as_ref() == Some(&scope))
    })
}

pub(super) fn set_keyboard_history(
    directory: &Path,
    status: &EncryptedSyncStatus,
    enabled: bool,
) -> Result<(), BackendError> {
    let scope = scope_for_history(status)
        .ok_or_else(|| error(BackendErrorCode::InvalidState, "sync_scope_unavailable"))?;
    modify(directory, |intent| {
        intent.keyboard_history_scope = enabled.then_some(scope)
    })
}

pub(super) fn style_change(
    directory: &Path,
    preferences: &openless_core::UserPreferences,
) -> Result<(), BackendError> {
    modify(directory, |intent| {
        intent.style_values = BTreeMap::from([
            (
                "activeStylePackId".into(),
                serde_json::json!(preferences.active_style_pack_id),
            ),
            (
                "defaultMode".into(),
                serde_json::json!(preferences.default_mode),
            ),
        ]);
    })
}

pub(super) fn dictionary_delete(
    directory: &Path,
    backend: &openless_core::OpenLessBackend,
    id: &str,
) -> Result<(), BackendError> {
    let Some(key) = backend.ios_vocabulary_deletion_key(id) else {
        return Ok(());
    };
    modify(directory, |intent| {
        intent.deleted.insert(key);
    })
}
