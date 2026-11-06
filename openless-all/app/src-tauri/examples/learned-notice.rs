//! Manual macOS integration fixture for the real learned-notice UI and Core undo.
//! It uses isolated stores, a deterministic local extractor and no microphone.
//! Compile with `cargo test --no-run --example learned-notice --features native-learned-notice-fixture`.
#![allow(dead_code, unexpected_cfgs)]

#[cfg(target_os = "macos")]
#[path = "../src/desktop_resources.rs"]
mod desktop_resources;
#[cfg(target_os = "macos")]
fn show_main_window<R: tauri::Runtime>(_: &tauri::AppHandle<R>) {
    unreachable!()
}

#[cfg(target_os = "macos")]
mod fixture {
    use super::desktop_resources;
    use core::ports::{EditObservationAdapter, EditObservationSink, HostAction, HostActions};
    use core::{BackendEventKind, CredentialStore};
    use openless_core as core;
    use std::{
        path::PathBuf,
        sync::{Arc, Mutex, OnceLock},
        time::{Duration, Instant},
    };
    use tauri::{Emitter, Manager};

    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    fn record(stage: &str, details: serde_json::Value) {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(ROOT.get().unwrap().join("native-learning.jsonl"))
            .unwrap();
        writeln!(file, "{}", serde_json::json!({"stage":stage,"at":chrono::Utc::now().to_rfc3339(),"details":details})).unwrap();
    }

    #[derive(Default)]
    struct Observation(Mutex<Option<Arc<dyn EditObservationSink>>>);
    impl EditObservationAdapter for Observation {
        fn arm(
            &self,
            _: String,
            sink: Arc<dyn EditObservationSink>,
        ) -> Result<(), core::BackendError> {
            *self.0.lock().unwrap() = Some(sink);
            Ok(())
        }
        fn disarm(&self) {
            self.0.lock().unwrap().take();
        }
    }
    struct Host;
    impl HostActions for Host {
        fn request(&self, _: HostAction) -> Result<(), core::BackendError> {
            Ok(())
        }
    }

    fn front_pid() -> i32 {
        unsafe {
            use objc2::msg_send;
            let workspace: *mut objc2::runtime::AnyObject =
                msg_send![objc2::class!(NSWorkspace), sharedWorkspace];
            let app: *mut objc2::runtime::AnyObject = msg_send![workspace, frontmostApplication];
            if app.is_null() {
                0
            } else {
                msg_send![app, processIdentifier]
            }
        }
    }

    #[tauri::command]
    fn get_startup_snapshot() -> serde_json::Value {
        serde_json::json!({"contractVersion":"2.0.0","backend":{"running":true}})
    }
    #[tauri::command]
    fn get_capsule_auxiliary_snapshot(
        window: tauri::WebviewWindow,
        backend: tauri::State<Arc<core::OpenLessBackend>>,
    ) -> serde_json::Value {
        let records = if window.label() == "capsule" {
            backend.pending_auto_learned()
        } else {
            Vec::new()
        };
        serde_json::json!({"suggestions":records,"fallback":null})
    }
    #[tauri::command]
    fn report_auto_learned_notice_rendered(
        backend: tauri::State<Arc<core::OpenLessBackend>>,
        rule_ids: Vec<String>,
    ) {
        let pending = backend.pending_auto_learned();
        assert!(pending.iter().any(|r| rule_ids.contains(&r.rule_id)));
        record(
            "painted",
            serde_json::json!({"rule_ids":rule_ids,"front_pid":front_pid()}),
        );
    }
    #[tauri::command]
    fn set_capsule_transcript_visible(visible: bool) {
        let _ = visible;
    }
    #[tauri::command]
    fn undo_auto_learned(backend: tauri::State<Arc<core::OpenLessBackend>>, id: String) -> bool {
        let undone = backend.undo_auto_learned(&id).unwrap();
        let entries = backend.list_vocabulary().unwrap();
        let rules = backend.list_correction_rules().unwrap();
        record(
            "undo",
            serde_json::json!({"ok":undone,"entries":entries.len(),"rules":rules.len(),"front_pid":front_pid()}),
        );
        assert!(undone && entries.is_empty() && rules.is_empty());
        undone
    }
    #[tauri::command]
    async fn fixture_start(
        app: tauri::AppHandle,
        backend: tauri::State<'_, Arc<core::OpenLessBackend>>,
        observer: tauri::State<'_, Arc<Observation>>,
    ) -> Result<(), String> {
        app.get_webview_window("main")
            .unwrap()
            .hide()
            .map_err(|e| e.to_string())?;
        backend.start().await.map_err(|e| e.to_string())?;
        backend.start_dictation().await.map_err(|e| e.to_string())?;
        backend.stop_dictation().await.map_err(|e| e.to_string())?;
        let sink = observer
            .0
            .lock()
            .unwrap()
            .take()
            .expect("Core armed its observation sink");
        let original = "我们用扣得克斯重构代码。";
        let edited = "我们用Codex重构代码。";
        let now = Instant::now();
        let mut tracker = core::host_document::EditTracker::new(
            original.into(),
            "isolated-native-fixture".into(),
            sink.tracker_config(),
            now,
        );
        use core::host_document::{Outcome, TrackerEvent};
        tracker.on_event(TrackerEvent::Snapshot {
            text: original.into(),
            at: now,
        });
        tracker.on_event(TrackerEvent::Snapshot {
            text: edited.into(),
            at: now + Duration::from_secs(1),
        });
        let Outcome::Settled(settlement) = tracker.on_event(TrackerEvent::Tick {
            at: now + Duration::from_secs(16),
        }) else {
            panic!("tracker did not settle")
        };
        assert!(sink.settled(&settlement));
        record(
            "settled",
            serde_json::json!({"original":original,"edited":edited}),
        );
        Ok(())
    }
    #[tauri::command]
    fn fixture_finish(app: tauri::AppHandle) {
        app.exit(0);
    }

    fn local_extractor() -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(15)))
                .unwrap();
            let mut request = Vec::new();
            let mut buf = [0; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                request.extend_from_slice(&buf[..n]);
                if let Some(end) = request.windows(4).position(|v| v == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..end]);
                    let length: usize = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse().unwrap())
                        })
                        .unwrap();
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            assert!(String::from_utf8_lossy(&request).contains("should_learn"));
            record(
                "extracting",
                serde_json::json!({"transport":"local mock","delay_seconds":6}),
            );
            // Leave enough time to return focus to the external test input.
            std::thread::sleep(Duration::from_secs(6));
            let answer = serde_json::json!({"should_learn":true,"wrong_phrase":"扣得克斯","correct_term":"Codex","reason":"测试产品名"});
            let body = serde_json::json!({"choices":[{"message":{"content":answer.to_string()}}]})
                .to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        });
        format!("http://{address}/v1")
    }

    pub fn run() {
        let root = std::env::current_exe()
            .unwrap()
            .ancestors()
            .nth(4)
            .unwrap()
            .to_path_buf();
        assert!(
            root.join("allow-isolated-learning-fixture").exists(),
            "fixture marker missing"
        );
        ROOT.set(root.clone()).unwrap();
        let data_dir = root.join(format!("isolated-stores-{}", std::process::id()));
        let observer = Arc::new(Observation::default());
        let credentials = Arc::new(core::InMemoryCredentialStore::default());
        let endpoint = local_extractor();
        tauri::async_runtime::block_on(async {
            for (account, value) in [
                (core::credentials::LLM_API_KEY_ACCOUNT, "fixture-key"),
                (core::credentials::LLM_ENDPOINT_ACCOUNT, endpoint.as_str()),
            ] {
                credentials
                    .write(
                        core::CredentialKey::new(
                            core::CredentialNamespace::Llm,
                            Some("ark".into()),
                            account,
                        )
                        .unwrap(),
                        core::SecretValue::new(value),
                    )
                    .await
                    .unwrap();
            }
        });
        let mut preferences = core::UserPreferences::default();
        preferences.use_system_proxy = false;
        preferences.vocabulary_learning_enabled = true;
        preferences.vocabulary_learning_settings.auto_learn = true;
        preferences.vocabulary_learning_settings.suggestion_seconds = 5;
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::write(
            data_dir.join("preferences.json"),
            serde_json::to_vec(&preferences).unwrap(),
        )
        .unwrap();
        let mut services = core::domains::BackendServices::unsupported();
        services.edit_observation = observer.clone();
        let backend = Arc::new(
            core::OpenLessBackend::new(
                core::BackendConfig {
                    data_dir: data_dir.clone(),
                    ..Default::default()
                },
                core::BackendDependencies {
                    host_actions: Arc::new(Host),
                    credential_store: credentials,
                    services,
                    task_spawner: Arc::new(core::TokioTaskSpawner),
                    dictation_engine: Arc::new(core::testing::FixtureDictationEngine::successful(
                        "我们用扣得克斯重构代码。",
                        "我们用扣得克斯重构代码。",
                    )),
                    text_inserter: Arc::new(core::testing::FixtureTextInserter::with_outcome(
                        core::InsertOutcome::Inserted,
                    )),
                    ..core::BackendDependencies::unsupported()
                },
            )
            .unwrap(),
        );
        let mut events = backend.subscribe();
        let mut context = tauri::generate_context!();
        context.config_mut().identifier = "com.openless.learned-notice-fixture".into();
        for window in &mut context.config_mut().app.windows {
            if window.label == "main" {
                window.title = "OpenLess 学词显示隔离验证".into();
                window.url = tauri::WebviewUrl::App("index.html?window=capsule".into());
                window.width = 560.;
                window.height = 170.;
                window.min_width = None;
                window.min_height = None;
                window.visible = true;
            }
        }
        desktop_resources::configure(&mut context, false);
        let backend_for_events = backend.clone();
        let app=tauri::Builder::default().plugin(tauri_nspanel::init()).manage(backend).manage(observer)
        .invoke_handler(tauri::generate_handler![get_startup_snapshot,get_capsule_auxiliary_snapshot,report_auto_learned_notice_rendered,set_capsule_transcript_visible,undo_auto_learned,fixture_start,fixture_finish])
        .setup(move |app| {
            desktop_resources::ensure_card_window(app.handle()).unwrap();
            let capsule=app.get_webview_window("capsule").unwrap();
            capsule.set_size(tauri::LogicalSize::new(320.,108.)).unwrap();
            capsule.set_position(tauri::LogicalPosition::new(240.,240.)).unwrap();
            capsule.set_ignore_cursor_events(false).unwrap();capsule.hide().unwrap();
            app.get_webview_window("main").unwrap().eval(r#"addEventListener('DOMContentLoaded',()=>{const d=document.createElement('div');d.style='position:fixed;inset:10px;z-index:99999;background:white;color:black;padding:15px';d.innerHTML='<p>隔离验证：模拟识别和模型；真实词库写入、通知和撤销。个人数据不参与。</p><button id="native-test-start">开始验证</button> <button id="native-test-finish">结束验证</button>';document.body.append(d);d.querySelector('#native-test-start').onclick=()=>{window.__TAURI_INTERNALS__.invoke('fixture_start').catch(e=>{d.textContent=String(e)})};d.querySelector('#native-test-finish').onclick=()=>window.__TAURI_INTERNALS__.invoke('fixture_finish');});"#).unwrap();
            let handle=app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Ok(event)=events.recv().await {
                    if !matches!(event.kind,BackendEventKind::AutoLearned(_)) {continue;}
                    let pending=backend_for_events.pending_auto_learned();
                    let main=handle.clone();
                    if pending.is_empty() {
                        let _=handle.emit_to("capsule","vocab:suggested",pending);
                        handle.run_on_main_thread(move || {
                            main.get_webview_window("capsule").unwrap().hide().unwrap();
                            record("dismissed",serde_json::json!({"front_pid":front_pid()}));
                            main.get_webview_window("main").unwrap().show().unwrap();
                        }).unwrap();
                        continue;
                    }
                    assert_eq!(backend_for_events.list_vocabulary().unwrap().len(),1);
                    assert_eq!(backend_for_events.list_correction_rules().unwrap().len(),1);
                    record("learned",serde_json::json!({"records":pending,"data_dir":data_dir}));
                    handle.run_on_main_thread(move || {
                        let window=main.get_webview_window("capsule").unwrap();let before=front_pid();
                        desktop_resources::show_capsule_panel(&window).unwrap();
                        record("presented",serde_json::json!({"front_before":before,"front_after":front_pid(),"visible":window.is_visible().unwrap()}));
                    }).unwrap();
                    handle.emit_to("capsule","vocab:suggested",pending).unwrap();
                }
            });
            record("ready",serde_json::json!({"personal_data":false}));
            Ok(())
        }).build(context).unwrap();
        app.run(|_, _| {});
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    fixture::run();
}
