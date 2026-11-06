//! Opt-in Step 10 replay: real Qwen Metal + real cloud polish + production Core
//! and PipelineDictationEngine. Capture and insertion are isolated file fixtures.
//! Never initializes the app, opens the microphone or touches the OS clipboard.
#![allow(dead_code)]

#[cfg(target_os = "macos")]
#[derive(Clone, Debug, Default)]
pub struct DecodeHints {
    pub vocabulary: Vec<String>,
    pub prompt: Option<String>,
}
#[cfg(target_os = "macos")]
#[path = "../src/asr/local/experimental/qwen_gguf.rs"]
mod qwen_gguf;

#[cfg(target_os = "macos")]
mod bench {
    use super::{qwen_gguf::QwenGguf, DecodeHints};
    use futures_util::future::BoxFuture;
    use openless_core::{self as core, ports::*, CredentialStore};
    use serde_json::json;
    use std::{
        io::Write,
        path::{Path, PathBuf},
        sync::{Arc, Mutex},
        time::Instant,
    };

    #[derive(Default, Clone, serde::Serialize)]
    struct Measures {
        capture_ms: f64,
        capture_stop_ms: f64,
        asr_ms: f64,
        polish_ms: f64,
        first_delta_ms: Option<f64>,
        insert_ms: f64,
        audio_ms: u64,
        partial_writes: usize,
        final_writes: usize,
        copied: usize,
        polish_error: Option<String>,
    }
    type Meter = Arc<Mutex<Measures>>;

    // Canonical WAV reader for fixed 16 kHz mono float/PCM16 fixtures.
    fn read_pcm(path: &Path) -> Result<Vec<u8>, String> {
        let data = std::fs::read(path).map_err(|e| e.to_string())?;
        if data.len() < 12 || &data[..4] != b"RIFF" || &data[8..12] != b"WAVE" {
            return Err("expected RIFF/WAVE".into());
        }
        let mut format = None;
        let mut samples = None;
        let mut offset = 12;
        while offset + 8 <= data.len() {
            let len = u32::from_le_bytes(data[offset + 4..offset + 8].try_into().unwrap()) as usize;
            let start = offset + 8;
            let end = start
                .checked_add(len)
                .filter(|e| *e <= data.len())
                .ok_or("truncated chunk")?;
            let chunk = &data[start..end];
            match &data[offset..offset + 4] {
                b"fmt " if len >= 16 => {
                    let u16_at = |n| u16::from_le_bytes(chunk[n..n + 2].try_into().unwrap());
                    let rate = u32::from_le_bytes(chunk[4..8].try_into().unwrap());
                    if u16_at(2) != 1 || rate != 16_000 {
                        return Err("expected mono 16kHz".into());
                    }
                    format = Some((u16_at(0), u16_at(14)));
                }
                b"data" => samples = Some(chunk),
                _ => (),
            }
            offset = end + (len & 1);
        }
        let samples = samples.ok_or("missing WAV samples")?;
        match format {
            Some((1, 16)) if samples.len() % 2 == 0 => Ok(samples.to_vec()),
            Some((3, 32)) if samples.len() % 4 == 0 => {
                let floats: Vec<f32> = samples
                    .chunks_exact(4)
                    .map(|v| f32::from_le_bytes(v.try_into().unwrap()))
                    .collect();
                if floats.iter().any(|s| !s.is_finite()) {
                    return Err("nonfinite audio".into());
                }
                Ok(core::pcm_f32_to_i16_le(&floats))
            }
            _ => Err("unsupported WAV sample format".into()),
        }
    }

    struct ReplayRecorder {
        current: Arc<Mutex<PathBuf>>,
        meter: Meter,
    }
    struct ReplayRecording(Meter);
    impl ActiveRecording for ReplayRecording {
        fn stop(self: Box<Self>) -> BoxFuture<'static, Result<(), core::BackendError>> {
            Box::pin(async move {
                let started = Instant::now();
                self.0.lock().unwrap().capture_stop_ms = started.elapsed().as_secs_f64() * 1000.;
                Ok(())
            })
        }
    }
    impl AudioRecorder for ReplayRecorder {
        fn start(
            &self,
            _: core::SessionId,
            _: Arc<core::DictationContext>,
            consumer: Arc<dyn AudioConsumer>,
            _: Arc<dyn RecordingProgressSink>,
        ) -> BoxFuture<'static, Result<Box<dyn ActiveRecording>, core::BackendError>> {
            let current = self.current.lock().unwrap().clone();
            let meter = self.meter.clone();
            Box::pin(async move {
                let started = Instant::now();
                let pcm = read_pcm(&current).map_err(failure)?;
                for chunk in pcm.chunks(3_200) {
                    consumer.consume_pcm_chunk(chunk);
                }
                {
                    let mut m = meter.lock().unwrap();
                    m.capture_ms = started.elapsed().as_secs_f64() * 1000.;
                    m.audio_ms = pcm.len() as u64 / 32;
                }
                Ok(Box::new(ReplayRecording(meter)) as Box<dyn ActiveRecording>)
            })
        }
    }

    struct QwenTranscriber {
        model: Arc<Mutex<QwenGguf>>,
        meter: Meter,
    }
    struct QwenSession {
        model: Arc<Mutex<QwenGguf>>,
        meter: Meter,
        pcm: Mutex<Vec<u8>>,
        hints: DecodeHints,
    }
    impl AudioConsumer for QwenSession {
        fn consume_pcm_chunk(&self, pcm: &[u8]) {
            self.pcm.lock().unwrap().extend_from_slice(pcm);
        }
    }
    impl TranscriptionSession for QwenSession {
        fn finish(&self) -> BoxFuture<'static, Result<TranscriptOutput, core::BackendError>> {
            let pcm = std::mem::take(&mut *self.pcm.lock().unwrap());
            let model = self.model.clone();
            let meter = self.meter.clone();
            let hints = self.hints.clone();
            Box::pin(async move {
                let started = Instant::now();
                let samples: Vec<f32> = pcm
                    .chunks_exact(2)
                    .map(|v| i16::from_le_bytes(v.try_into().unwrap()) as f32 / 32768.)
                    .collect();
                let text = model
                    .lock()
                    .unwrap()
                    .transcribe_with(&samples, &|| false, &hints)
                    .map_err(failure)?;
                meter.lock().unwrap().asr_ms = started.elapsed().as_secs_f64() * 1000.;
                Ok(TranscriptOutput {
                    text,
                    duration_ms: samples.len() as u64 / 16,
                })
            })
        }
        fn cancel(&self) -> BoxFuture<'static, Result<(), core::BackendError>> {
            Box::pin(async { Ok(()) })
        }
    }
    impl TranscriptionEngine for QwenTranscriber {
        fn start(
            &self,
            _: core::SessionId,
            context: Arc<core::DictationContext>,
            _: Arc<dyn TextStreamSink>,
        ) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, core::BackendError>> {
            let session = Arc::new(QwenSession {
                model: self.model.clone(),
                meter: self.meter.clone(),
                pcm: Mutex::new(Vec::new()),
                hints: DecodeHints {
                    vocabulary: context.polish.hotwords.clone(),
                    prompt: context.asr.prompt.clone(),
                },
            });
            Box::pin(async move { Ok(session as Arc<dyn TranscriptionSession>) })
        }
    }

    struct TimedPolisher {
        inner: Arc<dyn TextPolisher>,
        meter: Meter,
    }
    struct TimedDeltas {
        inner: Arc<dyn TextStreamSink>,
        started: Instant,
        meter: Meter,
    }
    impl TextStreamSink for TimedDeltas {
        fn publish(&self, chunk: TextStreamChunk) -> Result<(), core::BackendError> {
            if !chunk.text.is_empty() {
                self.meter
                    .lock()
                    .unwrap()
                    .first_delta_ms
                    .get_or_insert(self.started.elapsed().as_secs_f64() * 1000.);
            }
            self.inner.publish(chunk)
        }
    }
    impl TextPolisher for TimedPolisher {
        fn polish(
            &self,
            session: core::SessionId,
            context: Arc<core::DictationContext>,
            raw: String,
            partials: Arc<dyn TextStreamSink>,
        ) -> BoxFuture<'static, Result<PolishOutput, core::BackendError>> {
            let inner = self.inner.clone();
            let meter = self.meter.clone();
            Box::pin(async move {
                let started = Instant::now();
                let partials = Arc::new(TimedDeltas {
                    inner: partials,
                    started,
                    meter: meter.clone(),
                });
                let result = inner.polish(session, context, raw, partials).await;
                let mut m = meter.lock().unwrap();
                m.polish_ms = started.elapsed().as_secs_f64() * 1000.;
                m.polish_error = result
                    .as_ref()
                    .err()
                    .map(|e| format!("{:?}: {}", e.code, e.message));
                result
            })
        }
        fn cancel(
            &self,
            session: core::SessionId,
        ) -> BoxFuture<'static, Result<(), core::BackendError>> {
            self.inner.cancel(session)
        }
    }

    // This is an asserted destination fixture, not native AX/keyboard insertion.
    // Advertising streaming catches any accidental pre-validation partial writes.
    struct FileInserter {
        target: Arc<Mutex<PathBuf>>,
        meter: Meter,
    }
    struct FileInsertion {
        target: PathBuf,
        meter: Meter,
    }
    impl TextInserter for FileInserter {
        fn begin(
            &self,
            _: core::SessionId,
            _: Arc<core::DictationContext>,
        ) -> BoxFuture<'static, Result<Arc<dyn TextInsertionSession>, core::BackendError>> {
            let session = Arc::new(FileInsertion {
                target: self.target.lock().unwrap().clone(),
                meter: self.meter.clone(),
            });
            Box::pin(async move { Ok(session as Arc<dyn TextInsertionSession>) })
        }
    }
    impl TextInsertionSession for FileInsertion {
        fn write(
            &self,
            _: String,
        ) -> BoxFuture<'static, Result<InsertWriteResult, core::BackendError>> {
            self.meter.lock().unwrap().partial_writes += 1;
            Box::pin(async { Err(failure("unexpected partial insertion")) })
        }
        fn copy(&self, _: String) -> BoxFuture<'static, Result<(), core::BackendError>> {
            self.meter.lock().unwrap().copied += 1;
            Box::pin(async { Err(failure("unexpected copy fallback")) })
        }
        fn finish(
            &self,
            text: String,
        ) -> BoxFuture<'static, Result<InsertOutcome, core::BackendError>> {
            let path = self.target.clone();
            let meter = self.meter.clone();
            Box::pin(async move {
                let started = Instant::now();
                std::fs::write(&path, text.as_bytes()).map_err(|e| failure(e.to_string()))?;
                let read_back =
                    std::fs::read_to_string(path).map_err(|e| failure(e.to_string()))?;
                if read_back != text || read_back.trim().is_empty() {
                    return Err(failure("destination verification failed"));
                }
                let mut m = meter.lock().unwrap();
                m.insert_ms = started.elapsed().as_secs_f64() * 1000.;
                m.final_writes += 1;
                Ok(InsertOutcome::Inserted)
            })
        }
        fn cancel(&self) -> BoxFuture<'static, Result<(), core::BackendError>> {
            Box::pin(async { Ok(()) })
        }
    }
    fn failure(message: impl Into<String>) -> core::BackendError {
        core::BackendError::new(core::BackendErrorCode::Platform, message)
    }

    pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
        let get = |k| std::env::var(k).expect(k);
        let root = PathBuf::from(get("OPENLESS_STRESS_OUTPUT"));
        assert!(!root.exists(), "use a new isolated directory for every run");
        std::fs::create_dir_all(root.join("targets"))?;
        let model_dir = PathBuf::from(get("OPENLESS_STRESS_MODEL_DIR"));
        let corpus_dir = PathBuf::from(get("OPENLESS_STRESS_WAV_DIR"));
        let mut rows = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(root.join("rounds.jsonl"))?;
        let load = Instant::now();
        let mut model = QwenGguf::load(&model_dir).map_err(failure)?;
        let backend_name = model.backend().to_owned();
        let load_ms = load.elapsed().as_secs_f64() * 1000.;
        // Mirror startup's warm pass, outside the measured steady-state rounds.
        let warm = Instant::now();
        model
            .transcribe(&[0.; 20_000], &|| false)
            .map_err(failure)?;
        let warm_ms = warm.elapsed().as_secs_f64() * 1000.;
        let meter = Arc::new(Mutex::new(Measures::default()));
        let current = Arc::new(Mutex::new(PathBuf::new()));
        let target = Arc::new(Mutex::new(PathBuf::new()));
        let credentials = Arc::new(core::InMemoryCredentialStore::default());
        for (account, value) in [
            ("ark.endpoint", get("OPENLESS_AB_BASE_URL")),
            ("ark.api_key", get("OPENLESS_AB_API_KEY")),
            ("ark.model_id", get("OPENLESS_AB_MODEL")),
            ("ark.request_format", "responses".into()),
        ] {
            credentials
                .write(
                    core::CredentialKey::new(
                        core::CredentialNamespace::Llm,
                        Some("ark".into()),
                        account,
                    )?,
                    core::SecretValue::new(value),
                )
                .await?;
        }
        let data_dir = root.join("data");
        std::fs::create_dir_all(&data_dir)?;
        let mut prefs = core::UserPreferences::default();
        prefs.default_mode = core::PolishMode::Structured;
        prefs.active_style_pack_id = "builtin.structured".into();
        prefs.vocabulary_learning_enabled = false;
        prefs.streaming_insert = true;
        prefs.streaming_insert_save_clipboard = false;
        prefs.llm_thinking_enabled = false;
        std::fs::write(
            data_dir.join("preferences.json"),
            serde_json::to_vec(&prefs)?,
        )?;
        let engine = core::PipelineDictationEngine::new(
            Arc::new(ReplayRecorder {
                current: current.clone(),
                meter: meter.clone(),
            }),
            Arc::new(QwenTranscriber {
                model: Arc::new(Mutex::new(model)),
                meter: meter.clone(),
            }),
            Arc::new(TimedPolisher {
                inner: Arc::new(core::SharedCloudTextPolisher::new(credentials.clone())),
                meter: meter.clone(),
            }),
        );
        let backend = core::OpenLessBackend::new(
            core::BackendConfig {
                data_dir,
                ..Default::default()
            },
            core::BackendDependencies {
                host_actions: Arc::new(core::testing::RecordingHostActions::default()),
                credential_store: credentials,
                task_spawner: Arc::new(core::TokioTaskSpawner),
                dictation_engine: Arc::new(engine),
                text_inserter: Arc::new(FileInserter {
                    target: target.clone(),
                    meter: meter.clone(),
                }),
                ..core::BackendDependencies::unsupported()
            },
        )?;
        for phrase in [
            "语音输入",
            "语音识别",
            "Codex",
            "CI",
            "PR",
            "beta",
            "Typeless",
            "VS Code",
            "Cursor",
            "New API",
            "issue",
            "优先级",
            "网关",
            "api.ppch.qzz.io",
        ] {
            backend.add_vocabulary(phrase.into(), None)?;
        }
        backend.start().await?;
        let meta = json!({"pid":std::process::id(),"backend":backend_name,"model_load_ms":load_ms,"warm_ms":warm_ms,"capture":"16k mono fixed WAV replay (not microphone)","asr":"production QwenGguf transcribe_with, one resident Metal session","polish":"production SharedCloudTextPolisher + guard","orchestration":"production OpenLessBackend + PipelineDictationEngine","insertion":"isolated file port, not native AX/clipboard","rounds_planned":50,"model":"gpt-6-luna"});
        std::fs::write(
            root.join("metadata.json"),
            serde_json::to_vec_pretty(&meta)?,
        )?;
        println!(
            "STRESS ready pid={} backend={backend_name}",
            std::process::id()
        );
        let mut passed = 0;
        for index in 0..50 {
            let id = format!("{:02}", index % 10 + 1);
            *current.lock().unwrap() = corpus_dir.join(format!("{id}.wav"));
            let destination = root.join("targets").join(format!("{:03}.txt", index + 1));
            *target.lock().unwrap() = destination.clone();
            *meter.lock().unwrap() = Measures::default();
            let started = Instant::now();
            let result = tokio::time::timeout(std::time::Duration::from_secs(45), async {
                backend
                    .start_dictation_with_options(core::DictationStartOptions {
                        window_key: Some(format!("fixture-round-{}", index + 1)),
                        ..Default::default()
                    })
                    .await?;
                let stopped = Instant::now();
                let result = backend.stop_dictation().await?;
                Ok::<_, core::BackendError>((result, stopped.elapsed().as_secs_f64() * 1000.))
            })
            .await;
            let m = meter.lock().unwrap().clone();
            let mut row = json!({"round":index+1,"fixture":id,"at":chrono::Utc::now().to_rfc3339(),"pipeline_ms":started.elapsed().as_secs_f64()*1000.,"stages":m});
            match result {
                Ok(Ok((result, stop_ms))) => {
                    let read_back = std::fs::read_to_string(destination).unwrap_or_default();
                    let ok = result.inserted == core::types::InsertStatus::Inserted
                        && read_back == result.polished_text
                        && !read_back.trim().is_empty()
                        && m.partial_writes == 0
                        && m.final_writes == 1
                        && m.copied == 0;
                    if ok {
                        passed += 1;
                    }
                    row["ok"] = json!(ok);
                    row["raw"] = json!(result.raw_text);
                    row["output"] = json!(result.polished_text);
                    row["stop_to_insert_ms"] = json!(stop_ms);
                }
                other => {
                    row["ok"] = json!(false);
                    row["error"] = json!(format!("{other:?}"));
                }
            }
            writeln!(rows, "{row}")?;
            rows.flush()?;
            println!("STRESS round={} fixture={id} ok={} asr_ms={:.1} polish_ms={:.1} stop_to_insert_ms={}",index+1,row["ok"],m.asr_ms,m.polish_ms,row["stop_to_insert_ms"]);
        }
        let history = backend.list_history()?;
        assert_eq!(
            history.len(),
            50,
            "every session retained in isolated history"
        );
        std::fs::write(
            root.join("summary.json"),
            serde_json::to_vec_pretty(
                &json!({"attempts":50,"passed":passed,"history_rows":history.len(),"process_completed":true}),
            )?,
        )?;
        backend.shutdown().await?;
        assert_eq!(passed, 50, "failed rounds must not be hidden or replaced");
        Ok(())
    }
}

#[cfg(target_os = "macos")]
#[tokio::main]
async fn main() {
    bench::run()
        .await
        .expect("Step 10 isolated pipeline stress failed");
}
#[cfg(not(target_os = "macos"))]
fn main() {
    panic!("Qwen Metal replay requires macOS");
}
