use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::cloud_sync_e2ee_protocol::types::{DocumentKind, LogicalDocument};

use super::{DocumentError, DocumentResult};

pub const CLIPBOARD_HISTORY_ID: &str = "text";
const MAX_TEXT_BYTES: usize = 256 * 1024;
const MAX_HISTORY_JSON_BYTES: usize = 512 * 1024;
pub const MAX_CLIPBOARD_RECORDS: usize = 200;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClipboardText {
    pub id: uuid::Uuid,
    pub text: String,
    pub copied_at_ms: i64,
    pub source_device: String,
}

impl fmt::Debug for ClipboardText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ClipboardText([REDACTED])")
    }
}

impl Drop for ClipboardText {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

fn valid(entry: &ClipboardText) -> bool {
    !entry.id.is_nil()
        && !entry.text.is_empty()
        && entry.text.len() <= MAX_TEXT_BYTES
        && entry.copied_at_ms > 0
        && entry.copied_at_ms < 253_402_300_800_000
        && !entry.source_device.is_empty()
        && entry.source_device.len() <= 128
        && !entry.source_device.chars().any(char::is_control)
}

pub(crate) fn read_clipboard(doc: &LogicalDocument) -> DocumentResult<Vec<ClipboardText>> {
    if doc.kind != DocumentKind::ClipboardHistory || doc.id != CLIPBOARD_HISTORY_ID {
        return Err(DocumentError::InvalidDocument);
    }
    let entries: Vec<ClipboardText> = super::validate::deserialize(&doc.value)?;
    if entries.len() > MAX_CLIPBOARD_RECORDS
        || !entries.iter().all(valid)
        || serde_json::to_vec(&doc.value)
            .map_err(|_| DocumentError::InvalidDocument)?
            .len()
            > MAX_HISTORY_JSON_BYTES
    {
        return Err(DocumentError::InvalidDocument);
    }
    Ok(entries)
}

/// Newest wins by timestamp, then stable source and ID. JSON byte counting
/// includes escaping and metadata, so control characters cannot inflate the budget.
pub fn merge_clipboard(mut entries: Vec<ClipboardText>, limit: usize) -> Vec<ClipboardText> {
    entries.retain(valid);
    entries.sort_unstable_by(|a, b| {
        (b.copied_at_ms, &b.source_device, b.id, &b.text).cmp(&(
            a.copied_at_ms,
            &a.source_device,
            a.id,
            &a.text,
        ))
    });
    let mut ids = HashSet::new();
    let mut texts = HashSet::new();
    let mut bytes = 2;
    let mut merged = Vec::new();
    for entry in &entries {
        if merged.len() >= limit.min(MAX_CLIPBOARD_RECORDS) {
            break;
        }
        if !ids.insert(entry.id) || !texts.insert(entry.text.as_str()) {
            continue;
        }
        let Ok(json) = serde_json::to_vec(entry) else {
            continue;
        };
        let size = json.len() + usize::from(!merged.is_empty());
        if bytes + size > MAX_HISTORY_JSON_BYTES {
            continue;
        }
        bytes += size;
        merged.push(entry.clone());
    }
    merged
}

pub(crate) fn clipboard_document(entries: &[ClipboardText]) -> DocumentResult<LogicalDocument> {
    Ok(LogicalDocument {
        kind: DocumentKind::ClipboardHistory,
        id: CLIPBOARD_HISTORY_ID.into(),
        schema_version: 1,
        value: serde_json::to_value(entries).map_err(|_| DocumentError::InvalidDocument)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u128, text: &str, time: i64) -> ClipboardText {
        ClipboardText {
            id: uuid::Uuid::from_u128(id),
            text: text.into(),
            copied_at_ms: time,
            source_device: format!("fixture-{id}"),
        }
    }

    #[test]
    fn merges_by_time_and_deduplicates_with_an_encoded_size_budget() {
        let entries = vec![
            entry(1, "duplicate", 2),
            entry(2, "duplicate", 3),
            entry(3, "local", 1),
        ];
        let merged = merge_clipboard(entries.clone(), 2);
        assert_eq!(merged, vec![entries[1].clone(), entries[2].clone()]);
        assert_eq!(
            merge_clipboard(entries.into_iter().rev().collect(), 1),
            vec![merged[0].clone()]
        );
        let escaped = "\0".repeat(100_000);
        let huge = entry(4, &escaped, 5);
        assert_eq!(
            merge_clipboard(vec![huge, merged[0].clone()], 10),
            vec![merged[0].clone()]
        );
        let mut doc = clipboard_document(&merged).unwrap();
        doc.value[0]["image"] = "base64".into();
        assert!(read_clipboard(&doc).is_err());
    }
}
