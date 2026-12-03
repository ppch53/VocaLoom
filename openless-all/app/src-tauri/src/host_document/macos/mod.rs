//! macOS Accessibility read implementation.
//!
//! Hand-written FFI, same lineage as `lib.rs::macos_capsule_ax` /
//! `selection.rs::macos_ax` (the repo has no precedent for an accessibility
//! crate). Adds only: full `AXValue` text, `CFRange` unpacking for
//! `kAXValueCFRangeType`, `AXStringForRange` + `AXNumberOfCharacters` for large
//! documents, and the **messaging timeout** both older copies lack.
//!
//! ## Coordinate systems
//!
//! All AX text indices are **UTF-16 code units**, while the window algorithm
//! works in chars. Chinese is 1 unit in UTF-16, emoji 2; the two coordinate
//! systems must be converted explicitly — see
//! [`utf16_offset_to_char_offset`](super::utf16_offset_to_char_offset).
//!
//! ## This file only runs inside `spawn_blocking`
//!
//! Every AX call can block up to `AX_MESSAGING_TIMEOUT_SECS`; none of it may
//! run on a tokio worker. Scheduling is handled by [`super::probe_around_cursor`].

use std::ffi::{c_void, CStr};
use std::os::raw::c_char;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use core_foundation::base::TCFType;
use core_foundation::runloop::{
    kCFRunLoopDefaultMode, CFRunLoop, CFRunLoopRunResult, CFRunLoopSource, CFRunLoopSourceRef,
};

use openless_core::host_document::{EditTracker, Outcome, TrackerEvent};
use openless_core::EditObservationSink;

use super::{
    evaluate_gate, plan_window, utf16_offset_to_char_offset, window_around_cursor, GateInputs,
    ReadOutcome, AX_MESSAGING_TIMEOUT_SECS,
};

/// Above this UTF-16 length, skip a full `AXValue` read and use
/// `AXStringForRange` to fetch only the span near the cursor.
///
/// On a 100k-character document `AXValue` copies the whole text across the
/// process boundary; marshalling alone can hit the timeout, and only a few
/// hundred characters are needed. The threshold sits far above any reasonable
/// budget, so normal documents keep the simple path.
const FULL_TEXT_MAX_UTF16: usize = 20_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DocumentLength {
    Unknown,
    WithinLimit(usize),
    OverLimit(usize),
}

fn classify_document_length(total: Option<usize>, limit: usize) -> DocumentLength {
    match total {
        None => DocumentLength::Unknown,
        Some(total) if total <= limit => DocumentLength::WithinLimit(total),
        Some(total) => DocumentLength::OverLimit(total),
    }
}




#[repr(C)]
struct OpaqueAxRef(c_void);
type AxUiElementRef = *mut OpaqueAxRef;
type CFStringRef = *const c_void;
type CFTypeRef = *const c_void;
type CFAllocatorRef = *const c_void;
type CFTypeId = usize;
type AxError = i32;
type AxValueRef = *const c_void;

/// CoreFoundation's `CFRange` (`CFIndex` = `isize`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CFRange {
    location: isize,
    length: isize,
}

const AX_ERROR_SUCCESS: AxError = 0;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_AX_VALUE_CF_RANGE_TYPE: i32 = 4;
/// `kCFNumberCFIndexType` — read as `CFIndex` (isize), matching AX's index width.
const K_CF_NUMBER_CF_INDEX_TYPE: i32 = 14;

/// Opaque handle for AXObserver.
#[repr(C)]
struct OpaqueAxObserver(c_void);
type AxObserverRef = *mut OpaqueAxObserver;

type AxObserverCallback = unsafe extern "C" fn(
    observer: AxObserverRef,
    element: AxUiElementRef,
    notification: CFStringRef,
    refcon: *mut c_void,
);

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateSystemWide() -> AxUiElementRef;
    fn AXUIElementCreateApplication(pid: i32) -> AxUiElementRef;
    fn AXUIElementGetPid(element: AxUiElementRef, pid: *mut i32) -> AxError;
    fn AXObserverCreate(
        application: i32,
        callback: AxObserverCallback,
        observer: *mut AxObserverRef,
    ) -> AxError;
    fn AXObserverAddNotification(
        observer: AxObserverRef,
        element: AxUiElementRef,
        notification: CFStringRef,
        refcon: *mut c_void,
    ) -> AxError;
    fn AXObserverRemoveNotification(
        observer: AxObserverRef,
        element: AxUiElementRef,
        notification: CFStringRef,
    ) -> AxError;
    fn AXObserverGetRunLoopSource(observer: AxObserverRef) -> CFRunLoopSourceRef;
    fn AXUIElementSetMessagingTimeout(element: AxUiElementRef, timeout: f32) -> AxError;
    fn AXUIElementCopyAttributeValue(
        element: AxUiElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> AxError;
    fn AXUIElementSetAttributeValue(
        element: AxUiElementRef,
        attribute: CFStringRef,
        value: CFTypeRef,
    ) -> AxError;
    fn AXUIElementCopyParameterizedAttributeValue(
        element: AxUiElementRef,
        parameterized_attribute: CFStringRef,
        parameter: CFTypeRef,
        value: *mut CFTypeRef,
    ) -> AxError;
    fn AXUIElementGetTypeID() -> CFTypeId;
    fn AXValueGetTypeID() -> CFTypeId;
    fn AXValueGetValue(value: AxValueRef, value_type: i32, out: *mut c_void) -> u8;
    fn AXValueCreate(value_type: i32, value_ptr: *const c_void) -> AxValueRef;
    /// WebKit text-marker API. Chromium/Electron controls expose neither `AXValue` nor
    /// `AXStringForRange`; what they do expose is a marker range for the caret, which these two
    /// functions split into its ends so we can ask for the text on either side of it.
    fn AXTextMarkerRangeCopyStartMarker(range: CFTypeRef) -> CFTypeRef;
    fn AXTextMarkerRangeCopyEndMarker(range: CFTypeRef) -> CFTypeRef;
}

/// `kCFTypeArrayCallBacks`, needed to hand two text markers to the parameterized
/// `AXTextMarkerRangeForUnorderedTextMarkers`. Only `version` (0 = kCFTypeArrayCallBacks)
/// is read by CoreFoundation; the callbacks are the framework's own retain/release pair.
#[repr(C)]
pub(super) struct CFArrayCallBacks {
    pub version: isize,
    pub retain: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    pub release: Option<unsafe extern "C" fn(*const c_void)>,
    pub copy_description: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    pub equal: Option<unsafe extern "C" fn(*const c_void, *const c_void) -> u8>,
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
    fn CFGetTypeID(cf: CFTypeRef) -> CFTypeId;
    fn CFStringGetTypeID() -> CFTypeId;
    fn CFNumberGetTypeID() -> CFTypeId;
    fn CFStringCreateWithCString(
        allocator: CFAllocatorRef,
        cstr: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFStringGetCStringPtr(s: CFStringRef, encoding: u32) -> *const c_char;
    // Returns `u8`, not `bool`: CoreFoundation's `Boolean` is `unsigned char`,
    // not C's `_Bool`. Rust's `bool` requires the bit pattern to be exactly 0
    // or 1 (anything else is UB), so it must not receive an `unsigned char`.
    // `AXValueGetValue` in this file already uses `u8`.
    fn CFStringGetCString(
        s: CFStringRef,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> u8;
    fn CFStringGetLength(s: CFStringRef) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFNumberGetValue(number: CFTypeRef, number_type: i32, value_ptr: *mut c_void) -> u8;
    static kCFTypeArrayCallBacks: CFArrayCallBacks;
    fn CFArrayCreate(
        allocator: CFAllocatorRef,
        values: *const CFTypeRef,
        num_values: isize,
        callbacks: *const CFArrayCallBacks,
    ) -> CFTypeRef;
    /// `AXChildren` arrives as a `CFArray` of elements; the outer-layer traversal
    /// is the first code in this file that walks it.
    fn CFArrayGetCount(array: CFTypeRef) -> isize;
    fn CFArrayGetTypeID() -> CFTypeId;
    fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> *const c_void;
    /// `CFBoolean`'s value; `u8`, not `bool` (see `CFStringGetCString` above).
    fn CFBooleanGetValue(boolean: CFTypeRef) -> u8;
    fn CFBooleanGetTypeID() -> CFTypeId;
    /// `AXURL` is a `CFURL` in WebKit, not a string.
    fn CFURLGetString(url: CFTypeRef) -> CFStringRef;
    fn CFURLGetTypeID() -> CFTypeId;
    /// The singleton `true`; `AXEnhancedUserInterface` takes a `CFBoolean`.
    static kCFBooleanTrue: CFTypeRef;
    static kCFBooleanFalse: CFTypeRef;
}

const K_AX_VALUE_CG_POINT_TYPE: i32 = 1;
const K_AX_VALUE_CG_SIZE_TYPE: i32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct CGSize {
    width: f64,
    height: f64,
}

mod collect;
mod focus;
mod keys;
pub(crate) use collect::{collect_outer_blocking, window_keys_blocking, OuterBudget, OuterOutcome};

/// Result of acquiring the focused element. The caller must `CFRelease` the ref in `Ready`.
enum GatedElement {
    Ready(AxUiElementRef),
    Blocked(super::BlockReason),
    Unavailable(&'static str),
}

/// **The only way to obtain the focused element — anything read from the host
/// app must come through here.**
///
/// Taking the element and passing the gate are fused: when they were separate,
/// the manual-edit observer opened its own path and read a terminal's full
/// text even though the context read was correctly blocked. One ungated path
/// means no gate.
///
/// Two checks in order, not merged:
///
/// 1. A coarse check against the **front app** (Secure Input, bundle
///    blacklist) — a hit sends no AX message at all;
/// 2. After taking the element, re-check using the **element's own pid** to
///    resolve the real bundle, together with `role` / `subrole` — this one
///    counts.
///
/// The second check re-resolves the bundle because the front app was sampled
/// before the element was taken and every AX call can block up to
/// [`AX_MESSAGING_TIMEOUT_SECS`]; if the user switched apps in between, the
/// stale identity would admit an element owned by the new app.
///
/// `AXUIElementSetMessagingTimeout` is also set here; without it AX's ~6s
/// default freezes the worker against a stuck app — the most important line
/// in this module.
unsafe fn focused_element_passing_the_gate(mut gate: GateInputs) -> GatedElement {
    if let Some(reason) = evaluate_gate(&gate) {
        return GatedElement::Blocked(reason);
    }

    let focused = match focus::read(gate.clone()) {
        Ok(element) => element.into_raw(),
        Err(focus::FocusError::Blocked(reason)) => return GatedElement::Blocked(reason),
        Err(focus::FocusError::Untrusted) => {
            return GatedElement::Unavailable(
                "accessibility permission not granted (AXIsProcessTrusted=false)",
            );
        }
        Err(focus::FocusError::TargetChanged) => {
            return GatedElement::Unavailable(
                "foreground app changed during accessibility wake",
            );
        }
        Err(focus::FocusError::Unavailable(reason)) => return GatedElement::Unavailable(reason),
    };
    // Set again explicitly: the process default only applies to refs created afterwards.
    AXUIElementSetMessagingTimeout(focused, AX_MESSAGING_TIMEOUT_SECS);

    // Re-check with the element's own identity; do not trust the front app sampled earlier.
    //
    // **Fail closed: if ownership cannot be confirmed, do not read.** Keeping
    // the front-app value sampled earlier falls back to a frontmost-app gate,
    // and clearing `bundle_id` to `None` is another fail-open (`evaluate_gate`
    // allows missing metadata, see `missing_metadata_does_not_block_by_itself`).
    //
    // The cost is that processes without a bundle id get no context. Few such
    // processes exist, and not reading is this feature's privacy baseline.
    let mut pid: i32 = 0;
    let owner = (AXUIElementGetPid(focused, &mut pid) == AX_ERROR_SUCCESS && pid > 0)
        .then(|| crate::selection::bundle_id_for_pid(pid))
        .flatten();
    let Some(owner) = owner else {
        CFRelease(focused as CFTypeRef);
        return GatedElement::Unavailable("could not confirm which app owns the focused element");
    };
    gate.bundle_id = Some(owner);
    // Secure Input is global state; refresh it too — it may have been enabled during these AX calls.
    gate.secure_input = crate::unicode_keystroke::is_secure_input_enabled();
    gate.role = copy_string_attr(focused, b"AXRole\0");
    gate.subrole = copy_string_attr(focused, b"AXSubrole\0");
    if let Some(reason) = evaluate_gate(&gate) {
        CFRelease(focused as CFTypeRef);
        return GatedElement::Blocked(reason);
    }

    GatedElement::Ready(focused)
}

/// Synchronously reads the document around the cursor. **Only callable in a
/// `spawn_blocking` context.**
///
/// `gate` carries the caller-filled `secure_input` / `bundle_id`;
/// [`focused_element_passing_the_gate`] fills in `role` / `subrole` and makes
/// the final decision.
pub(super) fn read_around_cursor_blocking(
    budget_chars: usize,
    gate: GateInputs,
    target: Option<crate::selection::SelectionInsertionTarget>,
) -> ReadOutcome {
    unsafe {
        if let Some(target) = target.as_ref() {
            if !crate::selection::selection_insertion_target_is_current(target) {
                return ReadOutcome::Unavailable("insertion target changed before capture");
            }
        }
        let focused = match focused_element_passing_the_gate(gate) {
            GatedElement::Ready(el) => el,
            GatedElement::Blocked(reason) => return ReadOutcome::Blocked(reason),
            GatedElement::Unavailable(why) => return ReadOutcome::Unavailable(why),
        };
        if let Some(target) = target.as_ref() {
            if !crate::selection::selection_insertion_target_is_current(target) {
                CFRelease(focused as CFTypeRef);
                return ReadOutcome::Unavailable("insertion target changed before AX read");
            }
        }
        let outcome = read_document(focused, budget_chars);
        if let Some(target) = target.as_ref() {
            if !crate::selection::selection_insertion_target_is_current(target) {
                CFRelease(focused as CFTypeRef);
                return ReadOutcome::Unavailable("insertion target changed during capture");
            }
        }
        CFRelease(focused as CFTypeRef);
        outcome
    }
}

/// 先走轨道 A（`AXValue` / `AXSelectedTextRange`），失败再走轨道 B（WebKit 文本标记），
/// 两条都拿不到才是 `Unavailable`。两条轨道各自的成败与耗时都记日志（不含正文）。
unsafe fn read_document(focused: AxUiElementRef, budget_chars: usize) -> ReadOutcome {
    match read_document_track_a(focused, budget_chars) {
        ReadOutcome::Window(window) => {
            log::info!(
                "[cursor-context] track=A chars_before={} chars_after={}",
                window.before().chars().count(),
                window.after().chars().count()
            );
            ReadOutcome::Window(window)
        }
        blocked @ ReadOutcome::Blocked(_) => blocked,
        ReadOutcome::Unavailable(reason_a) => {
            let started = std::time::Instant::now();
            match read_via_text_markers(focused, budget_chars) {
                Some(window) => {
                    log::info!(
                        "[cursor-context] track=B elapsed_ms={} chars_before={} chars_after={}",
                        started.elapsed().as_millis(),
                        window.before().chars().count(),
                        window.after().chars().count()
                    );
                    ReadOutcome::Window(window)
                }
                None => {
                    log::info!(
                        "[cursor-context] track=none track_a={reason_a} track_b_elapsed_ms={}",
                        started.elapsed().as_millis()
                    );
                    ReadOutcome::Unavailable(reason_a)
                }
            }
        }
    }
}

/// 轨道 A：`AXValue`（整篇）+ `AXSelectedTextRange`（光标位置），大文档退到 `AXStringForRange`。
unsafe fn read_document_track_a(focused: AxUiElementRef, budget_chars: usize) -> ReadOutcome {
    let Some(cursor_utf16) = copy_caret_offset(focused) else {
        return ReadOutcome::Unavailable("AXSelectedTextRange unavailable (not a text element?)");
    };
    let total_utf16 = match classify_document_length(
        copy_index_attr(focused, b"AXNumberOfCharacters\0"),
        FULL_TEXT_MAX_UTF16,
    ) {
        DocumentLength::Unknown => {
            return ReadOutcome::Unavailable(
                "AXNumberOfCharacters unavailable; refusing an unbounded AXValue read",
            );
        }
        DocumentLength::WithinLimit(total) => {
            // Small document (the common case): read the whole text and slice
            // the window precisely in chars. If AXValue is unreadable, fall
            // through to the bounded AXStringForRange path using the known length.
            if let Some(text) = copy_string_attr(focused, b"AXValue\0") {
                let cursor = utf16_offset_to_char_offset(&text, cursor_utf16);
                return ReadOutcome::Window(window_around_cursor(&text, cursor, budget_chars));
            }
            total
        }
        DocumentLength::OverLimit(total) => total,
    };

    // Fallback: the document is too large, or the control exposes no AXValue
    // (common in Electron apps). Request only a span around the cursor. The
    // UTF-16 budget is doubled — better to over-fetch and trim here than to
    // lose context to char/UTF-16 conversion drift.
    let span = plan_window(total_utf16, cursor_utf16, budget_chars.saturating_mul(2));
    if span.len == 0 {
        return ReadOutcome::Window(super::DocumentWindow {
            text: String::new(),
            cursor: 0,
        });
    }
    let Some(text) = copy_string_for_range(focused, span.start, span.len) else {
        return ReadOutcome::Unavailable("AXStringForRange unavailable");
    };
    let cursor = utf16_offset_to_char_offset(&text, span.cursor_in_span);
    ReadOutcome::Window(window_around_cursor(&text, cursor, budget_chars))
}

/// 轨道 B（WebKit / Chromium / Electron）：用文本标记（text marker）读光标前后文。
///
/// 这些控件既不暴露 `AXValue` 也不吃 `AXStringForRange`，但会给出光标的标记范围：
/// 拿 `AXSelectedTextMarkerRange` 取出两端标记，再分别与文档首尾标记组合成两段范围，
/// 用参数化属性 `AXStringForTextMarkerRange` 取回文字。任何一步不可用就返回 `None`，
/// 由调用方继续降级（绝不中断上屏路径）。
unsafe fn read_via_text_markers(
    focused: AxUiElementRef,
    budget_chars: usize,
) -> Option<super::DocumentWindow> {
    let anchor = editable_ancestor(focused)?;
    let selected_ref = copy_attr(anchor, b"AXSelectedTextMarkerRange\0");
    let document_start = copy_attr(anchor, b"AXStartTextMarker\0");
    let document_end = copy_attr(anchor, b"AXEndTextMarker\0");
    let (selected_ref, document_start, document_end) =
        match (selected_ref, document_start, document_end) {
            (Some(a), Some(b), Some(c)) => (a, b, c),
            (a, b, c) => {
                for value in [a, b, c].into_iter().flatten() {
                    CFRelease(value);
                }
                if anchor != focused {
                    CFRelease(anchor as CFTypeRef);
                }
                return None;
            }
        };
    let caret_start = AXTextMarkerRangeCopyStartMarker(selected_ref);
    let caret_end = AXTextMarkerRangeCopyEndMarker(selected_ref);
    let selected_text = marker_range_string(anchor, selected_ref);
    let before_text = marker_text_between(anchor, document_start, caret_start);
    let after_text = marker_text_between(anchor, caret_end, document_end);

    if !caret_start.is_null() {
        CFRelease(caret_start);
    }
    if !caret_end.is_null() {
        CFRelease(caret_end);
    }
    CFRelease(document_start);
    CFRelease(document_end);
    CFRelease(selected_ref);
    if anchor != focused {
        CFRelease(anchor as CFTypeRef);
    }

    let window = window_from_parts(
        before_text.as_deref()?,
        selected_text.as_deref().unwrap_or(""),
        after_text.as_deref()?,
        budget_chars,
    );
    Some(window)
}

/// 找可编辑祖先：优先 `AXEditableAncestor`，否则沿 `AXParent` 向上找带标记范围的那个元素。
unsafe fn editable_ancestor(focused: AxUiElementRef) -> Option<AxUiElementRef> {
    // 焦点控件自己带标记范围时就用它本身（contenteditable 通常如此）。返回借用指针，
    // 调用方按 `anchor != focused` 判断是否负责释放，所以这里不能预先 retain。
    if let Some(value) = copy_attr(focused, b"AXSelectedTextMarkerRange\0") {
        CFRelease(value);
        return Some(focused);
    }
    if let Some(value) = copy_attr(focused, b"AXEditableAncestor\0") {
        if CFGetTypeID(value) == AXUIElementGetTypeID() {
            return Some(value as AxUiElementRef);
        }
        CFRelease(value);
    }
    let mut current = CFRetain(focused as CFTypeRef) as AxUiElementRef;
    for _ in 0..8 {
        let parent = copy_attr(current, b"AXParent\0");
        CFRelease(current as CFTypeRef);
        let Some(parent) = parent else { return None };
        if CFGetTypeID(parent) != AXUIElementGetTypeID() {
            CFRelease(parent);
            return None;
        }
        let parent = parent as AxUiElementRef;
        // 探测属性返回的是 +1 引用：只看有没有也得把它还回去，否则每次读都漏一个对象。
        if let Some(value) = copy_attr(parent, b"AXSelectedTextMarkerRange\0") {
            CFRelease(value);
            return Some(parent);
        }
        current = parent;
    }
    CFRelease(current as CFTypeRef);
    None
}

/// `AXTextMarkerRangeForUnorderedTextMarkers([a, b])` — 两端的先后顺序由框架判断。
unsafe fn marker_range_between(
    anchor: AxUiElementRef,
    a: CFTypeRef,
    b: CFTypeRef,
) -> Option<CFTypeRef> {
    let markers = [a, b];
    let array = CFArrayCreate(
        std::ptr::null(),
        markers.as_ptr(),
        markers.len() as isize,
        &kCFTypeArrayCallBacks,
    );
    if array.is_null() {
        return None;
    }
    let attr = cfstring_from_static(b"AXTextMarkerRangeForUnorderedTextMarkers\0")?;
    let mut out: CFTypeRef = std::ptr::null();
    let err = AXUIElementCopyParameterizedAttributeValue(anchor, attr, array, &mut out);
    CFRelease(attr);
    CFRelease(array);
    if err != AX_ERROR_SUCCESS || out.is_null() {
        return None;
    }
    Some(out)
}

/// 两个 marker 之间的文字；marker 为空指针（调用方没拿到那一端）时返回 `None`。
///
/// `marker_range_between` 的结果是 +1 引用，读完字符串必须还回去——旧代码把整段
/// 范围直接漏掉了，每次读光标上下文都留下两个 CF 对象。
unsafe fn marker_text_between(
    anchor: AxUiElementRef,
    a: CFTypeRef,
    b: CFTypeRef,
) -> Option<String> {
    if a.is_null() || b.is_null() {
        return None;
    }
    let range = marker_range_between(anchor, a, b)?;
    let text = marker_range_string(anchor, range);
    CFRelease(range);
    text
}

/// `AXStringForTextMarkerRange(range)` 的包装；非 CFString 一律当作没有。
unsafe fn marker_range_string(anchor: AxUiElementRef, range: CFTypeRef) -> Option<String> {
    let attr = cfstring_from_static(b"AXStringForTextMarkerRange\0")?;
    let mut out: CFTypeRef = std::ptr::null();
    let err = AXUIElementCopyParameterizedAttributeValue(anchor, attr, range, &mut out);
    CFRelease(attr);
    if err != AX_ERROR_SUCCESS || out.is_null() {
        return None;
    }
    let text = if CFGetTypeID(out) == CFStringGetTypeID() {
        cfstring_to_rust(out)
    } else {
        None
    };
    CFRelease(out);
    text
}

/// 把「光标前 / 选中 / 光标后」拼成本模块统一的窗口表示，并按预算裁剪两侧
/// （保留离光标最近的文字：before 取尾部、after 取头部）。
///
/// 选中部分**不进窗口**：插入会替换掉它，润色看到的应该是插入之后仍然留在光标两侧的文字。
/// 没有选中时（常态）三者关系与轨道 A 完全一致。
pub(super) fn window_from_parts(
    before: &str,
    selected: &str,
    after: &str,
    budget_chars: usize,
) -> super::DocumentWindow {
    let _ = selected;
    let mut before: String = before.to_string();
    let mut after: String = after.to_string();
    let before_chars = before.chars().count();
    if before_chars > budget_chars {
        before = before
            .chars()
            .skip(before_chars - budget_chars)
            .collect::<String>();
    }
    if after.chars().count() > budget_chars {
        after = after.chars().take(budget_chars).collect::<String>();
    }
    let cursor = before.chars().count();
    let text = format!("{before}{after}");
    super::DocumentWindow { text, cursor }
}

/// Reads the start of `AXSelectedTextRange` — with no selection it is the caret position (length == 0).
unsafe fn copy_caret_offset(focused: AxUiElementRef) -> Option<usize> {
    let range = copy_selected_range(focused)?;
    caret_offset_from_location(range.location)
}

/// Converts an `AXSelectedTextRange` location into a caret offset.
/// **Negative means "no caret", not 0.**
///
/// Some apps (notably Electron ones) return `kCFNotFound` (-1) when there is
/// no insertion point. The old `.max(0)` treated "caret unknown" as "caret at
/// the start", silently sending the document's opening lines as cursor
/// context (`before=0 after=N` in logs looked like empty context). Returning
/// `None` routes `read_document` to `Unavailable`: no context beats wrong
/// context.
fn caret_offset_from_location(location: isize) -> Option<usize> {
    (location >= 0).then_some(location as usize)
}

unsafe fn copy_selected_range(focused: AxUiElementRef) -> Option<CFRange> {
    copy_range_attr(focused, b"AXSelectedTextRange\0")
}

unsafe fn copy_range_attr(element: AxUiElementRef, attr: &'static [u8]) -> Option<CFRange> {
    let value = copy_attr(element, attr)?;
    let mut range = CFRange::default();
    let ok = AXValueGetValue(
        value as AxValueRef,
        K_AX_VALUE_CF_RANGE_TYPE,
        &mut range as *mut _ as *mut c_void,
    );
    CFRelease(value);
    (ok != 0).then_some(range)
}

#[derive(Debug, Clone)]
pub(super) struct VoiceEditTarget {
    element: SendableElement,
    text: String,
    selection_utf16: CFRange,
}

fn voice_edit_gate() -> GateInputs {
    GateInputs {
        secure_input: crate::unicode_keystroke::is_secure_input_enabled(),
        bundle_id: crate::selection::current_front_app_parts().1,
        ..GateInputs::default()
    }
}

unsafe fn voice_edit_text(element: AxUiElementRef) -> Option<String> {
    // A context window or the selection module's 4000-char summary cannot be an edit baseline.
    let total = copy_index_attr(element, b"AXNumberOfCharacters\0")?;
    if total > FULL_TEXT_MAX_UTF16 {
        return None;
    }
    let text = copy_string_attr(element, b"AXValue\0")
        .or_else(|| copy_string_for_range(element, 0, total))?;
    (text.encode_utf16().count() == total).then_some(text)
}

pub(super) fn capture_voice_edit_target() -> Result<
    (
        String,
        Option<openless_core::TextSelection>,
        VoiceEditTarget,
    ),
    String,
> {
    unsafe {
        let GatedElement::Ready(element) = focused_element_passing_the_gate(voice_edit_gate())
        else {
            return Err("voiceEditTargetUnavailable".into());
        };
        let retained = SendableElement::retained(element);
        CFRelease(element as CFTypeRef);
        let text = voice_edit_text(retained.as_ref())
            .ok_or_else(|| "voiceEditTargetUnavailable".to_string())?;
        let range = copy_selected_range(retained.as_ref())
            .filter(|range| {
                range.location >= 0
                    && range.length >= 0
                    && (range.location as usize)
                        .checked_add(range.length as usize)
                        .is_some_and(|end| end <= text.encode_utf16().count())
            })
            .ok_or_else(|| "voiceEditTargetUnavailable".to_string())?;
        let GatedElement::Ready(current) = focused_element_passing_the_gate(voice_edit_gate())
        else {
            return Err("voiceEditTargetChanged".into());
        };
        let same = CFEqual(current as CFTypeRef, retained.as_ref() as CFTypeRef) != 0;
        CFRelease(current as CFTypeRef);
        if !same {
            return Err("voiceEditTargetChanged".into());
        }
        let selection = (range.length > 0).then(|| openless_core::TextSelection {
            start: utf16_offset_to_char_offset(&text, range.location as usize) as u32,
            end: utf16_offset_to_char_offset(&text, (range.location + range.length) as usize)
                as u32,
        });
        Ok((
            text.clone(),
            selection,
            VoiceEditTarget {
                element: retained,
                text,
                selection_utf16: range,
            },
        ))
    }
}

unsafe fn set_voice_edit_selection(element: AxUiElementRef, range: CFRange) -> Result<(), String> {
    let attribute = cfstring_from_static(b"AXSelectedTextRange\0")
        .ok_or_else(|| "voiceEditTargetUnavailable".to_string())?;
    let value = AXValueCreate(
        K_AX_VALUE_CF_RANGE_TYPE,
        &range as *const _ as *const c_void,
    );
    if value.is_null() {
        CFRelease(attribute);
        return Err("voiceEditTargetUnavailable".into());
    }
    let selected = AXUIElementSetAttributeValue(element, attribute, value) == AX_ERROR_SUCCESS;
    CFRelease(attribute);
    CFRelease(value);
    if !selected || copy_selected_range(element) != Some(range) {
        return Err("voiceEditTargetUnavailable".into());
    }
    Ok(())
}

pub(super) fn apply_voice_edit_target(
    target: &VoiceEditTarget,
    text: &str,
    insert: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(), String> {
    unsafe {
        let GatedElement::Ready(element) = focused_element_passing_the_gate(voice_edit_gate())
        else {
            return Err("voiceEditTargetUnavailable".into());
        };
        let retained = SendableElement::retained(element);
        CFRelease(element as CFTypeRef);
        let element = retained.as_ref();
        if CFEqual(element as CFTypeRef, target.element.as_ref() as CFTypeRef) == 0 {
            return Err("voiceEditTargetChanged".into());
        }
        if voice_edit_text(element).as_deref() != Some(target.text.as_str())
            || copy_selected_range(element) != Some(target.selection_utf16)
        {
            return Err("voiceEditFieldChanged".into());
        }
        let range = if target.selection_utf16.length > 0 {
            target.selection_utf16
        } else {
            CFRange {
                location: 0,
                length: target.text.encode_utf16().count() as isize,
            }
        };
        super::write_with_selection_recovery(
            || {
                set_voice_edit_selection(element, range)?;
                let GatedElement::Ready(current) =
                    focused_element_passing_the_gate(voice_edit_gate())
                else {
                    return Err("voiceEditTargetChanged".into());
                };
                let same = CFEqual(current as CFTypeRef, element as CFTypeRef) != 0;
                CFRelease(current as CFTypeRef);
                if !same {
                    return Err("voiceEditTargetChanged".into());
                }
                if voice_edit_text(element).as_deref() != Some(target.text.as_str()) {
                    return Err("voiceEditFieldChanged".into());
                }
                insert(text)
            },
            || {
                let GatedElement::Ready(current) =
                    focused_element_passing_the_gate(voice_edit_gate())
                else {
                    return;
                };
                let same = CFEqual(current as CFTypeRef, element as CFTypeRef) != 0;
                CFRelease(current as CFTypeRef);
                if same
                    && voice_edit_text(element).as_deref() == Some(target.text.as_str())
                    && copy_selected_range(element) == Some(range)
                {
                    let _ = set_voice_edit_selection(element, target.selection_utf16);
                }
            },
        )
    }
}

/// Confirms all posted keyboard input against the original text control's caret.
/// Only metadata is read; the target's document text is never fetched.
/// Create, wait and drop on the same blocking insertion thread.
pub(crate) struct KeyboardDelivery {
    element: AxUiElementRef,
    progress: KeyboardDeliveryProgress,
}

impl KeyboardDelivery {
    pub(crate) fn capture() -> Option<Self> {
        let gate = GateInputs {
            secure_input: crate::unicode_keystroke::is_secure_input_enabled(),
            bundle_id: crate::selection::current_front_app_parts().1,
            ..GateInputs::default()
        };
        // SAFETY: the shared gate returns a retained AX element with a messaging
        // timeout. This thread owns it until Drop, including failed caret reads.
        unsafe {
            let GatedElement::Ready(element) = focused_element_passing_the_gate(gate) else {
                return None;
            };
            Some(Self {
                element,
                progress: KeyboardDeliveryProgress::new(copy_caret_offset(element)),
            })
        }
    }

    pub(crate) fn is_focused(&self) -> bool {
        // AX capture can take time. Recheck the exact control before sending
        // keys so a focus change during capture does not redirect this chunk.
        unsafe {
            let system = AXUIElementCreateSystemWide();
            if system.is_null() {
                return false;
            }
            AXUIElementSetMessagingTimeout(system, AX_MESSAGING_TIMEOUT_SECS);
            let focused = copy_element_attr(system, b"AXFocusedUIElement\0");
            CFRelease(system as CFTypeRef);
            let Some(focused) = focused else { return false };
            let same = CFEqual(focused as CFTypeRef, self.element as CFTypeRef) != 0;
            CFRelease(focused as CFTypeRef);
            same
        }
    }

    /// Account only for the prefix actually posted by the native typer. This
    /// never reads AX or waits, so another streamed chunk can follow immediately.
    pub(crate) fn record_posted(
        &mut self,
        posted_text: &str,
        newline_mode: crate::types::MacosNewlineMode,
    ) {
        self.progress.record_posted(posted_text, newline_mode);
    }

    /// One terminal delivery barrier, on the same thread that captured the
    /// element. Unreadable/stale controls keep the existing posted-input fallback.
    pub(crate) fn finish(self) -> KeyboardDeliveryOutcome {
        let started = Instant::now();
        let outcome = match self.progress.expected() {
            DeliveryExpectation::NothingPosted => KeyboardDeliveryOutcome::Delivered,
            DeliveryExpectation::Unavailable => KeyboardDeliveryOutcome::Unavailable,
            DeliveryExpectation::Caret { start, expected } => wait_for_caret_delivery(
                start,
                expected,
                || {
                    if crate::unicode_keystroke::is_secure_input_enabled() {
                        return None;
                    }
                    // SAFETY: self retains the original control on this worker.
                    unsafe { copy_selected_range(self.element) }.and_then(|range| {
                        if range.length < 0 {
                            return None;
                        }
                        caret_offset_from_location(range.location)
                            .map(|offset| (offset, range.length))
                    })
                },
                || started.elapsed(),
                || std::thread::sleep(Duration::from_millis(10)),
            ),
        };
        log::info!(
            "[insertion] final keyboard delivery outcome={outcome:?} elapsed_ms={}",
            started.elapsed().as_millis()
        );
        outcome
    }
}

impl Drop for KeyboardDelivery {
    fn drop(&mut self) {
        // SAFETY: capture owns exactly one retained reference.
        unsafe { CFRelease(self.element as CFTypeRef) };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyboardDeliveryOutcome {
    Delivered,
    Unavailable,
    NoProgress,
    TimedOut,
}

const DELIVERY_NO_PROGRESS_BUDGET: Duration = Duration::from_millis(250);
const DELIVERY_TOTAL_BUDGET: Duration = Duration::from_secs(10);

#[derive(Debug, PartialEq, Eq)]
enum DeliveryExpectation {
    NothingPosted,
    Unavailable,
    Caret { start: usize, expected: usize },
}

/// Pure accounting, independent of AX ownership. A terminal capture cannot
/// substitute for this cumulative offset: previously posted keys may still queue.
#[derive(Debug)]
struct KeyboardDeliveryProgress {
    start: Option<usize>,
    expected: Option<usize>,
    posted: bool,
}

impl KeyboardDeliveryProgress {
    fn new(start: Option<usize>) -> Self {
        Self {
            start,
            expected: start,
            posted: false,
        }
    }

    fn record_posted(&mut self, text: &str, newline_mode: crate::types::MacosNewlineMode) {
        let mut units = 0usize;
        for ch in text.chars().filter(|ch| *ch != '\r') {
            self.posted = true;
            units = units.saturating_add(ch.len_utf16());
            if ch == '\n' && newline_mode == crate::types::MacosNewlineMode::Return {
                // A submitting Return can clear the field or move focus. Keep
                // its keys, but never wait for a monotonically increasing caret.
                self.expected = None;
            }
        }
        self.expected = self.expected.and_then(|offset| offset.checked_add(units));
    }

    fn expected(&self) -> DeliveryExpectation {
        if !self.posted {
            return DeliveryExpectation::NothingPosted;
        }
        match (self.start, self.expected) {
            (Some(start), Some(expected)) => DeliveryExpectation::Caret { start, expected },
            _ => DeliveryExpectation::Unavailable,
        }
    }
}

fn wait_for_caret_delivery(
    start: usize,
    expected: usize,
    mut read: impl FnMut() -> Option<(usize, isize)>,
    mut elapsed: impl FnMut() -> Duration,
    mut pause: impl FnMut(),
) -> KeyboardDeliveryOutcome {
    let mut high_water = start;
    let mut last_progress = Duration::ZERO;
    loop {
        let now = elapsed();
        if now >= DELIVERY_TOTAL_BUDGET {
            return KeyboardDeliveryOutcome::TimedOut;
        }
        if now.saturating_sub(last_progress) >= DELIVERY_NO_PROGRESS_BUDGET {
            return KeyboardDeliveryOutcome::NoProgress;
        }
        let Some((offset, selected_length)) = read() else {
            return KeyboardDeliveryOutcome::Unavailable;
        };
        let now = elapsed();
        if now >= DELIVERY_TOTAL_BUDGET {
            return KeyboardDeliveryOutcome::TimedOut;
        }
        if selected_length == 0 && offset >= expected {
            return KeyboardDeliveryOutcome::Delivered;
        }
        if offset > high_water {
            high_water = offset;
            last_progress = now;
        }
        if now.saturating_sub(last_progress) >= DELIVERY_NO_PROGRESS_BUDGET {
            return KeyboardDeliveryOutcome::NoProgress;
        }
        pause();
    }
}

#[cfg(test)]
mod keyboard_delivery_tests {
    use super::*;
    use crate::types::MacosNewlineMode;
    use std::cell::Cell;

    #[test]
    fn cumulative_receipt_counts_only_posted_unicode_and_ignores_swallowed_cr() {
        let mut progress = KeyboardDeliveryProgress::new(Some(7));
        assert_eq!(progress.expected(), DeliveryExpectation::NothingPosted);
        progress.record_posted("A🙂\r", MacosNewlineMode::ShiftReturn);
        progress.record_posted("\n界", MacosNewlineMode::ShiftReturn);
        assert_eq!(
            progress.expected(),
            DeliveryExpectation::Caret {
                start: 7,
                expected: 12
            }
        );
    }

    #[test]
    fn submitting_return_and_unknown_offsets_keep_posted_input_fallback() {
        let mut progress = KeyboardDeliveryProgress::new(Some(5));
        progress.record_posted("first", MacosNewlineMode::Return);
        progress.record_posted("\nsecond", MacosNewlineMode::Return);
        progress.record_posted("more", MacosNewlineMode::Return);
        assert_eq!(progress.expected(), DeliveryExpectation::Unavailable);
        let mut unknown = KeyboardDeliveryProgress::new(None);
        unknown.record_posted("text", MacosNewlineMode::ShiftReturn);
        assert_eq!(unknown.expected(), DeliveryExpectation::Unavailable);
        let mut cr = KeyboardDeliveryProgress::new(None);
        cr.record_posted("\r", MacosNewlineMode::Return);
        assert_eq!(cr.expected(), DeliveryExpectation::NothingPosted);
    }

    #[test]
    fn delivery_offset_overflow_does_not_wrap_into_a_false_receipt() {
        let mut progress = KeyboardDeliveryProgress::new(Some(usize::MAX));
        progress.record_posted("x", MacosNewlineMode::ShiftReturn);
        assert_eq!(progress.expected(), DeliveryExpectation::Unavailable);
    }

    #[test]
    fn final_delivery_waits_for_the_cumulative_end_not_a_selected_range() {
        let mut samples = [(120, 20), (101, 0), (119, 0), (120, 0)].into_iter();
        let clock = Cell::new(Duration::ZERO);
        assert_eq!(
            wait_for_caret_delivery(
                100,
                120,
                || samples.next(),
                || clock.get(),
                || clock.set(clock.get() + Duration::from_millis(10))
            ),
            KeyboardDeliveryOutcome::Delivered
        );
        assert_eq!(clock.get(), Duration::from_millis(30));
    }

    #[test]
    fn stale_readable_caret_stops_after_short_no_progress_budget() {
        let clock = Cell::new(Duration::ZERO);
        assert_eq!(
            wait_for_caret_delivery(
                100,
                120,
                || Some((100, 0)),
                || clock.get(),
                || clock.set(clock.get() + Duration::from_millis(10))
            ),
            KeyboardDeliveryOutcome::NoProgress
        );
        assert_eq!(clock.get(), DELIVERY_NO_PROGRESS_BUDGET);
    }

    #[test]
    fn progressing_target_can_take_longer_than_one_no_progress_budget() {
        let clock = Cell::new(Duration::ZERO);
        let offset = Cell::new(0);
        assert_eq!(
            wait_for_caret_delivery(
                0,
                5,
                || {
                    offset.set(offset.get() + 1);
                    Some((offset.get(), 0))
                },
                || clock.get(),
                || clock.set(clock.get() + Duration::from_millis(200))
            ),
            KeyboardDeliveryOutcome::Delivered
        );
        assert_eq!(clock.get(), Duration::from_millis(800));
    }

    #[test]
    fn even_progressing_targets_have_a_hard_deadline() {
        let clock = Cell::new(Duration::ZERO);
        let offset = Cell::new(0);
        assert_eq!(
            wait_for_caret_delivery(
                0,
                usize::MAX,
                || {
                    offset.set(offset.get() + 1);
                    Some((offset.get(), 0))
                },
                || clock.get(),
                || clock.set(clock.get() + Duration::from_millis(100))
            ),
            KeyboardDeliveryOutcome::TimedOut
        );
        assert_eq!(clock.get(), DELIVERY_TOTAL_BUDGET);
    }

    #[test]
    fn unavailable_range_never_waits() {
        assert_eq!(
            wait_for_caret_delivery(
                0,
                5,
                || None,
                || Duration::ZERO,
                || panic!("unavailable target must not wait")
            ),
            KeyboardDeliveryOutcome::Unavailable
        );
    }

    #[test]
    fn a_slow_ax_read_cannot_extend_the_total_deadline() {
        let clock = Cell::new(Duration::ZERO);
        assert_eq!(
            wait_for_caret_delivery(
                0,
                5,
                || {
                    clock.set(DELIVERY_TOTAL_BUDGET);
                    Some((5, 0))
                },
                || clock.get(),
                || panic!("deadline already elapsed"),
            ),
            KeyboardDeliveryOutcome::TimedOut
        );
    }
}

/// `AXStringForRange(range)` — copies only the span near the cursor across the process boundary.
unsafe fn copy_string_for_range(
    focused: AxUiElementRef,
    start: usize,
    len: usize,
) -> Option<String> {
    let attr = cfstring_from_static(b"AXStringForRange\0")?;
    let range = CFRange {
        location: start as isize,
        length: len as isize,
    };
    let range_value = AXValueCreate(
        K_AX_VALUE_CF_RANGE_TYPE,
        &range as *const _ as *const c_void,
    );
    if range_value.is_null() {
        CFRelease(attr);
        return None;
    }

    let mut out: CFTypeRef = std::ptr::null();
    let err = AXUIElementCopyParameterizedAttributeValue(focused, attr, range_value, &mut out);
    CFRelease(attr);
    CFRelease(range_value);
    if err != AX_ERROR_SUCCESS || out.is_null() {
        return None;
    }

    let text = if CFGetTypeID(out) == CFStringGetTypeID() {
        cfstring_to_rust(out)
    } else {
        None
    };
    CFRelease(out);
    text
}

/// Reads an attribute and verifies it is really a CFString.
///
/// The type check is not redundant: `AXValue` is a number on sliders, a
/// boolean on checkboxes; decoding a CFNumber as a string yields garbage or
/// an out-of-bounds read.
unsafe fn copy_string_attr(element: AxUiElementRef, attribute: &[u8]) -> Option<String> {
    let value = copy_attr(element, attribute)?;
    let text = if CFGetTypeID(value) == CFStringGetTypeID() {
        cfstring_to_rust(value)
    } else {
        None
    };
    CFRelease(value);
    text
}

/// Reads a CFNumber attribute as a `CFIndex`.
unsafe fn copy_index_attr(element: AxUiElementRef, attribute: &[u8]) -> Option<usize> {
    let value = copy_attr(element, attribute)?;
    if CFGetTypeID(value) != CFNumberGetTypeID() {
        CFRelease(value);
        return None;
    }
    let mut out: isize = 0;
    let ok = CFNumberGetValue(
        value,
        K_CF_NUMBER_CF_INDEX_TYPE,
        &mut out as *mut _ as *mut c_void,
    );
    CFRelease(value);
    if ok != 0 && out >= 0 {
        Some(out as usize)
    } else {
        None
    }
}

/// Reads an attribute whose value is itself an AXUIElement (e.g. `AXFocusedUIElement`).
unsafe fn copy_element_attr(element: AxUiElementRef, attribute: &[u8]) -> Option<AxUiElementRef> {
    copy_attr(element, attribute).map(|value| value as AxUiElementRef)
}

/// Reads the raw CFTypeRef of any attribute. **Caller must `CFRelease`.**
unsafe fn copy_attr(element: AxUiElementRef, attribute: &[u8]) -> Option<CFTypeRef> {
    let attr = cfstring_from_static(attribute)?;
    let mut value: CFTypeRef = std::ptr::null();
    let err = AXUIElementCopyAttributeValue(element, attr, &mut value);
    CFRelease(attr);
    if err != AX_ERROR_SUCCESS || value.is_null() {
        None
    } else {
        Some(value)
    }
}

unsafe fn cfstring_from_static(bytes_with_nul: &[u8]) -> Option<CFStringRef> {
    let cstr = CStr::from_bytes_with_nul(bytes_with_nul).ok()?;
    let s = CFStringCreateWithCString(std::ptr::null(), cstr.as_ptr(), K_CF_STRING_ENCODING_UTF8);
    if s.is_null() {
        None
    } else {
        Some(s)
    }
}

unsafe fn cfstring_to_rust(s: CFStringRef) -> Option<String> {
    let direct = CFStringGetCStringPtr(s, K_CF_STRING_ENCODING_UTF8);
    if !direct.is_null() {
        return CStr::from_ptr(direct).to_str().ok().map(str::to_string);
    }
    let length = CFStringGetLength(s);
    if length <= 0 {
        return Some(String::new());
    }
    let max_bytes = CFStringGetMaximumSizeForEncoding(length, K_CF_STRING_ENCODING_UTF8) + 1;
    let mut buf: Vec<u8> = vec![0; max_bytes as usize];
    let ok = CFStringGetCString(
        s,
        buf.as_mut_ptr() as *mut c_char,
        max_bytes,
        K_CF_STRING_ENCODING_UTF8,
    );
    if ok == 0 {
        return None;
    }
    CStr::from_ptr(buf.as_ptr() as *const c_char)
        .to_str()
        .ok()
        .map(str::to_string)
}

// ═══════════════════════════════════════════════════════════════════════════
// Manual edit watch (AXObserver)
// ═══════════════════════════════════════════════════════════════════════════
//
// Same shape as `device_watch.rs` (CoreAudio device watch): dedicated thread →
// register callback (user_data double indirection wrapping the closure fat
// pointer) → `CFRunLoop::run_in_mode(1s)` rotation + stop flag → unregister
// before exit → warn only on failure. Cross-thread `CFRunLoopStop` is avoided
// for the same reason documented there: it races and can leak the thread.
//
// **Disarm must be guaranteed.** A leaked observer keeps AX references to
// another app and wakes on every keystroke — a resource leak and a privacy
// issue. Three safeguards: caller disarm, 60s hard timeout, self-termination
// when the front app changes.

/// Carrier for passing an AX reference across threads.
///
/// `AXUIElementRef` is a CFType, safe to use across threads (CF refcounting is
/// atomic), but the raw pointer is not `Send`. Same approach as
/// `unicode_keystroke::PreviousInputSource`: store as `usize` + manual `Send`,
/// `CFRetain` before handoff, `CFRelease` when done.
///
/// The element is captured on the calling thread instead of having the worker
/// read `AXFocusedUIElement` itself: arming happens right after insertion
/// lands, while focus is still on the target control; a new thread reading a
/// few ms later may find focus already moved elsewhere.
#[derive(Debug)]
struct SendableElement(usize);
unsafe impl Send for SendableElement {}

impl Clone for SendableElement {
    fn clone(&self) -> Self {
        unsafe { Self::retained(self.as_ref()) }
    }
}

impl SendableElement {
    /// # Safety
    /// `element` must be a valid `AXUIElementRef`. This function retains it
    /// itself; the caller's ownership is unaffected (still must be released).
    unsafe fn retained(element: AxUiElementRef) -> Self {
        CFRetain(element as CFTypeRef);
        Self(element as usize)
    }

    fn as_ref(&self) -> AxUiElementRef {
        self.0 as AxUiElementRef
    }
}

impl Drop for SendableElement {
    fn drop(&mut self) {
        // SAFETY: `retained` did one CFRetain; release it in pairs here.
        unsafe { CFRelease(self.0 as CFTypeRef) };
    }
}

#[derive(Default)]
pub(super) struct EditWatchSignal {
    next_dictation: AtomicBool,
    runloop: Mutex<Option<CFRunLoop>>,
}

impl EditWatchSignal {
    pub(super) fn before_dictation(&self) {
        self.next_dictation.store(true, Ordering::Release);
        self.wake();
    }

    pub(super) fn wake(&self) {
        if let Some(runloop) = self
            .runloop
            .lock()
            .expect("edit runloop lock poisoned")
            .as_ref()
        {
            runloop.stop();
        }
    }
}

/// All state held by the watch thread. The AX callback and the key tap both
/// receive it via `refcon`.
///
/// **Single-threaded by construction.** The AX observer and the key tap are
/// installed on this thread's runloop, so both callbacks dispatch here, one after
/// the other. `Cell`/`RefCell` are therefore enough — no lock can be held across a
/// cross-process AX call, and the tracker can never be re-entered.
struct WatchContext {
    element: SendableElement,
    window: Option<SendableElement>,
    /// Stop flag, the same one [`run_edit_watch_loop`] holds.
    ///
    /// The callbacks must check it too, not just the loop: when the disarm signal
    /// arrives the thread may be parked in `CFRunLoop::run_in_mode` (up to 1s), and
    /// AX notifications queued in that window still dispatch. This is the earliest,
    /// cheapest defense: a mismatch skips the cross-process AX full-text read.
    stop: Arc<AtomicBool>,
    /// The Step 8 state machine (blueprint `Class Zm`): decides when an edit has
    /// settled, whether it is worth learning from, and against which baseline.
    tracker: std::cell::RefCell<EditTracker>,
    /// The watch is over (settled or discarded); the loop exits at its next check.
    finished: std::cell::Cell<bool>,
    sink: Arc<dyn EditObservationSink>,
    /// Time of the last successful field read. The 1s poll skips its own read while
    /// this is fresh, so an app that notifies per keystroke is not read twice.
    last_read: std::cell::Cell<Option<Instant>>,
    /// Key tap port, so a tap the system disabled can be re-enabled (see [`keys`]).
    key_tap: std::cell::Cell<usize>,
    /// Notifications received during this window, logged at disarm. This one number
    /// separates "the observer never worked" (0) from "notifications arrived but the
    /// tracker discarded them" (>0) — without it both look identical in the logs.
    notifications: std::cell::Cell<u64>,
    /// Edit keys received during this window, same purpose for the key channel.
    keys: std::cell::Cell<u64>,
}

impl Drop for WatchContext {
    fn drop(&mut self) {
        if !self.finished.get() {
            self.sink.discarded();
        }
    }
}

/// Feed one event to the tracker and act on the outcome.
///
/// The tracker borrow is released before anything else runs: a settlement calls
/// back into the Core, and holding a `RefCell` borrow across that would make any
/// future re-entry a panic in this thread's most sensitive path.
fn feed_edit_event(ctx: &WatchContext, event: TrackerEvent) {
    if ctx.finished.get() {
        return;
    }
    let outcome = { ctx.tracker.borrow_mut().on_event(event) };
    handle_tracker_outcome(ctx, outcome);
}

fn handle_tracker_outcome(ctx: &WatchContext, outcome: Outcome) {
    match outcome {
        Outcome::Tracking => {}
        Outcome::Settled(settlement) => {
            log::info!(
                "[learn-tracker] settle trigger={} added={} removed={} changed={} original_chars={} edited_chars={} elapsed_ms={}",
                settlement.trigger.as_str(),
                settlement.modification.added,
                settlement.modification.removed,
                settlement.modification.changed,
                settlement.original_full.chars().count(),
                settlement.edited_full.chars().count(),
                settlement.elapsed_ms,
            );
            let accepted = ctx.sink.settled(&settlement);
            if !accepted {
                log::debug!(
                    "[learn-tracker] settlement trigger={} produced no vocabulary candidate",
                    settlement.trigger.as_str()
                );
            }
            ctx.finished.set(true);
        }
        Outcome::Discarded(reason) => {
            // `reason` is the whole point of the local pre-filter: "continuation"
            // and "large_modification" are the user writing, not correcting.
            log::info!("[learn-tracker] discard reason={}", reason.as_str());
            ctx.sink.discarded();
            ctx.finished.set(true);
        }
    }
}

/// `AXValueChanged` / `AXSelectedTextChanged` callback: read the field, hand it to
/// the tracker. Notification details are not interpreted here any more — the
/// tracker decides what a change means and when it has settled.
///
/// # Safety
/// `refcon` must be the `*const WatchContext` passed when [`run_edit_watch_loop`]
/// registered the observer, valid for the observer's lifetime (owned by the watch
/// thread's stack; unregistration happens before it returns).
unsafe extern "C" fn value_changed_shim(
    _observer: AxObserverRef,
    element: AxUiElementRef,
    _notification: CFStringRef,
    refcon: *mut c_void,
) {
    if refcon.is_null() {
        return;
    }
    let ctx = &*(refcon as *const WatchContext);
    ctx.notifications.set(ctx.notifications.get() + 1);
    // Do nothing once disarmed or settled. **This check must precede the AXValue
    // read**: a notification queued while the thread was parked still dispatches
    // here, and the loop's own stop check cannot cover the callback path.
    if ctx.stop.load(Ordering::Relaxed) || ctx.finished.get() {
        return;
    }
    if ctx
        .window
        .as_ref()
        .is_some_and(|window| CFEqual(window.as_ref() as CFTypeRef, element as CFTypeRef) != 0)
    {
        ctx.sink.window_closed();
        ctx.sink.discarded();
        ctx.finished.set(true);
        return;
    }
    observe_snapshot(ctx);
}

unsafe fn observe_composition(ctx: &WatchContext, at: Instant) -> bool {
    let active = copy_range_attr(ctx.element.as_ref(), b"AXMarkedTextRange\0")
        .is_some_and(|range| range.location >= 0 && range.length > 0);
    feed_edit_event(ctx, TrackerEvent::Composition { active, at });
    active
}

unsafe fn observe_snapshot(ctx: &WatchContext) {
    let at = Instant::now();
    if observe_composition(ctx, at) {
        feed_edit_event(ctx, TrackerEvent::SnapshotUnavailable { at });
    } else {
        match read_field_once(ctx) {
            Some(text) => feed_edit_event(ctx, TrackerEvent::Snapshot { text, at }),
            None => feed_edit_event(ctx, TrackerEvent::SnapshotUnavailable { at }),
        }
    }
}

/// One field read, recording when it happened so the poll can tell how quiet the
/// notification channel is.
unsafe fn read_field_once(ctx: &WatchContext) -> Option<String> {
    let text = read_watched_field(ctx.element.as_ref());
    if text.is_some() {
        ctx.last_read.set(Some(Instant::now()));
    }
    text
}

/// The whole field text of a watched element.
///
/// **Track A** (`AXValue`) first: the usual single-call native text path.
/// **Track B** (text markers) second: rich-text controls may expose an element
/// marker range and `AXStringForTextMarkerRange` without an `AXValue` at all.
unsafe fn read_watched_field(element: AxUiElementRef) -> Option<String> {
    if let Some(text) = copy_string_attr(element, b"AXValue\0") {
        return Some(text);
    }
    read_field_via_text_markers(element)
}

/// Read the range belonging to this field, through its editable ancestor.
/// Document-level start/end markers can cover the whole webpage, including
/// other inputs, so they cannot be used as the baseline of a single-field watch.
unsafe fn read_field_via_text_markers(element: AxUiElementRef) -> Option<String> {
    let anchor = editable_ancestor(element).unwrap_or(element);
    let text = (|| {
        let attribute = cfstring_from_static(b"AXTextMarkerRangeForUIElement\0")?;
        let mut range: CFTypeRef = std::ptr::null();
        let err = AXUIElementCopyParameterizedAttributeValue(
            anchor,
            attribute,
            element as CFTypeRef,
            &mut range,
        );
        CFRelease(attribute);
        if err != AX_ERROR_SUCCESS && !range.is_null() {
            CFRelease(range);
            range = std::ptr::null();
        }
        // Only a focused editable text root may use its own endpoints. A
        // WebArea's endpoints can include other fields and the rest of the page.
        if range.is_null()
            && anchor == element
            && matches!(
                copy_string_attr(anchor, b"AXRole\0").as_deref(),
                Some("AXTextArea" | "AXTextField" | "AXComboBox")
            )
        {
            let start = copy_attr(anchor, b"AXStartTextMarker\0");
            let end = copy_attr(anchor, b"AXEndTextMarker\0");
            if let (Some(start), Some(end)) = (start, end) {
                range = marker_range_between(anchor, start, end).unwrap_or(std::ptr::null());
            }
            for marker in [start, end].into_iter().flatten() {
                CFRelease(marker);
            }
        }
        if range.is_null() {
            return None;
        }
        let text = marker_range_string(anchor, range);
        CFRelease(range);
        text
    })();
    if anchor != element {
        CFRelease(anchor as CFTypeRef);
    }
    text
}

/// Blueprint channel A, identity half: is the focused input box still the one this
/// tracker was armed on?
///
/// The cheap test comes first — the front app, no AX call — then the fingerprint.
/// The fingerprint needs the element identity (`CFEqual`), its role and subrole and
/// the window title, because switching browser tabs or two windows of one app keeps
/// the same app in front and changes nothing else. See [`input_box_identifier`].
unsafe fn input_box_changed(
    ctx: &WatchContext,
    bundle_id: &Option<String>,
    armed: &str,
) -> bool {
    let (_, current_bundle) = crate::selection::current_front_app_parts();
    if &current_bundle != bundle_id {
        return true;
    }
    let gate = GateInputs {
        secure_input: crate::unicode_keystroke::is_secure_input_enabled(),
        bundle_id: current_bundle.clone(),
        role: None,
        subrole: None,
    };
    match focused_element_passing_the_gate(gate) {
        // A blocked field (password input, secure input, password manager) ends the
        // observation rather than being polled: the tracker settles with what it
        // already had, and nothing more is read from this window.
        GatedElement::Blocked(reason) => {
            log::info!("[learn-tracker] focus moved behind the gate ({reason:?}); ending the window");
            true
        }
        // Transient: the app may be rebuilding the element right now. The next
        // rotation decides — treating it as a switch would end every window in
        // Electron editors, which rebuild their input on each keystroke.
        GatedElement::Unavailable(_) => false,
        GatedElement::Ready(focused) => {
            let same = CFEqual(focused as CFTypeRef, ctx.element.as_ref() as CFTypeRef) != 0;
            let mut pid: i32 = 0;
            if AXUIElementGetPid(focused, &mut pid) != AX_ERROR_SUCCESS {
                pid = 0;
            }
            let identifier = input_box_identifier(focused, &current_bundle, pid, same);
            CFRelease(focused as CFTypeRef);
            if identifier != armed {
                // Fingerprints only: the window title is part of the hash, never
                // in the log.
                log::info!("[learn-tracker] input box changed {armed} -> {identifier}");
                return true;
            }
            false
        }
    }
}

/// Fingerprint of the input box: what makes "the same place to type" the same place.
///
/// A hash rather than the raw parts: window titles are file paths, customer names
/// and page titles, and this value reaches the logs. FNV-1a, shared with the
/// window key of the context capture, so the two agree on what a window is.
unsafe fn input_box_identifier(
    element: AxUiElementRef,
    bundle: &Option<String>,
    pid: i32,
    same_element: bool,
) -> String {
    let role = copy_string_attr(element, b"AXRole\0").unwrap_or_default();
    let subrole = copy_string_attr(element, b"AXSubrole\0").unwrap_or_default();
    let title = copy_element_attr(element, b"AXWindow\0")
        .map(|window| {
            let title = copy_string_attr(window, b"AXTitle\0").unwrap_or_default();
            CFRelease(window as CFTypeRef);
            title
        })
        .unwrap_or_default();
    collect::stable_key(&[
        bundle.as_deref().unwrap_or_default(),
        &role,
        &subrole,
        &title,
        &pid.to_string(),
        if same_element { "same" } else { "other" },
    ])
}

/// How long the notification channel must be quiet before the poll reads the field
/// on its own. Below this the AX callbacks are already delivering the same bytes.
const POLL_QUIET: Duration = Duration::from_millis(800);
/// Rotation of the poll loop (blueprint: once per second).
const ROTATION: Duration = Duration::from_secs(1);
/// Floor for the loop's wait, so a due time in the past cannot spin the thread.
const MIN_WAIT: Duration = Duration::from_millis(20);

/// Largest document the observer will watch (UTF-16 code units).
///
/// Every notification triggers a full `AXValue` read plus a diff; past a certain
/// size that becomes "copy the whole document cross-process per keystroke" — lag,
/// even AX timeouts. Same order as [`FULL_TEXT_MAX_UTF16`]: a document too large to
/// read once is not worth watching per key. Beyond it, do not arm at all — missing
/// a word is acceptable, making typing laggy is not.
const EDIT_WATCH_MAX_UTF16: usize = 20_000;

/// Arms the tracker watch. Returns the stop flag on success, `None` on failure
/// (warn only; never disturbs the main path).
///
/// `typed_text` is what the user actually saw land on screen — under streaming it
/// is the content really typed, not the full LLM output; the two can differ.
///
/// **The focused element and the baseline are read on the new thread, not the
/// caller's.** The caller `arm_edit_watch` sits on the async `end_session` path,
/// i.e. a tokio worker, and each of these AX calls can burn
/// [`AX_MESSAGING_TIMEOUT_SECS`] against an AX-unresponsive app — the very case the
/// timeout exists for. The cost is a thread spawn (tens of µs); better than
/// `spawn_blocking`, which queues on the tokio blocking pool and can be later.
pub(super) fn spawn_edit_settlement_watcher(
    typed_text: String,
    sink: Arc<dyn EditObservationSink>,
    signal: Arc<EditWatchSignal>,
) -> Option<Arc<AtomicBool>> {
    let config = sink.tracker_config().normalized();
    let thread_sink = Arc::clone(&sink);
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let spawn_result = std::thread::Builder::new()
        .name("openless-learn-tracker".into())
        .spawn(move || {
            let Some(focused) = grab_focused_element() else {
                thread_sink.discarded();
                return;
            };
            let (element, baseline, pid, input_box_id) = focused;
            if thread_sink.learning_window_key().is_some_and(|expected| unsafe {
                collect::window_keys_for_element(element.as_ref(), false)
                    .and_then(|keys| keys.learning)
                    .as_deref() != Some(expected)
            }) {
                thread_sink.discarded();
                return;
            }
            let baseline_utf16 = baseline.encode_utf16().count();
            if baseline_utf16 > EDIT_WATCH_MAX_UTF16 {
                log::info!(
                    "[learn-tracker] skipped: field is {baseline_utf16} UTF-16 units (limit {EDIT_WATCH_MAX_UTF16})"
                );
                thread_sink.discarded();
                return;
            }
            let (_, bundle_id) = crate::selection::current_front_app_parts();
            let lifetime = config.window;
            let window = unsafe {
                copy_element_attr(element.as_ref(), b"AXWindow\0").map(|window| {
                    let retained = SendableElement::retained(window);
                    CFRelease(window as CFTypeRef);
                    retained
                })
            };
            let ctx = WatchContext {
                element,
                window,
                stop: Arc::clone(&thread_stop),
                tracker: std::cell::RefCell::new(EditTracker::new(
                    typed_text,
                    input_box_id.clone(),
                    config,
                    Instant::now(),
                )),
                finished: std::cell::Cell::new(false),
                sink: thread_sink,
                // The arm-time read below counts as this thread's first read.
                last_read: std::cell::Cell::new(Some(Instant::now())),
                key_tap: std::cell::Cell::new(0),
                notifications: std::cell::Cell::new(0),
                keys: std::cell::Cell::new(0),
            };
            // The arm-time read doubles as the anchor probe: on the streaming path
            // the inserted text may already be visible, and when it is not, the
            // tracker keeps its deadline and asks for a fresh read.
            unsafe { observe_composition(&ctx, Instant::now()); }
            feed_edit_event(
                &ctx,
                TrackerEvent::Snapshot {
                    text: baseline,
                    at: Instant::now(),
                },
            );
            if ctx.finished.get() {
                // Only reachable through `FieldTooLarge`, i.e. the field grew past
                // the limit between the two reads. Nothing to watch then.
                return;
            }
            run_edit_watch_loop(ctx, pid, bundle_id, thread_stop, input_box_id, lifetime, signal);
        });

    if let Err(err) = spawn_result {
        log::warn!("[learn-tracker] spawn watch thread failed: {err}");
        sink.discarded();
        return None;
    }
    Some(stop)
}

/// Grabs the focused element, reads the baseline full text once, and fingerprints
/// the input box. **Only called on the watch thread.**
///
/// ## The security gate must run here too
///
/// The observer reads exactly what [`read_around_cursor_blocking`] reads — the
/// focused element's full `AXValue` — just more often (once per notification for the
/// whole window), and the diff may reach logs or become a suggestion card.
///
/// The two paths reach AX **separately**: the read path via `probe_around_cursor`,
/// the watch path via `arm_edit_watch`. When only the former was gated, the latter
/// was a bypass — dictating in a terminal had the context read correctly blocked,
/// yet the watcher still armed and read the terminal's full text. The feature's
/// entire premise is "never read password fields / Secure Input / password managers
/// / terminals"; both paths must answer identically. Hence the same
/// [`focused_element_passing_the_gate`], no separate route.
fn grab_focused_element() -> Option<(SendableElement, String, i32, String)> {
    let (_, bundle_id) = crate::selection::current_front_app_parts();
    let gate = GateInputs {
        secure_input: crate::unicode_keystroke::is_secure_input_enabled(),
        bundle_id: bundle_id.clone(),
        role: None,
        subrole: None,
    };

    unsafe {
        let focused = match focused_element_passing_the_gate(gate) {
            GatedElement::Ready(el) => el,
            GatedElement::Blocked(reason) => {
                log::info!("[learn-tracker] blocked: {reason:?}");
                return None;
            }
            GatedElement::Unavailable(why) => {
                log::info!("[learn-tracker] skipped: {why}");
                return None;
            }
        };

        // Ask the length before deciding on a full copy — same approach as
        // `read_document`. `AXValue` copies the whole document cross-process; on a
        // 100k-character file marshalling alone can hit the timeout, and over-limit
        // documents are not watched anyway (see `EDIT_WATCH_MAX_UTF16`), so the copy
        // would be pure waste.
        //
        // A missing `AXNumberOfCharacters` is **not** a reason to give up: the
        // rich-text controls that report no length are also the ones with no
        // `AXValue`, and those are exactly the ones track B can still read. The
        // bound is applied to whatever came back instead.
        if let DocumentLength::OverLimit(total) = classify_document_length(
            copy_index_attr(focused, b"AXNumberOfCharacters\0"),
            EDIT_WATCH_MAX_UTF16,
        ) {
            log::info!(
                "[learn-tracker] skipped: document is {total} UTF-16 units (limit {EDIT_WATCH_MAX_UTF16})"
            );
            CFRelease(focused as CFTypeRef);
            return None;
        }

        let baseline = match copy_string_attr(focused, b"AXValue\0") {
            Some(text) => Some(text),
            None => {
                // Say it once, at arm time: from here on the per-notification reads
                // take the same path silently.
                log::info!(
                    "[learn-tracker] field has no AXValue; reading through the text markers instead"
                );
                read_field_via_text_markers(focused)
            }
        };
        let mut pid: i32 = 0;
        let pid_err = AXUIElementGetPid(focused, &mut pid);
        let identifier = input_box_identifier(focused, &bundle_id, pid, true);
        let element = SendableElement::retained(focused);
        CFRelease(focused as CFTypeRef);

        let Some(baseline) = baseline else {
            log::info!("[learn-tracker] skipped: neither AXValue nor the text markers gave up the field text");
            return None;
        };
        if baseline.encode_utf16().count() > EDIT_WATCH_MAX_UTF16 {
            log::info!(
                "[learn-tracker] skipped: field is {} UTF-16 units (limit {EDIT_WATCH_MAX_UTF16})",
                baseline.encode_utf16().count()
            );
            return None;
        }
        if pid_err != AX_ERROR_SUCCESS || pid <= 0 {
            log::info!("[learn-tracker] skipped: AXUIElementGetPid failed");
            return None;
        }
        Some((element, baseline, pid, identifier))
    }
}

fn run_edit_watch_loop(
    ctx: WatchContext,
    pid: i32,
    bundle_id: Option<String>,
    stop: Arc<AtomicBool>,
    input_box_id: String,
    lifetime: Duration,
    signal: Arc<EditWatchSignal>,
) {
    unsafe {
        let mut observer: AxObserverRef = std::ptr::null_mut();
        let err = AXObserverCreate(pid, value_changed_shim, &mut observer);
        if err != AX_ERROR_SUCCESS || observer.is_null() {
            log::warn!("[learn-tracker] AXObserverCreate failed: AXError={err}");
            return;
        }
        // Register two notifications, not one.
        //
        // `AXValueChanged` is the standard "text content changed" signal, but not
        // every text control emits it. `AXSelectedTextChanged` (caret/selection
        // moved) is a second evidence path for the same event — editing a word
        // necessarily moves the caret. Either one triggers a text read; missing one
        // means the whole feature silently dies in that app.
        let element = ctx.element.as_ref();
        let mut notifications = vec![
            (element, &b"AXValueChanged\0"[..]),
            (element, &b"AXSelectedTextChanged\0"[..]),
        ];
        if let Some(window) = ctx.window.as_ref() {
            notifications.push((window.as_ref(), &b"AXUIElementDestroyed\0"[..]));
        }
        let mut registered = Vec::new();
        for (element, name) in notifications {
            let Some(notification) = cfstring_from_static(name) else {
                continue;
            };
            // SAFETY: &ctx lives until this function returns, and unregistration
            // happens before the return, so C never sees a dangling pointer.
            let add_err = AXObserverAddNotification(
                observer,
                element,
                notification,
                &ctx as *const _ as *mut c_void,
            );
            let label = std::str::from_utf8(&name[..name.len() - 1]).unwrap_or("?");
            if add_err == AX_ERROR_SUCCESS {
                registered.push((element, notification, label));
            } else {
                log::info!(
                    "[learn-tracker] {label} not registered: AXError={add_err} (app does not emit it)"
                );
                CFRelease(notification);
            }
        }
        if registered.is_empty() {
            log::info!("[learn-tracker] no usable AX notification on this element; edit watch off");
            CFRelease(observer as CFTypeRef);
            return;
        }

        // Use core_foundation's wrapper for the runloop part instead of
        // re-declaring the externs: `hotkey.rs` already declares
        // CFRunLoopGetCurrent / CFRunLoopAddSource, and duplicates trigger
        // clashing_extern_declarations (ABI-compatible, but only by luck).
        let source = CFRunLoopSource::wrap_under_get_rule(AXObserverGetRunLoopSource(observer));
        let runloop = CFRunLoop::get_current();
        // SAFETY: kCFRunLoopDefaultMode is a CoreFoundation 'static constant string.
        let mode = kCFRunLoopDefaultMode;
        runloop.add_source(&source, mode);
        *signal.runloop.lock().expect("edit runloop lock poisoned") = Some(runloop.clone());
        // Key channel on the *same* runloop: no cross-thread wake-up, no runloop
        // reference outliving this thread.
        let key_tap = keys::KeyTap::install(&ctx);
        log::info!(
            "[learn-tracker] armed pid={pid} bundle={bundle_id:?} box={input_box_id} {} notifications=[{}]",
            if key_tap.is_some() { "key-tap=on" } else { "key-tap=off" },
            registered
                .iter()
                .map(|(_, _, label)| *label)
                .collect::<Vec<_>>()
                .join(", ")
        );

        let started = Instant::now();
        let mut end_reason = "disarmed";
        let mut identity_due = Instant::now();
        loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if ctx.finished.get() {
                end_reason = "settled";
                break;
            }
            if started.elapsed() >= lifetime {
                feed_edit_event(&ctx, TrackerEvent::Tick { at: Instant::now() });
                end_reason = "track ceiling";
                break;
            }
            let next_dictation = signal.next_dictation.swap(false, Ordering::AcqRel);
            let read_due = next_dictation || should_read_field(&ctx);
            // Check the original input before the scheduled read, especially when
            // the shortcut was used just after switching to another window.
            if Instant::now() >= identity_due || read_due {
                let identity_changed = input_box_changed(&ctx, &bundle_id, &input_box_id);
                identity_due = Instant::now() + ROTATION;
                if identity_changed {
                    feed_edit_event(
                        &ctx,
                        TrackerEvent::Identity {
                            changed: true,
                            at: Instant::now(),
                        },
                    );
                    end_reason = "input box changed";
                    break;
                }
            }
            if read_due {
                observe_snapshot(&ctx);
            }
            if next_dictation {
                feed_edit_event(&ctx, TrackerEvent::NextDictation { at: Instant::now() });
                end_reason = "next dictation";
                break;
            }
            feed_edit_event(&ctx, TrackerEvent::Tick { at: Instant::now() });
            if ctx.finished.get() {
                end_reason = "settled";
                break;
            }
            // Re-evaluate deadlines after each source callback: Enter can request
            // a 100ms read while an earlier one-second rotation is still waiting.
            let wait = wait_before_rotation(&ctx)
                .min(identity_due.saturating_duration_since(Instant::now()))
                .max(MIN_WAIT);
            let result = CFRunLoop::run_in_mode(mode, wait, true);
            // Finished means the runloop has no input source — the observer's source
            // is installed, so this normally cannot happen; if it does, the focused
            // element is gone. Stop.
            if matches!(result, CFRunLoopRunResult::Finished) {
                end_reason = "focused element gone";
                break;
            }
        }

        *signal.runloop.lock().expect("edit runloop lock poisoned") = None;
        drop(key_tap);
        runloop.remove_source(&source, mode);
        for (element, notification, label) in registered {
            let remove_err = AXObserverRemoveNotification(observer, element, notification);
            if remove_err != AX_ERROR_SUCCESS {
                // -25202 = notification not registered, usually because the target
                // app destroyed and recreated the element (Electron does this on
                // every input) — which also explains why notifications stopped.
                log::warn!(
                    "[learn-tracker] remove {label} failed: AXError={remove_err} (element gone?)"
                );
            }
            CFRelease(notification);
        }
        CFRelease(observer as CFTypeRef);
        log::info!(
            "[learn-tracker] disarmed after {}ms ({end_reason}, {} notifications, {} keys, anchored={})",
            started.elapsed().as_millis(),
            ctx.notifications.get(),
            ctx.keys.get(),
            ctx.tracker.borrow().is_anchored(),
        );
        // ctx drops here — the observer is removed and C no longer calls back; safe.
        drop(ctx);
    }
}

/// Whether the loop should read the field on this rotation.
///
/// Three reasons, in order of urgency: a keystroke scheduled a debounced read, the
/// baseline does not exist yet (the anchor probe), or the notification channel has
/// been quiet long enough that the poll is the only thing keeping the tracker
/// current — the case of an app that never emits `AXValueChanged`.
fn should_read_field(ctx: &WatchContext) -> bool {
    let now = Instant::now();
    {
        let tracker = ctx.tracker.borrow();
        if tracker.next_snapshot_due().is_some_and(|due| due <= now) {
            return true;
        }
        if !tracker.is_anchored() {
            return true;
        }
    }
    ctx.last_read
        .get()
        .is_none_or(|last| now.saturating_duration_since(last) >= POLL_QUIET)
}

fn wait_before_rotation(ctx: &WatchContext) -> Duration {
    let now = Instant::now();
    let mut wait = ROTATION;
    if let Some(due) = ctx.tracker.borrow().next_snapshot_due() {
        wait = wait.min(due.saturating_duration_since(now));
    }
    wait.max(MIN_WAIT)
}

#[cfg(test)]
mod tests {
    /// 轨道 B 的拼接与裁剪是纯逻辑：before 保留离光标最近的尾部、after 保留头部，
    /// 选中部分原样夹在中间（光标位置 = before 的字符数）。
    #[test]
    fn window_from_parts_trims_around_the_caret() {
        let window = super::window_from_parts("今天我们先看一下这个", "选中", "再说下一句", 4);
        assert_eq!(window.before(), "一下这个");
        assert_eq!(window.after(), "再说下一");
        assert_eq!(window.cursor, window.before().chars().count());
        // 选中部分不进窗口：插入会替换它。
        assert_eq!(window.text, "一下这个再说下一");

        // 预算充足时原样保留。
        let window = super::window_from_parts("前文", "", "后文", 100);
        assert_eq!(window.text, "前文后文");
        assert_eq!(window.cursor, 2);
    }

    use super::{
        caret_offset_from_location, classify_document_length, DocumentLength,
        K_AX_VALUE_CG_POINT_TYPE, K_AX_VALUE_CG_SIZE_TYPE,
    };

    #[test]
    fn ax_geometry_value_types_match_the_macos_sdk() {
        assert_eq!(K_AX_VALUE_CG_POINT_TYPE, 1);
        assert_eq!(K_AX_VALUE_CG_SIZE_TYPE, 2);
    }

    #[test]
    fn unknown_document_length_is_not_safe_for_a_full_value_read() {
        assert_eq!(
            classify_document_length(None, 20_000),
            DocumentLength::Unknown
        );
    }

    #[test]
    fn small_document_length_allows_a_full_value_read() {
        assert_eq!(
            classify_document_length(Some(20_000), 20_000),
            DocumentLength::WithinLimit(20_000)
        );
    }

    #[test]
    fn large_document_length_requires_a_bounded_range_read() {
        assert_eq!(
            classify_document_length(Some(20_001), 20_000),
            DocumentLength::OverLimit(20_001)
        );
    }

    /// A negative location is a "no caret" sentinel and must stay distinct
    /// from "caret at the start".
    ///
    /// Electron apps repeatedly produced `before=0 after=N` on hardware,
    /// long taken as "this app's context is unreadable"; actually
    /// `AXSelectedTextRange` returned kCFNotFound(-1), clamped to 0, so the
    /// document's opening was read and sent to the LLM as cursor context.
    /// Wrong context is worse than none — it looks right.
    #[test]
    fn a_negative_caret_location_is_not_the_start_of_the_document() {
        assert_eq!(caret_offset_from_location(0), Some(0), "光标真在开头");
        assert_eq!(caret_offset_from_location(42), Some(42));
        assert_eq!(
            caret_offset_from_location(-1),
            None,
            "kCFNotFound：没有光标"
        );
        assert_eq!(caret_offset_from_location(isize::MIN), None);
    }
}
