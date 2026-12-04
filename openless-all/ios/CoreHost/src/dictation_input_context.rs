//! Only the iOS host's verified, volatile inputs reach the Core prompt builder.
use futures_util::future::BoxFuture;
use openless_core::api::IosDictationContext;
use openless_core::dictation_context::{CaptureScope, EnrichedContext, PolishHistoryTurn};
use openless_core::host_document::window_from_split;
use openless_core::ports::{HostContextAdapter, HostContextCapture};
use openless_core::types::{DictationResult, InsertStatus};
use openless_core::BackendError;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

const SCENE_TTL: Duration = Duration::from_secs(120);
const CLIPBOARD_TTL_MS: u64 = 60_000;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct InputContext {
    pub(super) return_edit: Option<crate::return_learning::ReturnedEdit>,
    cursor: Option<Cursor>,
    clipboard: Option<Clipboard>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cursor {
    before: String,
    after: String,
    scene: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Clipboard {
    text: String,
    valid_for_ms: u64,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Scene {
    key: [u8; 32],
    style: String,
    translation_language: Option<String>,
}

impl Scene {
    fn new(id: Uuid, style: String, translation_language: Option<String>) -> Self {
        Self {
            key: Sha256::digest(id.as_bytes()).into(),
            style,
            translation_language,
        }
    }
}

pub(super) struct SceneHistory {
    scene: Option<Scene>,
    last_receipt: Instant,
    turns: VecDeque<PolishHistoryTurn>,
}

impl Default for SceneHistory {
    fn default() -> Self {
        Self {
            scene: None,
            last_receipt: Instant::now(),
            turns: VecDeque::new(),
        }
    }
}

impl SceneHistory {
    fn context(
        &mut self,
        scene: Option<&Scene>,
        now: Instant,
        vocabulary: &[String],
    ) -> (Vec<PolishHistoryTurn>, Vec<String>) {
        if self.scene.as_ref() != scene || now.duration_since(self.last_receipt) >= SCENE_TTL {
            self.turns.clear();
            self.scene = scene.cloned();
        }
        let mut terms = Vec::new();
        for term in vocabulary
            .iter()
            .filter(|term| (2..=48).contains(&term.chars().count()))
        {
            if terms.len() == 8 {
                break;
            }
            if self
                .turns
                .iter()
                .any(|turn| turn.polished_text.contains(term))
                && !terms.contains(term)
            {
                terms.push(term.clone());
            }
        }
        (self.turns.iter().cloned().collect(), terms)
    }

    pub(super) fn record(&mut self, scene: &Scene, result: &DictationResult, now: Instant) {
        if self.scene.as_ref() != Some(scene)
            || !matches!(
                result.inserted,
                InsertStatus::Inserted | InsertStatus::PasteSent
            )
            || result.polished_text.trim().is_empty()
            || result.raw_text.trim().is_empty()
        {
            return;
        }
        self.last_receipt = now;
        self.turns.push_front(PolishHistoryTurn {
            raw_text: result.raw_text.chars().take(600).collect(),
            polished_text: result.polished_text.chars().take(600).collect(),
        });
        self.turns.truncate(3);
    }

    pub(super) fn clear(&mut self) {
        self.scene = None;
        self.turns.clear();
    }
}

#[derive(Default)]
pub(super) struct ClipboardReader {
    clipboard: Arc<Mutex<Option<(Instant, String)>>>,
}
impl ClipboardReader {
    fn attach(clipboard: Option<Clipboard>) -> Self {
        let reader = Self::default();
        let Some(clipboard) = clipboard else {
            return reader;
        };
        if clipboard.text.trim().is_empty()
            || clipboard.text.len() > 9_600
            || clipboard.text.chars().count() > 2_400
            || !(1..=CLIPBOARD_TTL_MS).contains(&clipboard.valid_for_ms)
        {
            return reader;
        }
        let deadline = Instant::now() + Duration::from_millis(clipboard.valid_for_ms);
        *reader.clipboard.lock().unwrap() = Some((deadline, clipboard.text));
        let slot = Arc::downgrade(&reader.clipboard);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                tokio::time::sleep_until(deadline.into()).await;
                if let Some(slot) = slot.upgrade() {
                    slot.lock().unwrap().take();
                }
            });
        }
        reader
    }
}
impl HostContextAdapter for ClipboardReader {
    fn capture(&self, _: bool) -> BoxFuture<'static, Result<HostContextCapture, BackendError>> {
        Box::pin(async { Ok(HostContextCapture::default()) })
    }

    fn cancel_enriched(&self) {
        self.clipboard.lock().unwrap().take();
    }

    fn take_enriched(&self, _: Duration) -> BoxFuture<'static, Option<EnrichedContext>> {
        let clipboard = self.clipboard.lock().unwrap().take();
        Box::pin(async move {
            let (deadline, text) = clipboard?;
            (Instant::now() < deadline).then_some(EnrichedContext {
                scope: CaptureScope::Full,
                window_visible: Some(text),
                layers: "clipboard=1".into(),
                ..Default::default()
            })
        })
    }
}

impl InputContext {
    pub(super) fn prepare(
        self,
        history: &mut SceneHistory,
        vocabulary: &[String],
        style: String,
        translation: Option<String>,
        allow_cursor: bool,
        allow_clipboard: bool,
    ) -> (IosDictationContext, Arc<ClipboardReader>, Option<Scene>) {
        let cursor = self.cursor.filter(|cursor| {
            allow_cursor
                && !cursor.scene.is_nil()
                && cursor.before.len() <= 2_400
                && cursor.after.len() <= 800
                && cursor.before.chars().count() <= 600
                && cursor.after.chars().count() <= 200
        });
        let scene = cursor
            .as_ref()
            .map(|cursor| Scene::new(cursor.scene, style, translation));
        let cursor_context = cursor
            .and_then(|cursor| window_from_split(&cursor.before, &cursor.after, 800))
            .map(|window| {
                openless_core::prompts::cursor_context_input(window.before(), window.after())
            });
        let (prior_turns, recent_session_terms) =
            history.context(scene.as_ref(), Instant::now(), vocabulary);
        let clipboard = ClipboardReader::attach(self.clipboard.filter(|_| allow_clipboard));
        (
            IosDictationContext {
                cursor_context,
                prior_turns,
                recent_session_terms,
            },
            Arc::new(clipboard),
            scene,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openless_core::prompt_compose::{render_context_envelope, ContextEnvelope};
    use openless_core::types::SessionId;

    #[tokio::test]
    async fn cursor_and_clipboard_use_distinct_core_envelopes() {
        let mut history = SceneHistory::default();
        let (context, reader, _) = InputContext {
            return_edit: None,
            cursor: Some(Cursor {
                before: "Cursor nearby".into(),
                after: "following".into(),
                scene: Uuid::new_v4(),
            }),
            clipboard: Some(Clipboard {
                text: "VocaLoom Project: Clipboard-only evidence".into(),
                valid_for_ms: 10_000,
            }),
        }
        .prepare(&mut history, &[], "builtin.polish".into(), None, true, true);
        let enriched = reader.take_enriched(Duration::ZERO).await.unwrap();
        assert_eq!(enriched.scope, CaptureScope::Full);
        assert!(reader.take_enriched(Duration::ZERO).await.is_none());
        let cursor_prompt = openless_core::prompts::cursor_context_block(
            context.cursor_context.as_deref().unwrap(),
        )
        .unwrap();
        let clipboard_prompt = render_context_envelope(&ContextEnvelope {
            window_visible: enriched.window_visible,
            ..Default::default()
        })
        .unwrap()
        .text;
        assert!(cursor_prompt.contains("<cursor_context>"));
        assert!(cursor_prompt.contains("Cursor nearby"));
        assert!(!cursor_prompt.contains("Clipboard-only evidence"));
        assert!(clipboard_prompt.contains("<window_visible_context>"));
        assert!(clipboard_prompt.contains("Clipboard-only evidence"));
        assert!(!clipboard_prompt.contains("Cursor nearby"));
    }

    #[test]
    fn only_receipted_turns_are_available_and_a_new_document_key_clears_the_scene() {
        let mut history = SceneHistory::default();
        let first = Scene::new(Uuid::new_v4(), "builtin.polish".into(), None);
        let next = Scene::new(Uuid::new_v4(), "builtin.polish".into(), None);
        let now = Instant::now();
        assert!(history.context(Some(&first), now, &[]).0.is_empty());
        let mut result = DictationResult {
            session_id: SessionId::new(),
            raw_text: "vocal loom".into(),
            polished_text: "VocaLoom".into(),
            polish_source: None,
            duration_ms: 100,
            inserted: InsertStatus::NotRequested,
        };
        history.record(&first, &result, now);
        assert!(history.context(Some(&first), now, &[]).0.is_empty());
        result.inserted = InsertStatus::PasteSent;
        history.record(&first, &result, now);
        let (turns, terms) =
            history.context(Some(&first), now, &["VocaLoom".into(), "Unrelated".into()]);
        assert_eq!(turns.len(), 1);
        assert_eq!(terms, ["VocaLoom"]);
        assert_ne!(first.key, next.key);
        assert!(history.context(Some(&next), now, &[]).0.is_empty());
        assert!(history.context(None, now, &[]).0.is_empty());
    }
}
