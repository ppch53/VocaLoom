use super::*;
use crate::{asr::TranscriptCapture, TokioTaskSpawner};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::WebSocketStream;

async fn receive(socket: &mut WebSocketStream<TcpStream>) -> Value {
    let message = socket.next().await.unwrap().unwrap();
    serde_json::from_str(message.to_text().unwrap()).unwrap()
}

async fn reply(socket: &mut WebSocketStream<TcpStream>, event: Value) {
    socket.send(Message::text(event.to_string())).await.unwrap();
}

#[test]
fn websocket_endpoint_keeps_the_gateway_prefix_and_sets_transcription_intent() {
    assert_eq!(
        endpoint("").unwrap().as_str(),
        "https://api.openai.com/v1/realtime?intent=transcription"
    );
    assert_eq!(
        endpoint("wss://example.test/gateway/v3/realtime?tenant=a&intent=old&model=old")
            .unwrap()
            .as_str(),
        "https://example.test/gateway/v3/realtime?tenant=a&intent=transcription"
    );
    assert_eq!(
        endpoint("https://example.test/v1/audio/transcriptions")
            .unwrap()
            .path(),
        "/v1/realtime"
    );
    assert!(endpoint("wss://user:secret@example.test/v1/realtime").is_err());
}

#[test]
fn preview_offsets_are_character_based_and_an_item_reset_keeps_the_session_budget() {
    let mut progress = TranscriptProgress {
        delta_bytes: MAX_TRANSCRIPT_BYTES - 4,
        ..Default::default()
    };
    progress.queue("你").unwrap();
    progress.publish(&TranscriptCapture::default()).unwrap();
    assert_eq!(progress.preview_offset, 1);
    progress.queue("a").unwrap();

    progress.reset_preview();
    let error = progress.queue("private text").unwrap_err();
    assert_eq!(
        error.to_string(),
        "OpenAI Realtime transcript exceeded the session size limit"
    );
    assert_eq!(progress.delta_bytes, MAX_TRANSCRIPT_BYTES);
    assert_eq!(progress.preview_offset, 0);
    assert!(progress.pending.is_empty());
}

#[test]
fn final_transcript_size_is_checked_before_copying_or_trimming() {
    assert!(check_transcript_size(MAX_TRANSCRIPT_BYTES).is_ok());
    assert!(check_transcript_size(MAX_TRANSCRIPT_BYTES + 1).is_err());
}

#[tokio::test]
async fn reaching_the_transcript_limit_closes_the_session_and_returns_a_redacted_error() {
    tokio::time::timeout(Duration::from_secs(5), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            // The progress below starts at its byte limit. An ordinary next word
            // is enough to exercise the worker's failure and close path.
            reply(
                &mut socket,
                json!({
                    "type": "conversation.item.input_audio_transcription.delta",
                    "item_id": "fixture",
                    "delta": "example"
                }),
            )
            .await;
            assert!(matches!(socket.next().await, Some(Ok(Message::Close(_)))));
        });
        let socket = websocket::upgrade(crate::net::credential_http_for_url(&url).get(&url), NAME)
            .await
            .unwrap();
        let capture = Arc::new(TranscriptCapture::default());
        let progress = TranscriptProgress {
            delta_bytes: MAX_TRANSCRIPT_BYTES,
            ..Default::default()
        };
        let sink = capture.clone();
        let session =
            StreamingPcm::spawn(NAME, Arc::new(TokioTaskSpawner), |commands, cancelled| {
                run(socket, commands, cancelled, sink, progress)
            });
        server.await.unwrap();
        let result = session.finish().await;
        assert_eq!(
            result.err().unwrap().to_string(),
            "OpenAI Realtime transcript exceeded the session size limit"
        );
        capture.assert_snapshots(&[]);
    })
    .await
    .expect("transcription worker did not close after reaching its limit");
}

#[tokio::test]
async fn streams_resampled_pcm_and_uses_the_authoritative_committed_transcript() {
    tokio::time::timeout(Duration::from_secs(8), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/gateway/v1", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            // Tungstenite owns the handshake callback's HTTP error type.
            #[allow(clippy::result_large_err)]
            let mut socket = tokio_tungstenite::accept_hdr_async(stream, |request: &Request, response: Response| {
                assert_eq!(request.uri().path_and_query().unwrap().as_str(), "/gateway/v1/realtime?intent=transcription");
                assert_eq!(request.headers()["authorization"], "Bearer fixture-key");
                Ok(response)
            }).await.unwrap();
            let update = receive(&mut socket).await;
            let input = &update["session"]["audio"]["input"];
            assert_eq!(update["type"], "session.update");
            assert_eq!(update["session"]["type"], "transcription");
            assert_eq!(input["format"], json!({"type":"audio/pcm","rate":24000}));
            assert_eq!(input["transcription"]["model"], MODEL);
            assert!(input["turn_detection"].is_null());
            reply(&mut socket, json!({"type":"session.updated"})).await;

            let mut bytes = 0;
            loop {
                let event = receive(&mut socket).await;
                if event["type"] == "input_audio_buffer.commit" {
                    break;
                }
                assert_eq!(event["type"], "input_audio_buffer.append");
                let pcm = base64::engine::general_purpose::STANDARD.decode(event["audio"].as_str().unwrap()).unwrap();
                assert_eq!(pcm.len() % 2, 0);
                if bytes == 0 {
                    assert!(pcm.iter().any(|value| *value != 0));
                    reply(&mut socket, json!({"type":"conversation.item.input_audio_transcription.delta","item_id":"one","delta":"partial"})).await;
                }
                bytes += pcm.len();
            }
            assert_eq!(bytes, 9_600);
            reply(&mut socket, json!({"type":"input_audio_buffer.committed","item_id":"one"})).await;
            reply(&mut socket, json!({"type":"conversation.item.input_audio_transcription.completed","item_id":"other","transcript":"wrong item"})).await;
            reply(&mut socket, json!({"type":"conversation.item.input_audio_transcription.completed","item_id":"one","transcript":"final transcript"})).await;
            let _ = socket.next().await;
        });

        let capture = Arc::new(TranscriptCapture::default());
        let asr = OpenaiRealtimeASR::connect(&endpoint, "fixture-key", MODEL, "", capture.clone(), Arc::new(TokioTaskSpawner)).await.unwrap();
        let pcm: Vec<_> = (0..3_200).flat_map(|_| 4_000i16.to_le_bytes()).collect();
        for chunk in pcm.chunks(513) {
            asr.consume_pcm_chunk(chunk);
        }
        let transcript = asr.finish().await.unwrap();
        assert_eq!(transcript.text, "final transcript");
        assert_eq!(transcript.duration_ms, 200);
        capture.assert_snapshots(&["partial"]);
        server.await.unwrap();
    }).await.expect("OpenAI Realtime mock stalled");
}
