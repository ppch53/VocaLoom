//! Real-time Gemini transcription, shared by Traditional and Smart dictation.

mod protocol;
mod session;
#[cfg(test)]
mod tests;
pub(crate) mod transport;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};

use super::gemini::TranscriptionMode;
use super::streaming_pcm::{Command, StreamingPcm};
use super::{AudioConsumer, RawTranscript};
use crate::config::TaskSpawner;
use crate::ports::TextStreamSink;

pub const MODEL: &str = "gemini-3.5-transcribe-live";
pub(crate) const ASR_MODELS: &[&str] = &[
    super::gemini::DEFAULT_MODEL,
    MODEL,
    "gemini-3.8-live",
    "gemini-3.8-live-extended-thinking",
    "gemini-3.1-flash-live-preview",
];

pub(crate) fn model_id(model: &str) -> &str {
    let model = model.trim();
    model.strip_prefix("models/").unwrap_or(model)
}

pub(crate) fn supports_model(model: &str) -> bool {
    let model = model_id(model);
    model != super::gemini::DEFAULT_MODEL && ASR_MODELS.contains(&model)
}
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const FINISH_TIMEOUT: Duration = Duration::from_secs(15);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// Per-recording credentials and structured transcription hints; never debug-log this value.
#[derive(Clone)]
pub struct GeminiLiveConfig {
    pub model: String,
    pub api_key: String,
    pub base_url: String,
    pub languages: Vec<String>,
    pub hotwords: Vec<String>,
    pub mode: TranscriptionMode,
    pub extra_headers: HashMap<String, String>,
}

pub struct GeminiLiveASR(StreamingPcm);

impl GeminiLiveASR {
    /// Finish setup before accepting audio. Dropping a pending handshake closes its socket.
    pub async fn connect(
        config: GeminiLiveConfig,
        partials: Arc<dyn TextStreamSink>,
        task_spawner: Arc<dyn TaskSpawner>,
    ) -> Result<Arc<Self>> {
        if config.api_key.trim().is_empty() {
            bail!("Gemini Live API key is required");
        }
        if !supports_model(&config.model) {
            bail!("Unsupported Gemini Live ASR model");
        }
        let socket = tokio::time::timeout(CONNECT_TIMEOUT, session::connect(&config))
            .await
            .context("Gemini Live setup timed out")??;
        Ok(Arc::new(Self(StreamingPcm::spawn(
            "Gemini Live",
            task_spawner,
            |commands, cancelled| session::run(socket, commands, cancelled, partials),
        ))))
    }

    pub async fn finish(&self) -> Result<RawTranscript> {
        self.0.finish().await
    }

    pub fn cancel(&self) {
        self.0.cancel();
    }
}

impl AudioConsumer for GeminiLiveASR {
    fn consume_pcm_chunk(&self, pcm: &[u8]) {
        self.0.consume_pcm_chunk(pcm);
    }
}
