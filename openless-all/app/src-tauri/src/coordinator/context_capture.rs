//! The concurrent outer-context capture.
//!
//! The caret read at key-down is synchronous and must stay in the low
//! milliseconds. The three outer layers (input-box surroundings, visible window
//! text, browser metadata) are far slower and can block on a busy app, so they
//! run on their own OS thread *while the user is speaking* and are collected at
//! the stop boundary.
//!
//! Lifecycle:
//!
//! ```text
//! key down ── capture() ──► start() ──► thread: gate → browser → caret → visible text
//!                                            │
//! key up   ── stop()   ──► take(150ms) ──────┘  (oneshot; late ⇒ partial)
//! ```
//!
//! Cancellation is cooperative: the core can drop the handle at any moment
//! (cancelled dictation, app switch) and the thread stops between layers. The
//! thread only ever reads; it never writes to the target app.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use openless_core::dictation_context::EnrichedContext;
use tokio::sync::oneshot;

/// Whole-capture budget. The layers stop at this deadline even when individual
/// layer budgets are left over, so a pathological app cannot hold the thread
/// past a normal utterance.
pub(crate) const OUTER_CAPTURE_TOTAL: Duration = Duration::from_millis(800);

/// How long the stop boundary waits for a capture that is still running.
/// Deliberately short: a short utterance must not delay the transcript.
pub(crate) const OUTER_CAPTURE_JOIN: Duration = Duration::from_millis(150);

pub(crate) struct PendingCapture {
    receiver: Option<oneshot::Receiver<Option<EnrichedContext>>>,
    cancel: Arc<AtomicBool>,
    deadline: Instant,
}

/// Dropping the handle without taking the result means the session ended some
/// other way (cancelled, failed, the app was switched out): tell the thread to
/// stop at the next layer boundary instead of reading a window nobody asked for.
impl Drop for PendingCapture {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl PendingCapture {
    /// Wait at most `wait`, and never past the thread's own budget.
    ///
    /// The caller owns the join policy — how much extra latency a longer context
    /// window is worth is a product decision, so it is not duplicated here.
    ///
    /// `None` means "nothing to merge": still running, blocked, or the app
    /// exposed nothing. All three leave the session context unchanged, and none
    /// of them delays the transcript.
    pub(crate) async fn take(mut self, wait: Duration) -> Option<EnrichedContext> {
        let mut receiver = self.receiver.take()?;
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        let wait = wait.min(remaining);
        if wait.is_zero() {
            // Out of budget does not mean out of result: a slow app can finish
            // after the deadline, and a finished capture must still be used.
            return receiver.try_recv().unwrap_or(None);
        }
        match tokio::time::timeout(wait, receiver).await {
            Ok(Ok(context)) => context,
            // The thread panicked; the session continues without outer layers.
            Ok(Err(_)) => None,
            Err(_) => None,
        }
    }
}

/// Start the capture thread. `None` when the feature is switched off or the
/// thread cannot be spawned — in both cases the dictation proceeds normally.
pub(crate) fn start(
    target: Option<crate::selection::SelectionInsertionTarget>,
    light: Option<openless_core::host_document::DocumentWindow>,
) -> Option<PendingCapture> {
    if !crate::host_document::outer_capture_enabled() {
        return None;
    }
    let (sender, receiver) = oneshot::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let thread_cancel = Arc::clone(&cancel);
    let started = Instant::now();
    std::thread::Builder::new()
        .name("openless-context-capture".into())
        .spawn(move || {
            let context =
                crate::host_document::collect_enriched_blocking(target, light, thread_cancel);
            match context.as_ref() {
                Some(context) => log::info!(
                    "[context-capture] scope={:?} layers={} elapsed_ms={} partial={} thread_ms={} \
                     cursor_chars={}/{} surrounding_chars={}/{} window_chars={} browser={:?}",
                    context.scope,
                    context.layers,
                    context.elapsed_ms,
                    context.partial,
                    started.elapsed().as_millis(),
                    chars(context.cursor_before.as_deref()),
                    chars(context.cursor_after.as_deref()),
                    chars(context.surrounding_before.as_deref()),
                    chars(context.surrounding_after.as_deref()),
                    chars(context.window_visible.as_deref()),
                    context.browser.as_ref().map(|browser| browser.domain.as_str()),
                ),
                None => log::info!(
                    "[context-capture] layers=none thread_ms={}",
                    started.elapsed().as_millis()
                ),
            }
            // A closed receiver means the session ended without asking for the
            // result; that is not an error worth logging.
            let _ = sender.send(context);
        })
        .ok()?;
    Some(PendingCapture {
        receiver: Some(receiver),
        cancel,
        deadline: Instant::now() + OUTER_CAPTURE_TOTAL,
    })
}

fn chars(value: Option<&str>) -> usize {
    value.map_or(0, |value| value.chars().count())
}
