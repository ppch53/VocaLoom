//! Scripted transcription for host lifecycle tests. Production registers cloud adapters.
use super::*;

pub(super) struct FixtureTranscriber(pub(super) Arc<Broker>);
struct FixtureSpeechSession {
    broker: Arc<Broker>,
    id: SessionId,
}
impl TranscriptionEngine for FixtureTranscriber {
    fn start(
        &self,
        id: SessionId,
        _context: Arc<DictationContext>,
        partials: Arc<dyn TextStreamSink>,
    ) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>> {
        let broker = self.0.clone();
        Box::pin(async move {
            let provider = "fixture-asr";
            broker.partials.lock().unwrap().insert(id, partials);
            if let Err(err) = broker
                .request("speechStart", id, json!({"provider":provider}))
                .await
            {
                broker.partials.lock().unwrap().remove(&id);
                return Err(err);
            }
            Ok(Arc::new(FixtureSpeechSession { broker, id }) as Arc<dyn TranscriptionSession>)
        })
    }
}
impl AudioConsumer for FixtureSpeechSession {
    fn consume_pcm_chunk(&self, pcm: &[u8]) {
        let callback = *self.broker.callbacks.lock().unwrap();
        if let Some(callback) = callback {
            let id = CString::new(self.id.to_string()).unwrap();
            (callback.audio)(callback.context, id.as_ptr(), pcm.as_ptr(), pcm.len());
        }
    }
}
impl TranscriptionSession for FixtureSpeechSession {
    fn finish(&self) -> BoxFuture<'static, Result<TranscriptOutput, BackendError>> {
        let broker = self.broker.clone();
        let id = self.id;
        Box::pin(async move {
            let result = broker.request("speechFinish", id, Value::Null).await;
            broker.partials.lock().unwrap().remove(&id);
            let result = result?;
            let text = result["text"].as_str().ok_or_else(|| {
                error(
                    BackendErrorCode::InvalidArgument,
                    "invalid transcription response",
                )
            })?;
            if text.len() > 128 * 1024 {
                return Err(error(
                    BackendErrorCode::InvalidArgument,
                    "transcript too large",
                ));
            }
            Ok(TranscriptOutput {
                text: text.into(),
                duration_ms: result["durationMs"].as_u64().unwrap_or(0),
            })
        })
    }
    fn cancel(&self) -> BoxFuture<'static, Result<(), BackendError>> {
        let broker = self.broker.clone();
        let id = self.id;
        Box::pin(async move {
            broker.partials.lock().unwrap().remove(&id);
            broker
                .request("speechCancel", id, Value::Null)
                .await
                .map(|_| ())
        })
    }
}
