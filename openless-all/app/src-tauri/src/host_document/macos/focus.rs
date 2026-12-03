//! Recover a dormant app's focused element without requiring that element to
//! exist before accessibility can be enabled. All callers share this policy.

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use super::super::{evaluate_gate, BlockReason, GateInputs, AX_MESSAGING_TIMEOUT_SECS};
use super::{
    cfstring_from_static, copy_element_attr, AXUIElementCopyAttributeValue,
    AXUIElementCreateApplication, AXUIElementCreateSystemWide, AXUIElementGetTypeID,
    AXUIElementSetAttributeValue, AXUIElementSetMessagingTimeout, AxError, AxUiElementRef,
    CFGetTypeID, CFRelease, CFTypeRef, AX_ERROR_SUCCESS,
};

const RETRY_DELAYS: [Duration; 2] = [Duration::from_millis(30), Duration::from_millis(60)];
static LAST_TRUST: AtomicU8 = AtomicU8::new(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FocusError {
    Untrusted,
    Blocked(BlockReason),
    TargetChanged,
    Unavailable(&'static str),
}

trait FocusProbe {
    type Element;
    fn check(&mut self) -> Result<(), FocusError>;
    fn read(&mut self) -> Option<Self::Element>;
    fn wake(&mut self, enhanced_fallback: bool);
    fn wait(&mut self, delay: Duration);
}

fn acquire<P: FocusProbe>(probe: &mut P) -> Result<P::Element, FocusError> {
    probe.check()?;
    if let Some(element) = probe.read() {
        probe.check()?;
        return Ok(element);
    }
    for (attempt, delay) in RETRY_DELAYS.into_iter().enumerate() {
        probe.check()?;
        probe.wake(attempt > 0);
        probe.wait(delay);
        probe.check()?;
        if let Some(element) = probe.read() {
            probe.check()?;
            return Ok(element);
        }
    }
    Err(FocusError::Unavailable(
        "no focused UI element after accessibility wake retries",
    ))
}

pub(super) struct OwnedElement(AxUiElementRef);

impl OwnedElement {
    pub(super) fn into_raw(self) -> AxUiElementRef {
        let raw = self.0;
        std::mem::forget(self);
        raw
    }
}

impl Drop for OwnedElement {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0 as CFTypeRef) };
    }
}

enum ReadError {
    Ax(AxError),
    Empty,
    WrongType,
}

impl std::fmt::Debug for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ax(code) => f.debug_tuple("Ax").field(code).finish(),
            Self::Empty => f.write_str("Empty"),
            Self::WrongType => f.write_str("WrongType"),
        }
    }
}

unsafe fn copy_focus(source: AxUiElementRef) -> Result<OwnedElement, ReadError> {
    let Some(attribute) = cfstring_from_static(b"AXFocusedUIElement\0") else {
        return Err(ReadError::Empty);
    };
    let mut value: CFTypeRef = std::ptr::null();
    let error = AXUIElementCopyAttributeValue(source, attribute, &mut value);
    CFRelease(attribute);
    if error != AX_ERROR_SUCCESS {
        if !value.is_null() {
            CFRelease(value);
        }
        return Err(ReadError::Ax(error));
    }
    if value.is_null() {
        return Err(ReadError::Empty);
    }
    if CFGetTypeID(value) != AXUIElementGetTypeID() {
        CFRelease(value);
        return Err(ReadError::WrongType);
    }
    Ok(OwnedElement(value as AxUiElementRef))
}

pub(super) unsafe fn set_true(element: AxUiElementRef, name: &[u8]) -> Option<AxError> {
    set_boolean(element, name, true)
}

pub(super) unsafe fn set_boolean(
    element: AxUiElementRef,
    name: &[u8],
    enabled: bool,
) -> Option<AxError> {
    let attribute = cfstring_from_static(name)?;
    let value = if enabled {
        super::kCFBooleanTrue
    } else {
        super::kCFBooleanFalse
    };
    let error = AXUIElementSetAttributeValue(element, attribute, value);
    CFRelease(attribute);
    Some(error)
}

struct NativeProbe {
    gate: GateInputs,
    expected: Option<(i32, String)>,
    system: Option<OwnedElement>,
    app: Option<OwnedElement>,
    manual: Option<AxError>,
    enhanced: Option<AxError>,
    window: Option<AxError>,
    reads: usize,
    errors: Vec<(&'static str, ReadError)>,
    source: &'static str,
}

fn front_identity() -> Option<(i32, String)> {
    let (_, bundle, pid) = crate::selection::current_front_app_snapshot();
    Some((pid?, bundle?))
}

fn trusted() -> bool {
    let trusted =
        crate::permissions::check_accessibility() == crate::permissions::PermissionStatus::Granted;
    if LAST_TRUST.swap(u8::from(trusted), Ordering::Relaxed) != u8::from(trusted) {
        log::info!(
            "[ax-focus] process_pid={} trusted={trusted}",
            std::process::id()
        );
    }
    trusted
}

impl NativeProbe {
    unsafe fn application(&mut self) -> Option<AxUiElementRef> {
        if let Some(app) = self.app.as_ref() {
            return Some(app.0);
        }
        let app = AXUIElementCreateApplication(self.expected.as_ref()?.0);
        if app.is_null() {
            return None;
        }
        self.app = Some(OwnedElement(app));
        AXUIElementSetMessagingTimeout(app, AX_MESSAGING_TIMEOUT_SECS);
        Some(app)
    }
}

impl FocusProbe for NativeProbe {
    type Element = OwnedElement;

    fn check(&mut self) -> Result<(), FocusError> {
        if !trusted() {
            return Err(FocusError::Untrusted);
        }
        let current = front_identity();
        let mut gate = self.gate.clone();
        gate.secure_input = crate::unicode_keystroke::is_secure_input_enabled();
        gate.bundle_id = current.as_ref().map(|(_, bundle)| bundle.clone());
        if let Some(reason) = evaluate_gate(&gate) {
            return Err(FocusError::Blocked(reason));
        }
        if self.expected.is_none() || current.is_none() {
            return Err(FocusError::Unavailable(
                "foreground app identity unavailable",
            ));
        }
        if current != self.expected {
            return Err(FocusError::TargetChanged);
        }
        Ok(())
    }

    fn read(&mut self) -> Option<Self::Element> {
        self.reads += 1;
        unsafe {
            if self.system.is_none() {
                let system = AXUIElementCreateSystemWide();
                if !system.is_null() {
                    self.system = Some(OwnedElement(system));
                    AXUIElementSetMessagingTimeout(system, AX_MESSAGING_TIMEOUT_SECS);
                }
            }
            if let Some(system) = self.system.as_ref() {
                match copy_focus(system.0) {
                    Ok(element) => {
                        self.source = "system";
                        return Some(element);
                    }
                    Err(error) => self.errors.push(("system", error)),
                }
            }
            // An application's focused element can be available even when the
            // system-wide lookup is empty. Try it before changing any flags.
            if let Some(app) = self.application() {
                match copy_focus(app) {
                    Ok(element) => {
                        self.source = "application";
                        return Some(element);
                    }
                    Err(error) => self.errors.push(("application", error)),
                }
            }
        }
        None
    }

    fn wake(&mut self, enhanced_fallback: bool) {
        unsafe {
            let Some(app) = self.application() else {
                return;
            };
            if self.manual.is_none() {
                self.manual = set_true(app, b"AXManualAccessibility\0");
            }
            // Prefer the documented Chromium/Electron switch. Enhanced UI is
            // only a fallback when that switch is unsupported or insufficient.
            if (self.manual != Some(AX_ERROR_SUCCESS) || enhanced_fallback)
                && self.enhanced.is_none()
                && self.window != Some(AX_ERROR_SUCCESS)
            {
                if let Some(window) = copy_element_attr(app, b"AXFocusedWindow\0") {
                    AXUIElementSetMessagingTimeout(window, AX_MESSAGING_TIMEOUT_SECS);
                    self.window = set_true(window, b"AXEnhancedUserInterface\0");
                    CFRelease(window as CFTypeRef);
                }
                if self.window != Some(AX_ERROR_SUCCESS) {
                    self.enhanced = set_true(app, b"AXEnhancedUserInterface\0");
                }
            }
        }
    }

    fn wait(&mut self, delay: Duration) {
        std::thread::sleep(delay);
    }
}

pub(super) fn read(gate: GateInputs) -> Result<OwnedElement, FocusError> {
    let started = Instant::now();
    let mut probe = NativeProbe {
        gate,
        expected: front_identity(),
        system: None,
        app: None,
        manual: None,
        enhanced: None,
        window: None,
        reads: 0,
        errors: Vec::new(),
        source: "none",
    };
    let result = acquire(&mut probe);
    if result.is_err() || !probe.errors.is_empty() {
        log::info!(
            "[ax-focus] result={} reason={:?} app_pid={:?} source={} attempts={} manual={:?} enhanced={:?} window={:?} read_errors={:?} elapsed_ms={}",
            if result.is_ok() { "recovered" } else { "unavailable" },
            result.as_ref().err(),
            probe.expected.as_ref().map(|(pid, _)| pid),
            probe.source,
            probe.reads,
            probe.manual,
            probe.enhanced,
            probe.window,
            probe.errors,
            started.elapsed().as_millis(),
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeProbe {
        denial: Option<FocusError>,
        ready: bool,
        wake_works: bool,
        switch_after_wait: bool,
        reads: usize,
        wakes: Vec<bool>,
        waits: Vec<Duration>,
    }

    impl FocusProbe for FakeProbe {
        type Element = ();
        fn check(&mut self) -> Result<(), FocusError> {
            self.denial.map_or(Ok(()), Err)
        }
        fn read(&mut self) -> Option<()> {
            self.reads += 1;
            self.ready.then_some(())
        }
        fn wake(&mut self, fallback: bool) {
            self.wakes.push(fallback);
            self.ready = self.wake_works;
        }
        fn wait(&mut self, delay: Duration) {
            self.waits.push(delay);
            if self.switch_after_wait {
                self.denial = Some(FocusError::TargetChanged);
            }
        }
    }

    #[test]
    fn dormant_focus_is_woken_before_the_retry() {
        let mut probe = FakeProbe {
            wake_works: true,
            ..Default::default()
        };
        assert_eq!(acquire(&mut probe), Ok(()));
        assert_eq!(probe.reads, 2);
        assert_eq!(probe.wakes, vec![false]);
        assert_eq!(probe.waits, vec![Duration::from_millis(30)]);
    }

    #[test]
    fn available_focus_does_not_toggle_flags_or_wait() {
        let mut probe = FakeProbe {
            ready: true,
            ..Default::default()
        };
        assert_eq!(acquire(&mut probe), Ok(()));
        assert_eq!(probe.reads, 1);
        assert!(probe.wakes.is_empty());
        assert!(probe.waits.is_empty());
    }

    #[test]
    fn permission_and_privacy_denials_do_not_read_or_wake() {
        for denial in [
            FocusError::Untrusted,
            FocusError::Blocked(BlockReason::SecureInput),
            FocusError::Blocked(BlockReason::BlockedApp),
        ] {
            let mut probe = FakeProbe {
                denial: Some(denial),
                ..Default::default()
            };
            assert_eq!(acquire(&mut probe), Err(denial));
            assert_eq!(probe.reads, 0);
            assert!(probe.wakes.is_empty());
        }
    }

    #[test]
    fn changing_apps_during_settle_stops_before_another_read() {
        let mut probe = FakeProbe {
            switch_after_wait: true,
            wake_works: true,
            ..Default::default()
        };
        assert_eq!(acquire(&mut probe), Err(FocusError::TargetChanged));
        assert_eq!(probe.reads, 1);
        assert_eq!(probe.wakes.len(), 1);
    }

    #[test]
    fn an_unresponsive_app_has_only_two_wake_attempts() {
        let mut probe = FakeProbe::default();
        assert!(matches!(
            acquire(&mut probe),
            Err(FocusError::Unavailable(_))
        ));
        assert_eq!(probe.reads, 3);
        assert_eq!(probe.wakes, vec![false, true]);
        assert_eq!(probe.waits, RETRY_DELAYS);
    }

    #[test]
    #[ignore = "requires an unlocked Mac with the owned Chrome focus fixture foregrounded"]
    fn live_chrome_focus_reads_the_owned_fixture() {
        let _ = env_logger::Builder::new()
            .is_test(true)
            .filter_level(log::LevelFilter::Info)
            .try_init();
        assert!(
            trusted(),
            "native test process needs existing AX authorization"
        );
        let (_, bundle, _) = crate::selection::current_front_app_snapshot();
        assert_eq!(bundle.as_deref(), Some("com.google.Chrome"));
        let gate = GateInputs {
            bundle_id: bundle,
            ..Default::default()
        };
        let element = match unsafe { super::super::focused_element_passing_the_gate(gate) } {
            super::super::GatedElement::Ready(raw) => OwnedElement(raw),
            _ => panic!("live Chrome focused element unavailable"),
        };
        unsafe {
            let window = copy_element_attr(element.0, b"AXWindow\0").expect("fixture window");
            let title = super::super::copy_string_attr(window, b"AXTitle\0").unwrap_or_default();
            CFRelease(window as CFTypeRef);
            assert!(
                title.contains("OpenLess AX focus check"),
                "only read the owned test page"
            );
            let text = super::super::read_watched_field(element.0).expect("fixture field text");
            assert!(
                text.contains("openless-ax-focus-fixture"),
                "focus must be the fixture textarea"
            );
            eprintln!(
                "[ax-live-check] focused fixture confirmed; chars={}",
                text.chars().count()
            );
        }
    }
}
