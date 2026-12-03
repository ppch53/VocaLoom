//! Track the last committed input-box snapshot until send, focus loss, or the next dictation.
//! A fixed five-minute lifetime bounds the platform observer. Time is passed in
//! events so composition, clearing and expiry can be tested without a window server.

use std::time::{Duration, Instant};

/// Maximum observation lifetime, measured from arming.
pub const DEFAULT_WINDOW: Duration = Duration::from_secs(5 * 60);
/// How long to wait for our own text to show up in the field before giving up.
///
/// The target app applies keystroke events tens to hundreds of ms after insertion
/// returns; a baseline read at arm time would be pre-insertion. When the app
/// transforms the text (smart quotes, autocomplete) the exact text never appears,
/// so waiting forever would silently disable learning — hence the deadline.
pub const DEFAULT_ANCHOR_TIMEOUT: Duration = Duration::from_millis(1500);
/// Blueprint's `debounceExecuteLastFocusedInfoTask` delay.
pub const DEFAULT_SNAPSHOT_DEBOUNCE: Duration = Duration::from_millis(100);
/// Only the first 1000 characters are diffed (blueprint `slice(0, 1000)`).
pub const DEFAULT_DIFF_CHARS: usize = 1000;
/// Same bound as the rest of the edit-observation path: a field too large to read
/// once per notification is not worth watching per key.
pub const DEFAULT_MAX_FIELD_UTF16: usize = 20_000;

/// Ratios behind the "large rewrite" gate. Blueprint values; configurable because
/// a user who edits in long paragraphs needs different numbers than a chat user.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModificationThresholds {
    /// Field shrank below this fraction of the original → treated as a rewrite.
    pub large_delete_ratio: f64,
    /// More than this fraction of the original removed → rewrite.
    pub removed_ratio: f64,
    /// Added plus removed characters above this multiple of the original → rewrite.
    pub changed_ratio: f64,
}

impl Default for ModificationThresholds {
    fn default() -> Self {
        Self {
            large_delete_ratio: 0.2,
            removed_ratio: 0.5,
            changed_ratio: 2.0,
        }
    }
}

impl ModificationThresholds {
    pub fn normalized(self) -> Self {
        Self {
            large_delete_ratio: self.large_delete_ratio.clamp(0.05, 0.95),
            removed_ratio: self.removed_ratio.clamp(0.1, 0.99),
            changed_ratio: self.changed_ratio.clamp(0.5, 10.0),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrackerConfig {
    pub window: Duration,
    pub anchor_timeout: Duration,
    /// Require proof that the insertion landed before accepting a baseline.
    pub require_exact_anchor: bool,
    pub snapshot_debounce: Duration,
    pub diff_chars: usize,
    pub max_field_utf16: usize,
    pub thresholds: ModificationThresholds,
}

impl Default for TrackerConfig {
    fn default() -> Self {
        Self {
            window: DEFAULT_WINDOW,
            anchor_timeout: DEFAULT_ANCHOR_TIMEOUT,
            require_exact_anchor: false,
            snapshot_debounce: DEFAULT_SNAPSHOT_DEBOUNCE,
            diff_chars: DEFAULT_DIFF_CHARS,
            max_field_utf16: DEFAULT_MAX_FIELD_UTF16,
            thresholds: ModificationThresholds::default(),
        }
    }
}

impl TrackerConfig {
    pub fn normalized(mut self) -> Self {
        self.window = self.window.clamp(Duration::from_secs(3), DEFAULT_WINDOW);
        self.anchor_timeout = self
            .anchor_timeout
            .clamp(Duration::from_millis(200), Duration::from_secs(5));
        self.snapshot_debounce = self
            .snapshot_debounce
            .clamp(Duration::from_millis(10), Duration::from_millis(1000));
        self.diff_chars = self.diff_chars.clamp(200, 4000);
        self.max_field_utf16 = self.max_field_utf16.clamp(1000, 200_000);
        self.thresholds = self.thresholds.normalized();
        self
    }
}

/// Edit keys the tracker reacts to (blueprint `Qm`). Arrows and modifiers are
/// deliberately absent: they move the caret without changing the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKey {
    Enter,
    Tab,
    Space,
    Delete,
    /// Letters, digits and the punctuation set — anything that types a character.
    Character,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TrackerEvent {
    /// Full field content as read from the platform.
    Snapshot { text: String, at: Instant },
    /// The host tried to read the field and the platform gave nothing back
    /// (element mid-rebuild, app not answering). No content to record — this
    /// exists so a pending read request is not retried in a tight loop.
    SnapshotUnavailable { at: Instant },
    /// An edit key was pressed while the window was armed.
    EditKey { key: EditKey, at: Instant },
    /// The platform re-checked which input box has focus.
    Identity { changed: bool, at: Instant },
    /// Native IME preedit must stay out of committed snapshots.
    Composition { active: bool, at: Instant },
    /// The shortcut was pressed again while the same field is still focused.
    NextDictation { at: Instant },
    /// Periodic rotation (blueprint channel A polls once per second).
    Tick { at: Instant },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    NextDictation,
    SwitchInputBox,
    ClearInputBox,
}

impl Trigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Trigger::NextDictation => "next_dictation",
            Trigger::SwitchInputBox => "switch_input_box",
            Trigger::ClearInputBox => "clear_input_box",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscardReason {
    /// Our text never appeared in the field: the insertion was rejected,
    /// transformed beyond recognition, or landed somewhere else entirely.
    NotAnchored,
    /// The field content is unchanged — the user did not fix anything.
    NoModification,
    /// Gate 1: our sentence is still there verbatim, the user kept writing after it.
    Continuation,
    /// Gate 2: too much of the field changed to call this a correction.
    LargeModification,
    /// Field larger than the observation limit.
    FieldTooLarge,
    /// The focus or dictation boundary occurred during IME preedit.
    Composing,
    /// Observation reached its lifetime without a semantic boundary.
    TimedOut,
    /// Nothing to compare (no inserted text, or an empty baseline).
    Empty,
}

impl DiscardReason {
    pub fn as_str(self) -> &'static str {
        match self {
            DiscardReason::NotAnchored => "not_anchored",
            DiscardReason::NoModification => "no_modification",
            DiscardReason::Continuation => "continuation",
            DiscardReason::LargeModification => "large_modification",
            DiscardReason::FieldTooLarge => "field_too_large",
            DiscardReason::Composing => "composing",
            DiscardReason::TimedOut => "timed_out",
            DiscardReason::Empty => "empty",
        }
    }
}

/// Result of the local character-level diff (`analysisModification`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModificationStats {
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
    pub original_len: usize,
    pub is_large_modify: bool,
}

/// A local-small-edit boundary: the pair worth showing to the user (Step 9 sends
/// it to the prompt LLM; Step 8 still ends in the existing suggestion card).
#[derive(Debug, Clone, PartialEq)]
pub struct Settlement {
    pub trigger: Trigger,
    /// Field content right after our insertion landed.
    pub original_full: String,
    /// Field content at the boundary — for `ClearInputBox`, the last non-empty
    /// snapshot, because the field itself is empty by then.
    pub edited_full: String,
    pub modification: ModificationStats,
    pub elapsed_ms: u64,
}

/// What the host should do next.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Keep watching; `next_snapshot_due` (if any) says when to read the field.
    Tracking,
    /// Terminal: hand the settlement to the Core and disarm.
    Settled(Box<Settlement>),
    /// Terminal: nothing worth learning, disarm.
    Discarded(DiscardReason),
}

/// Sliding-window edit tracker. One instance per insertion.
#[derive(Debug)]
pub struct EditTracker {
    refined_text: String,
    input_box_id: String,
    config: TrackerConfig,
    armed_at: Instant,
    anchored: bool,
    anchor_deadline: Instant,
    /// Whether the host ever managed to read the field. Without a single read
    /// there is nothing to anchor to; see [`DiscardReason::NotAnchored`].
    saw_snapshot: bool,
    original_full: String,
    current_full: String,
    deadline: Instant,
    snapshot_due: Option<Instant>,
    composing: bool,
    finished: bool,
}

impl EditTracker {
    /// `input_box_id` is the host's input-box fingerprint; identity changes are
    /// the host's job to detect (it owns AX), the tracker only reacts.
    pub fn new(
        refined_text: String,
        input_box_id: String,
        config: TrackerConfig,
        at: Instant,
    ) -> Self {
        let config = config.normalized();
        Self {
            refined_text,
            input_box_id,
            anchor_deadline: at + config.anchor_timeout,
            deadline: at + config.window,
            armed_at: at,
            config,
            anchored: false,
            saw_snapshot: false,
            original_full: String::new(),
            current_full: String::new(),
            snapshot_due: None,
            composing: false,
            finished: false,
        }
    }

    /// Debounce whole-field reads after edit keys, including Enter.
    pub fn next_snapshot_due(&self) -> Option<Instant> {
        self.snapshot_due
    }

    pub fn is_anchored(&self) -> bool {
        self.anchored
    }

    /// A terminal outcome consumes the observation; later callbacks are ignored.
    pub fn on_event(&mut self, event: TrackerEvent) -> Outcome {
        if self.finished {
            return Outcome::Tracking;
        }
        let at = match &event {
            TrackerEvent::Snapshot { at, .. }
            | TrackerEvent::SnapshotUnavailable { at }
            | TrackerEvent::EditKey { at, .. }
            | TrackerEvent::Identity { at, .. }
            | TrackerEvent::Composition { at, .. }
            | TrackerEvent::NextDictation { at }
            | TrackerEvent::Tick { at } => *at,
        };
        let outcome = if at >= self.deadline {
            Outcome::Discarded(DiscardReason::TimedOut)
        } else {
            match event {
                TrackerEvent::Snapshot { text, .. } => self.on_snapshot(text, at),
                TrackerEvent::SnapshotUnavailable { .. } => {
                    self.snapshot_due = None;
                    Outcome::Tracking
                }
                TrackerEvent::EditKey { .. } => {
                    self.snapshot_due = Some(at + self.config.snapshot_debounce);
                    Outcome::Tracking
                }
                TrackerEvent::Composition { active, .. } => {
                    self.composing = active;
                    Outcome::Tracking
                }
                TrackerEvent::Identity { changed: true, .. } => {
                    self.settle(Trigger::SwitchInputBox, at)
                }
                TrackerEvent::NextDictation { .. } => self.settle(Trigger::NextDictation, at),
                TrackerEvent::Tick { .. } if !self.anchored && at >= self.anchor_deadline => {
                    if self.saw_snapshot && !self.config.require_exact_anchor {
                        self.anchor(self.current_full.clone());
                        Outcome::Tracking
                    } else {
                        Outcome::Discarded(DiscardReason::NotAnchored)
                    }
                }
                _ => Outcome::Tracking,
            }
        };
        self.finished = !matches!(outcome, Outcome::Tracking);
        outcome
    }

    fn on_snapshot(&mut self, text: String, at: Instant) -> Outcome {
        self.snapshot_due = None;
        if self.composing {
            return Outcome::Tracking;
        }
        if text.encode_utf16().count() > self.config.max_field_utf16 {
            return Outcome::Discarded(DiscardReason::FieldTooLarge);
        }
        if !self.anchored && self.config.require_exact_anchor && at >= self.anchor_deadline {
            return Outcome::Discarded(DiscardReason::NotAnchored);
        }
        self.saw_snapshot = true;
        if self.anchored && text.trim().is_empty() && !self.current_full.trim().is_empty() {
            return self.settle(Trigger::ClearInputBox, at);
        }
        self.current_full = text;
        if !self.anchored
            && (includes_refined_text(&self.current_full, &self.refined_text)
                || at >= self.anchor_deadline)
        {
            self.anchor(self.current_full.clone());
        }
        Outcome::Tracking
    }

    fn anchor(&mut self, text: String) {
        self.anchored = true;
        self.original_full = text;
        self.snapshot_due = None;
    }

    /// The two local gates plus the "was there any change at all" filter.
    fn settle(&mut self, trigger: Trigger, at: Instant) -> Outcome {
        if self.composing {
            return Outcome::Discarded(DiscardReason::Composing);
        }
        if !self.anchored {
            return Outcome::Discarded(DiscardReason::NotAnchored);
        }
        let edited_full = self.current_full.clone();
        let original_full = self.original_full.clone();
        if self.refined_text.trim().is_empty() || original_full.trim().is_empty() {
            return Outcome::Discarded(DiscardReason::Empty);
        }
        let modification = analysis_modification_tuned(
            &original_full,
            &edited_full,
            &self.config.thresholds,
            self.config.diff_chars,
        );
        if normalize_text(&original_full) == normalize_text(&edited_full) {
            return Outcome::Discarded(DiscardReason::NoModification);
        }
        // Gate 1 — the sentence survived untouched: the user was writing, not fixing.
        if includes_refined_text(&edited_full, &self.refined_text) {
            return Outcome::Discarded(DiscardReason::Continuation);
        }
        // Gate 2 — too much of the field moved: a rewrite is not a correction.
        if modification.is_large_modify {
            return Outcome::Discarded(DiscardReason::LargeModification);
        }
        Outcome::Settled(Box::new(Settlement {
            trigger,
            original_full,
            edited_full,
            modification,
            elapsed_ms: at.saturating_duration_since(self.armed_at).as_millis() as u64,
        }))
    }

    /// Fingerprint the host computed for the field this tracker is bound to.
    pub fn input_box_id(&self) -> &str {
        &self.input_box_id
    }
}

/// Strip everything that is layout rather than content (blueprint `normalizeText`):
/// line breaks and the zero-width/BOM family. Two fields that differ only in those
/// are the same text to a reader, and the local gates must agree with the reader.
pub fn normalize_text(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !matches!(
                c,
                '\r' | '\n'
                    | '\u{200b}'
                    | '\u{200c}'
                    | '\u{200d}'
                    | '\u{200e}'
                    | '\u{200f}'
                    | '\u{feff}'
            )
        })
        .collect()
}

/// Gate 1 predicate: is our inserted sentence still there, verbatim?
pub fn includes_refined_text(current: &str, refined: &str) -> bool {
    if refined.trim().is_empty() {
        return false;
    }
    normalize_text(current).contains(&normalize_text(refined))
}

/// Local pre-filter with the default thresholds.
pub fn analysis_modification(original: &str, edited: &str, diff_chars: usize) -> ModificationStats {
    analysis_modification_tuned(
        original,
        edited,
        &ModificationThresholds::default(),
        diff_chars,
    )
}

/// Blueprint `analysisModification`: character counts on the first `diff_chars`
/// characters, then three ratio tests.
///
/// Deviation from the blueprint, on purpose: it mixes raw lengths (test 1) with
/// normalized ones (tests 2–3), which makes the same edit pass or fail depending
/// on where the user's line breaks happen to sit. Both sides are normalized here.
pub fn analysis_modification_tuned(
    original: &str,
    edited: &str,
    thresholds: &ModificationThresholds,
    diff_chars: usize,
) -> ModificationStats {
    let original_norm = normalize_text(&first_chars(original, diff_chars));
    let edited_norm = normalize_text(&first_chars(edited, diff_chars));
    let (added, removed) = diff_counts(&original_norm, &edited_norm);
    let changed = added + removed;
    let original_len = original_norm.chars().count();
    let edited_len = edited_norm.chars().count();
    let is_large_modify = (original_len == 0 && edited_len > 0)
        || (edited_len as f64) < (original_len as f64) * thresholds.large_delete_ratio
        || (removed as f64) > (original_len as f64) * thresholds.removed_ratio
        || (changed as f64) > (original_len as f64) * thresholds.changed_ratio;
    ModificationStats {
        added,
        removed,
        changed,
        original_len,
        is_large_modify,
    }
}

fn first_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    text.chars().take(limit).collect()
}

/// Added/removed character counts between the two normalized strings.
///
/// jsdiff's `diffChars` reports a replaced run as removed **and** added; that is
/// what the thresholds in the blueprint were tuned against, so the counts here are
/// produced the same way: strip the common prefix and suffix, then count the still
/// common characters inside what is left (LCS) as unchanged.
fn diff_counts(original: &str, edited: &str) -> (usize, usize) {
    let old: Vec<char> = original.chars().collect();
    let new: Vec<char> = edited.chars().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let max_suffix = (old.len() - prefix).min(new.len() - prefix);
    let suffix = (0..max_suffix)
        .take_while(|i| old[old.len() - 1 - i] == new[new.len() - 1 - i])
        .count();
    let old_middle = &old[prefix..old.len() - suffix];
    let new_middle = &new[prefix..new.len() - suffix];
    if old_middle.is_empty() || new_middle.is_empty() {
        return (new_middle.len(), old_middle.len());
    }
    let common = longest_common_subsequence(old_middle, new_middle);
    (
        new_middle.len().saturating_sub(common),
        old_middle.len().saturating_sub(common),
    )
}

/// Cell budget for the LCS table. Above it the middle spans are reported as having
/// nothing in common: `changed` is then over-counted, which can only make the
/// "large rewrite" gate discard more, never less.
const LCS_CELL_BUDGET: usize = 250_000;

fn longest_common_subsequence(a: &[char], b: &[char]) -> usize {
    if a.len().saturating_mul(b.len()) > LCS_CELL_BUDGET {
        return 0;
    }
    let mut previous = vec![0usize; b.len() + 1];
    let mut current = vec![0usize; b.len() + 1];
    for left in a {
        for (index, right) in b.iter().enumerate() {
            current[index + 1] = if left == right {
                previous[index] + 1
            } else {
                previous[index + 1].max(current[index])
            };
        }
        std::mem::swap(&mut previous, &mut current);
        current.fill(0);
    }
    previous[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOX: &str = "box-1";

    fn new_tracker(refined: &str, at: Instant) -> EditTracker {
        EditTracker::new(
            refined.to_string(),
            BOX.to_string(),
            TrackerConfig::default(),
            at,
        )
    }

    fn snapshot(tracker: &mut EditTracker, text: &str, at: Instant) -> Outcome {
        tracker.on_event(TrackerEvent::Snapshot {
            text: text.to_string(),
            at,
        })
    }

    fn settled(outcome: &Outcome) -> &Settlement {
        match outcome {
            Outcome::Settled(settlement) => settlement,
            other => panic!("expected a settlement, got {other:?}"),
        }
    }

    #[test]
    fn a_pause_over_fifteen_seconds_and_enter_leave_the_draft_open() {
        let start = Instant::now();
        let mut tracker = new_tracker("识别车", start);
        snapshot(&mut tracker, "请把识别车的方案发给我", start);
        snapshot(
            &mut tracker,
            "请把识别出的方案发给我",
            start + Duration::from_secs(1),
        );
        let at = start + Duration::from_secs(20);
        assert_eq!(
            tracker.on_event(TrackerEvent::Tick { at }),
            Outcome::Tracking
        );
        tracker.on_event(TrackerEvent::EditKey {
            key: EditKey::Enter,
            at,
        });
        assert_eq!(
            tracker.next_snapshot_due(),
            Some(at + DEFAULT_SNAPSHOT_DEBOUNCE)
        );
        assert_eq!(
            snapshot(
                &mut tracker,
                "请把识别出的方案发给我",
                at + DEFAULT_SNAPSHOT_DEBOUNCE
            ),
            Outcome::Tracking
        );

        let outcome = snapshot(&mut tracker, "", at + Duration::from_secs(1));
        let result = settled(&outcome);
        assert_eq!(result.trigger, Trigger::ClearInputBox);
        assert_eq!(result.original_full, "请把识别车的方案发给我");
        assert_eq!(result.edited_full, "请把识别出的方案发给我");
    }

    #[test]
    fn a_second_dictation_settles_the_latest_complete_draft_once() {
        let start = Instant::now();
        let mut tracker = new_tracker("已有扣得克斯版本", start);
        snapshot(&mut tracker, "已有扣得克斯版本可以测试", start);
        let at = start + Duration::from_secs(16);
        snapshot(&mut tracker, "已有 Codex 版本可以测试", at);
        let outcome = tracker.on_event(TrackerEvent::NextDictation { at });
        let result = settled(&outcome);
        assert_eq!(result.trigger, Trigger::NextDictation);
        assert_eq!(result.edited_full, "已有 Codex 版本可以测试");
        assert_eq!(
            tracker.on_event(TrackerEvent::NextDictation { at }),
            Outcome::Tracking
        );
    }

    #[test]
    fn loss_of_focus_discards_uncommitted_composition() {
        let start = Instant::now();
        let mut tracker = new_tracker("识别车", start);
        snapshot(&mut tracker, "记录识别车结果", start);
        let at = start + Duration::from_secs(1);
        tracker.on_event(TrackerEvent::Composition { active: true, at });
        snapshot(&mut tracker, "记录识别ch结果", at);
        assert_eq!(
            tracker.on_event(TrackerEvent::Identity { changed: true, at }),
            Outcome::Discarded(DiscardReason::Composing)
        );
    }

    #[test]
    fn focus_loss_settles_committed_edits_and_rejects_continuation_or_rewrites() {
        let start = Instant::now();
        for (after, expected) in [
            ("记录识别出结果", None),
            (
                "记录识别车结果，然后继续。",
                Some(DiscardReason::Continuation),
            ),
            (
                "请把之前所有工作全部停止",
                Some(DiscardReason::LargeModification),
            ),
        ] {
            let mut tracker = new_tracker("识别车", start);
            snapshot(&mut tracker, "记录识别车结果", start);
            let at = start + Duration::from_secs(1);
            snapshot(&mut tracker, after, at);
            let outcome = tracker.on_event(TrackerEvent::Identity { changed: true, at });
            match expected {
                Some(reason) => assert_eq!(outcome, Outcome::Discarded(reason)),
                None => assert_eq!(settled(&outcome).trigger, Trigger::SwitchInputBox),
            }
        }
    }

    #[test]
    fn five_minutes_discards_even_a_recent_edit() {
        let start = Instant::now();
        let mut tracker = new_tracker("识别车", start);
        snapshot(&mut tracker, "记录识别车结果", start);
        snapshot(
            &mut tracker,
            "记录识别出结果",
            start + DEFAULT_WINDOW - Duration::from_secs(1),
        );
        assert_eq!(
            tracker.on_event(TrackerEvent::Tick {
                at: start + DEFAULT_WINDOW
            }),
            Outcome::Discarded(DiscardReason::TimedOut)
        );
    }

    #[test]
    fn a_field_that_transformed_the_insertion_can_still_anchor() {
        let start = Instant::now();
        let mut tracker = new_tracker("识别车", start);
        snapshot(&mut tracker, "别人的文字", start);
        assert!(!tracker.is_anchored());
        tracker.on_event(TrackerEvent::Tick {
            at: start + DEFAULT_ANCHOR_TIMEOUT,
        });
        assert!(tracker.is_anchored());
    }

    #[test]
    fn a_field_that_could_never_be_read_is_not_tracked_forever() {
        let start = Instant::now();
        let mut silent = new_tracker("识别车", start);
        assert_eq!(
            silent.on_event(TrackerEvent::Tick {
                at: start + DEFAULT_ANCHOR_TIMEOUT
            }),
            Outcome::Discarded(DiscardReason::NotAnchored)
        );
    }

    #[test]
    fn an_unreadable_field_answers_a_pending_read_request() {
        let start = Instant::now();
        let mut tracker = new_tracker("识别车", start);
        snapshot(&mut tracker, "识别车", start);
        let pressed_at = start + Duration::from_secs(1);
        tracker.on_event(TrackerEvent::EditKey {
            key: EditKey::Delete,
            at: pressed_at,
        });
        snapshot(&mut tracker, "识别出", pressed_at);
        // The sentence is broken now, so the next keystroke asks for a read...
        let pressed_at = pressed_at + Duration::from_secs(1);
        tracker.on_event(TrackerEvent::EditKey {
            key: EditKey::Delete,
            at: pressed_at,
        });
        assert_eq!(
            tracker.next_snapshot_due(),
            Some(pressed_at + DEFAULT_SNAPSHOT_DEBOUNCE)
        );
        // ... and a read that returns nothing still answers it.
        assert_eq!(
            tracker.on_event(TrackerEvent::SnapshotUnavailable { at: pressed_at }),
            Outcome::Tracking
        );
        assert_eq!(
            tracker.next_snapshot_due(),
            None,
            "no retry in a tight loop"
        );
    }

    #[test]
    fn an_oversized_field_ends_the_observation() {
        let start = Instant::now();
        let mut tracker = new_tracker("识别车", start);
        let huge = "大".repeat(DEFAULT_MAX_FIELD_UTF16 + 1);
        assert_eq!(
            snapshot(&mut tracker, &huge, start),
            Outcome::Discarded(DiscardReason::FieldTooLarge)
        );
    }

    #[test]
    fn normalization_ignores_layout_characters_only() {
        assert_eq!(normalize_text("a\r\nb\u{200b}c\nd"), "abcd");
        assert!(includes_refined_text("前\u{200b}后", "前后"));
        assert!(!includes_refined_text("前言后语", "前后"));
        assert!(!includes_refined_text("abc", "   "));
    }

    #[test]
    fn modification_counts_match_a_replacement() {
        let stats = analysis_modification("今天讲大禹。", "今天讲Codex。", DEFAULT_DIFF_CHARS);
        assert_eq!((stats.added, stats.removed), (5, 2));
        assert_eq!(stats.changed, 7);
        assert!(!stats.is_large_modify);
    }

    #[test]
    fn modification_thresholds_are_ratio_tests_on_the_first_thousand_characters() {
        // Pure deletion below the "shrank to 20%" line but above the removed ratio.
        let long = "字".repeat(100);
        let deleted = "字".repeat(40);
        let stats = analysis_modification(&long, &deleted, DEFAULT_DIFF_CHARS);
        assert_eq!(stats.removed, 60);
        assert!(
            stats.is_large_modify,
            "60 removed of 100 original is a rewrite"
        );

        // The same absolute deletion is no longer "large" in a longer field: the
        // ratios are relative to the text inside the diffed window.
        let tail = format!("{}{}", long, "尾".repeat(900));
        let tail_edit = format!("{}{}", deleted, "尾".repeat(900));
        let stats = analysis_modification(&tail, &tail_edit, DEFAULT_DIFF_CHARS);
        assert_eq!(stats.removed, 60);
        assert!(!stats.is_large_modify);

        // Anything past the window is invisible to the counts.
        let beyond = format!("{}甲", "字".repeat(1000));
        let beyond_edit = format!("{}乙", "字".repeat(1000));
        let stats = analysis_modification(&beyond, &beyond_edit, DEFAULT_DIFF_CHARS);
        assert_eq!((stats.added, stats.removed), (0, 0));

        // Field shrinking below 20% of itself trips the first test.
        let stats = analysis_modification("abcdef", "a", DEFAULT_DIFF_CHARS);
        assert!(stats.is_large_modify);
        let stats = analysis_modification("ab", "a", DEFAULT_DIFF_CHARS);
        assert!(!stats.is_large_modify);

        let thresholds = ModificationThresholds {
            removed_ratio: 0.9,
            changed_ratio: 10.0,
            ..ModificationThresholds::default()
        };
        let stats =
            analysis_modification_tuned(&long, &"字".repeat(80), &thresholds, DEFAULT_DIFF_CHARS);
        assert!(
            !stats.is_large_modify,
            "configurable thresholds change the gate"
        );
    }

    #[test]
    fn an_empty_baseline_or_an_empty_insertion_is_discarded() {
        let start = Instant::now();
        let mut tracker = new_tracker("识别车", start);
        snapshot(&mut tracker, "", start);
        snapshot(&mut tracker, "", start + DEFAULT_ANCHOR_TIMEOUT);
        assert_eq!(
            tracker.on_event(TrackerEvent::NextDictation {
                at: start + Duration::from_secs(20)
            }),
            Outcome::Discarded(DiscardReason::Empty)
        );

        let mut no_text = EditTracker::new(
            "   ".to_string(),
            BOX.to_string(),
            TrackerConfig::default(),
            start,
        );
        snapshot(&mut no_text, "随便什么", start);
        snapshot(&mut no_text, "随便什么", start + DEFAULT_ANCHOR_TIMEOUT);
        assert_eq!(
            no_text.on_event(TrackerEvent::NextDictation {
                at: start + Duration::from_secs(20)
            }),
            Outcome::Discarded(DiscardReason::Empty)
        );
    }
}
