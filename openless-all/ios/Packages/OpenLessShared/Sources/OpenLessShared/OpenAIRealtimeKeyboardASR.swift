import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// Text-message WebSocket surface so the session flow is testable without a
/// live OpenAI Realtime endpoint.
protocol KeyboardRealtimeSocket: Sendable {
  func send(_ text: String) async throws
  /// Returns a text message; throws when the socket closes or errors.
  func receive() async throws -> String
  func cancel()
}

private struct URLSessionRealtimeSocket: KeyboardRealtimeSocket, @unchecked Sendable {
  let task: URLSessionWebSocketTask
  func send(_ text: String) async throws { try await task.send(.string(text)) }
  func receive() async throws -> String {
    switch try await task.receive() {
    case .string(let text): return text
    case .data(let data): return String(decoding: data, as: UTF8.self)
    @unknown default: throw KeyboardCloudFailure.network
    }
  }
  func cancel() { task.cancel(with: .normalClosure, reason: nil) }
}

/// OpenAI Realtime transcription over `input_audio_buffer` events, mirroring
/// `asr/openai_realtime.rs` in Core. PCM arrives at 16 kHz mono PCM16LE and is
/// resampled to the session's fixed 24 kHz rate.
enum OpenAIRealtimeKeyboardASR {
  static let inputRate = 16_000
  static let sessionRate = 24_000
  /// The Realtime server requires at least 100 ms of committed audio.
  static let minimumSamples = 2_400
  /// Appends are bounded to half a second of audio per message.
  static let chunkSamples = 12_000

  static func transcribe(_ pcm: Data, request: URLRequest, model: String,
    prompt: String?
  ) async throws -> String {
    let socket = KeyboardCloudDictation.session.webSocketTask(with: request)
    socket.maximumMessageSize = 384 * 1024
    let wrapped = URLSessionRealtimeSocket(task: socket)
    return try await withTaskCancellationHandler {
      let deadline = Task {
        do { try await Task.sleep(for: .seconds(45)) } catch { return }
        socket.cancel(with: .goingAway, reason: nil)
      }
      defer {
        deadline.cancel()
        socket.cancel(with: .normalClosure, reason: nil)
      }
      socket.resume()
      do {
        return try await run(pcm, socket: wrapped, model: model, prompt: prompt)
      } catch {
        socket.cancel(with: .goingAway, reason: nil)
        throw error
      }
    } onCancel: { socket.cancel(with: .goingAway, reason: nil) }
  }

  static func run(_ pcm: Data, socket: any KeyboardRealtimeSocket, model: String,
    prompt: String?
  ) async throws -> String {
    var transcription: [String: Any] = ["model": model]
    if let prompt, !prompt.isEmpty { transcription["prompt"] = prompt }
    try await send(socket, [
      "type": "session.update",
      "session": ["type": "transcription", "audio": ["input": [
        "format": ["type": "audio/pcm", "rate": sessionRate],
        "transcription": transcription,
        "turn_detection": NSNull(),
      ]]],
    ])
    try await waitForSessionUpdated(socket)
    var samples = resample(pcm)
    if samples.count < minimumSamples {
      samples.append(contentsOf: [Int16](repeating: 0, count: minimumSamples - samples.count))
    }
    var offset = samples.startIndex
    while offset < samples.endIndex {
      try Task.checkCancellation()
      let next = min(offset + chunkSamples, samples.endIndex)
      let chunk = samples[offset..<next].flatMap { $0.littleEndianBytes }
      try await send(socket, [
        "type": "input_audio_buffer.append",
        "audio": Data(chunk).base64EncodedString(),
      ])
      offset = next
    }
    try await send(socket, ["type": "input_audio_buffer.commit"])
    return try await waitForTranscript(socket)
  }

  /// Deterministic linear-interpolation 16 kHz → 24 kHz resampling of PCM16LE.
  static func resample(_ pcm: Data) -> [Int16] {
    let input = pcm.chunkedBytes().map { Int16(littleEndian: $0) }
    guard !input.isEmpty else { return [] }
    var output = [Int16]()
    output.reserveCapacity(input.count * sessionRate / inputRate + 1)
    var j = 0
    while j * inputRate < input.count * sessionRate {
      let position = j * inputRate // fixed-point in output-sample units
      let index = position / sessionRate
      let remainder = position % sessionRate
      let current = Int32(input[index])
      let next = index + 1 < input.count ? Int32(input[index + 1]) : current
      output.append(Int16(clamping: current + (next - current) * Int32(remainder) / Int32(sessionRate)))
      j += 1
    }
    return output
  }

  private static func waitForSessionUpdated(_ socket: any KeyboardRealtimeSocket) async throws {
    let deadline = Date().addingTimeInterval(15)
    while true {
      try Task.checkCancellation()
      guard Date() < deadline else { throw KeyboardCloudFailure.network }
      if (try await event(socket))["type"] as? String == "session.updated" { return }
    }
  }

  private static func waitForTranscript(_ socket: any KeyboardRealtimeSocket) async throws -> String {
    let deadline = Date().addingTimeInterval(20)
    while true {
      try Task.checkCancellation()
      guard Date() < deadline else { throw KeyboardCloudFailure.network }
      let event = try await event(socket)
      if event["type"] as? String == "conversation.item.input_audio_transcription.completed",
        let transcript = event["transcript"] as? String {
        return transcript
      }
    }
  }

  private static func event(_ socket: any KeyboardRealtimeSocket) async throws -> [String: Any] {
    let text = try await socket.receive()
    guard let event = try JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any] else {
      throw KeyboardCloudFailure.network
    }
    if let type = event["type"] as? String,
      type == "error" || type == "conversation.item.input_audio_transcription.failed" {
      throw KeyboardCloudFailure.network
    }
    return event
  }

  private static func send(_ socket: any KeyboardRealtimeSocket,
    _ object: [String: Any]
  ) async throws {
    let data = try JSONSerialization.data(withJSONObject: object)
    try await socket.send(String(decoding: data, as: UTF8.self))
  }
}

private extension Int16 {
  init(littleEndian bytes: (UInt8, UInt8)) {
    self.init(bitPattern: UInt16(bytes.0) | UInt16(bytes.1) << 8)
  }
  var littleEndianBytes: [UInt8] {
    [UInt8(truncatingIfNeeded: self), UInt8(truncatingIfNeeded: self >> 8)]
  }
}

private extension Data {
  func chunkedBytes() -> [(UInt8, UInt8)] {
    var pairs = [(UInt8, UInt8)]()
    pairs.reserveCapacity(count / 2)
    var index = startIndex
    while index + 1 < endIndex {
      pairs.append((self[index], self[index + 1]))
      index += 2
    }
    return pairs
  }
}
