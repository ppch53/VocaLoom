import Foundation
import XCTest
@testable import OpenLessShared

/// Scripted text-message socket: `sent` records outbound events in order and
/// `incoming` replays the server's messages.
private final class ScriptedSocket: KeyboardRealtimeSocket, @unchecked Sendable {
  var sent: [[String: Any]] = []
  var incoming: [[String: Any]]
  init(incoming: [[String: Any]]) { self.incoming = incoming }

  func send(_ text: String) async throws {
    sent.append(try JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any] ?? [:])
  }

  func receive() async throws -> String {
    guard !incoming.isEmpty else { throw KeyboardCloudFailure.network }
    let event = incoming.removeFirst()
    return String(decoding: try JSONSerialization.data(withJSONObject: event), as: UTF8.self)
  }

  func cancel() {}
}

final class OpenAIRealtimeKeyboardASRTests: XCTestCase {
  private func pcm(_ samples: Int16...) -> Data {
    Data(samples.flatMap { [UInt8(truncatingIfNeeded: $0), UInt8(truncatingIfNeeded: $0 >> 8)] })
  }

  func testResampleProducesThreeHalvesLengthAndInterpolates() {
    let input = pcm(0, 1000, -1000, 500)
    let output = OpenAIRealtimeKeyboardASR.resample(input)
    XCTAssertEqual(output.count, 6) // 4 samples at 16 kHz -> 6 at 24 kHz
    XCTAssertEqual(output[0], 0)
    XCTAssertEqual(output[1], 666) // 1000 * 16000/24000
    XCTAssertEqual(output[2], 334) // 1000 - 666 (Int32 truncation toward zero)
    XCTAssertEqual(output[3], -1000)
    XCTAssertEqual(output[4], 0) // -1000 + 1500 * 16000/24000
    XCTAssertEqual(output[5], 500)
    XCTAssertTrue(OpenAIRealtimeKeyboardASR.resample(Data()).isEmpty)
  }

  func testRunSendsSessionAppendCommitAndReturnsTranscript() async throws {
    let socket = ScriptedSocket(incoming: [
      ["type": "session.updated"],
      ["type": "input_audio_buffer.committed"],
      ["type": "conversation.item.input_audio_transcription.delta", "delta": "你"],
      ["type": "conversation.item.input_audio_transcription.completed", "transcript": "你好"],
    ])
    // 1 000 samples at 16 kHz -> 1 500 at 24 kHz, padded to the 2 400 minimum.
    let transcript = try await OpenAIRealtimeKeyboardASR.run(
      Data(repeating: 0, count: 2_000), socket: socket, model: "gpt-live-transcribe",
      prompt: "词典词")

    XCTAssertEqual(transcript, "你好")
    XCTAssertEqual(socket.sent.first?["type"] as? String, "session.update")
    let session = try XCTUnwrap(socket.sent.first?["session"] as? [String: Any])
    let audio = try XCTUnwrap(session["audio"] as? [String: Any])
    let input = try XCTUnwrap(audio["input"] as? [String: Any])
    XCTAssertEqual((input["format"] as? [String: Any])?["rate"] as? Int, 24_000)
    let transcription = try XCTUnwrap(input["transcription"] as? [String: Any])
    XCTAssertEqual(transcription["model"] as? String, "gpt-live-transcribe")
    XCTAssertEqual(transcription["prompt"] as? String, "词典词")
    XCTAssertTrue(input["turn_detection"] is NSNull)

    let appends = socket.sent.filter { $0["type"] as? String == "input_audio_buffer.append" }
    XCTAssertEqual(appends.count, 1)
    let encoded = try XCTUnwrap(appends.first?["audio"] as? String)
    XCTAssertEqual(Data(base64Encoded: encoded)?.count, 4_800) // 2 400 padded samples
    XCTAssertEqual(socket.sent.last?["type"] as? String, "input_audio_buffer.commit")
  }

  func testRunChunksAppendsAtHalfSecondBoundaries() async throws {
    let socket = ScriptedSocket(incoming: [
      ["type": "session.updated"],
      ["type": "conversation.item.input_audio_transcription.completed", "transcript": "ok"],
    ])
    // 20 000 samples at 16 kHz -> 30 000 at 24 kHz -> three ≤12 000-sample appends.
    _ = try await OpenAIRealtimeKeyboardASR.run(Data(repeating: 1, count: 40_000),
      socket: socket, model: "gpt-live-transcribe", prompt: nil)
    let appends = socket.sent.filter { $0["type"] as? String == "input_audio_buffer.append" }
    XCTAssertEqual(appends.count, 3)
    let bytes = appends.compactMap { $0["audio"] as? String }
      .compactMap { Data(base64Encoded: $0)?.count }
    XCTAssertEqual(bytes, [24_000, 24_000, 12_000])
  }

  func testErrorEventFails() async {
    let socket = ScriptedSocket(incoming: [
      ["type": "session.updated"],
      ["type": "error", "error": ["message": "bad request"]],
    ])
    do {
      _ = try await OpenAIRealtimeKeyboardASR.run(Data(repeating: 0, count: 2_000),
        socket: socket, model: "gpt-live-transcribe", prompt: nil)
      XCTFail("expected failure")
    } catch {
      XCTAssertEqual(error as? KeyboardCloudFailure, .network)
    }
  }

  func testTranscriptionFailedEventFails() async {
    let socket = ScriptedSocket(incoming: [
      ["type": "session.updated"],
      ["type": "conversation.item.input_audio_transcription.failed"],
    ])
    do {
      _ = try await OpenAIRealtimeKeyboardASR.run(Data(repeating: 0, count: 2_000),
        socket: socket, model: "gpt-live-transcribe", prompt: nil)
      XCTFail("expected failure")
    } catch {
      XCTAssertEqual(error as? KeyboardCloudFailure, .network)
    }
  }
}
