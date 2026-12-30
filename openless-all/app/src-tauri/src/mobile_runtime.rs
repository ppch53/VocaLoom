//! Minimal Tauri mobile runtime — single main window, no tray/hotkey/updater.

use std::sync::Arc;

use tauri::{AppHandle, Manager, RunEvent};

use crate::coordinator::Coordinator;

pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init());
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let builder = builder.plugin(tauri_plugin_fs::init());

    // Coordinator is created inside setup (after Android storage roots are ready).
    // Managing state in setup is supported by Tauri 2 and avoids constructing
    // PreferencesStore against /data/local/tmp before JNI Context exists.
    builder
        .setup(|app| {
            #[cfg(target_os = "android")]
            {
                if let Err(error) = crate::persistence::init_android_storage_roots() {
                    eprintln!("[android-storage] ERROR init failed: {error:#}");
                }
            }

            crate::init_file_logger();
            log::info!("=== OpenLess mobile 启动 ===");
            initialize_android_ndk_context_for_audio();

            if let Some(main) = app.get_webview_window("main") {
                let _ = main.show();
            }
            if let Some(qa) = app.get_webview_window("qa") {
                let _ = qa.hide();
            }

            // IME / RuntimeService may already have started Core without a
            // WebView. Reuse that Coordinator so Tauri managed state and the
            // JNI backend stay the same instance. Android startup is
            // serialized with the headless path so a launcher cold-start
            // cannot create a second Coordinator while Application is still
            // inside core_backend.start().
            #[cfg(target_os = "android")]
            let coordinator = start_android_core_runtime()
                .map_err(|error| -> Box<dyn std::error::Error> { error.into() })?;
            #[cfg(not(target_os = "android"))]
            let coordinator = Arc::new(Coordinator::new());
            app.manage(coordinator.clone());
            let core_backend = coordinator.backend();
            app.manage(Arc::clone(&core_backend));
            coordinator.tauri_host().bind(app.handle().clone());
            // Mirrors run_desktop(): without this, cloud-sync restore's runtime_effects()
            // stays unbound forever and every restore fails with `sync_documents_unsupported`
            // before it ever inspects a document (NativeLease::preflight()).
            coordinator.bind_restore_runtime_effects()?;
            if !core_backend.snapshot().running {
                let startup = tauri::async_runtime::block_on(core_backend.start())?;
                if !startup.backend.running {
                    return Err("OpenLess Core did not reach the running state".into());
                }
            }
            crate::tauri_events::start(app.handle().clone(), Arc::clone(&core_backend));
            #[cfg(target_os = "android")]
            {
                crate::android::register_android_backend(core_backend);
                crate::android::register_android_coordinator(coordinator.clone());
                crate::android::register_android_app_handle(app.handle().clone());
                coordinator.apply_android_overlay_on_startup();
            }
            Ok(())
        })
        .invoke_handler(crate::app_invoke_handler_mobile!())
        .build(tauri::generate_context!())
        .expect("error while building tauri mobile application")
        .run(|app, event| match event {
            // Tao's Android backend treats "window destroyed" as "the whole
            // app should exit" and calls std::process::exit() once this
            // event isn't prevented (tauri-runtime-wry's on Destroyed
            // handler, then tao::platform_impl::android exiting on
            // ControlFlow::Exit). That exit() runs process-wide C++ static
            // destructors (libhwui/libminikin included) while the
            // Kotlin-side OpenLessImeService is still live in this same
            // process, which produced repeated "destroyed mutex" native
            // aborts unrelated to any Activity visibility. The backend must
            // outlive this window, so always prevent the exit here.
            RunEvent::ExitRequested { api, .. } => {
                api.prevent_exit();
            }
            RunEvent::Exit => {
                // With ExitRequested now always prevented above, reaching
                // this point at all means something forced the exit despite
                // that (or a future code path calls AppHandle::exit()/
                // restart() directly) — worth recording as its own distinct
                // restart-cause bucket, separate from an OS-level process
                // kill, since it means Tauri itself decided to tear down.
                #[cfg(target_os = "android")]
                {
                    let _ = crate::android::jni::android::with_android_env(|env, context| {
                        crate::android::jni::android::start_service_action(
                            env,
                            context,
                            "com.openless.app.OpenLessRuntimeService",
                            "com.openless.app.action.RUNTIME_EXITED",
                        )
                    });
                }
                if let Some(coordinator) = app.try_state::<Arc<Coordinator>>() {
                    coordinator.stop_hotkey_listener();
                    let backend = coordinator.backend();
                    tauri::async_runtime::spawn(async move {
                        let _ = backend.shutdown().await;
                    });
                }
            }
            _ => {}
        });
}

/// Serializes headless Core start and Tauri `setup()` so both reuse one
/// Coordinator / OpenLessBackend. The lock is module-scoped: a function-local
/// mutex would not stop `run()` from constructing a second instance.
#[cfg(target_os = "android")]
static ANDROID_CORE_START_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Starts the shared Core backend from Application / RuntimeService without
/// creating or focusing a Tauri WebView Activity. Settings UI still launches
/// `OpenLessBackendWarmupActivity` only when the user opens the app.
#[cfg(target_os = "android")]
pub fn ensure_android_core_started() -> Result<(), String> {
    start_android_core_runtime().map(|_| ())
}

/// Shared Android Core startup used by both the headless JNI entry and
/// `mobile_runtime::run()`. Registers the Coordinator before `start()` so a
/// concurrent caller waiting on the same lock reuses this instance.
#[cfg(target_os = "android")]
fn start_android_core_runtime() -> Result<Arc<Coordinator>, String> {
    let _guard = ANDROID_CORE_START_LOCK
        .lock()
        .map_err(|_| "android core start lock poisoned".to_string())?;

    if let Some(coordinator) = crate::android::native_bridge::registered_android_coordinator() {
        let core_backend = coordinator.backend();
        if !core_backend.snapshot().running {
            let startup = tauri::async_runtime::block_on(core_backend.start())
                .map_err(|error| format!("core start: {error}"))?;
            if !startup.backend.running {
                return Err("OpenLess Core did not reach the running state".into());
            }
        }
        return Ok(coordinator);
    }

    crate::persistence::init_android_storage_roots()
        .map_err(|error| format!("android storage roots: {error:#}"))?;
    crate::init_file_logger();
    initialize_android_ndk_context_for_audio();

    let coordinator = Arc::new(Coordinator::new());
    let core_backend = coordinator.backend();
    crate::android::register_android_backend(Arc::clone(&core_backend));
    crate::android::register_android_coordinator(Arc::clone(&coordinator));
    if !core_backend.snapshot().running {
        let startup = tauri::async_runtime::block_on(core_backend.start())
            .map_err(|error| format!("core start: {error}"))?;
        if !startup.backend.running {
            return Err("OpenLess Core did not reach the running state".into());
        }
    }
    log::info!("[android] Core backend started without Tauri WebView");
    Ok(coordinator)
}

#[allow(dead_code)]
pub(crate) fn show_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.set_focus();
    }
}

#[cfg(target_os = "android")]
fn initialize_android_ndk_context_for_audio() {
    static INIT: std::sync::Once = std::sync::Once::new();

    INIT.call_once(|| {
        if let Some(context) = tao::platform::android::prelude::main_android_context() {
            let result = std::panic::catch_unwind(|| unsafe {
                ndk_context::initialize_android_context(context.java_vm, context.context_jobject);
            });
            if result.is_ok() {
                log::info!("[android] initialized ndk-context for audio backend");
            } else {
                log::warn!("[android] ndk-context was already initialized or rejected initialization");
            }
            return;
        }

        // Headless IME start has no Tao Activity. Keep a process-lifetime
        // GlobalRef so cpal can still open the default input device.
        match crate::android::jni::android::initialize_ndk_context_from_registered() {
            Ok(()) => log::info!("[android] initialized ndk-context from registered Context"),
            Err(error) => {
                log::warn!("[android] tao Android context unavailable; audio backend may fail: {error}")
            }
        }
    });
}

#[cfg(not(target_os = "android"))]
fn initialize_android_ndk_context_for_audio() {}
