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

use std::cell::OnceCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use openless_core::dictation_context::{BrowserContext, CaptureScope, EnrichedContext};

use super::super::{BlockReason, DocumentWindow, GateInputs, ReadOutcome, WindowKeys};
use super::{
    cfstring_to_rust, copy_attr, copy_element_attr, copy_string_attr,
    focused_element_passing_the_gate, read_document, AXUIElementGetTypeID, AxUiElementRef,
    CFArrayGetCount, CFArrayGetValueAtIndex, CFBooleanGetTypeID, CFBooleanGetValue, CFGetTypeID,
    CFRelease, CFStringGetTypeID, CFTypeRef, CFURLGetString, CFURLGetTypeID, CGSize, GatedElement,
    AX_ERROR_SUCCESS, K_AX_VALUE_CG_POINT_TYPE, K_AX_VALUE_CG_SIZE_TYPE,
};

/// Characters kept on each side of the caret for the *surrounding* layer.
pub(super) const OUTER_CONTENT_CHARS: usize = 1_000;
/// Characters kept from the visible window text.
pub(super) const OUTER_VISIBLE_CHARS: usize = 10_000;
/// How deep the visible-text traversal may descend.
const VISIBLE_DEPTH_LIMIT: usize = 40;
const VISIBLE_NODE_LIMIT: usize = 2_000;
const LEAF_VALUE_MAX_UTF16: usize = 4_000;
/// `AXEnhancedUserInterface` is a request to the app, not a switch: WebKit and
/// Chromium rebuild their accessibility tree asynchronously after it is set.
const ENHANCED_UI_SETTLE: Duration = Duration::from_millis(30);
/// How many ancestors to walk looking for the web area / the window.
const ANCESTOR_LIMIT: usize = 32;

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
        let outcome = collect_gated(focused, light.as_ref(), &cancelled, deadline, layer_budget);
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
    let _app_accessibility = enable_enhanced_ui(focused);
    std::thread::sleep(ENHANCED_UI_SETTLE);
    let (main, web) = content_ancestors(focused, cancelled);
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
        let host_window = copy_element_attr(focused, b"AXWindow\0").map(OwnedElement::from);
        let window_node = host_window
            .as_ref()
            .map(|window| AxNode::borrowed(window.as_ref()));
        let (content_node, source) = if let Some(main) = main.as_ref() {
            (Some(AxNode::borrowed(main.as_ref())), "main")
        } else if let Some(web) = web.as_ref() {
            (Some(AxNode::borrowed(web.as_ref())), "web")
        } else {
            (None, "window")
        };
        let root = content_node.as_ref().or(window_node.as_ref());
        let viewport = root.and_then(|root| visible_viewport(window_node.as_ref(), root));
        if let (Some(root), Some(viewport)) = (root, viewport) {
            let (text, stats) = collect_visible(
                root,
                Some(&AxNode::borrowed(focused)),
                OUTER_VISIBLE_CHARS,
                VISIBLE_DEPTH_LIMIT,
                Some(viewport),
                &|| cancelled() || Instant::now() >= visible_deadline,
            );
            partial |= stats.partial();
            log::info!(
                "[context-visible] root={} nodes={} max_depth={} clipped={} unmeasured={} depth_limited={} \
                 time_limited={} char_limited={} node_limited={} chars={}",
                source,
                stats.nodes,
                stats.max_depth,
                stats.clipped,
                stats.unmeasured,
                stats.depth_limited,
                stats.time_limited,
                stats.char_limited,
                stats.node_limited,
                text.chars().count(),
            );
            if !text.trim().is_empty() {
                window_visible = Some(text);
            }
        } else {
            log::info!(
                "[context-visible] root={} unavailable=window_geometry",
                source
            );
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

/// Accessibility coordinates in the same screen space as the host window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct ScreenRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl ScreenRect {
    fn has_area(&self) -> bool {
        self.width > 0.0 && self.height > 0.0
    }

    fn intersection(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let width = (self.x + self.width).min(other.x + other.width) - x;
        let height = (self.y + self.height).min(other.y + other.height) - y;
        (width > 0.0 && height > 0.0).then_some(Self {
            x,
            y,
            width,
            height,
        })
    }
}

pub(super) enum NodeText {
    None,
    Label(String),
    VisibleRange(String),
    ValueIfLeaf,
}

/// The traversal's node interface, shared by native reads and synthetic trees.
pub(super) trait VisibleNode {
    fn same_element(&self, other: &Self) -> bool;
    fn text(&self) -> NodeText;
    fn leaf_value(&self) -> Option<String>;
    fn children(&self) -> Vec<Self>
    where
        Self: Sized;
    fn hidden(&self) -> bool;
    fn empty_size(&self) -> bool;
    fn bounds(&self) -> Option<ScreenRect>;
    fn clips_children(&self) -> bool;
}

fn visible_viewport<T: VisibleNode>(window: Option<&T>, root: &T) -> Option<ScreenRect> {
    window
        .and_then(VisibleNode::bounds)
        .filter(ScreenRect::has_area)
        .or_else(|| root.bounds().filter(ScreenRect::has_area))
}

#[derive(Debug, Default)]
pub(super) struct VisibleReadStats {
    nodes: usize,
    max_depth: usize,
    clipped: usize,
    unmeasured: usize,
    depth_limited: bool,
    time_limited: bool,
    char_limited: bool,
    node_limited: bool,
}

impl VisibleReadStats {
    fn partial(&self) -> bool {
        self.depth_limited || self.time_limited || self.char_limited || self.node_limited
    }

    fn stopped(&self) -> bool {
        self.time_limited || self.char_limited || self.node_limited
    }
}

/// Reading-order walk of the visible tree.
///
/// Returns text and the reasons a read ended. Offscreen children are excluded
/// without marking a snapshot partial. A leaf at the depth limit is complete.
///
/// The deadline, character cap and node cap stop the walk. A branch at the depth
/// limit leaves its children unread, then continues with its siblings.
///
/// Invisible nodes are skipped *without* marking the read short: an app hiding a
/// panel is not a short read.
pub(super) fn collect_visible<T: VisibleNode>(
    root: &T,
    focused: Option<&T>,
    cap_chars: usize,
    depth_limit: usize,
    viewport: Option<ScreenRect>,
    stopped: &dyn Fn() -> bool,
) -> (String, VisibleReadStats) {
    let mut out = String::new();
    let mut stats = VisibleReadStats::default();
    walk(
        root,
        focused,
        0,
        depth_limit,
        cap_chars,
        viewport,
        stopped,
        &mut out,
        &mut stats,
    );
    (clean_visible_text(&out), stats)
}

fn walk<T: VisibleNode>(
    node: &T,
    focused: Option<&T>,
    depth: usize,
    depth_limit: usize,
    cap_chars: usize,
    viewport: Option<ScreenRect>,
    stopped: &dyn Fn() -> bool,
    out: &mut String,
    stats: &mut VisibleReadStats,
) {
    if stats.stopped() {
        return;
    }
    // Checked before any attribute read: with a 0.2 s messaging timeout, three
    // calls on a hung app would overrun the deadline by more than half a second.
    if stopped() {
        stats.time_limited = true;
        return;
    }
    if focused.is_some_and(|focused| node.same_element(focused)) {
        return;
    }
    if stats.nodes >= VISIBLE_NODE_LIMIT {
        stats.node_limited = true;
        return;
    }
    stats.nodes += 1;
    stats.max_depth = stats.max_depth.max(depth);
    if node.hidden() || node.empty_size() {
        return;
    }
    let bounds = node.bounds();
    if let (Some(viewport), Some(bounds)) = (viewport, bounds) {
        if viewport.intersection(bounds).is_none() {
            stats.clipped += 1;
            return;
        }
    }
    let viewport = if node.clips_children() {
        match (viewport, bounds) {
            (Some(viewport), Some(bounds)) => viewport.intersection(bounds),
            _ => viewport.or(bounds),
        }
    } else {
        viewport
    };
    // Structural wrappers may lack geometry. Descend through them, but require
    // a text node to have bounds when a screen viewport is being enforced.
    let text = if viewport.is_some() && bounds.is_none() {
        stats.unmeasured += 1;
        NodeText::None
    } else {
        node.text()
    };
    let skip_children = matches!(&text, NodeText::VisibleRange(_));
    let mut children = None;
    let text = match text {
        NodeText::None => None,
        NodeText::Label(text) | NodeText::VisibleRange(text) => Some(text),
        NodeText::ValueIfLeaf => {
            let nodes = node.children();
            let text = if nodes.is_empty() {
                node.leaf_value()
            } else {
                None
            };
            children = Some(nodes);
            text
        }
    };
    if let Some(text) = text {
        if !text.trim().is_empty() {
            out.push_str(&text);
            out.push('\n');
            if out.chars().count() >= cap_chars {
                *out = out.chars().take(cap_chars).collect();
                stats.char_limited = true;
                // Nothing more can be appended, so walking on would only spend
                // AX round trips to throw their results away.
                return;
            }
        }
    }
    if skip_children {
        return;
    }
    let children = children.unwrap_or_else(|| node.children());
    if depth >= depth_limit && !children.is_empty() {
        stats.depth_limited = true;
        return;
    }
    for child in children {
        walk(
            &child,
            focused,
            depth + 1,
            depth_limit,
            cap_chars,
            viewport,
            stopped,
            out,
            stats,
        );
        if stats.stopped() {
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

/// Find the main content landmark and web area after accessibility is enabled.
/// Chromium can expose an AXWebArea without an AXURL in a desktop shell.
unsafe fn content_ancestors(
    focused: AxUiElementRef,
    stopped: &dyn Fn() -> bool,
) -> (Option<OwnedElement>, Option<OwnedElement>) {
    let mut current = OwnedElement::retain(focused);
    let mut main = None;
    let mut url_root = None;
    for _ in 0..=ANCESTOR_LIMIT {
        if stopped() {
            break;
        }
        let role = copy_string_attr(current.as_ref(), b"AXRole\0");
        if role.as_deref() == Some("AXWebArea") {
            return (main, Some(current));
        }
        if matches!(role.as_deref(), Some("AXWindow" | "AXApplication")) {
            break;
        }
        if main.is_none()
            && (role.as_deref() == Some("AXLandmarkMain")
                || copy_string_attr(current.as_ref(), b"AXSubrole\0").as_deref()
                    == Some("AXLandmarkMain"))
        {
            main = Some(OwnedElement::retain(current.as_ref()));
        }
        if url_root.is_none() && copy_url_attr(current.as_ref(), b"AXURL\0").is_some() {
            url_root = Some(OwnedElement::retain(current.as_ref()));
        }
        match copy_element_attr(current.as_ref(), b"AXParent\0") {
            Some(parent) => current = OwnedElement::from(parent),
            None => break,
        }
    }
    (main, url_root)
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

const ENHANCED_UI_ATTR: &[u8] = b"AXEnhancedUserInterface\0";

struct RestoreAppAccessibility(OwnedElement);

impl Drop for RestoreAppAccessibility {
    fn drop(&mut self) {
        unsafe {
            super::focus::set_boolean(self.0.as_ref(), ENHANCED_UI_ATTR, false);
        }
    }
}

/// Ask for Chromium/Electron accessibility first. On other apps, try Enhanced
/// UI on the window or focused element before changing the application.
unsafe fn enable_enhanced_ui(element: AxUiElementRef) -> Option<RestoreAppAccessibility> {
    let mut pid = 0;
    let app = if super::AXUIElementGetPid(element, &mut pid) == AX_ERROR_SUCCESS && pid > 0 {
        let app = super::AXUIElementCreateApplication(pid);
        (!app.is_null()).then(|| {
            super::AXUIElementSetMessagingTimeout(app, super::super::AX_MESSAGING_TIMEOUT_SECS);
            OwnedElement::from(app)
        })
    } else {
        None
    };
    let set_flag = |target, flag| super::focus::set_true(target, flag) == Some(AX_ERROR_SUCCESS);
    let mut restore_app = false;
    if !enable_accessibility(
        || {
            app.as_ref()
                .is_some_and(|app| set_flag(app.as_ref(), b"AXManualAccessibility\0"))
        },
        || {
            let window = copy_element_attr(element, b"AXWindow\0").map(OwnedElement::from);
            window
                .as_ref()
                .is_some_and(|window| set_flag(window.as_ref(), ENHANCED_UI_ATTR))
                || set_flag(element, ENHANCED_UI_ATTR)
        },
        || {
            app.as_ref().is_some_and(|app| {
                let previous = copy_attr(app.as_ref(), ENHANCED_UI_ATTR).and_then(|value| {
                    let enabled = (CFGetTypeID(value) == CFBooleanGetTypeID())
                        .then(|| CFBooleanGetValue(value) != 0);
                    CFRelease(value);
                    enabled
                });
                if previous == Some(true) {
                    return true;
                }
                let enabled = set_flag(app.as_ref(), ENHANCED_UI_ATTR);
                restore_app = enabled && previous == Some(false);
                enabled
            })
        },
    ) {
        log::info!("[context-capture] enhanced_ui=unavailable");
    }
    app.filter(|_| restore_app).map(RestoreAppAccessibility)
}

fn enable_accessibility(
    manual: impl FnOnce() -> bool,
    local_enhanced: impl FnOnce() -> bool,
    app_enhanced: impl FnOnce() -> bool,
) -> bool {
    manual() || local_enhanced() || app_enhanced()
}

/// Read both keys from one gated AX window.
pub(crate) fn window_keys_blocking(
    gate: GateInputs,
    target: Option<crate::selection::SelectionInsertionTarget>,
    include_history: bool,
) -> WindowKeys {
    unsafe {
        if let Some(target) = target.as_ref() {
            if !crate::selection::selection_insertion_target_is_current(target) {
                return WindowKeys::default();
            }
        }
        let focused = match focused_element_passing_the_gate(gate) {
            GatedElement::Ready(element) => element,
            GatedElement::Blocked(_) | GatedElement::Unavailable(_) => {
                return WindowKeys::default();
            }
        };
        let focused = OwnedElement::from(focused);
        window_keys_for_element(focused.as_ref(), include_history).unwrap_or_default()
    }
}

pub(super) unsafe fn window_keys_for_element(
    element: AxUiElementRef,
    include_history: bool,
) -> Option<WindowKeys> {
    let bundle = owner_bundle(element)?;
    let window = OwnedElement::from(copy_element_attr(element, b"AXWindow\0")?);
    let title = include_history
        .then(|| copy_string_attr(window.as_ref(), b"AXTitle\0").unwrap_or_default());
    let identity = core_foundation::base::CFHash(window.as_ref() as CFTypeRef).to_string();
    Some(window_keys(&bundle, title.as_deref(), &identity))
}

fn window_keys(bundle: &str, title: Option<&str>, identity: &str) -> WindowKeys {
    WindowKeys {
        history: title.map(|title| stable_key(&[bundle, title])),
        learning: Some(stable_key(&[bundle, identity])),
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
    bounds: OnceCell<Option<ScreenRect>>,
    role: OnceCell<Option<String>>,
}

impl AxNode {
    /// Borrow `element` without retaining it; the caller keeps it alive.
    pub(super) fn borrowed(element: AxUiElementRef) -> Self {
        Self {
            element,
            owns: false,
            bounds: OnceCell::new(),
            role: OnceCell::new(),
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
            bounds: OnceCell::new(),
            role: OnceCell::new(),
        }
    }

    fn role(&self) -> Option<&str> {
        self.role
            .get_or_init(|| unsafe { copy_string_attr(self.element, b"AXRole\0") })
            .as_deref()
    }
}

/// Returns the first nonempty child array with its retained reference.
unsafe fn copy_child_array(
    mut copy: impl FnMut(&[u8]) -> Option<CFTypeRef>,
) -> Option<(CFTypeRef, isize)> {
    for attribute in [b"AXVisibleChildren\0".as_slice(), b"AXChildren\0"] {
        let Some(array) = copy(attribute) else {
            continue;
        };
        if CFGetTypeID(array) == super::CFArrayGetTypeID() {
            let count = CFArrayGetCount(array);
            if count > 0 {
                return Some((array, count));
            }
        }
        CFRelease(array);
    }
    None
}

impl Drop for AxNode {
    fn drop(&mut self) {
        if self.owns {
            unsafe { CFRelease(self.element as CFTypeRef) };
        }
    }
}

impl VisibleNode for AxNode {
    fn same_element(&self, other: &Self) -> bool {
        unsafe { super::CFEqual(self.element as CFTypeRef, other.element as CFTypeRef) != 0 }
    }

    fn text(&self) -> NodeText {
        // Containers can aggregate the entire scrollback into AXValue. Read
        // their individually positioned text children instead.
        unsafe {
            match self.role() {
                Some("AXTextArea" | "AXTextField") => {
                    let Some(value) = copy_attr(self.element, b"AXVisibleCharacterRange\0") else {
                        return NodeText::ValueIfLeaf;
                    };
                    let mut range = super::CFRange::default();
                    let valid = CFGetTypeID(value) == super::AXValueGetTypeID()
                        && super::AXValueGetValue(
                            value,
                            super::K_AX_VALUE_CF_RANGE_TYPE,
                            &mut range as *mut _ as *mut std::ffi::c_void,
                        ) != 0
                        && range.location >= 0
                        && range.length >= 0;
                    CFRelease(value);
                    if !valid || range.length == 0 {
                        return NodeText::None;
                    }
                    super::copy_string_for_range(
                        self.element,
                        range.location as usize,
                        (range.length as usize).min(OUTER_VISIBLE_CHARS * 2),
                    )
                    .filter(|text| !text.is_empty())
                    .map_or(NodeText::None, NodeText::VisibleRange)
                }
                Some("AXStaticText" | "AXHeading" | "AXLink") => {
                    copy_string_attr(self.element, b"AXValue\0")
                        .or_else(|| copy_string_attr(self.element, b"AXTitle\0"))
                        .or_else(|| copy_string_attr(self.element, b"AXDescription\0"))
                        .map_or(NodeText::None, NodeText::Label)
                }
                _ => NodeText::None,
            }
        }
    }

    fn leaf_value(&self) -> Option<String> {
        unsafe {
            // Skip the AXValue round trip when the provider reports a long document.
            if super::copy_index_attr(self.element, b"AXNumberOfCharacters\0")
                .is_some_and(|length| length > LEAF_VALUE_MAX_UTF16)
            {
                return None;
            }
            let value = copy_attr(self.element, b"AXValue\0")?;
            let text = if CFGetTypeID(value) == CFStringGetTypeID()
                && super::CFStringGetLength(value) <= LEAF_VALUE_MAX_UTF16 as isize
            {
                cfstring_to_rust(value)
            } else {
                None
            };
            CFRelease(value);
            text
        }
    }

    fn children(&self) -> Vec<Self> {
        unsafe {
            let Some((array, count)) =
                copy_child_array(|attribute| copy_attr(self.element, attribute))
            else {
                return Vec::new();
            };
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
        if matches!(
            self.role(),
            Some(
                "AXToolbar" | "AXMenuBar" | "AXMenu" | "AXLandmarkNavigation" | "AXSecureTextField"
            )
        ) {
            return true;
        }
        unsafe {
            if matches!(self.role(), Some("AXGroup" | "AXTextArea" | "AXTextField"))
                && matches!(
                    copy_string_attr(self.element, b"AXSubrole\0").as_deref(),
                    Some("AXLandmarkNavigation" | "AXSecureTextField")
                )
            {
                return true;
            }
            let Some(value) = copy_attr(self.element, b"AXHidden\0") else {
                return false;
            };
            let hidden =
                CFGetTypeID(value) == CFBooleanGetTypeID() && CFBooleanGetValue(value) != 0;
            CFRelease(value);
            hidden
        }
    }

    fn empty_size(&self) -> bool {
        self.bounds().is_some_and(|bounds| !bounds.has_area())
    }

    fn bounds(&self) -> Option<ScreenRect> {
        *self
            .bounds
            .get_or_init(|| unsafe { copy_bounds(self.element) })
    }

    fn clips_children(&self) -> bool {
        matches!(self.role(), Some("AXScrollArea" | "AXWebArea"))
    }
}

unsafe fn copy_bounds(element: AxUiElementRef) -> Option<ScreenRect> {
    #[repr(C)]
    #[derive(Default)]
    struct Point {
        x: f64,
        y: f64,
    }

    let size_value = copy_attr(element, b"AXSize\0")?;
    let mut size = CGSize::default();
    let has_size = CFGetTypeID(size_value) == super::AXValueGetTypeID()
        && super::AXValueGetValue(
            size_value,
            K_AX_VALUE_CG_SIZE_TYPE,
            &mut size as *mut _ as *mut std::ffi::c_void,
        ) != 0;
    CFRelease(size_value);
    if !has_size {
        return None;
    }
    let position_value = copy_attr(element, b"AXPosition\0")?;
    let mut point = Point::default();
    let has_position = CFGetTypeID(position_value) == super::AXValueGetTypeID()
        && super::AXValueGetValue(
            position_value,
            K_AX_VALUE_CG_POINT_TYPE,
            &mut point as *mut _ as *mut std::ffi::c_void,
        ) != 0;
    CFRelease(position_value);
    (has_position
        && [point.x, point.y, size.width, size.height]
            .iter()
            .all(|n| n.is_finite()))
    .then_some(ScreenRect {
        x: point.x,
        y: point.y,
        width: size.width,
        height: size.height,
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use core_foundation::{array::CFArray, base::TCFType, string::CFString};

    use super::*;

    #[derive(Clone, Default)]
    struct FakeNode {
        id: Option<u32>,
        text: Option<&'static str>,
        visible_range: Option<&'static str>,
        fallback_value: Option<&'static str>,
        hidden: bool,
        empty: bool,
        bounds: Option<ScreenRect>,
        clips_children: bool,
        children: Vec<FakeNode>,
        children_read: Cell<bool>,
    }

    impl VisibleNode for FakeNode {
        fn same_element(&self, other: &Self) -> bool {
            self.id.is_some() && self.id == other.id
        }

        fn text(&self) -> NodeText {
            if let Some(range) = self.visible_range {
                NodeText::VisibleRange(range.to_string())
            } else if self.fallback_value.is_some() {
                NodeText::ValueIfLeaf
            } else {
                self.text
                    .map_or(NodeText::None, |text| NodeText::Label(text.to_string()))
            }
        }
        fn leaf_value(&self) -> Option<String> {
            self.fallback_value.map(str::to_string)
        }
        fn children(&self) -> Vec<Self> {
            self.children_read.set(true);
            self.children.clone()
        }
        fn hidden(&self) -> bool {
            self.hidden
        }
        fn empty_size(&self) -> bool {
            self.empty
        }
        fn bounds(&self) -> Option<ScreenRect> {
            self.bounds
        }
        fn clips_children(&self) -> bool {
            self.clips_children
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
    fn a_focused_editor_and_its_descendants_are_skipped() {
        let focused = FakeNode {
            id: Some(1),
            text: Some("draft"),
            children: vec![leaf("draft child")],
            ..FakeNode::default()
        };
        let tree = FakeNode {
            children: vec![
                leaf("prior message"),
                focused.clone(),
                leaf("following message"),
            ],
            ..FakeNode::default()
        };
        let (text, stats) = collect_visible(
            &tree,
            Some(&focused),
            10_000,
            VISIBLE_DEPTH_LIMIT,
            None,
            &never(),
        );
        assert_eq!(text, "prior message\nfollowing message");
        assert!(!stats.partial());
    }

    #[test]
    fn accessibility_prefers_manual_then_scoped_then_application() {
        assert!(enable_accessibility(
            || true,
            || panic!("scoped"),
            || panic!("app")
        ));
        assert!(enable_accessibility(|| false, || true, || panic!("app")));
        let app_called = Cell::new(false);
        assert!(enable_accessibility(
            || false,
            || false,
            || {
                app_called.set(true);
                true
            }
        ));
        assert!(app_called.get());
    }

    #[test]
    fn history_uses_the_legacy_key_and_learning_follows_the_native_window() {
        let first = window_keys("com.example.App", Some("Inbox"), "100");
        let retitled = window_keys("com.example.App", Some("(3) Inbox"), "100");
        let reopened = window_keys("com.example.App", Some("Inbox"), "200");
        let learning_only = window_keys("com.example.App", None, "100");

        assert_eq!(
            first.history,
            Some(stable_key(&["com.example.App", "Inbox"]))
        );
        assert_eq!(first.history, reopened.history);
        assert_ne!(first.history, retitled.history);
        assert_eq!(first.learning, retitled.learning);
        assert_ne!(first.learning, reopened.learning);
        assert_eq!(first.learning, learning_only.learning);
        assert!(learning_only.history.is_none());
    }

    #[test]
    fn missing_invalid_or_empty_visible_children_fall_back_to_all_children() {
        let empty = CFArray::<CFString>::from_CFTypes(&[]);
        let wrong_type = CFString::new("wrong type");
        let all_children = CFArray::from_CFTypes(&[CFString::new("child")]);
        let fallback = all_children.as_CFTypeRef();
        for preferred in [
            None,
            Some(wrong_type.as_CFTypeRef()),
            Some(empty.as_CFTypeRef()),
        ] {
            let mut reads = Vec::new();
            let (array, count) = unsafe {
                copy_child_array(|attribute| {
                    let visible = attribute == b"AXVisibleChildren\0";
                    reads.push(visible);
                    let value = if visible { preferred } else { Some(fallback) };
                    value.map(|value| super::super::CFRetain(value))
                })
            }
            .expect("AXChildren should be used");
            unsafe { CFRelease(array) };
            assert_eq!((array, count), (fallback, 1));
            assert_eq!(reads, [true, false]);
        }

        let (array, count) = unsafe {
            copy_child_array(|attribute| {
                assert_eq!(attribute, b"AXVisibleChildren\0");
                Some(super::super::CFRetain(fallback))
            })
        }
        .expect("a nonempty AXVisibleChildren should be used directly");
        unsafe { CFRelease(array) };
        assert_eq!((array, count), (fallback, 1));
    }

    #[test]
    fn a_text_areas_visible_range_is_collected_once() {
        let tree = FakeNode {
            visible_range: Some("可见正文"),
            children: vec![leaf("可见正文")],
            ..FakeNode::default()
        };
        let (text, stats) =
            collect_visible(&tree, None, 10_000, VISIBLE_DEPTH_LIMIT, None, &never());
        assert_eq!(text, "可见正文");
        assert!(!tree.children_read.get());
        assert!(!stats.partial());
    }

    #[test]
    fn an_editable_value_is_used_only_when_the_node_has_no_children() {
        let mut tree = FakeNode {
            fallback_value: Some("短文本"),
            children: vec![leaf("子节点文本")],
            ..FakeNode::default()
        };
        let collect = |tree: &FakeNode| {
            collect_visible(tree, None, 10_000, VISIBLE_DEPTH_LIMIT, None, &never()).0
        };
        assert_eq!(collect(&tree), "子节点文本");
        tree.children.clear();
        assert_eq!(collect(&tree), "短文本");
    }

    #[test]
    fn missing_window_geometry_uses_the_selected_roots_bounds() {
        let mut window = FakeNode::default();
        let root = FakeNode {
            bounds: Some(rect(100.0, 300.0)),
            ..FakeNode::default()
        };
        assert_eq!(visible_viewport(Some(&window), &root), root.bounds);
        assert_eq!(visible_viewport(None, &root), root.bounds);
        window.bounds = Some(rect(0.0, 800.0));
        assert_eq!(visible_viewport(Some(&window), &root), window.bounds);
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
        let (text, partial) =
            collect_visible(&tree, None, 10_000, VISIBLE_DEPTH_LIMIT, None, &never());
        assert_eq!(text, "顶层\n可见正文");
        assert!(
            !partial.partial(),
            "an app hiding a panel is not a short read"
        );
    }

    #[test]
    fn the_character_cap_truncates_and_marks_the_read_short() {
        let tree = FakeNode {
            text: Some("甲"),
            children: vec![leaf("abcdefghij")],
            ..FakeNode::default()
        };
        let (text, partial) = collect_visible(&tree, None, 6, VISIBLE_DEPTH_LIMIT, None, &never());
        assert_eq!(text.chars().count(), 6);
        assert!(partial.char_limited);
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
        let (text, short) = collect_visible(&tree, None, 10_000, 3, None, &never());
        assert!(!text.contains("工具栏"), "the deep branch is left unread");
        assert!(text.contains("正文第一段") && text.contains("正文第二段"));
        assert!(
            short.partial(),
            "the unread branch still makes this a short read"
        );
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
        let (text, short) = collect_visible(&tree, None, 4, VISIBLE_DEPTH_LIMIT, None, &stopped);
        assert_eq!(text.chars().count(), 4);
        assert!(short.partial());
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
        let (text, partial) = collect_visible(&deep, None, 10_000, 2, None, &never());
        assert_eq!(text, "1\n2\n3");
        assert!(partial.depth_limited);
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
        let (text, partial) =
            collect_visible(&tree, None, 10_000, VISIBLE_DEPTH_LIMIT, None, &stopped);
        assert!(text.starts_with('一'));
        assert!(!text.contains('四'));
        assert!(
            partial.partial(),
            "stopping early means there was more to read; the log must say so"
        );
    }

    #[test]
    fn zero_width_line_breaks_become_newlines_and_the_rest_disappear() {
        assert_eq!(
            clean_visible_text("第一段\u{200b}第二段\u{feff}第三段"),
            "第一段\n第二段\n第三段"
        );
        assert_eq!(
            clean_visible_text("连\u{200d}接\u{200c}器\u{2060}"),
            "连接器"
        );
        assert_eq!(clean_visible_text("软\u{00ad}连字符"), "软连字符");
    }

    #[test]
    fn blank_runs_collapse_so_the_budget_is_spent_on_text() {
        assert_eq!(clean_visible_text("上\n\n\n\n\n下"), "上\n\n下");
        assert_eq!(clean_visible_text("   \n\n  上  \n"), "上");
    }

    #[test]
    fn a_leaf_at_the_depth_limit_is_complete() {
        let tree = FakeNode {
            children: vec![leaf("正文")],
            ..FakeNode::default()
        };
        let (text, stats) = collect_visible(&tree, None, 10_000, 1, None, &never());
        assert_eq!(text, "正文");
        assert!(!stats.partial());
        assert_eq!(stats.max_depth, 1);
    }

    #[test]
    fn deeply_nested_visible_body_is_reachable_with_the_capture_limit() {
        let tree = (0..24).fold(leaf("项目名称 OrionKite"), |child, _| FakeNode {
            children: vec![child],
            ..FakeNode::default()
        });
        let (old_text, old_stats) = collect_visible(&tree, None, 10_000, 12, None, &never());
        assert!(old_text.is_empty());
        assert!(old_stats.depth_limited);
        let (text, stats) =
            collect_visible(&tree, None, 10_000, VISIBLE_DEPTH_LIMIT, None, &never());
        assert!(text.contains("OrionKite"));
        assert!(!stats.partial());
    }

    fn rect(y: f64, height: f64) -> ScreenRect {
        ScreenRect {
            x: 200.0,
            y,
            width: 600.0,
            height,
        }
    }

    #[test]
    fn the_scroll_viewport_excludes_old_messages_and_other_columns() {
        let tree = FakeNode {
            bounds: Some(rect(100.0, 300.0)),
            clips_children: true,
            children: vec![
                FakeNode {
                    text: Some("滚出屏幕的旧消息"),
                    bounds: Some(rect(-200.0, 100.0)),
                    ..FakeNode::default()
                },
                FakeNode {
                    text: Some("当前正文 OrionKite"),
                    bounds: Some(rect(200.0, 100.0)),
                    ..FakeNode::default()
                },
                FakeNode {
                    text: Some("侧栏消息"),
                    bounds: Some(ScreenRect {
                        x: 0.0,
                        y: 200.0,
                        width: 160.0,
                        height: 100.0,
                    }),
                    ..FakeNode::default()
                },
            ],
            ..FakeNode::default()
        };
        let (text, stats) = collect_visible(
            &tree,
            None,
            10_000,
            VISIBLE_DEPTH_LIMIT,
            Some(rect(0.0, 800.0)),
            &never(),
        );
        assert_eq!(text, "当前正文 OrionKite");
        assert_eq!(stats.clipped, 2);
        assert!(!stats.partial());
    }

    #[test]
    fn the_window_viewport_clips_a_document_taller_than_the_screen() {
        let tree = FakeNode {
            bounds: Some(rect(0.0, 20_000.0)),
            children: vec![
                FakeNode {
                    text: Some("窗口外的段落"),
                    bounds: Some(rect(1_000.0, 50.0)),
                    ..FakeNode::default()
                },
                FakeNode {
                    text: Some("窗口内的段落"),
                    bounds: Some(rect(200.0, 50.0)),
                    ..FakeNode::default()
                },
            ],
            ..FakeNode::default()
        };
        let (text, stats) = collect_visible(
            &tree,
            None,
            10_000,
            VISIBLE_DEPTH_LIMIT,
            Some(rect(0.0, 800.0)),
            &never(),
        );
        assert_eq!(text, "窗口内的段落");
        assert_eq!(stats.clipped, 1);
    }

    #[test]
    fn an_unmeasured_wrapper_keeps_its_children_under_the_existing_viewport() {
        let tree = FakeNode {
            children: vec![
                FakeNode {
                    text: Some("可见正文"),
                    bounds: Some(rect(200.0, 50.0)),
                    ..FakeNode::default()
                },
                FakeNode {
                    text: Some("屏幕外正文"),
                    bounds: Some(rect(1_000.0, 50.0)),
                    ..FakeNode::default()
                },
            ],
            ..FakeNode::default()
        };
        let (text, _) = collect_visible(
            &tree,
            None,
            10_000,
            VISIBLE_DEPTH_LIMIT,
            Some(rect(0.0, 800.0)),
            &never(),
        );
        assert_eq!(text, "可见正文");
    }

    #[test]
    fn the_node_limit_bounds_wide_provider_trees() {
        let tree = FakeNode {
            children: (0..VISIBLE_NODE_LIMIT).map(|_| leaf("正文")).collect(),
            ..FakeNode::default()
        };
        let (_, stats) = collect_visible(&tree, None, 10_000, VISIBLE_DEPTH_LIMIT, None, &never());
        assert_eq!(stats.nodes, VISIBLE_NODE_LIMIT);
        assert!(stats.node_limited);
        assert!(!stats.char_limited);
    }

    #[test]
    fn text_with_unknown_geometry_is_omitted_from_a_screen_viewport() {
        let tree = FakeNode {
            text: Some("位置未知的文字"),
            children: vec![FakeNode {
                text: Some("可见正文"),
                bounds: Some(rect(200.0, 50.0)),
                ..FakeNode::default()
            }],
            ..FakeNode::default()
        };
        let (text, stats) = collect_visible(
            &tree,
            None,
            10_000,
            VISIBLE_DEPTH_LIMIT,
            Some(rect(0.0, 800.0)),
            &never(),
        );
        assert_eq!(text, "可见正文");
        assert_eq!(stats.unmeasured, 1);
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
        assert_eq!(
            domain_of("http://docs.google.com/document/d/1"),
            "docs.google.com"
        );
        assert_eq!(domain_of("https://user:pw@host.tld:8443/x"), "host.tld");
        assert_eq!(domain_of("about:blank"), "about");
        assert_eq!(domain_of(""), "");
    }
}
