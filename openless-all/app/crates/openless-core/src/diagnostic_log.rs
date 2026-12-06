//! Optimization-phase local diagnostic log.
//!
//! One JSON object per line in `<dir>/diagnostic-logs.jsonl`, capped at the
//! newest [`MAX_RECORDS`] records and [`MAX_BYTES`] bytes. The file is local
//! only: it is never part of E2EE sync and never receives credentials,
//! request bodies or unredacted clipboard text (callers pass the already
//! filtered `⟪...⟫` output). Every append/trim/clear/read takes an exclusive
//! `flock` on a *separate* `diagnostic-logs.lock` file so the atomic rename
//! used for trimming cannot strand a lock taken on the old data inode.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

pub const MAX_RECORDS: usize = 200;
pub const MAX_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_TEXT_CHARS: usize = 4_000;
pub const MAX_RAW_OUTPUT_CHARS: usize = 2_000;

/// Fields shared by every record kind.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticBase {
    pub kind: DiagnosticKind,
    pub id: String,
    /// RFC 3339 UTC with milliseconds.
    pub timestamp: String,
    /// "ios" | "macos" | "android" | "windows" | "linux".
    pub platform: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticKind {
    #[default]
    Dictation,
    ReturnEdit,
    Decision,
}

/// Dictation-context snapshot logged with `kind = "dictation"`. Every field is
/// optional and omitted from the JSON line when absent.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticContext {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor_before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor_after: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor_skipped_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_raw_chars: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_visible: Option<String>,
    /// Already-redacted clipboard text (⟪...⟫ labels), never the raw value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clipboard: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clipboard_item_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dictionary_count: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DictationRecord {
    #[serde(flatten)]
    pub base: DiagnosticBase,
    /// "keyboardDirect" | "compatibility" | "mainApp" | "desktop" | "android".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asr_provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asr_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub llm_provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub llm_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avg_rms_db: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peak_rms_db: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<DiagnosticContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asr_raw: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub polished: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_or_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReturnEditRecord {
    #[serde(flatten)]
    pub base: DiagnosticBase,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped_reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecisionRecord {
    #[serde(flatten)]
    pub base: DiagnosticBase,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_summary: Option<String>,
    /// Raw provider response, truncated to [`MAX_RAW_OUTPUT_CHARS`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted_terms: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rejected_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub enum DiagnosticRecord {
    Dictation(Box<DictationRecord>),
    ReturnEdit(ReturnEditRecord),
    Decision(DecisionRecord),
}

impl DiagnosticRecord {
    fn to_json(&self) -> Result<String, serde_json::Error> {
        match self {
            Self::Dictation(record) => serde_json::to_string(record),
            Self::ReturnEdit(record) => serde_json::to_string(record),
            Self::Decision(record) => serde_json::to_string(record),
        }
    }
}

/// Truncate to at most `limit` chars on a char boundary, dropping a dangling
/// `⟪...` tail so a redaction label is never cut in half (same rule as
/// `ClipboardContextFilter`).
pub fn truncate_field(text: &str, limit: usize) -> String {
    let clipped: String = text.chars().take(limit).collect();
    let mut clipped = clipped;
    if clipped.chars().count() < text.chars().count() {
        if let Some(opening) = clipped.rfind('⟪') {
            if !clipped[opening..].contains('⟫') {
                clipped.truncate(opening);
            }
        }
    }
    clipped
}

/// Incremental PCM level meter for one dictation session: 16 kHz mono Int16
/// little-endian input, 20 ms (320-sample) frames.
#[derive(Debug)]
pub struct SignalMeter {
    sum_squares: f64,
    samples: u64,
    peak_rms_db: f64,
    tail: Vec<u8>,
}

impl Default for SignalMeter {
    fn default() -> Self {
        Self {
            sum_squares: 0.0,
            samples: 0,
            peak_rms_db: f64::NEG_INFINITY,
            tail: Vec::new(),
        }
    }
}

impl SignalMeter {
    const FRAME_SAMPLES: usize = 320;

    pub fn feed(&mut self, pcm: &[u8]) {
        let mut data = std::mem::take(&mut self.tail);
        data.extend_from_slice(pcm);
        let frame_bytes = Self::FRAME_SAMPLES * 2;
        let frames = data.len() / frame_bytes;
        let mut offset = 0;
        for _ in 0..frames {
            self.consume_frame(&data[offset..offset + frame_bytes]);
            offset += frame_bytes;
        }
        self.tail = data.split_off(offset);
    }

    fn consume_frame(&mut self, frame: &[u8]) {
        let mut frame_squares = 0.0f64;
        for pair in frame.as_chunks::<2>().0 {
            let sample = i16::from_le_bytes(*pair) as f64;
            frame_squares += sample * sample;
        }
        self.sum_squares += frame_squares;
        self.samples += Self::FRAME_SAMPLES as u64;
        let frame_rms_db = dbfs((frame_squares / Self::FRAME_SAMPLES as f64).sqrt() / 32768.0);
        self.peak_rms_db = self.peak_rms_db.max(frame_rms_db);
    }

    /// (average RMS dBFS, peak frame RMS dBFS), rounded to 0.1; `None` when no
    /// complete 20 ms frame was ever fed.
    pub fn stats(&self) -> Option<(f64, f64)> {
        if self.samples == 0 {
            return None;
        }
        let avg = dbfs((self.sum_squares / self.samples as f64).sqrt() / 32768.0);
        Some((round1(avg), round1(self.peak_rms_db)))
    }

    /// Whole-buffer convenience wrapper used by tests and single-shot callers.
    pub fn measure(pcm: &[u8]) -> Option<(f64, f64)> {
        let mut meter = Self::default();
        meter.feed(pcm);
        meter.stats()
    }
}

fn dbfs(rms_over_full_scale: f64) -> f64 {
    (20.0 * rms_over_full_scale.max(1e-12).log10()).max(-120.0)
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Local diagnostic log bound to one directory. `dir == None` disables every
/// operation (iOS without a resolvable App Group). The master switch lives in
/// `diagnostic-logs-settings.json` and is re-read on every append so the toggle
/// takes effect immediately for both the Core and the keyboard writers.
pub struct DiagnosticLog {
    dir: Mutex<Option<PathBuf>>,
}

impl DiagnosticLog {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir: Mutex::new(dir),
        }
    }

    fn dir(&self) -> Option<PathBuf> {
        self.dir.lock().expect("diagnostic log dir lock poisoned").clone()
    }

    pub fn set_dir(&self, dir: Option<PathBuf>) {
        *self.dir.lock().expect("diagnostic log dir lock poisoned") = dir;
    }

    pub fn file_path(&self) -> Option<PathBuf> {
        self.dir().map(|dir| dir.join("diagnostic-logs.jsonl"))
    }

    fn lock_path(dir: &Path) -> PathBuf {
        dir.join("diagnostic-logs.lock")
    }

    fn settings_path(dir: &Path) -> PathBuf {
        dir.join("diagnostic-logs-settings.json")
    }

    pub fn is_enabled(&self) -> bool {
        let Some(dir) = self.dir() else {
            return false;
        };
        Self::settings_enabled(&dir)
    }

    fn settings_enabled(dir: &Path) -> bool {
        std::fs::read_to_string(Self::settings_path(dir))
            .ok()
            .and_then(|body| serde_json::from_str::<serde_json::Value>(&body).ok())
            .and_then(|value| value.get("enabled").and_then(serde_json::Value::as_bool))
            .unwrap_or(true)
    }

    pub fn set_enabled(&self, enabled: bool) {
        let Some(dir) = self.dir() else {
            return;
        };
        let body = serde_json::json!({ "enabled": enabled }).to_string();
        if let Err(error) = std::fs::write(Self::settings_path(&dir), body) {
            log::warn!("[diagnostic-log] failed to write settings: {error}");
        }
    }

    /// Append one record. No-op when disabled; failures are warnings only and
    /// never propagate into dictation.
    pub fn append(&self, record: &DiagnosticRecord) {
        let Some(dir) = self.dir() else {
            return;
        };
        if !Self::settings_enabled(&dir) {
            return;
        }
        if let Err(error) = self.append_inner(&dir, record) {
            log::warn!("[diagnostic-log] append failed: {error}");
        }
    }

    fn append_inner(&self, dir: &Path, record: &DiagnosticRecord) -> std::io::Result<()> {
        let lock = Self::acquire_lock(dir)?;
        let _guard = LockGuard(&lock);
        let mut line = record
            .to_json()
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        line.push('\n');
        let path = dir.join("diagnostic-logs.jsonl");
        let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
        file.write_all(line.as_bytes())?;
        file.sync_data()?;
        drop(file);
        self.trim_locked(dir, &path)
    }

    /// Newest-first parsed entries; malformed lines are skipped.
    pub fn entries(&self) -> Vec<serde_json::Value> {
        let Some(dir) = self.dir() else {
            return Vec::new();
        };
        let Ok(lock) = Self::acquire_lock(&dir) else {
            return Vec::new();
        };
        let _guard = LockGuard(&lock);
        let Ok(mut file) = File::open(dir.join("diagnostic-logs.jsonl")) else {
            return Vec::new();
        };
        let mut body = String::new();
        if file.read_to_string(&mut body).is_err() {
            return Vec::new();
        }
        body.lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect()
    }

    pub fn clear(&self) {
        let Some(dir) = self.dir() else {
            return;
        };
        let Ok(lock) = Self::acquire_lock(&dir) else {
            return;
        };
        let _guard = LockGuard(&lock);
        let _ = std::fs::remove_file(dir.join("diagnostic-logs.jsonl"));
    }

    fn acquire_lock(dir: &Path) -> std::io::Result<File> {
        if let Err(error) = std::fs::create_dir_all(dir) {
            log::warn!("[diagnostic-log] failed to create {}: {error}", dir.display());
            return Err(error);
        }
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(Self::lock_path(dir))?;
        lock.lock()?;
        Ok(lock)
    }

    /// Enforce MAX_RECORDS + MAX_BYTES under the already-held lock. Rewrites go
    /// through a temp file + atomic rename.
    fn trim_locked(&self, dir: &Path, path: &Path) -> std::io::Result<()> {
        let metadata = std::fs::metadata(path)?;
        let body = std::fs::read(path)?;
        if metadata.len() <= MAX_BYTES {
            let lines = body.split(|byte| *byte == b'\n').count();
            let records = lines.saturating_sub(1);
            if records <= MAX_RECORDS {
                return Ok(());
            }
        }
        let text = String::from_utf8_lossy(&body);
        let mut kept: Vec<&str> = text.lines().collect();
        if kept.len() > MAX_RECORDS {
            kept = kept.split_off(kept.len() - MAX_RECORDS);
        }
        let mut out = kept.join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        while out.len() as u64 > MAX_BYTES {
            let Some(newline) = out.find('\n') else { break };
            out.drain(..=newline);
        }
        let temp = dir.join("diagnostic-logs.jsonl.tmp");
        {
            let mut file = File::create(&temp)?;
            file.write_all(out.as_bytes())?;
            file.sync_data()?;
        }
        std::fs::rename(&temp, path)?;
        Ok(())
    }
}

/// RAII unlock; `File::unlock` is stable since 1.89.
struct LockGuard<'a>(&'a File);

impl Drop for LockGuard<'_> {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Millisecond-precision RFC 3339 UTC timestamp, e.g. `2026-12-06T13:16:46.917Z`.
pub fn timestamp_now() -> String {
    let now = chrono::Utc::now();
    now.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

#[cfg(test)]
mod tests;
