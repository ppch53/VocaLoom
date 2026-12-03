#[cfg(target_os = "android")]
use jni::{
    objects::{JClass, JString, JValue},
    sys::{jboolean, jint, jlong},
    JNIEnv,
};
use openless_core::{
    host_document::{DiscardReason, EditTracker, Outcome, Settlement, TrackerEvent},
    EditObservationSink,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const MIN_ANCHOR_TIMEOUT: Duration = Duration::from_secs(2);
type Sink = Arc<dyn EditObservationSink>;

struct Observation {
    generation: u64,
    tracker: EditTracker,
    sink: Sink,
    started: Instant,
    lifetime: Duration,
    bound_window: Option<String>,
}

impl Observation {
    fn new(generation: u64, text: String, sink: Sink, now: Instant) -> Self {
        let mut config = sink.tracker_config().normalized();
        config.anchor_timeout = config.anchor_timeout.max(MIN_ANCHOR_TIMEOUT);
        config.require_exact_anchor = true;
        Self {
            generation,
            lifetime: config.window,
            tracker: EditTracker::new(text, generation.to_string(), config, now),
            sink,
            started: now,
            bound_window: None,
        }
    }
}

struct WindowWatch {
    identity: String,
    generation: u64,
    deadline: Instant,
    // A send or focus boundary ends text observation. Keep the window's sinks
    // until it closes so a Decision still in flight cannot repopulate its terms.
    sinks: Vec<(Instant, Sink)>,
}

impl WindowWatch {
    fn close(self) {
        for (_, sink) in self.sinks {
            sink.window_closed();
        }
    }
}

enum Resolution {
    Settled(Box<Settlement>),
    Discarded(Option<DiscardReason>),
}

struct Terminal {
    generation: u64,
    sink: Sink,
    resolution: Resolution,
}

impl Terminal {
    fn deliver(self) {
        match self.resolution {
            Resolution::Settled(settlement) => {
                log::debug!(
                    "[android-edit-observation] settled trigger={} changed={}",
                    settlement.trigger.as_str(),
                    settlement.modification.changed,
                );
                self.sink.settled(&settlement);
            }
            Resolution::Discarded(reason) => {
                log::debug!(
                    "[android-edit-observation] discarded reason={}",
                    reason.map_or("disarmed", DiscardReason::as_str),
                );
                self.sink.discarded();
            }
        }
    }
}

enum Transition {
    Inactive,
    Tracking,
    Terminal(Terminal),
}

enum Boundary {
    FocusLost,
    WindowClosed,
    DiscardWindow,
}

#[derive(Default)]
struct WatchState {
    active: Option<Observation>,
    window: Option<WindowWatch>,
}

impl WatchState {
    fn apply(&mut self, generation: u64, event: TrackerEvent) -> Transition {
        let Some(active) = self.active.as_mut().filter(|o| o.generation == generation) else {
            return Transition::Inactive;
        };
        let resolution = match active.tracker.on_event(event) {
            Outcome::Tracking => return Transition::Tracking,
            Outcome::Settled(settlement) => Resolution::Settled(settlement),
            Outcome::Discarded(reason) => Resolution::Discarded(Some(reason)),
        };
        let active = self.active.take().expect("matched the active observation");
        Transition::Terminal(Terminal {
            generation,
            sink: active.sink,
            resolution,
        })
    }

    fn discard(&mut self, generation: u64) -> Option<Terminal> {
        self.active
            .as_ref()
            .filter(|o| o.generation == generation)?;
        self.active.take().map(|active| Terminal {
            generation,
            sink: active.sink,
            resolution: Resolution::Discarded(None),
        })
    }

    fn bind(
        &mut self,
        generation: u64,
        identity: String,
        app_fallback: &str,
        now: Instant,
    ) -> (bool, Option<WindowWatch>) {
        let Some(active) = self.active.as_mut().filter(|o| o.generation == generation) else {
            return (false, None);
        };
        if active
            .sink
            .learning_window_key()
            .is_some_and(|key| key != identity && key != app_fallback)
        {
            return (false, None);
        }
        if let Some(bound) = active.bound_window.as_deref() {
            return (bound == identity, None);
        }
        active.bound_window = Some(identity.clone());
        let closed = if self
            .window
            .as_ref()
            .is_some_and(|window| window.identity != identity)
        {
            self.window.take()
        } else {
            None
        };
        let deadline = active.started + active.lifetime;
        let window = self.window.get_or_insert_with(|| WindowWatch {
            identity,
            generation,
            deadline,
            sinks: Vec::new(),
        });
        window.generation = generation;
        window.deadline = deadline;
        window.sinks.retain(|(until, _)| *until > now);
        window.sinks.push((deadline, Arc::clone(&active.sink)));
        (true, closed)
    }

    fn take_window(&mut self, generation: u64) -> Option<WindowWatch> {
        self.window
            .as_ref()
            .filter(|window| window.generation == generation)?;
        self.window.take()
    }

    fn boundary(
        &mut self,
        generation: u64,
        kind: Boundary,
        at: Instant,
    ) -> (Transition, Option<WindowWatch>) {
        match kind {
            Boundary::FocusLost => (
                self.apply(generation, TrackerEvent::Identity { changed: true, at }),
                None,
            ),
            Boundary::WindowClosed => (
                self.apply(generation, TrackerEvent::Identity { changed: true, at }),
                self.take_window(generation),
            ),
            Boundary::DiscardWindow => (
                self.discard(generation)
                    .map_or(Transition::Inactive, Transition::Terminal),
                self.take_window(generation),
            ),
        }
    }
}

#[cfg(target_os = "android")]
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};

#[cfg(target_os = "android")]
static OBSERVATION: Mutex<WatchState> = Mutex::new(WatchState {
    active: None,
    window: None,
});
#[cfg(target_os = "android")]
static NEXT: AtomicU64 = AtomicU64::new(1);

#[cfg(target_os = "android")]
fn notify(generation: u64, method: &str) -> Result<(), String> {
    super::jni::android::with_android_env(|env, context| {
        let class = super::jni::android::load_context_class(
            env,
            context,
            "com.openless.app.OpenLessAccessibilityService",
        )?;
        env.call_static_method(class, method, "(J)V", &[JValue::Long(generation as i64)])
            .map_err(|e| e.to_string())?;
        Ok(())
    })
}

#[cfg(target_os = "android")]
fn finish(terminal: Terminal) {
    let _ = notify(terminal.generation, "disarmVocabularyObservation");
    terminal.deliver();
}

#[cfg(target_os = "android")]
fn transition(result: Transition) -> (bool, bool) {
    match result {
        Transition::Inactive => (false, false),
        Transition::Tracking => (true, true),
        Transition::Terminal(terminal) => {
            finish(terminal);
            (true, false)
        }
    }
}

#[cfg(target_os = "android")]
fn update(generation: u64, event: TrackerEvent) -> (bool, bool) {
    let result = OBSERVATION.lock().map_or(Transition::Inactive, |mut slot| {
        slot.apply(generation, event)
    });
    transition(result)
}

#[cfg(target_os = "android")]
pub fn arm_settlements(text: String, sink: Sink) -> Option<u64> {
    if text.trim().is_empty() {
        return None;
    }
    let generation = NEXT.fetch_add(1, Ordering::AcqRel);
    let previous = OBSERVATION.lock().ok()?.active.replace(Observation::new(
        generation,
        text,
        sink,
        Instant::now(),
    ));
    if let Some(previous) = previous {
        finish(Terminal {
            generation: previous.generation,
            sink: previous.sink,
            resolution: Resolution::Discarded(None),
        });
    }
    if notify(generation, "armVocabularyObservation").is_err() {
        disarm(generation);
        return None;
    }
    // The accessibility process can disconnect or miss a callback. Use the
    // same tracker clock to expire an inactive editor or its metadata lease.
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let now = Instant::now();
            let (result, closed, watching) = {
                let Ok(mut slot) = OBSERVATION.lock() else {
                    break;
                };
                let result = slot.apply(generation, TrackerEvent::Tick { at: now });
                let expired = slot.window.as_ref().is_some_and(|window| {
                    window.generation == generation && now >= window.deadline
                });
                let closed = if expired {
                    slot.take_window(generation)
                } else {
                    None
                };
                let watching = slot
                    .window
                    .as_ref()
                    .is_some_and(|window| window.generation == generation);
                (result, closed, watching)
            };
            let (_, tracking) = transition(result);
            if let Some(closed) = closed {
                closed.close();
            }
            if !tracking && !watching {
                break;
            }
        }
    });
    Some(generation)
}

#[cfg(target_os = "android")]
pub fn before_dictation(generation: u64) -> bool {
    update(
        generation,
        TrackerEvent::NextDictation { at: Instant::now() },
    )
    .0
}

#[cfg(target_os = "android")]
pub fn disarm(generation: u64) {
    let terminal = OBSERVATION
        .lock()
        .ok()
        .and_then(|mut slot| slot.discard(generation));
    if let Some(terminal) = terminal {
        finish(terminal);
    }
}

#[cfg(target_os = "android")]
fn observation_remaining(generation: u64) -> Duration {
    OBSERVATION
        .lock()
        .ok()
        .and_then(|slot| {
            slot.active
                .as_ref()
                .filter(|observation| observation.generation == generation)
                .map(|observation| {
                    observation
                        .lifetime
                        .saturating_sub(observation.started.elapsed())
                })
        })
        .unwrap_or_default()
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_openless_app_OpenLessNative_nativeCurrentVocabularyObservation(
    _: JNIEnv,
    _: JClass,
) -> jlong {
    OBSERVATION
        .lock()
        .ok()
        .and_then(|slot| {
            slot.active
                .as_ref()
                .map(|observation| observation.generation as jlong)
        })
        .unwrap_or(0)
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_openless_app_OpenLessNative_nativeStopVocabularyObservation(
    _: JNIEnv,
    _: JClass,
    generation: jlong,
) {
    disarm(generation as u64);
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_openless_app_OpenLessNative_nativeVocabularyObservationActive(
    _: JNIEnv,
    _: JClass,
    generation: jlong,
) -> jboolean {
    (!observation_remaining(generation as u64).is_zero()) as jboolean
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_openless_app_OpenLessNative_nativeVocabularyObservationRemainingMs(
    _: JNIEnv,
    _: JClass,
    generation: jlong,
) -> jlong {
    observation_remaining(generation as u64).as_millis() as jlong
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_openless_app_OpenLessNative_nativeVocabularyObservationAnchored(
    _: JNIEnv,
    _: JClass,
    generation: jlong,
) -> jboolean {
    OBSERVATION.lock().ok().is_some_and(|slot| {
        slot.active.as_ref().is_some_and(|observation| {
            observation.generation == generation as u64 && observation.tracker.is_anchored()
        })
    }) as jboolean
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_openless_app_OpenLessNative_nativeBindVocabularyWindow(
    mut env: JNIEnv,
    _: JClass,
    generation: jlong,
    package_name: JString,
    window_identity: JString,
) -> jboolean {
    let Ok(package_name) = env.get_string(&package_name).map(String::from) else {
        return 0;
    };
    let Ok(window_identity) = env.get_string(&window_identity).map(String::from) else {
        return 0;
    };
    let identity = crate::core_adapters::android_window_key(&package_name, &window_identity);
    let fallback = crate::core_adapters::android_window_key(&package_name, "");
    let (bound, closed) = OBSERVATION.lock().map_or((false, None), |mut slot| {
        slot.bind(generation as u64, identity, &fallback, Instant::now())
    });
    if let Some(closed) = closed {
        closed.close();
    }
    bound as jboolean
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_openless_app_OpenLessNative_nativeVocabularyObservationBoundary(
    _: JNIEnv,
    _: JClass,
    generation: jlong,
    kind: jint,
) {
    let generation = generation as u64;
    let kind = match kind {
        1 => Boundary::FocusLost,
        2 => Boundary::WindowClosed,
        3 => Boundary::DiscardWindow,
        _ => return,
    };
    let (result, closed) = {
        let Ok(mut slot) = OBSERVATION.lock() else {
            return;
        };
        slot.boundary(generation, kind, Instant::now())
    };
    transition(result);
    if let Some(closed) = closed {
        closed.close();
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_openless_app_OpenLessNative_nativeObserveVocabularyText(
    mut env: JNIEnv,
    _: JClass,
    generation: jlong,
    text: JString,
) -> jboolean {
    let Ok(text) = env.get_string(&text) else {
        return 0;
    };
    update(
        generation as u64,
        TrackerEvent::Snapshot {
            text: text.into(),
            at: Instant::now(),
        },
    )
    .1 as jboolean
}

#[cfg(target_os = "android")]
pub fn show_suggestions(suggestions: &[crate::types::PendingCorrection]) {
    let Ok(json) = serde_json::to_string(suggestions) else {
        return;
    };
    let _ = super::jni::android::with_android_env(|env, context| {
        let class = super::jni::android::load_context_class(
            env,
            context,
            "com.openless.app.OpenLessAccessibilityService",
        )?;
        let json = env.new_string(json).map_err(|e| e.to_string())?;
        env.call_static_method(
            class,
            "showVocabularySuggestions",
            "(Ljava/lang/String;)V",
            &[JValue::Object(json.as_ref())],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use openless_core::host_document::{EditPair, Trigger};
    use std::sync::Mutex;

    const GENERATION: u64 = 7;
    const ORIGINAL: &str = "我们昨天一起测试了福卡鲁姆，大家都说这款语音键盘很顺手。";
    const EDITED: &str = "我们昨天一起测试了VocaLoom，大家都说这款语音键盘很顺手。";

    #[derive(Debug, PartialEq, Eq)]
    enum Call {
        Settled(Trigger, String, String),
        Discarded,
        Closed,
    }

    #[derive(Default)]
    struct Recorder(Mutex<Vec<Call>>);

    impl EditObservationSink for Recorder {
        fn publish(&self, _: EditPair) -> bool {
            panic!("Android must use the semantic tracker")
        }

        fn settled(&self, settlement: &Settlement) -> bool {
            self.0.lock().unwrap().push(Call::Settled(
                settlement.trigger,
                settlement.original_full.clone(),
                settlement.edited_full.clone(),
            ));
            true
        }

        fn discarded(&self) {
            self.0.lock().unwrap().push(Call::Discarded);
        }

        fn learning_window_key(&self) -> Option<&str> {
            Some("window-key")
        }

        fn window_closed(&self) {
            self.0.lock().unwrap().push(Call::Closed);
        }
    }

    fn watch() -> (WatchState, Arc<Recorder>, Instant) {
        let now = Instant::now();
        let sink = Arc::new(Recorder::default());
        let mut slot = WatchState {
            active: Some(Observation::new(
                GENERATION,
                ORIGINAL.into(),
                sink.clone(),
                now,
            )),
            window: None,
        };
        let (bound, closed) = slot.bind(GENERATION, "window-key".into(), "app-fallback", now);
        assert!(bound && closed.is_none());
        (slot, sink, now)
    }

    fn snapshot(slot: &mut WatchState, text: &str, at: Instant) -> Transition {
        slot.apply(
            GENERATION,
            TrackerEvent::Snapshot {
                text: text.into(),
                at,
            },
        )
    }

    fn settle(result: Transition) {
        let Transition::Terminal(terminal) = result else {
            panic!("expected a terminal outcome")
        };
        assert_eq!(terminal.generation, GENERATION);
        terminal.deliver();
    }

    #[test]
    fn send_focus_loss_and_next_dictation_settle_the_latest_committed_edit_once() {
        for trigger in [
            Trigger::ClearInputBox,
            Trigger::SwitchInputBox,
            Trigger::NextDictation,
        ] {
            let (mut slot, sink, now) = watch();
            assert!(matches!(
                snapshot(&mut slot, ORIGINAL, now),
                Transition::Tracking
            ));
            assert!(matches!(
                snapshot(&mut slot, EDITED, now + Duration::from_secs(1)),
                Transition::Tracking
            ));
            assert!(sink.0.lock().unwrap().is_empty());
            let at = now + Duration::from_secs(2);
            let result = match trigger {
                Trigger::ClearInputBox => snapshot(&mut slot, "", at),
                Trigger::SwitchInputBox => slot.boundary(GENERATION, Boundary::FocusLost, at).0,
                Trigger::NextDictation => {
                    slot.apply(GENERATION, TrackerEvent::NextDictation { at })
                }
            };
            settle(result);
            assert!(matches!(snapshot(&mut slot, "", at), Transition::Inactive));
            assert_eq!(
                *sink.0.lock().unwrap(),
                [Call::Settled(trigger, ORIGINAL.into(), EDITED.into())]
            );
        }
    }

    #[test]
    fn a_large_rewrite_and_a_missing_ime_commit_are_discarded() {
        for anchor in [true, false] {
            let (mut slot, sink, now) = watch();
            if anchor {
                assert!(matches!(
                    snapshot(&mut slot, ORIGINAL, now),
                    Transition::Tracking
                ));
            }
            assert!(matches!(
                snapshot(&mut slot, "另一段完全无关的原有文字", now),
                Transition::Tracking
            ));
            let at = now + MIN_ANCHOR_TIMEOUT;
            let result = if anchor {
                slot.apply(GENERATION, TrackerEvent::NextDictation { at })
            } else {
                slot.apply(GENERATION, TrackerEvent::Tick { at })
            };
            let Transition::Terminal(ref terminal) = result else {
                panic!("expected a discard")
            };
            let expected = if anchor {
                DiscardReason::LargeModification
            } else {
                DiscardReason::NotAnchored
            };
            assert!(
                matches!(terminal.resolution, Resolution::Discarded(Some(reason)) if reason == expected)
            );
            settle(result);
            assert_eq!(*sink.0.lock().unwrap(), [Call::Discarded]);
        }
    }

    #[test]
    fn switching_windows_settles_and_notifies_the_sink_of_the_closed_window() {
        let (mut slot, sink, now) = watch();
        snapshot(&mut slot, ORIGINAL, now);
        snapshot(&mut slot, EDITED, now);
        let (result, closed) = slot.boundary(GENERATION, Boundary::WindowClosed, now);
        settle(result);
        closed.unwrap().close();
        assert_eq!(
            *sink.0.lock().unwrap(),
            [
                Call::Settled(Trigger::SwitchInputBox, ORIGINAL.into(), EDITED.into()),
                Call::Closed,
            ]
        );
    }

    #[test]
    fn a_window_can_close_after_send_ended_the_text_observation() {
        let (mut slot, sink, now) = watch();
        snapshot(&mut slot, ORIGINAL, now);
        snapshot(&mut slot, EDITED, now);
        settle(snapshot(&mut slot, "", now));
        let (result, closed) = slot.boundary(GENERATION, Boundary::WindowClosed, now);
        assert!(matches!(result, Transition::Inactive));
        closed.unwrap().close();
        assert_eq!(
            *sink.0.lock().unwrap(),
            [
                Call::Settled(Trigger::ClearInputBox, ORIGINAL.into(), EDITED.into()),
                Call::Closed,
            ]
        );
    }

    #[test]
    fn privacy_disarm_discards_even_an_edited_field_and_rejects_stale_events() {
        let (mut slot, sink, now) = watch();
        snapshot(&mut slot, ORIGINAL, now);
        snapshot(&mut slot, EDITED, now);
        let (stale, closed) = slot.boundary(GENERATION - 1, Boundary::WindowClosed, now);
        assert!(matches!(stale, Transition::Inactive) && closed.is_none());
        let (result, closed) = slot.boundary(GENERATION, Boundary::DiscardWindow, now);
        settle(result);
        closed.unwrap().close();
        assert_eq!(*sink.0.lock().unwrap(), [Call::Discarded, Call::Closed]);
    }
}
