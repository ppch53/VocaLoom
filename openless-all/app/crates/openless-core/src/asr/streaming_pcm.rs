//! Recording input shared by the manually committed transcription providers.

use std::future::Future;
use std::sync::Arc;

use anyhow::{Context, Result};
use parking_lot::Mutex;
use tokio::sync::{mpsc, oneshot, watch};

use super::{AudioConsumer, RawTranscript};
use crate::config::TaskSpawner;

const CHUNK_BYTES: usize = 3_200;
const MAX_AUDIO_BYTES: usize = 32_000 * 600;
// History retries can replay a complete recording synchronously.
const QUEUE_FRAMES: usize = MAX_AUDIO_BYTES / CHUNK_BYTES + 2;

pub(super) enum Command {
    Audio(Vec<u8>),
    Finish { duration_ms: u64, silence: bool },
}

struct AudioState {
    sender: Option<mpsc::Sender<Command>>,
    pending: Vec<u8>,
    bytes: usize,
    silence: bool,
}

/// Bounded PCM queue and lifecycle for one manually delimited recording.
pub(super) struct StreamingPcm {
    name: &'static str,
    audio: Mutex<AudioState>,
    result: Mutex<Option<oneshot::Receiver<Result<RawTranscript>>>>,
    shutdown: watch::Sender<Option<String>>,
}

impl StreamingPcm {
    pub(super) fn spawn<F>(
        name: &'static str,
        task_spawner: Arc<dyn TaskSpawner>,
        run: impl FnOnce(mpsc::Receiver<Command>, watch::Receiver<Option<String>>) -> F,
    ) -> Self
    where
        F: Future<Output = Result<RawTranscript>> + Send + 'static,
    {
        let (sender, receiver) = mpsc::channel(QUEUE_FRAMES);
        let (result_tx, result_rx) = oneshot::channel();
        let (shutdown, cancelled) = watch::channel(None);
        let worker = run(receiver, cancelled);
        task_spawner.spawn(Box::pin(async move {
            let _ = result_tx.send(worker.await);
        }));
        Self {
            name,
            audio: Mutex::new(AudioState {
                sender: Some(sender),
                pending: Vec::new(),
                bytes: 0,
                silence: true,
            }),
            result: Mutex::new(Some(result_rx)),
            shutdown,
        }
    }

    /// Queue the trailing PCM and stop marker in order, then await authoritative text.
    pub(super) async fn finish(&self) -> Result<RawTranscript> {
        let result = self
            .result
            .lock()
            .take()
            .with_context(|| format!("{} session already finished", self.name))?;
        let _cleanup = CancelOnDrop(self);
        {
            let mut audio = self.audio.lock();
            if let Some(sender) = audio.sender.take() {
                if !audio.pending.len().is_multiple_of(2) {
                    self.fail("audio ended with an incomplete PCM sample");
                } else {
                    let tail = std::mem::take(&mut audio.pending);
                    if !tail.is_empty() && sender.try_send(Command::Audio(tail)).is_err() {
                        self.fail("audio queue is unavailable");
                    }
                    let duration_ms = super::pcm::pcm_duration_ms_from_bytes(audio.bytes as u64);
                    let _ = sender
                        .try_send(Command::Finish {
                            duration_ms,
                            silence: audio.silence,
                        })
                        .map_err(|_| self.fail("audio queue is unavailable"));
                }
            }
        }
        result
            .await
            .with_context(|| format!("{} transcription worker stopped", self.name))?
    }

    /// Cancellation is synchronous and also interrupts a blocked socket write.
    pub(super) fn cancel(&self) {
        self.fail("transcription cancelled");
        let mut audio = self.audio.lock();
        audio.sender.take();
        audio.pending.clear();
    }

    fn fail(&self, reason: &'static str) {
        self.shutdown.send_if_modified(|current| {
            if current.is_some() {
                false
            } else {
                *current = Some(format!("{} {reason}", self.name));
                true
            }
        });
    }
}

impl AudioConsumer for StreamingPcm {
    fn consume_pcm_chunk(&self, pcm: &[u8]) {
        let mut audio = self.audio.lock();
        let Some(sender) = audio.sender.clone() else {
            return;
        };
        if pcm.is_empty() || self.shutdown.borrow().is_some() {
            return;
        }
        if pcm.len() > MAX_AUDIO_BYTES.saturating_sub(audio.bytes) {
            self.fail("recordings are limited to 10 minutes");
            return;
        }
        audio.bytes += pcm.len();
        audio.silence &= pcm.iter().all(|byte| *byte == 0);
        // Keep at most one incomplete frame outside the bounded worker queue.
        for chunk in pcm.chunks(CHUNK_BYTES) {
            audio.pending.extend_from_slice(chunk);
            if audio.pending.len() >= CHUNK_BYTES {
                let tail = audio.pending.split_off(CHUNK_BYTES);
                let frame = std::mem::replace(&mut audio.pending, tail);
                if sender.try_send(Command::Audio(frame)).is_err() {
                    self.fail("audio queue overflowed or disconnected; retry the recording");
                    return;
                }
            }
        }
    }
}

impl Drop for StreamingPcm {
    fn drop(&mut self) {
        self.fail("transcription cancelled");
    }
}

/// A dropped finish future must stop its detached worker even if the session is retained.
struct CancelOnDrop<'a>(&'a StreamingPcm);

impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        self.0.fail("transcription cancelled");
    }
}

pub(super) async fn cancellation(
    mut cancelled: watch::Receiver<Option<String>>,
    name: &str,
) -> String {
    loop {
        if let Some(reason) = cancelled.borrow_and_update().as_ref() {
            return reason.clone();
        }
        if cancelled.changed().await.is_err() {
            return format!("{name} session dropped");
        }
    }
}
