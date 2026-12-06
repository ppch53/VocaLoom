//! Core v1 write projection for the approved iOS scope. The encrypted service
//! remains gated until the scoped bridge and external interop are admitted.
use openless_core::cloud_sync_e2ee_documents::{
    DocumentKind, DocumentSet, LogicalDocument, Revision, Tombstone,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const MODE_STYLE_REFERENCES: &[&str] = &[
    "defaultMode",
    "enabledModes",
    "activeStylePackId",
    "selectionPolishStylePackId",
];
const DICTIONARY_FIELDS: &[&str] = &["phrase", "note", "enabled"];
pub(super) type DocumentKey = (DocumentKind, String);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ScopeError {
    PreviewRequired,
    OutsideScope,
    BaseChanged,
    InvalidDocument,
}

#[derive(Default)]
pub(super) struct ScopedEdits {
    upserts: BTreeMap<DocumentKey, LogicalDocument>,
    deletes: BTreeSet<DocumentKey>,
}

pub(super) fn in_scope(kind: DocumentKind, id: &str) -> bool {
    kind == DocumentKind::Dictionary
        || kind == DocumentKind::ClipboardHistory
        || (matches!(kind, DocumentKind::Channels | DocumentKind::ProviderCredentials)
            && id.split_once(':').is_some_and(|(namespace, _)| matches!(namespace, "asr" | "llm" | "decision")))
        || (kind == DocumentKind::Preferences && (MODE_STYLE_REFERENCES.contains(&id)
            || matches!(id, "decisionSettings" | "vocabularyLearningEnabled" | "vocabularyLearningSettings")))
}

impl ScopedEdits {
    pub(super) fn upsert(&mut self, entry: LogicalDocument) -> Result<(), ScopeError> {
        if !in_scope(entry.kind, &entry.id) {
            return Err(ScopeError::OutsideScope);
        }
        if entry.schema_version != 1 {
            return Err(ScopeError::InvalidDocument);
        }
        let key = (entry.kind, entry.id.clone());
        self.deletes.remove(&key);
        self.upserts.insert(key, entry);
        Ok(())
    }

    pub(super) fn delete(&mut self, kind: DocumentKind, id: String) -> Result<(), ScopeError> {
        if !in_scope(kind, &id) {
            return Err(ScopeError::OutsideScope);
        }
        let key = (kind, id);
        self.upserts.remove(&key);
        self.deletes.insert(key);
        Ok(())
    }

    pub(super) fn apply(
        self,
        baseline: &DocumentSet,
        current: &DocumentSet,
        revision: Revision,
        now: &str,
    ) -> Result<DocumentSet, ScopeError> {
        let mut result = current.clone();
        let mut next_sort = result
            .documents
            .iter()
            .filter(|doc| doc.kind == DocumentKind::Dictionary)
            .filter_map(|doc| doc.value.get("sortIndex")?.as_u64())
            .max()
            .map_or(0, |max| max.saturating_add(1));
        for ((kind, id), change) in self.upserts {
            let existing = result
                .documents
                .iter_mut()
                .find(|doc| doc.kind == kind && doc.id == id);
            let previous = baseline
                .documents
                .iter()
                .find(|doc| doc.kind == kind && doc.id == id);
            if existing.as_deref() != previous {
                return Err(ScopeError::BaseChanged);
            }
            if result
                .tombstones
                .iter()
                .any(|row| row.kind == kind && row.id == id)
            {
                return Err(ScopeError::BaseChanged);
            }
            if kind == DocumentKind::Dictionary {
                let incoming = change
                    .value
                    .as_object()
                    .ok_or(ScopeError::InvalidDocument)?;
                if incoming.get("id").and_then(Value::as_str) != Some(id.as_str()) {
                    return Err(ScopeError::InvalidDocument);
                }
                if let Some(existing) = existing {
                    let row = existing
                        .value
                        .as_object_mut()
                        .ok_or(ScopeError::InvalidDocument)?;
                    for field in DICTIONARY_FIELDS {
                        if let Some(value) = incoming.get(*field) {
                            row.insert((*field).into(), value.clone());
                        }
                    }
                    continue;
                }
                let mut row = serde_json::Map::new();
                for field in DICTIONARY_FIELDS.iter().copied().chain(["id", "createdAt"]) {
                    if let Some(value) = incoming.get(field) {
                        row.insert(field.into(), value.clone());
                    }
                }
                if row
                    .get("phrase")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                {
                    return Err(ScopeError::InvalidDocument);
                }
                row.insert("hits".into(), 0.into());
                row.insert("sortIndex".into(), next_sort.into());
                next_sort = next_sort
                    .checked_add(1)
                    .ok_or(ScopeError::InvalidDocument)?;
                result.documents.push(LogicalDocument {
                    schema_version: 1,
                    kind,
                    id,
                    value: Value::Object(row),
                });
            } else if let Some(existing) = existing {
                *existing = change;
            } else {
                result.documents.push(change);
            }
        }
        for (kind, id) in self.deletes {
            let before = baseline
                .documents
                .iter()
                .find(|document| document.kind == kind && document.id == id);
            if let Some(index) = result
                .documents
                .iter()
                .position(|document| document.kind == kind && document.id == id)
            {
                if Some(&result.documents[index]) != before {
                    return Err(ScopeError::BaseChanged);
                }
                result.documents.remove(index);
                result.tombstones.push(Tombstone {
                    id,
                    kind,
                    deleted_at: now.into(),
                    base_revision: revision,
                });
            }
        }
        Ok(result)
    }
}

pub(super) fn require_restore_preview(
    remote_revision: Option<Revision>,
    reviewed_revision: Option<Revision>,
) -> Result<(), ScopeError> {
    if remote_revision.is_some() && remote_revision != reviewed_revision {
        Err(ScopeError::PreviewRequired)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openless_core::cloud_sync_e2ee_documents::{parse_sync_documents, SourceDevice};
    use serde_json::json;

    const NOW: &str = "2026-12-04T00:00:00Z";

    fn document(kind: DocumentKind, id: &str, value: Value) -> LogicalDocument {
        LogicalDocument {
            id: id.into(),
            kind,
            schema_version: 1,
            value,
        }
    }

    fn desktop_export() -> DocumentSet {
        // Core v1 exports documents in (kind, id) order and includes a style
        // definition even when the receiving device has no local copy.
        serde_json::from_value(json!({
            "schemaVersion":1,"exportedAt":NOW,
            "sourceDevice":{"id":"mac","os":"macos","arch":"aarch64","appVersion":"2.0.2"},
            "documents":[
                document(DocumentKind::Preferences, "activeStylePackId", json!("desktop.custom")),
                document(DocumentKind::Preferences, "futurePortable", json!({"future":["kept",42]})),
                document(DocumentKind::Preferences, "pipelineMode", json!("traditional")),
                document(DocumentKind::Channels, "llm:desktop-channel", json!({
                    "id":"desktop-channel","namespace":"llm","providerType":"openai-compatible",
                    "name":"Desktop channel","enabled":true,"order":0,"active":true,"configuration":{}
                })),
                document(DocumentKind::ProviderCredentials, "llm:desktop-channel", json!({
                    "channelId":"desktop-channel","namespace":"llm","accounts":{"ark.api_key":"fixture-desktop-secret"}
                })),
                document(DocumentKind::Dictionary, "first", json!({"id":"first","phrase":"Original","hits":9,"sortIndex":0})),
                document(DocumentKind::StylePacks, "desktop.custom", json!({
                    "pack":{
                        "id":"desktop.custom","name":"Desktop style","description":"Fixture style",
                        "version":"1.0.0","kind":"imported","baseMode":"structured","enabled":true,
                        "prompt":"Format the transcript.","selectionPrompt":"Format the selection.",
                        "voiceEditPrompt":"Apply the requested edit.","examples":[],"tags":[]
                    },"icon":null
                })),
                document(DocumentKind::History, "desktop-history", json!({
                    "id":"desktop-history","createdAt":NOW,"rawTranscript":"Fixture history",
                    "finalText":"Fixture history","mode":"structured","stylePackId":"desktop.custom",
                    "insertStatus":"inserted","hasAudioRecording":false,"sortIndex":0
                })),
                document(DocumentKind::DeviceProfile, "android-other", json!({
                    "device":SourceDevice{id:"android-other".into(), os:"android".into(), arch:"aarch64".into(), app_version:"2.0.2".into()},
                    "preferences":{"microphoneDeviceName":"Android-only input"},"channels":[],"providerCredentials":[],"windowPositions":[]
                })),
                document(DocumentKind::DeviceProfile, "mac", json!({
                    "device":SourceDevice{id:"mac".into(), os:"macos".into(), arch:"aarch64".into(), app_version:"2.0.2".into()},
                    "preferences":{"localAsrActiveModel":"fixture-local-model"},"channels":[],"providerCredentials":[],"windowPositions":[]
                }))
            ], "tombstones":[]
        })).unwrap()
    }

    fn revision(value: &str) -> Revision {
        serde_json::from_value(json!(value)).unwrap()
    }

    #[test]
    fn mac_ios_android_unedited_wire_round_trip_is_exact() {
        let original = desktop_export();
        let version = revision("4");
        let wire = serde_json::to_vec(&original).unwrap();
        let mac = parse_sync_documents(&wire, version).unwrap();
        let ios = ScopedEdits::default()
            .apply(mac.documents(), mac.documents(), version, NOW)
            .unwrap();
        let ios_wire = serde_json::to_vec(&ios).unwrap();
        let android = parse_sync_documents(&ios_wire, version).unwrap();
        assert_eq!(android.documents(), mac.documents());
        assert_eq!(ios, original);
        assert!(ios_wire == wire, "unedited wire bytes changed");
    }

    #[test]
    fn one_dictionary_edit_does_not_rewrite_sibling_documents_or_usage() {
        let original = desktop_export();
        let mut edits = ScopedEdits::default();
        edits
            .upsert(document(
                DocumentKind::Dictionary,
                "first",
                json!({"id":"first","phrase":"VocaLoom","hits":0,"sortIndex":99}),
            ))
            .unwrap();
        let updated = edits
            .apply(&original, &original, revision("4"), NOW)
            .unwrap();
        let mut expected = original;
        first_dictionary(&mut expected).value["phrase"] = json!("VocaLoom");
        assert_eq!(updated, expected);
    }

    #[test]
    fn missing_style_and_future_preferences_survive_a_local_fallback() {
        let original = desktop_export();
        let exported = ScopedEdits::default()
            .apply(&original, &original, revision("4"), NOW)
            .unwrap();
        assert_eq!(exported, original);
    }

    fn first_dictionary(set: &mut DocumentSet) -> &mut LogicalDocument {
        set.documents
            .iter_mut()
            .find(|doc| doc.kind == DocumentKind::Dictionary && doc.id == "first")
            .unwrap()
    }

    #[test]
    fn explicit_tombstones_do_not_cover_missing_fields_or_concurrent_rewrites() {
        let original = desktop_export();
        let mut changed = original.clone();
        first_dictionary(&mut changed).value["phrase"] = json!("edited remotely");
        let mut edits = ScopedEdits::default();
        assert_eq!(
            edits.delete(
                DocumentKind::ProviderCredentials,
                "omni:desktop-channel".into()
            ),
            Err(ScopeError::OutsideScope)
        );
        edits
            .delete(DocumentKind::Dictionary, "first".into())
            .unwrap();
        assert_eq!(
            edits.apply(&original, &changed, revision("5"), NOW),
            Err(ScopeError::BaseChanged)
        );
        let mut edits = ScopedEdits::default();
        edits
            .delete(DocumentKind::Dictionary, "first".into())
            .unwrap();
        let updated = edits
            .apply(&original, &original, revision("4"), NOW)
            .unwrap();
        assert_eq!(updated.tombstones.len(), 1);
        assert_eq!(updated.tombstones[0].id, "first");
        let mut expected = original;
        expected
            .documents
            .retain(|doc| !(doc.kind == DocumentKind::Dictionary && doc.id == "first"));
        assert_eq!(updated.documents, expected.documents);
    }

    #[test]
    fn first_enable_needs_the_reviewed_remote_revision() {
        assert_eq!(require_restore_preview(None, None), Ok(()));
        assert_eq!(
            require_restore_preview(Some(revision("4")), None),
            Err(ScopeError::PreviewRequired)
        );
        assert_eq!(
            require_restore_preview(Some(revision("5")), Some(revision("4"))),
            Err(ScopeError::PreviewRequired)
        );
        assert_eq!(
            require_restore_preview(Some(revision("4")), Some(revision("4"))),
            Ok(())
        );
    }
}

#[test]
fn opening_ios_preserves_portable_values_and_uses_missing_style_fallback() {
    use crate::control_tests::open_at;
    use crate::credentials::MemoryVault;
    use crate::{host, ol_ios_destroy};
    use std::sync::Arc;

    let mut preserved =
        serde_json::to_value(openless_core::shared_types::UserPreferences::default()).unwrap();
    preserved["activeStylePackId"] = serde_json::json!("desktop.not-installed-on-ios");
    preserved["streamingInsert"] = serde_json::json!(true);
    preserved["futurePortable"] = serde_json::json!({"keep": true});
    let mut legacy = preserved.clone();
    legacy
        .as_object_mut()
        .unwrap()
        .remove("streamingInsertDefaultMigrated");
    for preferences in [preserved, legacy] {
        let directory = tempfile::tempdir().unwrap();
        let preferences_path = directory.path().join("preferences.json");
        let original = serde_json::to_vec_pretty(&preferences).unwrap();
        std::fs::write(&preferences_path, &original).unwrap();
        let (handle, _) = open_at(directory.path(), false, Arc::new(MemoryVault::default()));
        let owner = host(handle).unwrap();
        assert_eq!(owner.runtime_style_id(), "builtin.raw");
        assert_eq!(
            owner.backend.get_preferences().active_style_pack_id,
            "desktop.not-installed-on-ios"
        );
        assert_eq!(std::fs::read(&preferences_path).unwrap(), original);
        ol_ios_destroy(handle);
    }
}
