//! In-process Qwen3-ASR 1.7B GGUF backend for the Qwen3 experimental variant.
//!
//! transcribe.cpp (ggml) through the `transcribe-cpp` crate: Metal on Apple
//! Silicon with the CPU as fallback. Modeled on Voltip's `voltip-asr-local`
//! `gguf.rs` (AGPL-3.0-or-later; behavior reference only, no code copied).
//! The 1.58 GiB GGUF already on disk (the Voltip install) is adopted into the
//! OpenLess model library by hard link — see [`adopt_external_model`] — so the
//! experiment needs no download.
use std::path::{Path, PathBuf};

use transcribe_cpp::{Backend, Model, ModelOptions, RunOptions, Session, SessionOptions};

use super::DecodeHints;

/// Voltip pads a take to at least 1.25 s before decoding; matches MIN_INPUT there.
const MIN_INPUT_SAMPLES: usize = 20_000;
/// Bound offline attention memory; mirrors the SenseVoice arm's 20 s chunks.
const CHUNK_SAMPLES: usize = 16_000 * 20;

/// A loaded GGUF session, kept resident in the experimental runtime's `Loaded`
/// slot until the experiment is disabled or the channel switches.
pub struct QwenGguf {
    session: Session,
    backend: String,
}

impl QwenGguf {
    pub fn load(directory: &Path) -> Result<Self, String> {
        let started = std::time::Instant::now();
        let path = directory.join("Qwen3-ASR-1.7B-Q6_K.gguf");
        // `no_mmap`: copy the weights into memory, so the model does not depend
        // on the (hard-linked) file staying readable for as long as it is loaded.
        let auto = ModelOptions { backend: Backend::Auto, device: None, no_mmap: true };
        let cpu_only = ModelOptions { backend: Backend::Cpu, device: None, no_mmap: true };
        let model = match Model::load_with(&path, &auto) {
            Ok(model) => model,
            Err(error) => {
                log::warn!("[qwen-asr] GPU load failed ({error}); retrying on the CPU");
                Model::load_with(&path, &cpu_only)
                    .map_err(|error| format!("transcribe.cpp could not load Qwen3-ASR: {error}"))?
            }
        };
        // No thread setting: ggml's own default (scales past the fixed sherpa cap).
        let session = model
            .session_with(&SessionOptions { n_threads: 0, ..SessionOptions::default() })
            .map_err(|error| format!("transcribe.cpp could not open a session: {error}"))?;
        let backend = model.backend();
        log::info!(
            "[qwen-asr] backend={backend} load_elapsed_ms={}",
            started.elapsed().as_millis()
        );
        Ok(Self { session, backend })
    }

    pub fn backend(&self) -> &str {
        &self.backend
    }

    /// Decode one take (16 kHz mono f32) without decode hints.
    pub fn transcribe(
        &mut self,
        samples: &[f32],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<String, String> {
        self.transcribe_with(samples, cancelled, &DecodeHints::default())
    }

    /// Decode one take with the dictionary's hotwords and the ASR context prompt.
    ///
    /// `vocabulary` is what the Step 4 / Step 7 experiments measured as the lever for
    /// letter-heavy terms (`T R` → `PR`, `TypePlus` → `Typeless`, `app` → `api`); `prompt`
    /// additionally steers casing and product names (`贝 two` → `beta`, `New API`).
    /// Both are ignored by families that do not advertise the feature, so this stays safe
    /// for every experimental model.
    ///
    /// Takes shorter than 1.25 s are padded; long takes are cut into 20 s chunks and joined.
    pub fn transcribe_with(
        &mut self,
        samples: &[f32],
        cancelled: &dyn Fn() -> bool,
        hints: &DecodeHints,
    ) -> Result<String, String> {
        let run_options = RunOptions {
            vocabulary: hints.vocabulary.clone(),
            prompt: hints.prompt.clone(),
            ..RunOptions::default()
        };
        let padded;
        let samples: &[f32] = if samples.len() < MIN_INPUT_SAMPLES {
            padded = {
                let mut padded = samples.to_vec();
                padded.resize(MIN_INPUT_SAMPLES, 0.0);
                padded
            };
            &padded
        } else {
            samples
        };
        let mut parts = Vec::new();
        for chunk in samples.chunks(CHUNK_SAMPLES) {
            if cancelled() {
                return Err("cancelled".into());
            }
            let started = std::time::Instant::now();
            // No language hint: the model detects the language itself (Voltip §17).
            let transcript = self
                .session
                .run(chunk, &run_options)
                .map_err(|error| error.to_string())?;
            log::info!(
                "[qwen-asr] stage=decode audio_ms={} elapsed_ms={} backend={} vocabulary={} prompt_chars={}",
                chunk.len() / 16,
                started.elapsed().as_millis(),
                self.backend,
                hints.vocabulary.len(),
                hints.prompt.as_deref().map(str::chars).map(Iterator::count).unwrap_or(0)
            );
            parts.push(transcript.text);
        }
        Ok(openless_core::asr::whisper::join_transcript_chunks(&parts))
    }
}

/// Adopt an external Qwen3-ASR GGUF (default: the Voltip model directory) into
/// the OpenLess model library before the experimental service resumes.
///
/// Hard link first (same APFS volume, zero extra bytes), then a symlink, then a
/// copy as the last resort. Writes the `.openless-model-ready` sentinel so
/// `ModelStore::is_installed` treats the directory as an installed package and
/// no download is ever attempted. Returns the model directory when it is ready.
pub fn adopt_external_model(
    store: &openless_core::ModelStore,
    configured: &str,
) -> Option<PathBuf> {
    use openless_core::experimental_asr::ExperimentalAsrModel as Registry;
    let model = Registry::Qwen3AsrGguf;
    let file = model.files().into_iter().next()?.path;
    let directory = store.model_dir(&model.target()).ok()?;
    let destination = directory.join(&file);
    if !destination.is_file() {
        let source = match external_source(configured, &file) {
            Some(source) => source,
            None => return None,
        };
        if !source.is_file() {
            log::info!("[qwen-asr] no external model at {source:?}; nothing to adopt");
            return None;
        }
        if let Err(error) = std::fs::create_dir_all(&directory) {
            log::error!("[qwen-asr] cannot create {directory:?}: {error}");
            return None;
        }
        match std::fs::hard_link(&source, &destination) {
            Ok(()) => log::info!(
                "[qwen-asr] adopted external model (hard link) {source:?} -> {destination:?}"
            ),
            Err(error) => {
                log::warn!("[qwen-asr] hard link failed ({error}); trying symlink");
                match std::os::unix::fs::symlink(&source, &destination) {
                    Ok(()) => log::info!("[qwen-asr] adopted external model (symlink)"),
                    Err(error) => {
                        log::warn!("[qwen-asr] symlink failed ({error}); copying 1.6 GiB");
                        if let Err(error) = std::fs::copy(&source, &destination) {
                            log::error!("[qwen-asr] copy failed: {error}");
                            return None;
                        }
                        log::info!("[qwen-asr] adopted external model (copy)");
                    }
                }
            }
        }
    }
    let sentinel = directory.join(openless_core::MODEL_READY_SENTINEL);
    if !sentinel.is_file() {
        if let Err(error) = std::fs::write(&sentinel, b"adopted-external\n") {
            log::warn!("[qwen-asr] cannot write the ready sentinel: {error}");
            return None;
        }
    }
    Some(directory)
}

/// Resolve the external model source: `OPENLESS_QWEN3_GGUF_PATH` (a file, or a
/// directory containing the file) wins over the preference, which wins over the
/// built-in Voltip install location. Non-absolute paths are rejected upstream.
fn external_source(configured: &str, file: &str) -> Option<PathBuf> {
    let path_to = |raw: &std::ffi::OsStr| -> PathBuf {
        let path = PathBuf::from(raw);
        if path.is_dir() {
            path.join(file)
        } else {
            path
        }
    };
    if let Some(raw) = std::env::var_os("OPENLESS_QWEN3_GGUF_PATH") {
        return Some(path_to(&raw));
    }
    if !configured.trim().is_empty() {
        return Some(path_to(std::ffi::OsStr::new(configured.trim())));
    }
    let home = std::env::var_os("HOME")?;
    Some(
        PathBuf::from(home)
            .join("Library/Application Support/dev.voltip.Voltip/models/qwen3-asr-1.7b")
            .join(file),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Machine-run audio bench over `QwenGguf` itself: set
    /// `OPENLESS_QWEN_BENCH_WAV_DIR` to a directory of 16 kHz mono WAV files
    /// (the corpus is rendered to WAV under `logs/step1-tts` in the workspace)
    /// and run `cargo test --lib bench_qwen_corpus -- --nocapture`.
    /// When the variable is unset the test does nothing, so the normal suite
    /// never needs the 1.6 GiB model.
    #[test]
    fn bench_qwen_corpus() {
        let Ok(directory) = std::env::var("OPENLESS_QWEN_BENCH_WAV_DIR") else {
            eprintln!("OPENLESS_QWEN_BENCH_WAV_DIR unset; skipping the audio bench");
            return;
        };
        let model_directory = std::env::var("OPENLESS_QWEN_BENCH_MODEL_DIR").unwrap_or_else(|_| {
            let home = std::env::var("HOME").expect("HOME is set");
            format!("{home}/Library/Application Support/dev.voltip.Voltip/models/qwen3-asr-1.7b")
        });
        let mut files: Vec<PathBuf> = std::fs::read_dir(&directory)
            .expect("bench wav directory is readable")
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.extension().is_some_and(|extension| extension == "wav"))
            .collect();
        files.sort();
        assert!(!files.is_empty(), "no .wav files in {directory}");
        let load_started = std::time::Instant::now();
        let mut engine = QwenGguf::load(Path::new(&model_directory)).expect("the model loads");
        println!(
            "BENCH model={model_directory} backend={} load_ms={} files={}",
            engine.backend(),
            load_started.elapsed().as_millis(),
            files.len()
        );
        let mut decode_ms = Vec::new();
        for path in &files {
            let samples = read_wav_16k_mono(path).expect("the wav parses");
            let started = std::time::Instant::now();
            let text = engine.transcribe(&samples, &|| false).expect("decode succeeds");
            let elapsed = started.elapsed().as_millis();
            decode_ms.push(elapsed);
            println!(
                "BENCH file={} audio_ms={} decode_ms={elapsed} text={text}",
                path.file_name().unwrap().to_string_lossy(),
                samples.len() / 16
            );
        }
        decode_ms.sort_unstable();
        println!(
            "BENCH summary n={} decode_ms_min={} decode_ms_median={} decode_ms_mean={} decode_ms_max={}",
            decode_ms.len(),
            decode_ms[0],
            decode_ms[decode_ms.len() / 2],
            decode_ms.iter().sum::<u128>() / decode_ms.len() as u128,
            decode_ms[decode_ms.len() - 1]
        );
    }

    /// 直接给 `verify_package`（启动预热时对 1.69 GB 全量 SHA-256 的那一步）计时。
    /// 与 `probe_qwen3_features` 同样由 `OPENLESS_QWEN_BENCH_MODEL_DIR` 门控。
    #[test]
    fn bench_verify_package() {
        let Ok(directory) = std::env::var("OPENLESS_QWEN_BENCH_MODEL_DIR") else {
            eprintln!("bench env unset; skipping the package verification bench");
            return;
        };
        let started = std::time::Instant::now();
        openless_core::experimental_asr::verify_package(
            openless_core::experimental_asr::ExperimentalAsrModel::Qwen3AsrGguf,
            Path::new(&directory),
        )
        .expect("the adopted package verifies");
        println!(
            "BENCH verify_package_ms={} dir={directory}",
            started.elapsed().as_millis()
        );
    }

    /// Capability probe for the Step 1 review: which optional `RunOptions`
    /// slots the Qwen3-ASR family advertises, and whether a `vocabulary` list
    /// rescues the letter-heavy corpus utterance (`09.wav`: the domain).
    /// Gated by `OPENLESS_QWEN_BENCH_MODEL_DIR` (unset = skipped).
    #[test]
    fn probe_qwen3_features() {
        let (Ok(directory), Ok(wav_directory)) = (
            std::env::var("OPENLESS_QWEN_BENCH_MODEL_DIR"),
            std::env::var("OPENLESS_QWEN_BENCH_WAV_DIR"),
        ) else {
            eprintln!("bench env unset; skipping the capability probe");
            return;
        };
        let path = Path::new(&directory).join("Qwen3-ASR-1.7B-Q6_K.gguf");
        let options = ModelOptions { backend: Backend::Auto, device: None, no_mmap: true };
        let model = Model::load_with(&path, &options).expect("the model loads");
        for feature in [
            transcribe_cpp::Feature::Vocabulary,
            transcribe_cpp::Feature::ContextPrompt,
            transcribe_cpp::Feature::Pnc,
            transcribe_cpp::Feature::Itn,
            transcribe_cpp::Feature::Cancellation,
            transcribe_cpp::Feature::LongForm,
            transcribe_cpp::Feature::InitialPrompt,
            transcribe_cpp::Feature::Instruct,
            transcribe_cpp::Feature::TranscriptPrefix,
            transcribe_cpp::Feature::Diarization,
        ] {
            println!("CAP feature={feature:?} supported={}", model.supports(feature));
        }
        let mut session = model
            .session_with(&SessionOptions { n_threads: 0, ..SessionOptions::default() })
            .expect("a session opens");
        let samples =
            read_wav_16k_mono(&Path::new(&wav_directory).join("09.wav")).expect("09.wav parses");
        let plain = session.run(&samples, &RunOptions::default()).expect("the plain run succeeds");
        println!("CAP plain text={}", plain.text);
        let hinted = session
            .run(
                &samples,
                &RunOptions {
                    vocabulary: vec![
                        "ppch".into(),
                        "qzz.io".into(),
                        "api.ppch.qzz.io".into(),
                        "New API".into(),
                    ],
                    ..RunOptions::default()
                },
            )
            .expect("the vocabulary run succeeds");
        println!("CAP vocabulary text={}", hinted.text);
    }

    /// 热词与上下文实验（Step 4 / Step 7 的前置验证）：同一批语料跑三遍——基线、加
    /// `vocabulary`（热词）、再加 `prompt`（上下文）——逐句对照，看热词能不能把
    /// 「运输 / 实验 / 实验室里实验 / Visio / 牛皮API / 一休」这类错误拉回来。
    /// Gate 与 `bench_qwen_corpus` 相同（`OPENLESS_QWEN_BENCH_MODEL_DIR` +
    /// `OPENLESS_QWEN_BENCH_WAV_DIR`，见 `logs/step1-tts`）。
    #[test]
    fn bench_qwen_hotwords() {
        let (Ok(model_directory), Ok(wav_directory)) = (
            std::env::var("OPENLESS_QWEN_BENCH_MODEL_DIR"),
            std::env::var("OPENLESS_QWEN_BENCH_WAV_DIR"),
        ) else {
            eprintln!("bench env unset; skipping the hotword bench");
            return;
        };
        // 语料里真正会错的词：中文同音（语音输入 / 语音识别）、英文缩写（CI / PR / beta）、
        // 专有名词（Typeless / VS Code / Cursor / Codex / New API）、域名。
        let hotwords: Vec<String> = [
            "语音输入",
            "语音输入法",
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
            "渠道",
            "网关",
            "api.ppch.qzz.io",
        ]
        .iter()
        .map(|word| (*word).to_string())
        .collect();
        let context = "下面是一段语音输入法的听写：内容涉及 PR、CI、beta 分支、Typeless 的上下文采集、\
                       VS Code、Cursor、Codex、New API 的渠道配置、issue 优先级，以及 api.ppch.qzz.io 网关。";
        let path = Path::new(&model_directory).join("Qwen3-ASR-1.7B-Q6_K.gguf");
        let options = ModelOptions { backend: Backend::Auto, device: None, no_mmap: true };
        let model = Model::load_with(&path, &options).expect("the model loads");
        let mut session = model
            .session_with(&SessionOptions { n_threads: 0, ..SessionOptions::default() })
            .expect("a session opens");
        let mut files: Vec<PathBuf> = std::fs::read_dir(&wav_directory)
            .expect("bench wav directory is readable")
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.extension().is_some_and(|extension| extension == "wav"))
            .collect();
        files.sort();
        assert!(!files.is_empty(), "no .wav files in {wav_directory}");
        for wav in &files {
            let name = wav.file_name().unwrap().to_string_lossy().to_string();
            let samples = read_wav_16k_mono(wav).expect("the wav parses");
            let baseline = session
                .run(&samples, &RunOptions::default())
                .expect("the baseline run succeeds");
            let hot = session
                .run(
                    &samples,
                    &RunOptions {
                        vocabulary: hotwords.clone(),
                        ..RunOptions::default()
                    },
                )
                .expect("the vocabulary run succeeds");
            let hot_context = session
                .run(
                    &samples,
                    &RunOptions {
                        vocabulary: hotwords.clone(),
                        prompt: Some(context.to_string()),
                        ..RunOptions::default()
                    },
                )
                .expect("the context run succeeds");
            println!("HOT file={name} mode=baseline text={}", baseline.text);
            println!("HOT file={name} mode=vocabulary text={}", hot.text);
            println!("HOT file={name} mode=vocabulary+prompt text={}", hot_context.text);
        }
    }

    /// Minimal RIFF reader for the bench: 16-bit PCM or 32-bit float, mono 16 kHz.
    fn read_wav_16k_mono(path: &Path) -> Result<Vec<f32>, String> {
        let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
        if bytes.len() < 44 || !bytes.starts_with(b"RIFF") || !bytes[8..].starts_with(b"WAVE") {
            return Err(format!("{path:?}: not a RIFF/WAVE file"));
        }
        let u16_at = |offset: usize| u16::from_le_bytes([bytes[offset], bytes[offset + 1]]);
        let u32_at = |offset: usize| {
            u32::from_le_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ])
        };
        let (mut format, mut channels, mut rate, mut bits) = (0u16, 0u16, 0u32, 0u16);
        let mut data: Option<&[u8]> = None;
        let mut offset = 12;
        while offset + 8 <= bytes.len() {
            let id = &bytes[offset..offset + 4];
            let size = u32_at(offset + 4) as usize;
            let body = offset + 8;
            if id.starts_with(b"fmt ") && body + 16 <= bytes.len() {
                format = u16_at(body);
                channels = u16_at(body + 2);
                rate = u32_at(body + 4);
                bits = u16_at(body + 14);
            } else if id.starts_with(b"data") {
                data = Some(&bytes[body..(body + size).min(bytes.len())]);
            }
            offset = body + size + (size & 1);
        }
        let data = data.ok_or_else(|| format!("{path:?}: no data chunk"))?;
        if channels != 1 || rate != 16_000 {
            return Err(format!("{path:?}: expected mono 16 kHz, got {channels} ch {rate} Hz"));
        }
        let samples = match (format, bits) {
            (3, 32) => data
                .chunks_exact(4)
                .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
                .collect(),
            (1, 16) => data
                .chunks_exact(2)
                .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32_768.0)
                .collect(),
            _ => return Err(format!("{path:?}: unsupported format {format} bits {bits}")),
        };
        Ok(samples)
    }
}
