//! A received edit is already bounded to one verified dictation insertion.
//! Decisions remain proposals until a distinct user action reaches Core.
use openless_core::host_document::{
    learned_rules_with_max_chars, minimal_edit, EditPair, EditTracker, Outcome, TrackerConfig,
    TrackerEvent,
};
use openless_core::BackendError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use uuid::Uuid;

use crate::{error, BackendErrorCode, Host};

const OFFER_TTL: Duration = Duration::from_secs(30);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReturnedEdit {
    receipt: Uuid,
    original: String,
    edited: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LearnedWord {
    id: String,
    phrase: String,
}

#[derive(Default)]
pub(super) struct ReturnLearning {
    session: Option<Uuid>,
    proposals: Vec<(LearnedWord, Instant)>,
}

impl ReturnLearning {
    pub(super) fn begin(&mut self, session: Option<Uuid>) {
        self.session = session;
        self.proposals.clear();
    }

    fn publish(&mut self, client: Uuid, words: Vec<String>) -> Option<Vec<&LearnedWord>> {
        if self.session != Some(client) {
            return None;
        }
        let expires = Instant::now() + OFFER_TTL;
        self.proposals = words
            .into_iter()
            .take(2)
            .map(|phrase| {
                (
                    LearnedWord {
                        id: Uuid::new_v4().to_string(),
                        phrase,
                    },
                    expires,
                )
            })
            .collect();
        Some(self.proposals.iter().map(|(word, _)| word).collect())
    }

    fn take(&mut self, id: &str) -> Option<LearnedWord> {
        let now = Instant::now();
        self.proposals.retain(|(_, expires)| *expires > now);
        let position = self.proposals.iter().position(|(word, _)| word.id == id)?;
        Some(self.proposals.swap_remove(position).0)
    }
}

fn settle(edit: ReturnedEdit) -> Result<EditPair, &'static str> {
    if edit.receipt.is_nil() {
        return Err("fieldChanged");
    }
    if edit.original.chars().count() > 500 || edit.edited.chars().count() > 500 {
        return Err("tooLong");
    }
    if edit.original.trim().is_empty() || edit.edited.trim().is_empty() {
        return Err("empty");
    }
    let now = Instant::now();
    let mut tracker = EditTracker::new(
        edit.original.clone(),
        edit.receipt.to_string(),
        TrackerConfig::default(),
        now,
    );
    tracker.on_event(TrackerEvent::Snapshot {
        text: edit.original,
        at: now,
    });
    tracker.on_event(TrackerEvent::Snapshot {
        text: edit.edited,
        at: now,
    });
    let Outcome::Settled(settlement) = tracker.on_event(TrackerEvent::NextDictation { at: now })
    else {
        return Err("noChange");
    };
    let pair = minimal_edit(&settlement.original_full, &settlement.edited_full)
        .ok_or("noChange")?;
    if pair.source.is_empty()
        || pair.target.is_empty()
        || (pair.before.is_empty() && pair.after.is_empty())
    {
        return Err("noChange");
    }
    Ok(pair)
}

impl Host {
    fn log_return_edit(
        &self,
        before: &str,
        after: &str,
        edit: Option<&EditPair>,
        skipped_reason: Option<&str>,
    ) {
        use openless_core::diagnostic_log as diag;
        self.backend
            .diagnostic_log()
            .append(&diag::DiagnosticRecord::ReturnEdit(diag::ReturnEditRecord {
                base: diag::DiagnosticBase {
                    kind: diag::DiagnosticKind::ReturnEdit,
                    id: Uuid::new_v4().to_string(),
                    timestamp: diag::timestamp_now(),
                    platform: "ios".into(),
                },
                before: Some(diag::truncate_field(before, diag::MAX_TEXT_CHARS)),
                after: Some(diag::truncate_field(after, diag::MAX_TEXT_CHARS)),
                diff_summary: edit.map(|edit| {
                    diag::truncate_field(
                        &format!("{} → {}", edit.source, edit.target),
                        diag::MAX_TEXT_CHARS,
                    )
                }),
                skipped_reason: skipped_reason.map(str::to_string),
            }));
    }

    pub(super) fn review_return_edit(
        self: &std::sync::Arc<Self>,
        client: Uuid,
        edit: ReturnedEdit,
    ) {
        let (original, edited) = (edit.original.clone(), edit.edited.clone());
        let edit = match settle(edit) {
            Ok(edit) => edit,
            Err(reason) => {
                self.log_return_edit(&original, &edited, None, Some(reason));
                return;
            }
        };
        let preferences = self.backend.get_preferences();
        let rules = learned_rules_with_max_chars(
            &edit,
            preferences
                .vocabulary_learning_settings
                .normalized()
                .max_phrase_chars as usize,
        );
        if rules.is_empty() {
            self.log_return_edit(&original, &edited, Some(&edit), Some("noCandidates"));
            return;
        }
        self.log_return_edit(&original, &edited, Some(&edit), None);
        let owner = self.clone();
        self.executor.spawn(async move {
            let words = owner.backend.ios_preview_learning(&edit, rules).await;
            if words.is_empty() {
                return;
            }
            let event = {
                let mut learning = owner.return_learning.lock().unwrap();
                let Some(proposals) = learning.publish(client, words) else {
                    return;
                };
                json!({"kind":"returnLearning","clientSessionID":client,"learnedWords":proposals})
            };
            owner.broker.emit(event);
        });
    }

    pub(super) fn confirm_return_word(&self, id: &str) -> Result<Value, BackendError> {
        let word = self
            .return_learning
            .lock()
            .unwrap()
            .take(id)
            .ok_or_else(|| {
                error(
                    BackendErrorCode::InvalidState,
                    "vocabulary_proposal_expired",
                )
            })?;
        let entry = self
            .backend
            .ios_confirm_learned_word(word.phrase)?
            .ok_or_else(|| error(BackendErrorCode::InvalidState, "vocabulary_entry_exists"))?;
        crate::vocabulary_bridge::confirm_explicit_edit(
            &self.backend,
            &self.translation_directory,
            &entry.id,
            &entry.phrase,
        )?;
        Ok(json!({"id":entry.id,"phrase":entry.phrase}))
    }

    pub(super) fn undo_return_word(&self, id: &str) -> Result<Value, BackendError> {
        let undone = self.backend.undo_auto_learned(id)?;
        if undone {
            crate::vocabulary_bridge::invalidate_entry(&self.translation_directory, id)?;
        }
        Ok(json!({"undone":undone}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openless_core::{BackendConfig, BackendDependencies, OpenLessBackend};

    #[test]
    fn next_dictation_settles_small_phrase_edit_without_the_host_field() {
        let pair = settle(ReturnedEdit {
            receipt: Uuid::new_v4(),
            original: "Discuss Vocal Room in tomorrow's planning session.".into(),
            edited: "Discuss VocaLoom in tomorrow's planning session.".into(),
        })
        .expect("small edit");
        assert!(pair.source.len() < 20);
        assert!(pair.target.len() < 20);
        assert!(pair.before.contains("Discuss"));
        assert_eq!(
            settle(ReturnedEdit {
                receipt: Uuid::new_v4(),
                original: "long original field".into(),
                edited: "other".into(),
            }),
            Err("noChange")
        );
    }

    #[test]
    fn confirmation_is_one_shot_and_undo_targets_only_the_created_dictionary_id() {
        let dir = tempfile::tempdir().unwrap();
        let backend = OpenLessBackend::new(
            BackendConfig {
                data_dir: dir.path().into(),
                ..Default::default()
            },
            BackendDependencies::unsupported(),
        )
        .unwrap();
        let existing = backend.add_vocabulary("Existing".into(), None).unwrap();
        let session = Uuid::new_v4();
        let mut learning = ReturnLearning::default();
        learning.begin(Some(session));
        let id = learning.publish(session, vec!["VocaLoom".into()]).unwrap()[0]
            .id
            .clone();
        assert_eq!(backend.list_vocabulary().unwrap().len(), 1);
        let word = learning.take(&id).unwrap();
        assert!(learning.take(&id).is_none());
        let added = backend
            .ios_confirm_learned_word(word.phrase)
            .unwrap()
            .unwrap();
        assert!(!backend.undo_auto_learned(&existing.id).unwrap());
        assert!(backend.undo_auto_learned(&added.id).unwrap());
        assert!(!backend.undo_auto_learned(&added.id).unwrap());
        assert_eq!(backend.list_vocabulary().unwrap()[0].id, existing.id);
    }
}
