//! Edit-key channel of the tracker (blueprint §2.1 channel B).
//!
//! The AX observer is the primary evidence that the field changed; this tap
//! exists for the gaps around it:
//!
//! * **Enter.** `AXValueChanged` says the text changed, never that the user
//!   finished the message — `press_enter` is a semantic boundary.
//! * **Silent apps.** An `AXValueChanged` that never arrives (some Electron and
//!   IME-hosted editors) leaves the field state stale until the next poll, so a
//!   keystroke schedules a debounced read 100ms later.
//!
//! The tap is **installed on the watch thread's runloop**, not on a thread of its
//! own: a callback there could only hand work over through a channel plus a
//! cross-thread `CFRunLoopWakeUp` on a runloop that the watch may have already
//! released (undefined behaviour). Sharing the runloop makes the callback a plain
//! state update on one thread, and the events themselves wake the loop out of
//! `run_in_mode`, so no explicit wake-up is needed either.
//!
//! The callback never touches AX: it classifies one integer and returns.

use std::ffi::c_void;
use std::time::Instant;

use core_foundation::base::TCFType;

use openless_core::host_document::{EditKey, TrackerEvent};

use super::{feed_edit_event, WatchContext};

type CGEventRef = *mut c_void;
type CGEventTapProxy = *mut c_void;
type CFMachPortRef = *mut c_void;
type CFRunLoopSourceRef = *mut c_void;

const KEY_DOWN: u32 = 10;
/// macOS tells the tap it was disabled (timeout / user input) with these codes.
const TAP_DISABLED_FIRST: u32 = 0xffff_fffe;
const TAP_DISABLED_LAST: u32 = 0xffff_ffff;
/// `kCGKeyboardEventKeycode`.
const KEYCODE_FIELD: u32 = 9;
const HEAD_INSERT_EVENT: u32 = 0;
const TAP_OPTION_DEFAULT: u32 = 0;
const KEY_DOWN_MASK: u64 = 1 << KEY_DOWN;

/// Carbon virtual key codes (`kVK_*`) that count as editing.
///
/// `0..=35` and `37..=50` cover A–Z, 0–9 and the punctuation in the blueprint's
/// key set (`= - ] [ ' ; \ , / . \``), which is exactly the ANSI layout minus the
/// keys that only move the caret. Arrows (52..=57), function keys, Home/End/Page
/// and the modifiers are deliberately absent: they do not type anything, and
/// counting them would keep a window open that has nothing left to observe.
const KEY_RETURN: i64 = 36;
const KEY_KEYPAD_ENTER: i64 = 76;
const KEY_TAB: i64 = 48;
const KEY_SPACE: i64 = 49;
const KEY_DELETE: i64 = 51;
const KEY_FORWARD_DELETE: i64 = 117;

pub(super) fn classify_edit_key(code: i64) -> Option<EditKey> {
    match code {
        KEY_RETURN | KEY_KEYPAD_ENTER => Some(EditKey::Enter),
        KEY_TAB => Some(EditKey::Tab),
        KEY_SPACE => Some(EditKey::Space),
        KEY_DELETE | KEY_FORWARD_DELETE => Some(EditKey::Delete),
        0..=35 | 37..=50 => Some(EditKey::Character),
        _ => None,
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventTapCreate(
        location: u32,
        placement: u32,
        options: u32,
        mask: u64,
        callback: extern "C" fn(*mut c_void, u32, *mut c_void, *mut c_void) -> *mut c_void,
        context: *mut c_void,
    ) -> *mut c_void;
    fn CGEventTapEnable(tap: *mut c_void, enabled: bool);
    fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFMachPortCreateRunLoopSource(
        allocator: *const c_void,
        port: *mut c_void,
        order: isize,
    ) -> *mut c_void;
    fn CFMachPortInvalidate(port: *mut c_void);
    fn CFRelease(value: *const c_void);
}

extern "C" fn key_tap_callback(
    _proxy: CGEventTapProxy,
    kind: u32,
    event: CGEventRef,
    refcon: *mut c_void,
) -> CGEventRef {
    if refcon.is_null() || event.is_null() {
        return event;
    }
    // SAFETY: `refcon` is the WatchContext owned by the watch thread's stack, and
    // this callback runs on that same thread's runloop.
    let ctx = unsafe { &*(refcon as *const WatchContext) };
    if kind >= TAP_DISABLED_FIRST && kind <= TAP_DISABLED_LAST {
        let tap = ctx.key_tap.get();
        if tap != 0 {
            unsafe { CGEventTapEnable(tap as *mut c_void, true) };
            log::warn!("[learn-tracker] key tap was disabled by the system; re-enabled");
        }
        return event;
    }
    if kind != KEY_DOWN || ctx.stop.load(std::sync::atomic::Ordering::Relaxed) {
        return event;
    }
    // SAFETY: `kind` is keyDown, so `event` really is a key event.
    let code = unsafe { CGEventGetIntegerValueField(event, KEYCODE_FIELD) };
    if let Some(key) = classify_edit_key(code) {
        // Counted even when the tracker ignores it: "0 keys" and "keys that did
        // not matter" must not look the same in the disarm log.
        ctx.keys.set(ctx.keys.get() + 1);
        feed_edit_event(
            ctx,
            TrackerEvent::EditKey {
                key,
                at: Instant::now(),
            },
        );
    }
    event
}

/// A key tap attached to the current thread's runloop. Dropping it detaches and
/// invalidates the tap; the caller must drop it before releasing `ctx`.
pub(super) struct KeyTap {
    tap: CFMachPortRef,
    source: CFRunLoopSourceRef,
}

impl KeyTap {
    /// Install the tap on the **current** runloop. `ctx` must stay alive and at the
    /// same address until the returned value is dropped.
    ///
    /// `None` when the tap cannot be created (no Accessibility trust): the key
    /// channel is a supplement, and losing it must not disable learning on apps
    /// that do emit `AXValueChanged`.
    pub(super) fn install(ctx: &WatchContext) -> Option<Self> {
        let tap = unsafe {
            CGEventTapCreate(
                HEAD_INSERT_EVENT,
                HEAD_INSERT_EVENT,
                TAP_OPTION_DEFAULT,
                KEY_DOWN_MASK,
                key_tap_callback,
                ctx as *const _ as *mut c_void,
            )
        };
        if tap.is_null() {
            log::info!(
                "[learn-tracker] key tap unavailable (no Accessibility trust); the AX channel still runs"
            );
            return None;
        }
        let source = unsafe { CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0) };
        if source.is_null() {
            unsafe {
                CFMachPortInvalidate(tap);
                CFRelease(tap as *const c_void);
            }
            return None;
        }
        // SAFETY: both refs are live and non-null; the runloop is this thread's.
        unsafe {
            let runloop = core_foundation::runloop::CFRunLoop::get_current();
            runloop.add_source(
                &core_foundation::runloop::CFRunLoopSource::wrap_under_get_rule(
                    source as core_foundation::runloop::CFRunLoopSourceRef,
                ),
                core_foundation::runloop::kCFRunLoopDefaultMode,
            );
            CGEventTapEnable(tap, true);
        }
        ctx.key_tap.set(tap as usize);
        log::debug!("[learn-tracker] key tap installed (keyDown only, events pass through unchanged)");
        Some(Self { tap, source })
    }
}

impl Drop for KeyTap {
    fn drop(&mut self) {
        unsafe {
            CGEventTapEnable(self.tap, false);
            let runloop = core_foundation::runloop::CFRunLoop::get_current();
            let source = core_foundation::runloop::CFRunLoopSource::wrap_under_get_rule(
                self.source as core_foundation::runloop::CFRunLoopSourceRef,
            );
            runloop.remove_source(
                &source,
                core_foundation::runloop::kCFRunLoopDefaultMode,
            );
            CFMachPortInvalidate(self.tap);
            CFRelease(self.tap as *const c_void);
            // `wrap_under_get_rule` added a reference for the wrapper; it releases
            // itself on drop, which balances that get.
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blueprint_key_set_maps_to_the_edit_keys() {
        // A, Z, 0, 9 and punctuation from the set.
        for code in [0, 6, 29, 25, 24, 27, 30, 33, 39, 41, 42, 43, 44, 47, 50] {
            assert_eq!(
                classify_edit_key(code),
                Some(EditKey::Character),
                "keycode {code} types a character"
            );
        }
        assert_eq!(classify_edit_key(KEY_RETURN), Some(EditKey::Enter));
        assert_eq!(classify_edit_key(KEY_KEYPAD_ENTER), Some(EditKey::Enter));
        assert_eq!(classify_edit_key(KEY_TAB), Some(EditKey::Tab));
        assert_eq!(classify_edit_key(KEY_SPACE), Some(EditKey::Space));
        assert_eq!(classify_edit_key(KEY_DELETE), Some(EditKey::Delete));
        assert_eq!(classify_edit_key(KEY_FORWARD_DELETE), Some(EditKey::Delete));
    }

    #[test]
    fn arrows_function_keys_and_modifiers_are_not_edit_keys() {
        for code in [53, 54, 55, 56, 57, 58, 59, 60, 63, 115, 116, 121] {
            assert_eq!(classify_edit_key(code), None, "keycode {code}");
        }
    }
}
