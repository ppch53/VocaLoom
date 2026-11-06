//! Typeless-style 15-second edit tracker (`Class Zm`, blueprint §2.1–2.2).
//!
//! After our text lands, the host watches the input box for 15 seconds. When the
//! user fixes one of our words, the field content is compared against the content
//! right after insertion and the pair is handed to the Core for lexicon learning.
//!
//! This module is **pure**: the host feeds four events, the tracker answers with a
//! terminal outcome and a "read the field now" hint. No clocks are read here (every
//! event carries its own [`Instant`]) and no platform calls happen, so the tricky
//! parts — the sliding deadline, the cached snapshot that survives a cleared field,
//! the two local gates and the four settlement triggers — are testable without a
//! window server.
//!
//! ## Why the tracker exists at all
//!
//! The previous design diffed the field on every AX notification and published the
//! diff immediately. That cannot express three situations that decide whether the
//! learned pair is meaningful:
//!
//! 1. **The field is gone.** Chat apps (WeChat, Feishu) send the message on Enter
//!    and clear the box. By the time the poll sees an empty field, the text to
//!    compare is only in the cached non-empty snapshot.
//! 2. **The user kept writing.** If our sentence is still there verbatim, the user
//!    appended a new sentence — nothing was corrected (`Continuation`).
//! 3. **The user rewrote the whole thing.** A large-scale rewrite is not a
//!    correction of one word (`LargeModification`); teaching the lexicon from it
//!    poisons it.

use std::time::{Duration, Instant};

/// Default observation window: `maxTrackTime` in the blueprint.
pub const DEFAULT_WINDOW: Duration = Duration::from_secs(15);
/// How long to wait for our own text to show up in the field before giving up.
///
/// The target app applies keystroke events tens to hundreds of ms after insertion
/// returns; a baseline read at arm time would be pre-insertion. When the app
/// transforms the text (smart quotes, autocomplete) the exact text never appears,
/// so waiting forever would silently disable learning — hence the deadline.
pub const DEFAULT_ANCHOR_TIMEOUT: Duration = Duration::from_millis(1500);
/// Blueprint's `debounceExecuteLastFocusedInfoTask` delay.
pub const DEFAULT_SNAPSHOT_DEBOUNCE: Duration = Duration::from_millis(100);
/// `press_enter`: Enter counts as "done editing" only this soon after a change.
pub const DEFAULT_PRESS_ENTER_WINDOW: Duration = Duration::from_millis(1000);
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
    pub snapshot_debounce: Duration,
    pub press_enter_window: Duration,
    pub diff_chars: usize,
    pub max_field_utf16: usize,
    pub thresholds: ModificationThresholds,
}

impl Default for TrackerConfig {
    fn default() -> Self {
        Self {
            window: DEFAULT_WINDOW,
            anchor_timeout: DEFAULT_ANCHOR_TIMEOUT,
            snapshot_debounce: DEFAULT_SNAPSHOT_DEBOUNCE,
            press_enter_window: DEFAULT_PRESS_ENTER_WINDOW,
            diff_chars: DEFAULT_DIFF_CHARS,
            max_field_utf16: DEFAULT_MAX_FIELD_UTF16,
            thresholds: ModificationThresholds::default(),
        }
    }
}

impl TrackerConfig {
    pub fn normalized(mut self) -> Self {
        self.window = self.window.clamp(Duration::from_secs(3), Duration::from_secs(120));
        self.anchor_timeout = self
            .anchor_timeout
            .clamp(Duration::from_millis(200), Duration::from_secs(5));
        self.snapshot_debounce = self
            .snapshot_debounce
            .clamp(Duration::from_millis(10), Duration::from_millis(1000));
        self.press_enter_window = self
            .press_enter_window
            .clamp(Duration::from_millis(100), Duration::from_secs(5));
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
    /// Periodic rotation (blueprint channel A polls once per second).
    Tick { at: Instant },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    PressEnter,
    SwitchInputBox,
    ClearInputBox,
    TrackTimeout,
}

impl Trigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Trigger::PressEnter => "press_enter",
            Trigger::SwitchInputBox => "switch_input_box",
            Trigger::ClearInputBox => "clear_input_box",
            Trigger::TrackTimeout => "track_timeout",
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
    last_nonempty_full: String,
    deadline: Instant,
    last_modification_at: Option<Instant>,
    snapshot_due: Option<Instant>,
    pending_enter: Option<PendingEnter>,
    finished: bool,
}

#[derive(Debug, Clone, Copy)]
struct PendingEnter {
    pressed_at: Instant,
    snapshot_due: Instant,
    recent_change: bool,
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
            last_nonempty_full: String::new(),
            last_modification_at: None,
            snapshot_due: None,
            pending_enter: None,
            finished: false,
        }
    }

    /// When the host should read the field next, if it is not already reading it on
    /// every rotation: set by an edit key that broke our sentence, 100ms later
    /// (blueprint `debounceExecuteLastFocusedInfoTask`). Cleared by any read,
    /// successful or not.
    pub fn next_snapshot_due(&self) -> Option<Instant> {
        self.snapshot_due
            .into_iter()
            .chain(self.pending_enter.map(|enter| enter.snapshot_due))
            .min()
    }

    pub fn is_anchored(&self) -> bool {
        self.anchored
    }

    /// One event in, one outcome out. After a terminal outcome the tracker must be
    /// dropped — every later event returns [`Outcome::Tracking`] without state
    /// changes, so a late callback cannot produce a second settlement.
    pub fn on_event(&mut self, event: TrackerEvent) -> Outcome {
        if self.finished {
            return Outcome::Tracking;
        }
        let outcome = match event {
            TrackerEvent::Snapshot { text, at } => self.on_snapshot(text, at),
            TrackerEvent::SnapshotUnavailable { at } => self.on_snapshot_unavailable(at),
            TrackerEvent::EditKey { key, at } => self.on_edit_key(key, at),
            TrackerEvent::Identity { changed, at } => self.on_identity(changed, at),
            TrackerEvent::Tick { at } => self.on_tick(at),
        };
        if !matches!(outcome, Outcome::Tracking) {
            self.finished = true;
        }
        outcome
    }

    /// Settles when the host reaches its hard observation lifetime ceiling while
    /// the user was still actively editing (so the sliding idle window had not
    /// expired yet). Preserves edits made before the ceiling instead of dropping
    /// the session without settlement.
    pub fn settle_on_ceiling(&mut self, at: Instant) -> Outcome {
        if self.finished {
            return Outcome::Tracking;
        }
        if !self.anchored {
            self.finished = true;
            return Outcome::Discarded(DiscardReason::NotAnchored);
        }
        let outcome = self.settle(Trigger::TrackTimeout, at);
        if !matches!(outcome, Outcome::Tracking) {
            self.finished = true;
        }
        outcome
    }

    fn on_snapshot(&mut self, text: String, at: Instant) -> Outcome {
        if text.encode_utf16().count() > self.config.max_field_utf16 {
            return Outcome::Discarded(DiscardReason::FieldTooLarge);
        }
        // The read happened: whatever asked for it is satisfied.
        self.snapshot_due = None;
        self.saw_snapshot = true;
        let changed = normalize_text(&text) != normalize_text(&self.current_full);
        self.current_full = text.clone();
        if !text.trim().is_empty() {
            self.last_nonempty_full = text.clone();
        }
        if !self.anchored {
            // Phase 1: our own text must land before the baseline means anything.
            // The deadline keeps apps that transform the inserted text (smart
            // quotes, autocomplete) from silently disabling learning: a slightly
            // off baseline still cancels out in the diff, a silent no-op does not.
            if includes_refined_text(&text, &self.refined_text) {
                self.anchor(text, at);
                log::debug!("[learn-tracker] baseline anchored (insertion landed)");
            } else if at >= self.anchor_deadline {
                self.anchor(text, at);
                log::info!(
                    "[learn-tracker] baseline anchored without the inserted text (target app transformed it)"
                );
            }
            return Outcome::Tracking;
        }
        if changed {
            // Sliding window: the countdown restarts on every change, so a user
            // editing slowly still gets a full window after the last keystroke.
            self.last_modification_at = Some(at);
            self.deadline = at + self.config.window;
        }
        // A keyDown precedes the target app's Enter handling (including IME
        // candidate commit). Early notifications may update the cache, but may
        // not satisfy the required read that starts after the debounce deadline.
        if self
            .pending_enter
            .is_some_and(|enter| at < enter.snapshot_due)
        {
            return Outcome::Tracking;
        }
        let enter = self.pending_enter.take();
        // A cleared box is the send case: the text worth comparing is the last
        // non-empty snapshot, not the empty field in front of us.
        if self.current_full.trim().is_empty() && !self.last_nonempty_full.trim().is_empty() {
            return self.settle(Trigger::ClearInputBox, at);
        }
        if let Some(enter) = enter {
            // The change can first become visible *after* Enter when an IME
            // commits its candidate. An unchanged late Enter is not a boundary.
            if enter.recent_change
                || self
                    .last_modification_at
                    .is_some_and(|changed_at| changed_at >= enter.pressed_at)
            {
                return self.settle(Trigger::PressEnter, at);
            }
        }
        self.snapshot_due = None;
        Outcome::Tracking
    }

    fn on_snapshot_unavailable(&mut self, at: Instant) -> Outcome {
        // No content, but the request is answered: otherwise the host would read
        // the same unreadable field again on every loop rotation.
        self.snapshot_due = None;
        if self
            .pending_enter
            .is_some_and(|enter| at >= enter.snapshot_due)
        {
            self.pending_enter = None;
            log::info!("[learn-tracker] Enter snapshot unavailable; continuing observation");
        }
        Outcome::Tracking
    }

    fn on_edit_key(&mut self, key: EditKey, at: Instant) -> Outcome {
        if !self.anchored {
            return Outcome::Tracking;
        }
        if key == EditKey::Enter {
            let recent_change = self.last_modification_at.is_some_and(|changed_at| {
                at.saturating_duration_since(changed_at) <= self.config.press_enter_window
            });
            self.pending_enter = Some(PendingEnter {
                pressed_at: at,
                snapshot_due: at + self.config.snapshot_debounce,
                recent_change,
            });
            log::info!(
                "[learn-tracker] Enter awaiting snapshot debounce_ms={} recent_change={recent_change}",
                self.config.snapshot_debounce.as_millis(),
            );
            return Outcome::Tracking;
        }
        // More typing means the user continued editing rather than finishing.
        self.pending_enter = None;
        // Channel B: a keystroke only restarts the window once it has actually
        // broken our sentence. Arrows, modifiers and keys pressed while our text
        // is still intact must not extend the observation.
        if !includes_refined_text(&self.current_full, &self.refined_text) {
            self.deadline = at + self.config.window;
            self.snapshot_due = Some(at + self.config.snapshot_debounce);
        }
        Outcome::Tracking
    }

    fn on_identity(&mut self, changed: bool, at: Instant) -> Outcome {
        if !changed {
            return Outcome::Tracking;
        }
        if !self.anchored {
            return Outcome::Discarded(DiscardReason::NotAnchored);
        }
        self.settle(Trigger::SwitchInputBox, at)
    }

    fn on_tick(&mut self, at: Instant) -> Outcome {
        if !self.anchored {
            if at >= self.anchor_deadline {
                // Out of patience: use whatever the field holds now. Only a field
                // that could never be read at all ends the observation here.
                if !self.saw_snapshot {
                    return Outcome::Discarded(DiscardReason::NotAnchored);
                }
                let current = self.current_full.clone();
                self.anchor(current, at);
            }
            // No read request here: the host polls the field once per rotation
            // while the baseline is missing, and asking on every tick would make it
            // read the whole document thirty times a second.
            return Outcome::Tracking;
        }
        if self.pending_enter.is_some() {
            return Outcome::Tracking;
        }
        if at >= self.deadline {
            return self.settle(Trigger::TrackTimeout, at);
        }
        Outcome::Tracking
    }

    fn anchor(&mut self, text: String, at: Instant) {
        self.anchored = true;
        self.original_full = text;
        // The window starts when the baseline exists, not when we armed: on the
        // streaming path the inserted text can take hundreds of ms to land.
        self.deadline = at + self.config.window;
        self.snapshot_due = None;
    }

    /// The two local gates plus the "was there any change at all" filter.
    fn settle(&mut self, trigger: Trigger, at: Instant) -> Outcome {
        let edited_full = if self.current_full.trim().is_empty() {
            self.last_nonempty_full.clone()
        } else {
            self.current_full.clone()
        };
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
                '\r' | '\n' | '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{200e}' | '\u{200f}' | '\u{feff}'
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
    let prefix = old
        .iter()
        .zip(&new)
        .take_while(|(a, b)| a == b)
        .count();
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
    fn a_local_fix_after_our_sentence_settles_on_the_timeout() {
        let start = Instant::now();
        let mut tracker = new_tracker("今天讲大禹", start);
        assert_eq!(snapshot(&mut tracker, "前面。今天讲大禹", start), Outcome::Tracking);
        let changed_at = start + Duration::from_secs(2);
        assert_eq!(
            snapshot(&mut tracker, "前面。今天讲Codex", changed_at),
            Outcome::Tracking
        );
        let outcome = tracker.on_event(TrackerEvent::Tick {
            at: changed_at + Duration::from_secs(15),
        });
        let settlement = settled(&outcome);
        assert_eq!(settlement.trigger, Trigger::TrackTimeout);
        assert_eq!(settlement.original_full, "前面。今天讲大禹");
        assert_eq!(settlement.edited_full, "前面。今天讲Codex");
        assert!(!settlement.modification.is_large_modify);
        assert_eq!(settlement.elapsed_ms, 17_000);
    }

    #[test]
    fn gate_one_discards_a_continuation() {
        let start = Instant::now();
        let mut tracker = new_tracker("今天讲大禹", start);
        snapshot(&mut tracker, "今天讲大禹", start);
        snapshot(&mut tracker, "今天讲大禹的故事，先看第一部分", start + Duration::from_secs(3));
        assert_eq!(
            tracker.on_event(TrackerEvent::Tick {
                at: start + Duration::from_secs(20)
            }),
            Outcome::Discarded(DiscardReason::Continuation)
        );
    }

    #[test]
    fn gate_two_discards_a_rewrite_but_keeps_a_one_word_fix() {
        let start = Instant::now();
        let long = "这是一段足够长的句子，用来验证重写阈值不会被正常的改词触发，因为原句有三十多个字。";

        let mut rewritten = new_tracker(long, start);
        snapshot(&mut rewritten, long, start);
        snapshot(&mut rewritten, "换了一套完全不同的说法。", start + Duration::from_secs(1));
        assert_eq!(
            rewritten.on_event(TrackerEvent::Tick {
                at: start + Duration::from_secs(20)
            }),
            Outcome::Discarded(DiscardReason::LargeModification)
        );

        let mut fixed = new_tracker(long, start);
        snapshot(&mut fixed, long, start);
        let fixed_text = long.replace("三十多个字", "三十几个字");
        snapshot(&mut fixed, &fixed_text, start + Duration::from_secs(1));
        let outcome = fixed.on_event(TrackerEvent::Tick {
            at: start + Duration::from_secs(20),
        });
        let settlement = settled(&outcome);
        assert_eq!(settlement.modification.added, 1);
        assert_eq!(settlement.modification.removed, 1);
    }

    #[test]
    fn press_enter_only_settles_within_a_second_of_a_change() {
        let start = Instant::now();
        let mut quick = new_tracker("识别车", start);
        snapshot(&mut quick, "识别车", start);
        let changed_at = start + Duration::from_secs(1);
        snapshot(&mut quick, "识别出来", changed_at);
        let outcome = quick.on_event(TrackerEvent::EditKey {
            key: EditKey::Enter,
            at: changed_at + Duration::from_millis(600),
        });
        assert_eq!(outcome, Outcome::Tracking);
        let outcome = snapshot(
            &mut quick,
            "识别出来",
            changed_at + Duration::from_millis(700),
        );
        assert_eq!(settled(&outcome).trigger, Trigger::PressEnter);

        let mut slow = new_tracker("识别车", start);
        snapshot(&mut slow, "识别车", start);
        let changed_at = start + Duration::from_secs(1);
        snapshot(&mut slow, "识别出来", changed_at);
        assert_eq!(
            slow.on_event(TrackerEvent::EditKey {
                key: EditKey::Enter,
                at: changed_at + Duration::from_millis(1400),
            }),
            Outcome::Tracking
        );
        assert_eq!(
            snapshot(
                &mut slow,
                "识别出来",
                changed_at + Duration::from_millis(1500)
            ),
            Outcome::Tracking
        );
        // Enter is only a boundary right after a change; a second fix and a
        // quick Enter settles that one instead.
        snapshot(
            &mut slow,
            "识别出来了",
            changed_at + Duration::from_millis(1600),
        );
        let outcome = slow.on_event(TrackerEvent::EditKey {
            key: EditKey::Enter,
            at: changed_at + Duration::from_millis(1700),
        });
        assert_eq!(outcome, Outcome::Tracking);
        let outcome = snapshot(
            &mut slow,
            "识别出来了",
            changed_at + Duration::from_millis(1800),
        );
        assert_eq!(settled(&outcome).trigger, Trigger::PressEnter);
    }

    #[test]
    fn enter_waits_for_the_latest_ime_commit_snapshot() {
        let start = Instant::now();
        let mut tracker = new_tracker("我想买 iPhone 多。", start);
        snapshot(&mut tracker, "我想买 iPhone 多。", start);
        let entered = start + Duration::from_secs(1);
        assert_eq!(
            tracker.on_event(TrackerEvent::EditKey {
                key: EditKey::Enter,
                at: entered
            }),
            Outcome::Tracking
        );
        let due = entered + DEFAULT_SNAPSHOT_DEBOUNCE;
        assert_eq!(tracker.next_snapshot_due(), Some(due));
        assert_eq!(
            snapshot(
                &mut tracker,
                "我想买 iPhone du。",
                entered + Duration::from_millis(30)
            ),
            Outcome::Tracking
        );
        assert_eq!(
            tracker.next_snapshot_due(),
            Some(due),
            "early AX notifications must not consume the Enter read"
        );
        assert_eq!(
            tracker.on_event(TrackerEvent::Tick { at: due }),
            Outcome::Tracking
        );
        let outcome = snapshot(&mut tracker, "我想买 iPhone duo。", due);
        assert_eq!(settled(&outcome).trigger, Trigger::PressEnter);
        assert_eq!(settled(&outcome).edited_full, "我想买 iPhone duo。");
    }

    #[test]
    fn enter_send_uses_the_latest_nonempty_snapshot_after_the_debounce() {
        let start = Instant::now();
        let mut tracker = new_tracker("我们用扣得克斯。", start);
        snapshot(&mut tracker, "我们用扣得克斯。", start);
        snapshot(&mut tracker, "我们用Code。", start + Duration::from_secs(1));
        let entered = start + Duration::from_millis(1100);
        tracker.on_event(TrackerEvent::EditKey {
            key: EditKey::Enter,
            at: entered,
        });
        assert_eq!(
            snapshot(
                &mut tracker,
                "我们用Codex。",
                entered + Duration::from_millis(20)
            ),
            Outcome::Tracking
        );
        assert_eq!(
            snapshot(&mut tracker, "", entered + Duration::from_millis(30)),
            Outcome::Tracking
        );
        let outcome = snapshot(&mut tracker, "", entered + DEFAULT_SNAPSHOT_DEBOUNCE);
        assert_eq!(settled(&outcome).trigger, Trigger::ClearInputBox);
        assert_eq!(settled(&outcome).edited_full, "我们用Codex。");
    }

    #[test]
    fn an_unavailable_enter_read_does_not_settle_the_stale_snapshot_or_spin() {
        let start = Instant::now();
        let mut tracker = new_tracker("我们用扣得克斯。", start);
        snapshot(&mut tracker, "我们用扣得克斯。", start);
        snapshot(&mut tracker, "我们用Code。", start + Duration::from_secs(1));
        let entered = start + Duration::from_millis(1100);
        tracker.on_event(TrackerEvent::EditKey {
            key: EditKey::Enter,
            at: entered,
        });
        assert_eq!(
            tracker.on_event(TrackerEvent::SnapshotUnavailable {
                at: entered + DEFAULT_SNAPSHOT_DEBOUNCE
            }),
            Outcome::Tracking
        );
        assert_eq!(tracker.next_snapshot_due(), None);
    }

    #[test]
    fn typing_after_enter_cancels_the_pending_boundary() {
        let start = Instant::now();
        let mut tracker = new_tracker("我们用扣得克斯。", start);
        snapshot(&mut tracker, "我们用扣得克斯。", start);
        snapshot(&mut tracker, "我们用Code。", start + Duration::from_secs(1));
        let entered = start + Duration::from_millis(1100);
        tracker.on_event(TrackerEvent::EditKey {
            key: EditKey::Enter,
            at: entered,
        });
        tracker.on_event(TrackerEvent::EditKey {
            key: EditKey::Character,
            at: entered + Duration::from_millis(20),
        });
        assert_eq!(
            snapshot(
                &mut tracker,
                "我们用Codex。",
                entered + Duration::from_millis(150)
            ),
            Outcome::Tracking
        );
    }

    #[test]
    fn repeated_identical_snapshots_do_not_extend_the_observation_window() {
        let start = Instant::now();
        let mut tracker = new_tracker("我们用扣得克斯。", start);
        snapshot(&mut tracker, "我们用扣得克斯。", start);
        snapshot(
            &mut tracker,
            "我们用Codex。",
            start + Duration::from_secs(1),
        );
        for second in [3, 6, 10, 15] {
            assert_eq!(
                snapshot(
                    &mut tracker,
                    "我们用Codex。",
                    start + Duration::from_secs(second)
                ),
                Outcome::Tracking
            );
        }
        let outcome = tracker.on_event(TrackerEvent::Tick {
            at: start + Duration::from_secs(16),
        });
        assert_eq!(settled(&outcome).trigger, Trigger::TrackTimeout);
    }

    #[test]
    fn a_sent_message_settles_against_the_last_non_empty_snapshot() {
        let start = Instant::now();
        let mut tracker = new_tracker("明天见", start);
        snapshot(&mut tracker, "明天见", start);
        let changed_at = start + Duration::from_secs(2);
        snapshot(&mut tracker, "后天见", changed_at);
        // WeChat / Feishu: Enter sends the message and the field is cleared.
        let outcome = snapshot(&mut tracker, "", changed_at + Duration::from_secs(3));
        let settlement = settled(&outcome);
        assert_eq!(settlement.trigger, Trigger::ClearInputBox);
        assert_eq!(settlement.original_full, "明天见");
        assert_eq!(settlement.edited_full, "后天见");
    }

    #[test]
    fn switching_input_box_settles_with_the_last_snapshot() {
        let start = Instant::now();
        let mut tracker = new_tracker("明天见", start);
        snapshot(&mut tracker, "明天见", start);
        snapshot(&mut tracker, "后天见", start + Duration::from_secs(1));
        let outcome = tracker.on_event(TrackerEvent::Identity {
            changed: true,
            at: start + Duration::from_secs(2),
        });
        assert_eq!(settled(&outcome).trigger, Trigger::SwitchInputBox);
        assert_eq!(settled(&outcome).edited_full, "后天见");
    }

    #[test]
    fn an_unchanged_field_discards_and_a_late_identity_change_is_not_a_settlement() {
        let start = Instant::now();
        let mut tracker = new_tracker("明天见", start);
        snapshot(&mut tracker, "明天见", start);
        assert_eq!(
            tracker.on_event(TrackerEvent::Identity {
                changed: false,
                at: start + Duration::from_secs(1),
            }),
            Outcome::Tracking
        );
        assert_eq!(
            tracker.on_event(TrackerEvent::Tick {
                at: start + Duration::from_secs(16)
            }),
            Outcome::Discarded(DiscardReason::NoModification)
        );
        // Terminal: a late AX callback cannot produce a second settlement.
        assert_eq!(
            tracker.on_event(TrackerEvent::Identity {
                changed: true,
                at: start + Duration::from_secs(17),
            }),
            Outcome::Tracking
        );
    }

    #[test]
    fn the_window_slides_with_each_change_and_with_broken_text_keystrokes() {
        let start = Instant::now();
        let mut tracker = new_tracker("识别车", start);
        snapshot(&mut tracker, "识别车", start);
        let typed_at = start + Duration::from_secs(10);
        snapshot(&mut tracker, "识别出来", typed_at);
        // 15s window restarted at the change, not at arm time.
        assert_eq!(
            tracker.on_event(TrackerEvent::Tick {
                at: typed_at + Duration::from_secs(14)
            }),
            Outcome::Tracking
        );
        assert_eq!(
            tracker.on_event(TrackerEvent::EditKey {
                key: EditKey::Character,
                at: typed_at + Duration::from_secs(14)
            }),
            Outcome::Tracking
        );
        // ... and the keystroke itself restarted it again.
        assert_eq!(
            tracker.on_event(TrackerEvent::Tick {
                at: typed_at + Duration::from_secs(28)
            }),
            Outcome::Tracking
        );
        let outcome = tracker.on_event(TrackerEvent::Tick {
            at: typed_at + Duration::from_secs(30),
        });
        assert_eq!(settled(&outcome).trigger, Trigger::TrackTimeout);
    }

    #[test]
    fn a_keystroke_that_leaves_our_sentence_intact_does_not_extend_the_window() {
        let start = Instant::now();
        let mut tracker = new_tracker("识别车", start);
        snapshot(&mut tracker, "识别车", start);
        assert_eq!(
            tracker.on_event(TrackerEvent::EditKey {
                key: EditKey::Space,
                at: start + Duration::from_secs(10)
            }),
            Outcome::Tracking
        );
        assert_eq!(
            tracker.on_event(TrackerEvent::Tick {
                at: start + Duration::from_secs(16)
            }),
            Outcome::Discarded(DiscardReason::NoModification)
        );
    }

    #[test]
    fn an_edit_key_schedules_a_debounced_snapshot() {
        let start = Instant::now();
        let mut tracker = new_tracker("识别车", start);
        snapshot(&mut tracker, "识别车", start);
        // Our sentence is intact, so a keystroke neither restarts the window nor
        // schedules a read: it is not an edit to our text yet.
        let intact_at = start + Duration::from_secs(1);
        assert_eq!(
            tracker.on_event(TrackerEvent::EditKey {
                key: EditKey::Delete,
                at: intact_at
            }),
            Outcome::Tracking
        );
        assert_eq!(tracker.next_snapshot_due(), None);
        snapshot(&mut tracker, "识别出", intact_at);
        // Now the sentence is broken: the debounced read is what captures the
        // keystroke even in apps that never emit AXValueChanged.
        let pressed_at = intact_at + Duration::from_secs(1);
        assert_eq!(
            tracker.on_event(TrackerEvent::EditKey {
                key: EditKey::Delete,
                at: pressed_at
            }),
            Outcome::Tracking
        );
        assert_eq!(
            tracker.next_snapshot_due(),
            Some(pressed_at + DEFAULT_SNAPSHOT_DEBOUNCE)
        );
        snapshot(&mut tracker, "识别出", pressed_at + Duration::from_millis(100));
        assert_eq!(tracker.next_snapshot_due(), None);
    }

    #[test]
    fn a_baseline_that_never_shows_our_text_falls_back_to_the_current_field() {
        let start = Instant::now();
        let mut tracker = new_tracker("识别车", start);
        assert_eq!(
            tracker.on_event(TrackerEvent::Tick { at: start }),
            Outcome::Tracking
        );
        assert_eq!(
            tracker.next_snapshot_due(),
            None,
            "the host already polls while the baseline is missing"
        );
        // The target app transformed the inserted text beyond recognition.
        snapshot(&mut tracker, "别人的文字", start + Duration::from_millis(50));
        assert!(!tracker.is_anchored(), "still inside the anchor deadline");
        assert_eq!(
            tracker.on_event(TrackerEvent::Tick {
                at: start + Duration::from_secs(1)
            }),
            Outcome::Tracking
        );
        assert_eq!(
            tracker.on_event(TrackerEvent::Tick {
                at: start + DEFAULT_ANCHOR_TIMEOUT
            }),
            Outcome::Tracking
        );
        assert!(tracker.is_anchored(), "the anchor deadline is the fallback");
        snapshot(
            &mut tracker,
            "别人的文字改过了",
            start + Duration::from_secs(2),
        );
        // The window runs from the fallback baseline, and the later snapshot slid
        // it forward — so the timeout lands 15s after that snapshot, not after the
        // (much earlier) anchor.
        let outcome = tracker.on_event(TrackerEvent::Tick {
            at: start + Duration::from_secs(2) + DEFAULT_WINDOW,
        });
        let settlement = settled(&outcome);
        assert_eq!(settlement.trigger, Trigger::TrackTimeout);
        assert_eq!(settlement.original_full, "别人的文字");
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
        assert_eq!(tracker.next_snapshot_due(), None, "no retry in a tight loop");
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
        assert!(stats.is_large_modify, "60 removed of 100 original is a rewrite");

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
        let stats = analysis_modification_tuned(
            &long,
            &"字".repeat(80),
            &thresholds,
            DEFAULT_DIFF_CHARS,
        );
        assert!(!stats.is_large_modify, "configurable thresholds change the gate");
    }

    #[test]
    fn an_empty_baseline_or_an_empty_insertion_is_discarded() {
        let start = Instant::now();
        let mut tracker = new_tracker("识别车", start);
        snapshot(&mut tracker, "", start);
        snapshot(&mut tracker, "", start + DEFAULT_ANCHOR_TIMEOUT);
        assert_eq!(
            tracker.on_event(TrackerEvent::Tick {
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
            no_text.on_event(TrackerEvent::Tick {
                at: start + Duration::from_secs(20)
            }),
            Outcome::Discarded(DiscardReason::Empty)
        );
    }
}
