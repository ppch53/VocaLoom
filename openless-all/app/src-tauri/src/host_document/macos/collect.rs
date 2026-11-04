//! Outer context layers: the text around the input box, the visible text of the
//! window and the browser URL/title (blueprint §3), collected **while the user
//! is still speaking**.
//!
//! This is a child of `macos` on purpose. It reuses that module's AX plumbing and
//! — the part that matters — its single gated entry point
//! [`focused_element_passing_the_gate`]: one ungated path would mean no gate.
//!
//! Three rules shape the code below:
//!
//! 1. **Every layer is optional.** An app that answers nothing must cost the user
//!    nothing: the caller gets `partial = true` and an otherwise useful snapshot.
//! 2. **Every layer is bounded** in characters, depth and wall-clock time, and
//!    each deadline is checked *between* nodes, because a single AX call can burn
//!    the whole 0.2 s messaging timeout on a busy app.
//! 3. **The pruning rules and the text cleaning are pure functions** — they decide
//!    what a stranger can read out of the user's screen, so they are unit-tested
//!    without AX rather than only exercised by hand.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use openless_core::dictation_context::{BrowserContext, CaptureScope, EnrichedContext};

use super::super::{BlockReason, DocumentWindow, GateInputs, ReadOutcome};
use super::{
    cfstring_from_static, cfstring_to_rust, copy_attr, copy_element_attr, copy_string_attr,
    focused_element_passing_the_gate, read_document, AxUiElementRef, CFArrayGetCount,
    CFArrayGetValueAtIndex, CFBooleanGetTypeID, CFBooleanGetValue, CFGetTypeID, CFRelease,
    CFStringGetTypeID, CFTypeRef, CFURLGetString, CFURLGetTypeID, CGSize, GatedElement,
    K_AX_VALUE_CG_SIZE_TYPE, AXUIElementGetTypeID, AX_ERROR_SUCCESS,
};

/// Characters kept on each side of the caret for the *surrounding* layer.
pub(super) const OUTER_CONTENT_CHARS: usize = 1_000;
/// Characters kept from the visible window text.
pub(super) const OUTER_VISIBLE_CHARS: usize = 10_000;
/// How deep the visible-text traversal may descend.
const VISIBLE_DEPTH_LIMIT: usize = 12;
/// `AXEnhancedUserInterface` is a request to the app, not a switch: WebKit and
/// Chromium rebuild their accessibility tree asynchronously after it is set.
const ENHANCED_UI_SETTLE: Duration = Duration::from_millis(30);
/// How many ancestors to walk looking for the web area / the window.
const ANCESTOR_LIMIT: usize = 8;

/// Per-layer and whole-capture budgets. The total stays far below a normal
/// utterance so the capture is finished, not cancelled, by the time the user
/// releases the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OuterBudget {
    pub layer_ms: u64,
    pub total_ms: u64,
}

impl Default for OuterBudget {
    fn default() -> Self {
        Self {
            layer_ms: 500,
            total_ms: 800,
        }
    }
}

pub(crate) enum OuterOutcome {
    Captured(Box<EnrichedContext>),
    Blocked(BlockReason),
    Unavailable(&'static str),
}

/// Collect every outer layer this app/URL is allowed to expose.
///
/// Only callable on the capture thread: every AX call in here blocks up to
/// `AX_MESSAGING_TIMEOUT_SECS`.
pub(crate) fn collect_outer_blocking(
    gate: GateInputs,
    target: Option<crate::selection::SelectionInsertionTarget>,
    light: Option<DocumentWindow>,
    cancel: Arc<AtomicBool>,
    budget: OuterBudget,
) -> OuterOutcome {
    let started = Instant::now();
    let deadline = started + Duration::from_millis(budget.total_ms);
    let layer_budget = Duration::from_millis(budget.layer_ms);
    let cancelled = || cancel.load(Ordering::Acquire) || Instant::now() >= deadline;

    unsafe {
        if let Some(target) = target.as_ref() {
            if !crate::selection::selection_insertion_target_is_current(target) {
                return OuterOutcome::Unavailable("insertion target changed before outer capture");
            }
        }
        let focused = match focused_element_passing_the_gate(gate) {
            GatedElement::Ready(element) => element,
            GatedElement::Blocked(reason) => return OuterOutcome::Blocked(reason),
            GatedElement::Unavailable(why) => return OuterOutcome::Unavailable(why),
        };
        let outcome = collect_gated(
            focused,
            light.as_ref(),
            &cancelled,
            deadline,
            layer_budget,
        );
        CFRelease(focused as CFTypeRef);
        match outcome {
            Collected::Context(mut context) => {
                context.elapsed_ms = started.elapsed().as_millis() as u64;
                if let Some(target) = target.as_ref() {
                    if !crate::selection::selection_insertion_target_is_current(target) {
                        return OuterOutcome::Unavailable(
                            "insertion target changed during outer capture",
                        );
                    }
                }
                OuterOutcome::Captured(Box::new(context))
            }
            Collected::Unavailable(why) => OuterOutcome::Unavailable(why),
        }
    }
}

enum Collected {
    Context(EnrichedContext),
    Unavailable(&'static str),
}

/// An AX reference this function owns and must release, released on drop so no
/// early return can leak it.
struct OwnedElement(Option<AxUiElementRef>);

impl OwnedElement {
    fn retain(element: AxUiElementRef) -> Self {
        unsafe { super::CFRetain(element as CFTypeRef) };
        Self(Some(element))
    }

    fn as_ref(&self) -> AxUiElementRef {
        self.0.expect("owned element is set until drop")
    }
}

impl From<AxUiElementRef> for OwnedElement {
    fn from(element: AxUiElementRef) -> Self {
        Self(Some(element))
    }
}

impl Drop for OwnedElement {
    fn drop(&mut self) {
        if let Some(element) = self.0 {
            unsafe { CFRelease(element as CFTypeRef) };
        }
    }
}

/// The layers, in cost order: the browser metadata is two attribute reads and it
/// decides the scope, so it runs before the expensive tree walk.
unsafe fn collect_gated(
    focused: AxUiElementRef,
    light: Option<&DocumentWindow>,
    cancelled: &dyn Fn() -> bool,
    deadline: Instant,
    layer_budget: Duration,
) -> Collected {
    let mut layers: Vec<(&'static str, bool)> = Vec::new();
    let mut partial = false;

    // The element's own bundle id, not the front app sampled at key-down: the
    // user may have switched apps while the recording was running.
    let bundle = owner_bundle(focused);
    let web = web_area_ancestor(focused);
    let browser = web.as_ref().map(|web| browser_context(web.as_ref()));
    let scope = match bundle.as_deref() {
        Some(bundle) => super::super::outer_capture_scope(
            bundle,
            browser.as_ref().map(|context| context.url.as_str()),
        ),
        // No confirmed owner means no outer layers. Failing closed is this
        // feature's privacy baseline, not an oversight.
        None => CaptureScope::CursorOnly,
    };
    layers.push(("browser", browser.is_some()));

    // The caret layer is always read: it is the one layer the blueprint keeps for
    // every app, and it is what Enhanced UI was enabled for.
    enable_enhanced_ui(focused);
    std::thread::sleep(ENHANCED_UI_SETTLE);
    let caret_deadline = (Instant::now() + layer_budget).min(deadline);
    let window = match read_document(focused, OUTER_CONTENT_CHARS) {
        ReadOutcome::Window(window) => Some(window),
        // The gate already passed on this element; a late block is the app
        // answering something else, and the light read is still valid.
        ReadOutcome::Blocked(_) | ReadOutcome::Unavailable(_) => None,
    };
    if Instant::now() >= caret_deadline || cancelled() {
        partial = true;
    }
    let window = window.as_ref().or(light);
    let (surrounding_before, surrounding_after, cursor_before, cursor_after) = split_layers(window);
    layers.push(("cursor", cursor_before.is_some()));
    layers.push(("outer", surrounding_before.is_some()));

    // Visible window text: the slowest layer, so it only runs with budget left.
    let mut window_visible = None;
    if scope == CaptureScope::Full && !cancelled() && Instant::now() < deadline {
        let visible_deadline = (Instant::now() + layer_budget).min(deadline);
        let root = match web.as_ref() {
            Some(web) => Some(OwnedElement::retain(web.as_ref())),
            None => copy_element_attr(focused, b"AXWindow\0").map(OwnedElement::from),
        };
        if let Some(root) = root {
            let node = AxNode::borrowed(root.as_ref());
            let (text, hit_cap) =
                collect_visible(&node, OUTER_VISIBLE_CHARS, VISIBLE_DEPTH_LIMIT, &|| {
                    cancelled() || Instant::now() >= visible_deadline
                });
            if hit_cap {
                partial = true;
            }
            if !text.trim().is_empty() {
                window_visible = Some(text);
            }
        }
    }
    layers.push(("window", window_visible.is_some()));
    if Instant::now() >= deadline {
        partial = true;
    }
    Collected::Context(EnrichedContext {
        cursor_before,
        cursor_after,
        surrounding_before,
        surrounding_after,
        window_visible,
        browser,
        scope,
        elapsed_ms: 0,
        partial,
        layers: layers
            .iter()
            .map(|(name, present)| format!("{name}={}", u8::from(*present)))
            .collect::<Vec<_>>()
            .join(" "),
    })
}

/// Split one document read into the two derived layers: the prompt-sized caret
/// neighbourhood and the wider surrounding text. One AX round trip serves both.
fn split_layers(
    window: Option<&DocumentWindow>,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let Some(window) = window else {
        return (None, None, None, None);
    };
    let before = window.before();
    let after = window.after();
    let (cursor_before, cursor_after) =
        truncate_around_caret(&before, &after, super::super::DEFAULT_BUDGET_CHARS);
    (
        Some(before.to_string()),
        Some(after.to_string()),
        Some(cursor_before),
        Some(cursor_after),
    )
}

/// Keeps the text nearest the caret — the tail before it, the head after it.
/// Pure and unit-tested: this is what the model is allowed to see.
pub(super) fn truncate_around_caret(before: &str, after: &str, budget: usize) -> (String, String) {
    let before_count = before.chars().count();
    let before = if before_count > budget {
        before
            .chars()
            .skip(before_count - budget)
            .collect::<String>()
    } else {
        before.to_string()
    };
    let after = if after.chars().count() > budget {
        after.chars().take(budget).collect::<String>()
    } else {
        after.to_string()
    };
    (before, after)
}

/// One node of the accessibility tree, reduced to what the traversal needs.
///
/// Generic so the pruning rules can be tested against a hand-built tree: they
/// decide how much of the user's screen leaves the process.
pub(super) trait VisibleNode {
    fn text(&self) -> Option<String>;
    fn children(&self) -> Vec<Self>
    where
        Self: Sized;
    fn hidden(&self) -> bool;
    fn empty_size(&self) -> bool;
}

/// Reading-order walk of the visible tree.
///
/// Returns the collected text and whether the snapshot is **short** — the
/// character cap, the depth limit or the caller's deadline cut it off. All three
/// mean "there was more to read", and the flag says so.
///
/// Being short is not the same as being *done*: only a deadline or the cap stops
/// the walk. A branch that merely hits the depth limit is left unread and the
/// walk continues with the next sibling, because the depth limit is reached
/// first by shallow decorative subtrees (toolbars, sidebars) — aborting there
/// would drop the document body that sits further right in the tree.
///
/// Invisible nodes are skipped *without* marking the read short: an app hiding a
/// panel is not a short read.
pub(super) fn collect_visible<T: VisibleNode>(
    root: &T,
    cap_chars: usize,
    depth_limit: usize,
    stopped: &dyn Fn() -> bool,
) -> (String, bool) {
    let mut out = String::new();
    let mut short = false;
    let mut abort = false;
    walk(
        root,
        0,
        depth_limit,
        cap_chars,
        stopped,
        &mut out,
        &mut short,
        &mut abort,
    );
    (clean_visible_text(&out), short)
}

fn walk<T: VisibleNode>(
    node: &T,
    depth: usize,
    depth_limit: usize,
    cap_chars: usize,
    stopped: &dyn Fn() -> bool,
    out: &mut String,
    short: &mut bool,
    abort: &mut bool,
) {
    if *abort {
        return;
    }
    // Checked before any attribute read: with a 0.2 s messaging timeout, three
    // calls on a hung app would overrun the deadline by more than half a second.
    if stopped() {
        *short = true;
        *abort = true;
        return;
    }
    if node.hidden() || node.empty_size() {
        return;
    }
    if let Some(text) = node.text() {
        if !text.trim().is_empty() {
            out.push_str(&text);
            out.push('\n');
            if out.chars().count() >= cap_chars {
                *out = out.chars().take(cap_chars).collect();
                *short = true;
                // Nothing more can be appended, so walking on would only spend
                // AX round trips to throw their results away.
                *abort = true;
                return;
            }
        }
    }
    if depth >= depth_limit {
        *short = true;
        return;
    }
    for child in node.children() {
        walk(
            &child,
            depth + 1,
            depth_limit,
            cap_chars,
            stopped,
            out,
            short,
            abort,
        );
        if *abort {
            return;
        }
    }
}

/// Electron editors (Feishu, Notion) use zero-width characters as soft line
/// breaks. Turning them into real newlines keeps the paragraph structure the
/// model needs; the remaining invisibles carry no structure and are dropped.
///
/// Runs of blank lines are collapsed, because a screen full of vertical space
/// would otherwise spend the whole character budget on nothing.
pub(super) fn clean_visible_text(raw: &str) -> String {
    let mut normalized = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\u{200b}' | '\u{feff}' => normalized.push('\n'),
            '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{00ad}' => {}
            '\r' => {}
            '\t' => normalized.push(' '),
            _ => normalized.push(ch),
        }
    }
    let mut out = String::with_capacity(normalized.len());
    let mut blank = false;
    for line in normalized.lines() {
        let line = line.trim();
        if line.is_empty() {
            if blank {
                continue;
            }
            blank = true;
        } else {
            blank = false;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
    }
    out.trim().to_string()
}

/// `https://www.example.com/path` → `example.com`. Pure.
pub(super) fn domain_of(url: &str) -> String {
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("");
    let host = host.split(':').next().unwrap_or("");
    host.strip_prefix("www.").unwrap_or(host).to_string()
}

/// Bundle id of the process owning `element`, or `None` when it cannot be
/// confirmed (in which case the caller must not read the outer layers).
unsafe fn owner_bundle(element: AxUiElementRef) -> Option<String> {
    let mut pid: i32 = 0;
    if super::AXUIElementGetPid(element, &mut pid) != AX_ERROR_SUCCESS || pid <= 0 {
        return None;
    }
    crate::selection::bundle_id_for_pid(pid)
}

/// Nearest ancestor (including `focused` itself) exposing `AXURL`.
///
/// This is WebKit's own marker for "the web content starts here", and it is what
/// lets the visible-text layer read the page instead of the browser chrome — or
/// the Notion sidebar instead of the whole window. Always returns a **retained**
/// element so the caller can treat the result uniformly.
unsafe fn web_area_ancestor(focused: AxUiElementRef) -> Option<OwnedElement> {
    let mut current = OwnedElement::retain(focused);
    for _ in 0..=ANCESTOR_LIMIT {
        if let Some(value) = copy_attr(current.as_ref(), b"AXURL\0") {
            CFRelease(value);
            return Some(current);
        }
        match copy_element_attr(current.as_ref(), b"AXParent\0") {
            Some(parent) => current = OwnedElement::from(parent),
            None => return None,
        }
    }
    None
}

unsafe fn browser_context(web: AxUiElementRef) -> BrowserContext {
    let url = copy_url_attr(web, b"AXURL\0").unwrap_or_default();
    let title = copy_string_attr(web, b"AXTitle\0");
    BrowserContext {
        domain: domain_of(&url),
        url,
        title,
    }
}

/// `AXURL` is a `CFURL` in WebKit and a plain string in some Chromium builds.
unsafe fn copy_url_attr(element: AxUiElementRef, attribute: &[u8]) -> Option<String> {
    let value = copy_attr(element, attribute)?;
    let text = if CFGetTypeID(value) == CFStringGetTypeID() {
        cfstring_to_rust(value as super::CFStringRef)
    } else if CFGetTypeID(value) == CFURLGetTypeID() {
        let string = CFURLGetString(value);
        if string.is_null() {
            None
        } else {
            cfstring_to_rust(string)
        }
    } else {
        None
    };
    CFRelease(value);
    text
}

/// Ask the app to expose its full accessibility tree.
///
/// Chromium and WebKit only build that tree for a window that has been asked for
/// it, which is why an unbriefed Chrome answers with ~20 characters of window
/// chrome. The write goes to the **focused window** (the same target Typeless's
/// `setFocusedWindowEnhancedUserInterface` uses) and falls back to the focused
/// element, because which of the two an app accepts is app-specific: measured on
/// this machine, Chrome answers `kAXErrorIllegalArgument` for a window that is
/// not focused.
///
/// Best-effort by design: an error code here is a normal answer, not a failure.
unsafe fn enable_enhanced_ui(element: AxUiElementRef) {
    let Some(attribute) = cfstring_from_static(b"AXEnhancedUserInterface\0") else {
        return;
    };
    let mut codes = Vec::new();
    let mut applied = false;
    let window = copy_element_attr(element, b"AXWindow\0");
    for target in [window, Some(element)].into_iter().flatten() {
        let error = super::AXUIElementSetAttributeValue(target, attribute, super::kCFBooleanTrue);
        codes.push(error);
        if error == AX_ERROR_SUCCESS {
            applied = true;
            break;
        }
    }
    if let Some(window) = window {
        CFRelease(window as CFTypeRef);
    }
    CFRelease(attribute);
    if !applied {
        log::info!("[context-capture] enhanced_ui=unavailable codes={codes:?}");
    }
}

/// Opaque key for "the window the caret is in".
///
/// Used to decide which recent dictations are worth sending as context: turns from
/// another window are noise, and worse, they can pull the polish towards a
/// different subject.
///
/// The key is a hash rather than `bundle · title` so that a document's **title
/// never leaves the host**: titles are file paths, customer names and page titles,
/// and the history file is plain JSON on disk. Two windows of the same app
/// collide only if their titles match, which is the intended meaning.
pub(crate) fn window_key_blocking(
    gate: GateInputs,
    target: Option<crate::selection::SelectionInsertionTarget>,
) -> Option<String> {
    unsafe {
        if let Some(target) = target.as_ref() {
            if !crate::selection::selection_insertion_target_is_current(target) {
                return None;
            }
        }
        let focused = match focused_element_passing_the_gate(gate) {
            GatedElement::Ready(element) => element,
            GatedElement::Blocked(_) | GatedElement::Unavailable(_) => return None,
        };
        let key = (|| {
            let bundle = owner_bundle(focused)?;
            let window = copy_element_attr(focused, b"AXWindow\0")?;
            let title = copy_string_attr(window, b"AXTitle\0").unwrap_or_default();
            CFRelease(window as CFTypeRef);
            Some(stable_key(&[&bundle, &title]))
        })();
        CFRelease(focused as CFTypeRef);
        key
    }
}

/// FNV-1a over UTF-8, rendered as 16 hex characters.
///
/// A fixed, dependency-free hash on purpose: the value is written to
/// `history.json` and read back on later runs, so it must not change between
/// builds. `DefaultHasher` gives no such guarantee.
pub(super) fn stable_key(parts: &[&str]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in part.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
        }
        // Separator so ["ab","c"] and ["a","bc"] cannot collide.
        hash ^= 0x1f;
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    format!("{hash:016x}")
}

/// The AX-backed [`VisibleNode`].
pub(super) struct AxNode {
    element: AxUiElementRef,
    owns: bool,
}

impl AxNode {
    /// Borrow `element` without retaining it; the caller keeps it alive.
    pub(super) fn borrowed(element: AxUiElementRef) -> Self {
        Self {
            element,
            owns: false,
        }
    }

    /// Take our own reference to a child handed out by `AXChildren`.
    ///
    /// `CFArrayGetValueAtIndex` returns a borrowed reference that is only valid
    /// while the array lives, so the retain is what keeps the node alive after
    /// `children()` releases the array — and what makes the `CFRelease` in
    /// [`Drop`] a balanced pair rather than a double free.
    fn retained(element: AxUiElementRef) -> Self {
        unsafe { super::CFRetain(element as CFTypeRef) };
        Self {
            element,
            owns: true,
        }
    }
}

impl Drop for AxNode {
    fn drop(&mut self) {
        if self.owns {
            unsafe { CFRelease(self.element as CFTypeRef) };
        }
    }
}

impl VisibleNode for AxNode {
    fn text(&self) -> Option<String> {
        unsafe {
            // `AXValue` first (text areas, page bodies); `AXTitle`/`AXDescription`
            // carry the visible label of a button or link, which is part of what
            // the user sees even though it is not document text.
            copy_string_attr(self.element, b"AXValue\0")
                .or_else(|| copy_string_attr(self.element, b"AXTitle\0"))
                .or_else(|| copy_string_attr(self.element, b"AXDescription\0"))
        }
    }

    fn children(&self) -> Vec<Self> {
        unsafe {
            let Some(array) = copy_attr(self.element, b"AXChildren\0") else {
                return Vec::new();
            };
            let count = CFArrayGetCount(array);
            let mut children = Vec::new();
            for index in 0..count {
                let child = CFArrayGetValueAtIndex(array, index) as AxUiElementRef;
                if child.is_null() || CFGetTypeID(child as CFTypeRef) != AXUIElementGetTypeID() {
                    continue;
                }
                children.push(Self::retained(child));
            }
            CFRelease(array);
            children
        }
    }

    fn hidden(&self) -> bool {
        unsafe {
            let Some(value) = copy_attr(self.element, b"AXHidden\0") else {
                return false;
            };
            let hidden = CFGetTypeID(value) == CFBooleanGetTypeID() && CFBooleanGetValue(value) != 0;
            CFRelease(value);
            hidden
        }
    }

    fn empty_size(&self) -> bool {
        unsafe {
            let Some(value) = copy_attr(self.element, b"AXSize\0") else {
                return false;
            };
            let mut size = CGSize::default();
            let ok = super::AXValueGetValue(
                value as super::AxValueRef,
                K_AX_VALUE_CG_SIZE_TYPE,
                &mut size as *mut _ as *mut std::ffi::c_void,
            );
            CFRelease(value);
            ok != 0 && (size.width <= 0.0 || size.height <= 0.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeNode {
        text: Option<&'static str>,
        hidden: bool,
        empty: bool,
        children: Vec<FakeNode>,
    }

    impl VisibleNode for FakeNode {
        fn text(&self) -> Option<String> {
            self.text.map(str::to_string)
        }
        fn children(&self) -> Vec<Self> {
            self.children.iter().map(FakeNode::clone_like).collect()
        }
        fn hidden(&self) -> bool {
            self.hidden
        }
        fn empty_size(&self) -> bool {
            self.empty
        }
    }

    impl FakeNode {
        fn clone_like(&self) -> FakeNode {
            FakeNode {
                text: self.text,
                hidden: self.hidden,
                empty: self.empty,
                children: self.children.iter().map(FakeNode::clone_like).collect(),
            }
        }
    }

    fn leaf(text: &'static str) -> FakeNode {
        FakeNode {
            text: Some(text),
            ..FakeNode::default()
        }
    }

    fn never() -> impl Fn() -> bool {
        || false
    }

    #[test]
    fn invisible_subtrees_cost_nothing_and_do_not_mark_the_read_short() {
        let tree = FakeNode {
            text: Some("顶层"),
            children: vec![
                FakeNode {
                    hidden: true,
                    children: vec![leaf("藏在面板里的秘密")],
                    ..FakeNode::default()
                },
                FakeNode {
                    empty: true,
                    children: vec![leaf("零面积")],
                    ..FakeNode::default()
                },
                leaf("可见正文"),
            ],
            ..FakeNode::default()
        };
        let (text, partial) = collect_visible(&tree, 10_000, VISIBLE_DEPTH_LIMIT, &never());
        assert_eq!(text, "顶层\n可见正文");
        assert!(!partial, "an app hiding a panel is not a short read");
    }

    #[test]
    fn the_character_cap_truncates_and_marks_the_read_short() {
        let tree = FakeNode {
            text: Some("甲"),
            children: vec![leaf("abcdefghij")],
            ..FakeNode::default()
        };
        let (text, partial) = collect_visible(&tree, 6, VISIBLE_DEPTH_LIMIT, &never());
        assert_eq!(text.chars().count(), 6);
        assert!(partial);
    }

    #[test]
    fn a_branch_hitting_the_depth_limit_does_not_abandon_its_siblings() {
        // A toolbar-like left branch runs deeper than the limit; the body sits
        // to the right of it. Aborting the whole walk on the first depth cut
        // would return the toolbar and nothing else.
        fn chain(depth: usize) -> FakeNode {
            if depth == 0 {
                return leaf("深处的工具栏");
            }
            FakeNode {
                children: vec![chain(depth - 1)],
                ..FakeNode::default()
            }
        }
        let tree = FakeNode {
            children: vec![chain(6), leaf("正文第一段"), leaf("正文第二段")],
            ..FakeNode::default()
        };
        let (text, short) = collect_visible(&tree, 10_000, 3, &never());
        assert!(!text.contains("工具栏"), "the deep branch is left unread");
        assert!(text.contains("正文第一段") && text.contains("正文第二段"));
        assert!(short, "the unread branch still makes this a short read");
    }

    #[test]
    fn only_the_deadline_or_the_cap_stops_the_walk_early() {
        // The cap is a hard stop: once the text is truncated, the remaining
        // nodes cannot contribute anything.
        let calls = std::cell::Cell::new(0);
        let stopped = || {
            calls.set(calls.get() + 1);
            false
        };
        let tree = FakeNode {
            text: Some("甲"),
            children: vec![leaf("乙丙丁戊己庚辛")],
            ..FakeNode::default()
        };
        let (text, short) = collect_visible(&tree, 4, VISIBLE_DEPTH_LIMIT, &stopped);
        assert_eq!(text.chars().count(), 4);
        assert!(short);
        // 甲 + 乙丙丁戊己庚辛 never gets a second visitor: the walk stopped.
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn the_depth_limit_stops_that_branch_and_marks_the_read_short() {
        let deep = FakeNode {
            text: Some("1"),
            children: vec![FakeNode {
                text: Some("2"),
                children: vec![FakeNode {
                    text: Some("3"),
                    children: vec![leaf("4")],
                    ..FakeNode::default()
                }],
                ..FakeNode::default()
            }],
            ..FakeNode::default()
        };
        let (text, partial) = collect_visible(&deep, 10_000, 2, &never());
        assert_eq!(text, "1\n2\n3");
        assert!(partial);
    }

    #[test]
    fn a_stopped_capture_keeps_what_it_already_read_and_says_the_read_is_short() {
        let calls = std::cell::Cell::new(0);
        let stopped = || {
            calls.set(calls.get() + 1);
            calls.get() > 2
        };
        let tree = FakeNode {
            text: Some("一"),
            children: vec![leaf("二"), leaf("三"), leaf("四")],
            ..FakeNode::default()
        };
        let (text, partial) = collect_visible(&tree, 10_000, VISIBLE_DEPTH_LIMIT, &stopped);
        assert!(text.starts_with('一'));
        assert!(!text.contains('四'));
        assert!(
            partial,
            "stopping early means there was more to read; the log must say so"
        );
    }

    #[test]
    fn zero_width_line_breaks_become_newlines_and_the_rest_disappear() {
        assert_eq!(
            clean_visible_text("第一段\u{200b}第二段\u{feff}第三段"),
            "第一段\n第二段\n第三段"
        );
        assert_eq!(clean_visible_text("连\u{200d}接\u{200c}器\u{2060}"), "连接器");
        assert_eq!(clean_visible_text("软\u{00ad}连字符"), "软连字符");
    }

    #[test]
    fn blank_runs_collapse_so_the_budget_is_spent_on_text() {
        assert_eq!(clean_visible_text("上\n\n\n\n\n下"), "上\n\n下");
        assert_eq!(clean_visible_text("   \n\n  上  \n"), "上");
    }

    #[test]
    fn the_caret_neighbourhood_keeps_the_text_nearest_the_caret() {
        let (before, after) = truncate_around_caret("0123456789", "abcdefghij", 4);
        assert_eq!(before, "6789");
        assert_eq!(after, "abcd");
        let (before, after) = truncate_around_caret("短", "短", 4);
        assert_eq!((before.as_str(), after.as_str()), ("短", "短"));
    }

    #[test]
    fn domains_are_extracted_without_the_scheme_path_or_www_prefix() {
        assert_eq!(domain_of("https://www.example.com/a/b?c#d"), "example.com");
        assert_eq!(domain_of("http://docs.google.com/document/d/1"), "docs.google.com");
        assert_eq!(domain_of("https://user:pw@host.tld:8443/x"), "host.tld");
        assert_eq!(domain_of("about:blank"), "about");
        assert_eq!(domain_of(""), "");
    }
}
