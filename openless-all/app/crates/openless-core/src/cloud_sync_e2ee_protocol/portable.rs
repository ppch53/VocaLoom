//! The released v1 reader retains foreign device profiles and omits all device
//! profiles from shareable exports. Carry the new kinds there at the encryption
//! boundary. The reserved profile ID cannot be a local or service device UUID.
use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{types::*, Error, Result};

const CARRIER_ID: &str = "openless:portable:v1";
// V1 devices accept objects for this profile field, but only materialize their
// own profile. Never hand the reserved profile to a native settings adapter.
const CARRIER_FIELD: &str = "androidOverlayGestureActions";

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PortableDocuments {
    documents: Vec<Positioned<LogicalDocument>>,
    tombstones: Vec<Positioned<Tombstone>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Positioned<T> {
    index: usize,
    row: T,
}

fn restore_positions<T>(rows: &mut Vec<T>, entries: Vec<Positioned<T>>) -> Result<()> {
    if entries
        .windows(2)
        .any(|pair| pair[0].index >= pair[1].index)
    {
        return Err(Error::InvalidWire("portable profile order"));
    }
    for entry in entries {
        // Older readers may contribute new rows or tombstones while relaying this profile.
        rows.insert(entry.index.min(rows.len()), entry.row);
    }
    Ok(())
}

fn uses_extension(kind: DocumentKind, id: &str) -> bool {
    kind == DocumentKind::ClipboardHistory
        || (matches!(
            kind,
            DocumentKind::ProviderCredentials | DocumentKind::Channels
        ) && id == "decision:default")
        || (kind == DocumentKind::Preferences
            && matches!(
                id,
                "decisionSettings" | "vocabularyLearningEnabled" | "vocabularyLearningSettings"
            ))
}

pub(super) fn pack(documents: &DocumentSet) -> Result<Cow<'_, DocumentSet>> {
    let mut portable = PortableDocuments::default();
    for (index, doc) in documents.documents.iter().enumerate() {
        if doc.kind == DocumentKind::DeviceProfile && doc.id == CARRIER_ID {
            return Err(Error::InvalidWire("reserved portable profile"));
        }
        if uses_extension(doc.kind, &doc.id) {
            portable.documents.push(Positioned {
                index,
                row: doc.clone(),
            });
        }
    }
    for (index, mark) in documents.tombstones.iter().enumerate() {
        if mark.kind == DocumentKind::DeviceProfile && mark.id == CARRIER_ID {
            return Err(Error::InvalidWire("reserved portable profile"));
        }
        if uses_extension(mark.kind, &mark.id) {
            portable.tombstones.push(Positioned {
                index,
                row: mark.clone(),
            });
        }
    }
    if portable.documents.is_empty() && portable.tombstones.is_empty() {
        return Ok(Cow::Borrowed(documents));
    }
    let mut set = documents.clone();
    set.documents
        .retain(|doc| !uses_extension(doc.kind, &doc.id));
    set.tombstones
        .retain(|doc| !uses_extension(doc.kind, &doc.id));
    set.documents.push(LogicalDocument {
        id: CARRIER_ID.into(),
        kind: DocumentKind::DeviceProfile,
        schema_version: 1,
        value: json!({
            "device": {"id": CARRIER_ID, "os": "openless-extension", "arch": "portable-v1", "appVersion": "1"},
            "preferences": {CARRIER_FIELD: portable},
            "channels": [],
            "providerCredentials": [],
            "windowPositions": []
        }),
    });
    Ok(Cow::Owned(set))
}

pub(super) fn unpack(mut set: DocumentSet) -> Result<DocumentSet> {
    let Some(index) = set
        .documents
        .iter()
        .position(|doc| doc.kind == DocumentKind::DeviceProfile && doc.id == CARRIER_ID)
    else {
        return Ok(set);
    };
    let mut carrier = set.documents.remove(index);
    if carrier.value["device"]["id"] != CARRIER_ID
        || carrier.value["device"]["os"] != "openless-extension"
        || carrier.value["device"]["arch"] != "portable-v1"
    {
        return Err(Error::InvalidWire("portable profile identity"));
    }
    let portable: PortableDocuments = serde_json::from_value(std::mem::take(
        &mut carrier.value["preferences"][CARRIER_FIELD],
    ))
    .map_err(|_| Error::InvalidWire("portable profile contents"))?;
    if portable
        .documents
        .iter()
        .any(|doc| !uses_extension(doc.row.kind, &doc.row.id))
        || portable
            .tombstones
            .iter()
            .any(|doc| !uses_extension(doc.row.kind, &doc.row.id))
    {
        return Err(Error::InvalidWire("portable profile document kind"));
    }
    restore_positions(&mut set.documents, portable.documents)?;
    restore_positions(&mut set.tombstones, portable.tombstones)?;
    set.validate()?;
    Ok(set)
}
