//! OpenAI Realtime transcription sessions with manual audio commit.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;
use url::Url;

use super::streaming_pcm::{self, Command, StreamingPcm};
use super::websocket::{self, Socket};
use super::{AudioConsumer, RawTranscript};
use crate::audio_dsp::SpeechResampler;
use crate::config::TaskSpawner;
use crate::ports::{TextStreamChunk, TextStreamSink};

#[cfg(test)]
mod tests;

pub(crate) const MODEL: &str = "gpt-live-transcribe";
pub(crate) const BATCH_MODEL: &str = "gpt-transcribe";
const NAME: &str = "OpenAI Realtime transcription";
const SAMPLE_RATE: u32 = 24_000;
const SETUP_TIMEOUT: Duration = Duration::from_secs(15);
const FINAL_TIMEOUT: Duration = Duration::from_secs(20);
const PREVIEW_INTERVAL: Duration = Duration::from_millis(100);
// A ten-minute session should fit comfortably, even with multibyte text.
const MAX_TRANSCRIPT_BYTES: usize = 128 * 1024;

pub(crate) struct OpenaiRealtimeASR(StreamingPcm);

impl OpenaiRealtimeASR {
    pub(crate) async fn connect(
        base_url: &str,
        api_key: &str,
        model: &str,
        prompt: &str,
        partials: Arc<dyn TextStreamSink>,
        task_spawner: Arc<dyn TaskSpawner>,
    ) -> Result<Arc<Self>> {
        let url = endpoint(base_url)?;
        let mut request = crate::net::credential_http_for_url(url.as_str()).get(url);
        if !api_key.trim().is_empty() {
            request = request.bearer_auth(api_key.trim());
        }
        let socket = tokio::time::timeout(SETUP_TIMEOUT, async {
            let mut socket = websocket::upgrade(request, NAME).await?;
            let mut transcription = json!({"model": model});
            if !prompt.trim().is_empty() {
                transcription["prompt"] = json!(prompt.trim());
            }
            send(
                &mut socket,
                json!({
                    "type": "session.update",
                    "session": {"type": "transcription", "audio": {"input": {
                        "format": {"type": "audio/pcm", "rate": SAMPLE_RATE},
                        "transcription": transcription,
                        "turn_detection": null
                    }}}
                }),
            )
            .await?;
            while read_event(&mut socket).await?["type"] != "session.updated" {}
            Ok::<_, anyhow::Error>(socket)
        })
        .await
        .context("OpenAI Realtime transcription setup timed out")??;

        Ok(Arc::new(Self(StreamingPcm::spawn(
            NAME,
            task_spawner,
            |commands, cancelled| {
                run(
                    socket,
                    commands,
                    cancelled,
                    partials,
                    TranscriptProgress::default(),
                )
            },
        ))))
    }

    pub(crate) async fn finish(&self) -> Result<RawTranscript> {
        self.0.finish().await
    }

    pub(crate) fn cancel(&self) {
        self.0.cancel();
    }
}

impl AudioConsumer for OpenaiRealtimeASR {
    fn consume_pcm_chunk(&self, pcm: &[u8]) {
        self.0.consume_pcm_chunk(pcm);
    }
}

pub(crate) fn endpoint(base_url: &str) -> Result<Url> {
    let base_url = base_url.trim();
    let mut url = Url::parse(if base_url.is_empty() {
        "https://api.openai.com/v1"
    } else {
        base_url
    })
    .map_err(|_| anyhow::anyhow!("invalid OpenAI Realtime endpoint"))?;
    let scheme = match url.scheme() {
        "https" | "wss" => "https",
        "http" | "ws" => "http",
        _ => bail!("OpenAI Realtime requires an HTTP(S) or WS(S) endpoint"),
    };
    url.set_scheme(scheme)
        .map_err(|_| anyhow::anyhow!("invalid OpenAI Realtime endpoint"))?;
    if !url.username().is_empty() || url.password().is_some() {
        bail!("OpenAI Realtime endpoint must not contain credentials");
    }
    url.set_fragment(None);
    crate::endpoint_security::validate_http_endpoint(url.as_str())
        .map_err(|_| anyhow::anyhow!("invalid OpenAI Realtime endpoint"))?;
    let path = url.path().trim_end_matches('/');
    if !path.ends_with("/realtime") {
        let root = path.strip_suffix("/audio/transcriptions").unwrap_or(path);
        let root = if root.is_empty() { "/v1" } else { root };
        url.set_path(&format!("{root}/realtime"));
    }
    let query: Vec<_> = url
        .query_pairs()
        .into_owned()
        .filter(|(key, _)| {
            !matches!(
                key.as_str(),
                "intent" | "model" | "api_key" | "key" | "access_token"
            )
        })
        .collect();
    url.query_pairs_mut()
        .clear()
        .extend_pairs(query)
        .append_pair("intent", "transcription");
    Ok(url)
}

async fn run(
    mut socket: Socket,
    commands: mpsc::Receiver<Command>,
    cancelled: watch::Receiver<Option<String>>,
    partials: Arc<dyn TextStreamSink>,
    progress: TranscriptProgress,
) -> Result<RawTranscript> {
    let result = tokio::select! {
        biased;
        reason = streaming_pcm::cancellation(cancelled, NAME) => Err(anyhow::anyhow!(reason)),
        result = transcribe(&mut socket, commands, partials, progress) => result,
    };
    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
    result
}

async fn transcribe(
    socket: &mut Socket,
    mut commands: mpsc::Receiver<Command>,
    partials: Arc<dyn TextStreamSink>,
    mut progress: TranscriptProgress,
) -> Result<RawTranscript> {
    let mut resampler = SpeechResampler::new(16_000, SAMPLE_RATE);
    let mut sent_samples = 0;
    let mut duration_ms = None;
    let mut item_id = None;
    let mut next_preview = Instant::now();
    let mut deadline = Instant::now() + Duration::from_secs(600) + FINAL_TIMEOUT;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => bail!("OpenAI Realtime transcription timed out"),
            _ = tokio::time::sleep_until(next_preview), if !progress.pending.is_empty() => {
                progress.publish(partials.as_ref())?;
                next_preview = Instant::now() + PREVIEW_INTERVAL;
            }
            event = read_event(socket) => {
                let event = event?;
                let id = event["item_id"].as_str();
                match event["type"].as_str() {
                    Some("input_audio_buffer.committed") if duration_ms.is_some() => {
                        if let Some(id) = id {
                            if item_id.as_deref() != Some(id) {
                                progress.reset_preview();
                            }
                            item_id = Some(id.to_owned());
                        }
                    }
                    Some("conversation.item.input_audio_transcription.delta")
                        if item_id.is_none() || item_id.as_deref() == id => {
                        if let Some(delta) = event["delta"].as_str() {
                            if item_id.is_none() {
                                item_id = id.map(str::to_owned);
                            }
                            progress.queue(delta)?;
                        }
                    }
                    Some("conversation.item.input_audio_transcription.completed")
                        if duration_ms.is_some() && (item_id.is_none() || item_id.as_deref() == id) => {
                        let text = event["transcript"].as_str().context("missing OpenAI Realtime transcript")?;
                        check_transcript_size(text.len())?;
                        progress.publish(partials.as_ref())?;
                        return Ok(RawTranscript {text: text.trim().to_owned(), duration_ms: duration_ms.unwrap()});
                    }
                    _ => {}
                }
            }
            command = commands.recv(), if duration_ms.is_none() => {
                match command {
                    Some(Command::Audio(bytes)) => {
                        let samples = resample(&mut resampler, &bytes, false);
                        sent_samples += samples.len();
                        append(socket, &samples).await?;
                    }
                    Some(Command::Finish {duration_ms: duration, silence}) => {
                        if silence {
                            return Ok(RawTranscript {text: String::new(), duration_ms: duration});
                        }
                        let mut tail = resample(&mut resampler, &[], true);
                        // The Realtime server requires at least 100 ms of committed audio.
                        tail.resize(tail.len().max((SAMPLE_RATE as usize / 10).saturating_sub(sent_samples)), 0);
                        append(socket, &tail).await?;
                        send(socket, json!({"type": "input_audio_buffer.commit"})).await?;
                        duration_ms = Some(duration);
                        deadline = Instant::now() + FINAL_TIMEOUT;
                    }
                    None => bail!("OpenAI Realtime audio source closed before commit"),
                }
            }
        }
    }
}

#[derive(Default)]
struct TranscriptProgress {
    delta_bytes: usize,
    preview_offset: u64,
    pending: String,
}

impl TranscriptProgress {
    fn queue(&mut self, text: &str) -> Result<()> {
        let total = self.delta_bytes + text.len();
        check_transcript_size(total)?;
        self.pending.push_str(text);
        self.delta_bytes = total;
        Ok(())
    }

    fn reset_preview(&mut self) {
        self.preview_offset = 0;
        self.pending.clear();
    }

    fn publish(&mut self, sink: &dyn TextStreamSink) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let text = std::mem::take(&mut self.pending);
        let offset = self.preview_offset;
        self.preview_offset += text.chars().count() as u64;
        sink.publish(TextStreamChunk { text, offset })
            .map_err(|_| anyhow::anyhow!("OpenAI Realtime preview delivery failed"))
    }
}

fn check_transcript_size(bytes: usize) -> Result<()> {
    if bytes > MAX_TRANSCRIPT_BYTES {
        bail!("OpenAI Realtime transcript exceeded the session size limit");
    }
    Ok(())
}

fn resample(resampler: &mut SpeechResampler, pcm: &[u8], finish: bool) -> Vec<i16> {
    let input: Vec<_> = pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|bytes| i16::from_le_bytes(*bytes) as f32 / 32_768.0)
        .collect();
    let mut output = Vec::new();
    resampler.push_into(&input, finish, &mut output);
    output
        .into_iter()
        .map(|sample| (sample * 32_768.0).round() as i16)
        .collect()
}

async fn append(socket: &mut Socket, pcm: &[i16]) -> Result<()> {
    if pcm.is_empty() {
        return Ok(());
    }
    let bytes: Vec<_> = pcm.iter().flat_map(|sample| sample.to_le_bytes()).collect();
    send(
        socket,
        json!({
            "type": "input_audio_buffer.append",
            "audio": base64::engine::general_purpose::STANDARD.encode(bytes)
        }),
    )
    .await
}

async fn send(socket: &mut Socket, event: Value) -> Result<()> {
    tokio::time::timeout(
        Duration::from_secs(5),
        socket.send(Message::text(event.to_string())),
    )
    .await
    .context("OpenAI Realtime write timed out")?
    .map_err(|_| anyhow::anyhow!("OpenAI Realtime write failed"))
}

async fn read_event(socket: &mut Socket) -> Result<Value> {
    loop {
        let message = socket
            .next()
            .await
            .context("OpenAI Realtime disconnected")?
            .map_err(|_| anyhow::anyhow!("OpenAI Realtime receive failed"))?;
        let event: Value = match message {
            Message::Text(text) => serde_json::from_str(&text),
            Message::Binary(bytes) => serde_json::from_slice(&bytes),
            Message::Close(_) => bail!("OpenAI Realtime disconnected"),
            _ => continue,
        }
        .map_err(|_| anyhow::anyhow!("invalid OpenAI Realtime event"))?;
        if matches!(
            event["type"].as_str(),
            Some("error" | "conversation.item.input_audio_transcription.failed")
        ) {
            bail!("OpenAI Realtime rejected the transcription request");
        }
        return Ok(event);
    }
}
