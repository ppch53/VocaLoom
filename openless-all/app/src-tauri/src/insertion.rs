//! 跨平台光标位置文本插入。
//!
//! 通用步骤：先写剪贴板（模拟失败时用户能手动粘贴）→ 模拟粘贴快捷键。
//! - macOS：用 CoreGraphics CGEvent 直接 post Cmd+V。
//! - Windows：用 enigo 按 `PasteShortcut` 模拟。
//!
//! macOS 上覆盖前会取整份剪贴板快照（[`macos_pasteboard`]）：每个 item、每种类型
//! 的原始字节都留一份，粘贴后原样还原，图片、富文本和 Finder 文件不再因为听写上屏
//! 而丢失。

#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(target_os = "macos")]
use std::sync::Arc;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::time::Duration;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
use once_cell::sync::Lazy;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use parking_lot::Mutex;

#[cfg(target_os = "macos")]
mod macos_pasteboard;

use crate::types::{InsertStatus, PasteShortcut};

#[cfg(not(any(target_os = "android", target_os = "ios")))]
const CLIPBOARD_RESTORE_DELAY: Duration = Duration::from_millis(750);

/// Put a text into the clipboard; used by the "Copy" button on the insertion-failure fallback card.
///
/// A separate entry instead of letting the frontend call `navigator.clipboard`: the card floats
/// above another app and its button does not take focus, and in an unfocused document that API
/// throws `Document is not focused`.
pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    if copy_to_clipboard(text) {
        Ok(())
    } else {
        Err("clipboard write failed".to_string())
    }
}

pub struct TextInserter;

impl TextInserter {
    pub fn new() -> Self {
        Self
    }

    /// Windows 路径：写剪贴板 + 模拟 `paste_shortcut`。
    /// - `restore_clipboard_after_paste`：粘贴后是否恢复用户原剪贴板。
    /// - `paste_shortcut`：模拟按下的粘贴快捷键（如终端可能要 Ctrl+Shift+V）。
    #[cfg(target_os = "windows")]
    pub fn insert(
        &self,
        text: &str,
        restore_clipboard_after_paste: bool,
        paste_shortcut: PasteShortcut,
    ) -> InsertStatus {
        if text.is_empty() {
            return InsertStatus::CopiedFallback;
        }
        insert_with_clipboard_restore(text, restore_clipboard_after_paste, paste_shortcut)
    }

    #[cfg(not(any(target_os = "macos", target_os = "android", target_os = "ios")))]
    pub fn insert_via_clipboard_fallback(
        &self,
        text: &str,
        restore_clipboard_after_paste: bool,
        paste_shortcut: PasteShortcut,
    ) -> InsertStatus {
        if text.is_empty() {
            return InsertStatus::CopiedFallback;
        }
        insert_with_clipboard_restore(text, restore_clipboard_after_paste, paste_shortcut)
    }

    #[cfg(target_os = "windows")]
    pub fn insert_via_unicode_keystrokes(
        &self,
        text: &str,
        options: crate::unicode_keystroke::WindowsSendInputOptions,
    ) -> InsertStatus {
        if text.is_empty() {
            return InsertStatus::CopiedFallback;
        }
        map_sendinput_type_result(
            text,
            crate::unicode_keystroke::type_unicode_chunk_with_options(text, options),
        )
    }

    /// macOS path: save the original clipboard -> write the transcribed text -> post Cmd+V ->
    /// restore the original clipboard on demand.
    /// `_paste_shortcut` is unused on macOS (fixed Cmd+V); it exists only to match the
    /// cross-platform signature.
    #[cfg(target_os = "macos")]
    pub fn insert(
        &self,
        text: &str,
        restore_clipboard_after_paste: bool,
        _paste_shortcut: PasteShortcut,
    ) -> InsertStatus {
        if text.is_empty() {
            return InsertStatus::CopiedFallback;
        }
        // issue #525: record the user's original clipboard first and restore it only after the
        // paste succeeds and the "restore clipboard" switch is on, so user-copied content is not
        // overwritten. macOS previously implemented no restore at all (the mechanism was
        // excluded by cfg), which made the settings switch a no-op on macOS — the clipboard was
        // left as the transcribed text regardless of the switch.
        let restore_plan = match copy_to_clipboard_with_restore_plan(text) {
            Ok(plan) => plan,
            Err(err) => {
                log::error!("[insertion] clipboard write failed: {}", err);
                return InsertStatus::Failed;
            }
        };
        if let Err(err) = simulate_paste() {
            log::warn!("[insertion] simulated paste failed: {}", err);
            // Paste failed: leave the transcribed text in the clipboard for manual pasting; no restore.
            return InsertStatus::CopiedFallback;
        }
        if restore_clipboard_after_paste {
            schedule_clipboard_restore(restore_plan);
        }
        insertion_success_status()
    }

    /// Android: cross-app input is handled by the dictation flow per user policy; generic
    /// insertion only writes the clipboard as a fallback.
    #[cfg(target_os = "android")]
    pub fn insert(
        &self,
        text: &str,
        _restore_clipboard_after_paste: bool,
        _paste_shortcut: PasteShortcut,
    ) -> InsertStatus {
        if text.is_empty() {
            return InsertStatus::CopiedFallback;
        }
        self.copy_fallback(text)
    }

    /// 无原生粘贴快捷键实现的桌面构建：退回剪贴板兜底，与
    /// [`Self::insert_via_clipboard_fallback`] 同语义（典型场景：终端/无合成键平台）。
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "android")))]
    pub fn insert(
        &self,
        text: &str,
        restore_clipboard_after_paste: bool,
        paste_shortcut: PasteShortcut,
    ) -> InsertStatus {
        self.insert_via_clipboard_fallback(text, restore_clipboard_after_paste, paste_shortcut)
    }

    /// 只写剪贴板、不模拟粘贴。用于目标控件活跃状态无法验证时的兜底路径。
    pub fn copy_fallback(&self, text: &str) -> InsertStatus {
        if text.is_empty() {
            return InsertStatus::CopiedFallback;
        }
        if copy_to_clipboard(text) {
            InsertStatus::CopiedFallback
        } else {
            InsertStatus::Failed
        }
    }

    /// 写入「同步到剪贴板」的最终文本（流式上屏之后那次便利性写入）。
    ///
    /// 与 [`Self::copy_fallback`] 的区别是意图：兜底路径的文本必须留在剪贴板等用户手动粘贴，
    /// 而这次写入只是方便 Cmd+V 到别处。所以开启 `restore_clipboard_after_paste` 时先对整块
    /// 剪贴板做快照，再在 [`CLIPBOARD_RESTORE_DELAY`] 之后把它还原——听写不再破坏用户复制的
    /// 图片 / 富文本 / 文件。`changeCount` 与「文本仍是我们的」两道守卫照旧：窗口期内用户自己
    /// 复制的新内容优先，绝不被覆盖。
    #[cfg(target_os = "macos")]
    pub fn copy_transcript(
        &self,
        text: &str,
        restore_clipboard_after_paste: bool,
    ) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        if !restore_clipboard_after_paste {
            return copy_text_to_clipboard(text);
        }
        let plan = copy_to_clipboard_with_restore_plan(text)?;
        schedule_clipboard_restore(plan);
        Ok(())
    }

    /// 非 macOS 平台保持上游行为：只写剪贴板（Windows / Linux 的插入路径本来就带自己的恢复逻辑）。
    #[cfg(not(target_os = "macos"))]
    pub fn copy_transcript(
        &self,
        text: &str,
        restore_clipboard_after_paste: bool,
    ) -> Result<(), String> {
        let _ = restore_clipboard_after_paste;
        if text.is_empty() {
            return Ok(());
        }
        copy_text_to_clipboard(text)
    }
}

impl Default for TextInserter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "windows")]
fn map_sendinput_type_result(
    text: &str,
    result: Result<usize, crate::unicode_keystroke::TypeError>,
) -> InsertStatus {
    let expected = crate::unicode_keystroke::expected_sendinput_typed_chars(text);
    match result {
        Ok(typed_chars) if typed_chars == expected => InsertStatus::Inserted,
        Ok(typed_chars) => {
            log::warn!("[insertion] Unicode SendInput typed only {typed_chars}/{expected} chars");
            InsertStatus::CopiedFallback
        }
        Err(err) => {
            log::warn!("[insertion] Unicode SendInput failed: {err}");
            InsertStatus::CopiedFallback
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug)]
struct ClipboardRestorePlan {
    inserted_text: String,
    /// 覆盖前剪贴板的内容。
    previous: ClipboardRestore,
    /// 写听写文本后的 `changeCount`（macOS）；`None` = 该平台没有这个守卫。
    change_count_after_write: Option<i64>,
}

/// 覆盖前剪贴板的内容。
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Clone)]
enum ClipboardRestore {
    /// 桌面（非 macOS）：arboard 只读得到纯文本，`None` = 当时没有文本。
    Text(Option<String>),
    /// macOS：整份快照，逐个 item 还原；空快照 = 覆盖前剪贴板本来就是空的。
    #[cfg(target_os = "macos")]
    Pasteboard(Arc<macos_pasteboard::PasteboardSnapshot>),
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Debug, Clone)]
struct PendingClipboardRestore {
    latest_restore_id: u64,
    original: ClipboardRestore,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
static NEXT_CLIPBOARD_RESTORE_ID: AtomicU64 = AtomicU64::new(1);

#[cfg(not(any(target_os = "android", target_os = "ios")))]
static PENDING_CLIPBOARD_RESTORE: Lazy<Mutex<Option<PendingClipboardRestore>>> =
    Lazy::new(|| Mutex::new(None));

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn copy_to_clipboard(text: &str) -> bool {
    let mut clipboard = match arboard::Clipboard::new() {
        Ok(c) => c,
        Err(err) => {
            log::error!("[insertion] clipboard init failed: {}", err);
            return false;
        }
    };
    if let Err(err) = clipboard.set_text(text.to_string()) {
        log::error!("[insertion] clipboard set_text failed: {}", err);
        return false;
    }
    true
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn copy_to_clipboard(text: &str) -> bool {
    #[cfg(target_os = "android")]
    {
        return crate::android::jni::android::with_android_env(|env, context| {
            crate::android::jni::android::copy_to_clipboard(env, context, text)
        })
        .unwrap_or_else(|error| {
            log::error!("[insertion] android clipboard failed: {error}");
            false
        });
    }

    #[cfg(target_os = "ios")]
    {
        let _ = text;
        log::warn!("[insertion] mobile clipboard fallback unavailable");
        false
    }
}

/// macOS：覆盖前取整份快照，写入的听写文本标记为瞬时，并记下写后的 `changeCount`。
#[cfg(target_os = "macos")]
fn copy_to_clipboard_with_restore_plan(text: &str) -> Result<ClipboardRestorePlan, String> {
    let captured = macos_pasteboard::snapshot();
    if !captured.complete {
        log::warn!(
            "[insertion] the pasteboard snapshot is partial; the restore will be missing formats"
        );
    }
    let change_count = macos_pasteboard::write_transient_text(text)?;
    log::info!(
        "[insertion] pasteboard snapshot items={} complete={} change_count={}",
        captured.items.len(),
        captured.complete,
        change_count
    );
    Ok(ClipboardRestorePlan {
        inserted_text: text.to_string(),
        previous: ClipboardRestore::Pasteboard(Arc::new(captured)),
        change_count_after_write: Some(change_count),
    })
}

/// 其它桌面平台：arboard 只能读写纯文本，也就只能还原纯文本。
#[cfg(not(any(target_os = "macos", target_os = "android", target_os = "ios")))]
fn copy_to_clipboard_with_restore_plan(text: &str) -> Result<ClipboardRestorePlan, String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    let previous_text = match clipboard.get_text() {
        Ok(existing) => Some(existing),
        Err(err) => {
            log::warn!(
                "[insertion] clipboard get_text failed before overwrite: {}",
                err
            );
            None
        }
    };
    clipboard
        .set_text(text.to_string())
        .map_err(|e| e.to_string())?;
    Ok(ClipboardRestorePlan {
        inserted_text: text.to_string(),
        previous: ClipboardRestore::Text(previous_text),
        change_count_after_write: None,
    })
}

#[cfg(not(any(target_os = "macos", target_os = "android", target_os = "ios")))]
fn insert_with_clipboard_restore(
    text: &str,
    restore_clipboard_after_paste: bool,
    paste_shortcut: PasteShortcut,
) -> InsertStatus {
    let restore_plan = match copy_to_clipboard_with_restore_plan(text) {
        Ok(plan) => plan,
        Err(err) => {
            log::error!("[insertion] clipboard write failed: {}", err);
            return InsertStatus::Failed;
        }
    };

    if let Err(err) = simulate_paste(paste_shortcut) {
        log::warn!("[insertion] simulated paste failed: {}", err);
        return InsertStatus::CopiedFallback;
    }

    if restore_clipboard_after_paste {
        schedule_clipboard_restore(restore_plan);
    }
    insertion_success_status()
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn schedule_clipboard_restore(plan: ClipboardRestorePlan) {
    let (restore_id, original) = remember_pending_clipboard_restore(plan.previous.clone());
    std::thread::spawn(move || {
        restore_clipboard_after_delay(plan, original, restore_id, CLIPBOARD_RESTORE_DELAY)
    });
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn remember_pending_clipboard_restore(previous: ClipboardRestore) -> (u64, ClipboardRestore) {
    let restore_id = NEXT_CLIPBOARD_RESTORE_ID.fetch_add(1, Ordering::SeqCst);
    let original = {
        let mut pending = PENDING_CLIPBOARD_RESTORE.lock();
        // A run of dictations keeps the first original until its last restore: the user's
        // clipboard never comes back as an intermediate dictation's text.
        let original = pending
            .as_ref()
            .map(|batch| batch.original.clone())
            .unwrap_or(previous);
        *pending = Some(PendingClipboardRestore {
            latest_restore_id: restore_id,
            original: original.clone(),
        });
        original
    };
    (restore_id, original)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn restore_clipboard_after_delay(
    plan: ClipboardRestorePlan,
    original: ClipboardRestore,
    restore_id: u64,
    delay: Duration,
) {
    std::thread::sleep(delay);

    if !is_latest_clipboard_restore(restore_id) {
        return;
    }

    if let Some(reason) = restore_blocked_reason(&plan) {
        log::info!("[insertion] skip clipboard restore: {reason}");
        clear_pending_clipboard_restore(restore_id);
        return;
    }

    if let Err(err) = write_clipboard_restore(&original) {
        log::warn!("[insertion] clipboard restore failed: {}", err);
    }

    clear_pending_clipboard_restore(restore_id);
}

/// 还原守卫：只有剪贴板仍是我们写下的那一版才还原。
/// - macOS：`changeCount` 没有被任何写入动过（用户在 750 ms 内复制了新内容 → 不覆盖它）；
/// - 所有桌面平台：文本仍是我们插入的那段听写文本。
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn restore_blocked_reason(plan: &ClipboardRestorePlan) -> Option<&'static str> {
    if !clipboard_change_count_matches(plan.change_count_after_write, current_change_count()) {
        return Some("the clipboard changed after the write");
    }
    if !should_restore_clipboard(current_clipboard_text().as_deref(), &plan.inserted_text) {
        return Some("the clipboard no longer holds the inserted text");
    }
    None
}

/// `changeCount` 守卫的纯函数形式（便于单测）：`after_write` 是 `None` 表示该平台
/// 没有这个守卫，直接交给文本守卫判定。
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn clipboard_change_count_matches(after_write: Option<i64>, current: Option<i64>) -> bool {
    match after_write {
        None => true,
        Some(expected) => current == Some(expected),
    }
}

#[cfg(target_os = "macos")]
fn current_change_count() -> Option<i64> {
    macos_pasteboard::change_count()
}

#[cfg(not(target_os = "macos"))]
fn current_change_count() -> Option<i64> {
    None
}

#[cfg(target_os = "macos")]
fn current_clipboard_text() -> Option<String> {
    macos_pasteboard::current_text()
}

#[cfg(not(any(target_os = "macos", target_os = "android", target_os = "ios")))]
fn current_clipboard_text() -> Option<String> {
    arboard::Clipboard::new()
        .ok()
        .and_then(|mut clipboard| clipboard.get_text().ok())
}

/// 把覆盖前的内容写回去。
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn write_clipboard_restore(original: &ClipboardRestore) -> Result<(), String> {
    match original {
        ClipboardRestore::Text(previous_text) => {
            let Some(previous_text) = previous_text else {
                return Ok(());
            };
            let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
            clipboard
                .set_text(previous_text.clone())
                .map_err(|e| e.to_string())
        }
        #[cfg(target_os = "macos")]
        ClipboardRestore::Pasteboard(captured) => macos_pasteboard::restore(captured),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn is_latest_clipboard_restore(restore_id: u64) -> bool {
    matches!(
        PENDING_CLIPBOARD_RESTORE.lock().as_ref(),
        Some(batch) if batch.latest_restore_id == restore_id
    )
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn clear_pending_clipboard_restore(restore_id: u64) {
    let mut pending = PENDING_CLIPBOARD_RESTORE.lock();
    if matches!(pending.as_ref(), Some(batch) if batch.latest_restore_id == restore_id) {
        pending.take();
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn should_restore_clipboard(current_text: Option<&str>, inserted_text: &str) -> bool {
    matches!(current_text, Some(current) if current == inserted_text)
}

#[cfg(any(target_os = "macos", test))]
fn simulate_macos_paste_with<P>(
    accessibility_granted: bool,
    secure_input_active: bool,
    post_cmd_v: P,
) -> Result<(), String>
where
    P: FnOnce() -> Result<(), String>,
{
    if !accessibility_granted {
        return Err("accessibility permission is not granted".into());
    }
    if secure_input_active {
        return Err("secure input is active".into());
    }
    // CoreGraphics can only confirm the synthetic event was constructed and delivered; it
    // cannot confirm the foreground app accepted Cmd+V or actually inserted text.
    post_cmd_v()
}

#[cfg(target_os = "macos")]
fn simulate_paste() -> Result<(), String> {
    simulate_macos_paste_with(
        matches!(
            crate::permissions::check_accessibility(),
            crate::permissions::PermissionStatus::Granted
        ),
        crate::unicode_keystroke::is_secure_input_enabled(),
        macos::post_cmd_v,
    )
}

/// Split `PasteShortcut` into `(modifiers, primary)`; the order defines press/release order.
#[cfg(not(any(target_os = "macos", target_os = "android", target_os = "ios")))]
fn paste_keys(shortcut: PasteShortcut) -> (Vec<enigo::Key>, enigo::Key) {
    use enigo::Key;
    match shortcut {
        PasteShortcut::CtrlV => (vec![Key::Control], Key::Unicode('v')),
        PasteShortcut::CtrlShiftV => (vec![Key::Control, Key::Shift], Key::Unicode('v')),
        PasteShortcut::ShiftInsert => (vec![Key::Shift], Key::Insert),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "android", target_os = "ios")))]
fn simulate_paste(shortcut: PasteShortcut) -> Result<(), String> {
    use enigo::{Direction, Enigo, Keyboard, Settings};
    let (modifiers, primary) = paste_keys(shortcut);
    let mut enigo = Enigo::new(&Settings::default()).map_err(|e| e.to_string())?;

    // Order: press modifiers -> tap the primary key -> release modifiers in reverse.
    // If any step fails, release the already-pressed modifiers in reverse to avoid stuck keys.
    let mut pressed = 0usize;
    let mut first_err: Option<String> = None;

    for modifier in &modifiers {
        if let Err(e) = enigo.key(*modifier, Direction::Press) {
            first_err = Some(e.to_string());
            break;
        }
        pressed += 1;
    }

    if first_err.is_none() {
        if let Err(e) = enigo.key(primary, Direction::Click) {
            first_err = Some(e.to_string());
        }
    }

    for modifier in modifiers[..pressed].iter().rev() {
        if let Err(e) = enigo.key(*modifier, Direction::Release) {
            if first_err.is_none() {
                first_err = Some(e.to_string());
            }
        }
    }

    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

#[cfg(target_os = "macos")]
fn insertion_success_status() -> InsertStatus {
    InsertStatus::Inserted
}

#[cfg(not(any(target_os = "macos", target_os = "android", target_os = "ios")))]
fn insertion_success_status() -> InsertStatus {
    InsertStatus::PasteSent
}

// ── macOS CGEvent paste ──
// Call the CoreGraphics FFI directly to send Cmd+V, avoiding TSM assertions enigo triggers
// off the main thread.

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;

    #[repr(C)]
    struct OpaqueCGEvent(c_void);
    type CGEventRef = *mut OpaqueCGEvent;

    #[repr(C)]
    struct OpaqueCGEventSource(c_void);
    type CGEventSourceRef = *mut OpaqueCGEventSource;

    type CGEventTapLocation = u32;
    type CGEventSourceStateID = i32;
    type CGKeyCode = u16;
    type CGEventFlags = u64;

    const KCG_HID_EVENT_TAP: CGEventTapLocation = 0;
    const KCG_EVENT_SOURCE_STATE_HID_SYSTEM_STATE: CGEventSourceStateID = 1;
    const KCG_EVENT_FLAG_MASK_COMMAND: CGEventFlags = 0x00100000;
    /// Virtual key code of "V" on a US/ANSI keyboard (kVK_ANSI_V).
    const KEY_V: CGKeyCode = 9;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceCreate(state_id: CGEventSourceStateID) -> CGEventSourceRef;
        fn CGEventCreateKeyboardEvent(
            source: CGEventSourceRef,
            virtual_key: CGKeyCode,
            key_down: bool,
        ) -> CGEventRef;
        fn CGEventSetFlags(event: CGEventRef, flags: CGEventFlags);
        fn CGEventPost(tap: CGEventTapLocation, event: CGEventRef);
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    /// Simulate Cmd+V: build V down/up events, add the Cmd flag, and post both to the HID event stream.
    pub fn post_cmd_v() -> Result<(), String> {
        unsafe {
            let source = CGEventSourceCreate(KCG_EVENT_SOURCE_STATE_HID_SYSTEM_STATE);
            // Posting is still legal when source is NULL (allowed by Apple's docs); not fatal.
            let down = CGEventCreateKeyboardEvent(source, KEY_V, true);
            let up = CGEventCreateKeyboardEvent(source, KEY_V, false);
            if down.is_null() || up.is_null() {
                if !source.is_null() {
                    CFRelease(source as *const c_void);
                }
                if !down.is_null() {
                    CFRelease(down as *const c_void);
                }
                if !up.is_null() {
                    CFRelease(up as *const c_void);
                }
                return Err("CGEventCreateKeyboardEvent returned null".into());
            }
            CGEventSetFlags(down, KCG_EVENT_FLAG_MASK_COMMAND);
            CGEventSetFlags(up, KCG_EVENT_FLAG_MASK_COMMAND);
            CGEventPost(KCG_HID_EVENT_TAP, down);
            CGEventPost(KCG_HID_EVENT_TAP, up);

            CFRelease(down as *const c_void);
            CFRelease(up as *const c_void);
            if !source.is_null() {
                CFRelease(source as *const c_void);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "windows")]
    use std::sync::{Arc, Mutex};
    #[cfg(target_os = "windows")]
    use std::thread;
    #[cfg(target_os = "windows")]
    use std::time::Duration;

    #[test]
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn restore_only_when_clipboard_still_holds_inserted_text() {
        assert!(should_restore_clipboard(
            Some("dictated text"),
            "dictated text"
        ));
        assert!(!should_restore_clipboard(
            Some("user changed clipboard"),
            "dictated text"
        ));
        assert!(!should_restore_clipboard(None, "dictated text"));
    }

    /// The configured shortcut must really map to the corresponding keys. Compares only the
    /// modifier count + primary key, bypassing enigo's internal PartialEq.
    #[test]
    #[cfg(not(any(target_os = "macos", target_os = "android", target_os = "ios")))]
    fn paste_keys_match_configured_shortcut() {
        use enigo::Key;

        let (mods, primary) = paste_keys(PasteShortcut::CtrlV);
        assert_eq!(mods.len(), 1);
        assert!(matches!(mods[0], Key::Control));
        assert!(matches!(primary, Key::Unicode('v')));

        let (mods, primary) = paste_keys(PasteShortcut::CtrlShiftV);
        assert_eq!(mods.len(), 2);
        assert!(matches!(mods[0], Key::Control));
        assert!(matches!(mods[1], Key::Shift));
        assert!(matches!(primary, Key::Unicode('v')));

        let (mods, primary) = paste_keys(PasteShortcut::ShiftInsert);
        assert_eq!(mods.len(), 1);
        assert!(matches!(mods[0], Key::Shift));
        assert!(matches!(primary, Key::Insert));
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn crlf_sendinput_success_uses_expected_typed_count() {
        // Includes the safely swallowed CR: the receipt reports the consumed source prefix,
        // not the number of keystrokes sent.
        let text = "a\r\nb";
        let expected = crate::unicode_keystroke::expected_sendinput_typed_chars(text);
        let status = map_sendinput_type_result(text, Ok(expected));
        assert_eq!(status, InsertStatus::Inserted);
        assert_eq!(expected, 4);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn crlf_sendinput_partial_mismatch_falls_back_to_clipboard() {
        // Only a + CR + LF were consumed; the trailing b was not, so the partial-failure
        // semantics must hold.
        let text = "a\r\nb";
        let expected = crate::unicode_keystroke::expected_sendinput_typed_chars(text);
        let mismatched = 3;
        assert_ne!(mismatched, expected);
        let status = map_sendinput_type_result(text, Ok(mismatched));
        assert_eq!(status, InsertStatus::CopiedFallback);
    }

    #[test]
    fn empty_insertions_never_touch_clipboard_or_paste_path() {
        let inserter = TextInserter::new();

        assert_eq!(
            inserter.insert("", true, PasteShortcut::CtrlV),
            InsertStatus::CopiedFallback
        );
        #[cfg(not(any(target_os = "macos", target_os = "android", target_os = "ios")))]
        {
            assert_eq!(
                inserter.insert_via_clipboard_fallback("", true, PasteShortcut::CtrlV),
                InsertStatus::CopiedFallback
            );
        }
        assert_eq!(inserter.copy_fallback(""), InsertStatus::CopiedFallback);
    }

    /// 系统剪贴板是全局状态：两个并行测试会同时改它（AppKit 直接 SIGTRAP），
    /// 用一把锁把触到真实剪贴板的测试串起来。中毒的锁照样放行，避免一个失败连带另一个。
    #[cfg(target_os = "macos")]
    static PASTEBOARD_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[cfg(target_os = "macos")]
    fn pasteboard_test_lock() -> std::sync::MutexGuard<'static, ()> {
        PASTEBOARD_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn text_of(restore: &ClipboardRestore) -> Option<&str> {
        match restore {
            ClipboardRestore::Text(text) => text.as_deref(),
            #[cfg(target_os = "macos")]
            ClipboardRestore::Pasteboard(_) => None,
        }
    }

    #[test]
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn pending_clipboard_restore_keeps_first_original_until_latest_restore() {
        *PENDING_CLIPBOARD_RESTORE.lock() = None;

        let (first_id, first_original) =
            remember_pending_clipboard_restore(ClipboardRestore::Text(Some(
                "user clipboard".to_string(),
            )));
        let (second_id, second_original) = remember_pending_clipboard_restore(
            ClipboardRestore::Text(Some("first dictated text".to_string())),
        );

        assert_ne!(first_id, second_id);
        assert_eq!(text_of(&first_original), Some("user clipboard"));
        assert_eq!(text_of(&second_original), Some("user clipboard"));
        assert!(!is_latest_clipboard_restore(first_id));
        assert!(is_latest_clipboard_restore(second_id));

        clear_pending_clipboard_restore(first_id);
        assert!(is_latest_clipboard_restore(second_id));
        clear_pending_clipboard_restore(second_id);
        assert!(!is_latest_clipboard_restore(second_id));
    }

    /// 写后 `changeCount` 被别人动过（用户在 750 ms 内复制了新内容）就绝不还原。
    #[test]
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn a_foreign_clipboard_write_cancels_the_restore() {
        assert!(clipboard_change_count_matches(Some(7), Some(7)));
        assert!(!clipboard_change_count_matches(Some(7), Some(8)));
        assert!(!clipboard_change_count_matches(Some(7), None));
        // 平台没有 changeCount 守卫（写后值总是 None）时交给文本守卫。
        assert!(clipboard_change_count_matches(None, Some(9)));
        assert!(clipboard_change_count_matches(None, None));
    }

    /// 真实剪贴板往返：快照 → 写听写文本（带瞬时标记）→ 还原。断言全部放在还原之后，
    /// 即使失败也不会把测试文本留在用户的剪贴板上。
    #[test]
    #[cfg(target_os = "macos")]
    fn macos_pasteboard_round_trip_restores_the_previous_content() {
        let _serialized = pasteboard_test_lock();
        let captured = macos_pasteboard::snapshot();
        let probe = format!("openless-pasteboard-probe-{}", std::process::id());
        let change_count =
            macos_pasteboard::write_transient_text(&probe).expect("the transient write succeeds");
        let written = macos_pasteboard::snapshot();
        let written_text = macos_pasteboard::current_text();
        let still_ours =
            clipboard_change_count_matches(Some(change_count), macos_pasteboard::change_count());
        let marked_transient = written.items.first().is_some_and(|formats| {
            formats
                .iter()
                .any(|format| format.name == "org.nspasteboard.TransientType")
        });
        // 空快照 = 覆盖前剪贴板本来就是空的：清空。
        macos_pasteboard::write_transient_text("openless-pasteboard-tmp").expect("a second write");
        macos_pasteboard::restore(&macos_pasteboard::PasteboardSnapshot::default())
            .expect("an empty snapshot clears the pasteboard");
        let cleared_text = macos_pasteboard::current_text();
        macos_pasteboard::restore(&captured).expect("the original content comes back");
        let restored_text = macos_pasteboard::current_text();

        assert_eq!(written_text.as_deref(), Some(probe.as_str()));
        assert!(
            still_ours,
            "the changeCount guard must still hold before the restore"
        );
        assert!(
            marked_transient,
            "the dictated text must carry the transient marker"
        );
        assert!(cleared_text.is_none());
        assert_eq!(restored_text, captured.text());
    }

    /// 覆盖前是图片、富文本、Finder 文件：听写上屏（写听写文本 + 还原）之后必须原样回来。
    /// 断言放在把用户原内容写回之后，失败也不留残留。
    #[test]
    #[cfg(target_os = "macos")]
    fn macos_pasteboard_keeps_non_text_items() {
        let _serialized = pasteboard_test_lock();
        let captured = macos_pasteboard::snapshot();
        let image = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/icons/icon.png"))
            .expect("the app icon is a real PNG on disk");
        let rich_text = b"{\\rtf1\\ansi openless clipboard probe}".to_vec();
        let file_url = b"file:///tmp/openless-clipboard-probe.txt".to_vec();
        write_probe_items(&[
            ("public.png", &image),
            ("public.rtf", &rich_text),
            ("public.file-url", &file_url),
        ]);
        let before = macos_pasteboard::snapshot();
        macos_pasteboard::write_transient_text("openless-dictated").expect("the dictation write");
        let restored = macos_pasteboard::restore(&before);
        let after = macos_pasteboard::snapshot();
        let put_back = macos_pasteboard::restore(&captured);

        assert!(restored.is_ok(), "{restored:?}");
        assert!(put_back.is_ok(), "{put_back:?}");
        for (name, bytes) in [
            ("public.png", &image),
            ("public.rtf", &rich_text),
            ("public.file-url", &file_url),
        ] {
            let found = after
                .items
                .iter()
                .flatten()
                .any(|format| format.name == name && format.bytes == *bytes);
            assert!(found, "{name} did not come back byte for byte");
        }
    }

    /// 往通用剪贴板写三个独立 item（图片 / 富文本 / 文件链接），模拟听写前的剪贴板。
    #[cfg(target_os = "macos")]
    fn write_probe_items(items: &[(&str, &[u8])]) {
        use objc2::rc::{autoreleasepool, Retained};
        use objc2::runtime::ProtocolObject;
        use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardWriting};
        use objc2_foundation::{NSArray, NSData, NSString};

        autoreleasepool(|_| {
            let pasteboard = unsafe { NSPasteboard::generalPasteboard() };
            unsafe { pasteboard.clearContents() };
            let objects: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = items
                .iter()
                .map(|(name, bytes)| {
                    let item = unsafe { NSPasteboardItem::new() };
                    let data = NSData::with_bytes(bytes);
                    let kind = NSString::from_str(name);
                    assert!(
                        unsafe { item.setData_forType(&data, &kind) },
                        "the pasteboard refused {name}"
                    );
                    ProtocolObject::from_retained(item)
                })
                .collect();
            let array = NSArray::from_vec(objects);
            assert!(
                unsafe { pasteboard.writeObjects(&array) },
                "the probe items were refused"
            );
        });
    }

    /// 「同步到剪贴板」的写入（流式上屏之后那次）也要连整块剪贴板一起还原：
    /// 剪贴板里是图片时，听写结束后图片必须原样回来，而不是被转写文本顶掉。
    /// 断言全部放在把用户原内容写回之后。
    #[test]
    #[cfg(target_os = "macos")]
    fn copy_transcript_puts_the_previous_pasteboard_back() {
        let _serialized = pasteboard_test_lock();
        let captured = macos_pasteboard::snapshot();
        let image = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/icons/icon.png"))
            .expect("the app icon is a real PNG on disk");
        write_probe_items(&[("public.png", &image)]);

        TextInserter::new()
            .copy_transcript("openless-synced-transcript", true)
            .expect("the transcript write succeeds");
        let during = macos_pasteboard::current_text();
        // 还原在后台线程里按 CLIPBOARD_RESTORE_DELAY 进行。
        std::thread::sleep(CLIPBOARD_RESTORE_DELAY + Duration::from_millis(300));
        let after = macos_pasteboard::snapshot();
        let put_back = macos_pasteboard::restore(&captured);

        assert_eq!(during.as_deref(), Some("openless-synced-transcript"));
        assert!(put_back.is_ok(), "{put_back:?}");
        let image_back = after
            .items
            .iter()
            .flatten()
            .any(|format| format.name == "public.png" && format.bytes == image);
        assert!(image_back, "the copied image did not come back after the sync");
    }

    /// 关掉恢复开关时保持上游行为：转写文本留在剪贴板，且不排任何还原（否则用户会莫名其妙
    /// 丢掉刚「同步」过来的文本）。
    #[test]
    #[cfg(target_os = "macos")]
    fn copy_transcript_without_the_restore_switch_keeps_the_transcript() {
        let _serialized = pasteboard_test_lock();
        let captured = macos_pasteboard::snapshot();

        TextInserter::new()
            .copy_transcript("openless-synced-transcript-kept", false)
            .expect("the transcript write succeeds");
        let text = macos_pasteboard::current_text();
        let pending = PENDING_CLIPBOARD_RESTORE.lock().is_some();
        let put_back = macos_pasteboard::restore(&captured);

        assert_eq!(text.as_deref(), Some("openless-synced-transcript-kept"));
        assert!(!pending, "the restore switch is off, nothing may be scheduled");
        assert!(put_back.is_ok(), "{put_back:?}");
    }

    /// 用户在我们等待还原的 750 ms 里复制了新内容：守卫必须拦下还原。
    #[test]
    #[cfg(target_os = "macos")]
    fn a_foreign_write_inside_the_restore_window_survives() {
        let _serialized = pasteboard_test_lock();
        let captured = macos_pasteboard::snapshot();
        let change_count = macos_pasteboard::write_transient_text("openless-dictated")
            .expect("the transient write succeeds");
        macos_pasteboard::write_transient_text("user copied something else")
            .expect("the foreign write succeeds");
        let guard_blocks =
            !clipboard_change_count_matches(Some(change_count), macos_pasteboard::change_count());
        let text = macos_pasteboard::current_text();
        macos_pasteboard::restore(&captured).expect("the original content comes back");

        assert!(guard_blocks, "a later write must invalidate the restore plan");
        assert_eq!(text.as_deref(), Some("user copied something else"));
    }

    #[test]
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn clipboard_restore_skips_when_clipboard_no_longer_matches_inserted_text() {
        assert!(should_restore_clipboard(
            Some("dictated text"),
            "dictated text"
        ));
        assert!(!should_restore_clipboard(
            Some("user edited clipboard"),
            "dictated text"
        ));
        assert!(!should_restore_clipboard(None, "dictated text"));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn macos_paste_success_reports_inserted_and_guards_restore() {
        // Paste success -> Inserted; restore runs only while the clipboard still holds the
        // just-inserted text (issue #525), i.e. the "restore clipboard" switch really works on
        // macOS.
        assert_eq!(insertion_success_status(), InsertStatus::Inserted);
        assert!(should_restore_clipboard(
            Some("dictated text"),
            "dictated text"
        ));
        assert!(!should_restore_clipboard(
            Some("user changed clipboard"),
            "dictated text"
        ));
    }

    #[test]
    fn macos_paste_preflight_rejects_missing_accessibility_before_posting() {
        let mut posted = false;
        let result = simulate_macos_paste_with(false, false, || {
            posted = true;
            Ok(())
        });

        assert_eq!(
            result.unwrap_err(),
            "accessibility permission is not granted"
        );
        assert!(!posted);
    }

    #[test]
    fn macos_paste_preflight_rejects_secure_input_before_posting() {
        let mut posted = false;
        let result = simulate_macos_paste_with(true, true, || {
            posted = true;
            Ok(())
        });

        assert_eq!(result.unwrap_err(), "secure input is active");
        assert!(!posted);
    }

    #[test]
    fn macos_paste_preflight_posts_when_guards_are_clear() {
        let mut posted = false;
        let result = simulate_macos_paste_with(true, false, || {
            posted = true;
            Ok(())
        });

        assert_eq!(result, Ok(()));
        assert!(posted);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn delayed_terminal_paste_must_see_dictated_text_before_clipboard_restore() {
        let inserted_text = "dictated text".to_string();
        let previous_text = "older clipboard".to_string();
        let clipboard = Arc::new(Mutex::new(inserted_text.clone()));
        let pasted = Arc::new(Mutex::new(None::<String>));

        let clipboard_for_paste = Arc::clone(&clipboard);
        let pasted_for_paste = Arc::clone(&pasted);
        let reader = thread::spawn(move || {
            thread::sleep(Duration::from_millis(250));
            let seen = clipboard_for_paste.lock().unwrap().clone();
            *pasted_for_paste.lock().unwrap() = Some(seen);
        });

        thread::sleep(CLIPBOARD_RESTORE_DELAY);
        let current_text = Some(clipboard.lock().unwrap().clone());
        if should_restore_clipboard(current_text.as_deref(), &inserted_text) {
            *clipboard.lock().unwrap() = previous_text;
        }

        reader.join().unwrap();

        assert_eq!(
            pasted.lock().unwrap().as_deref(),
            Some(inserted_text.as_str())
        );
    }
}
