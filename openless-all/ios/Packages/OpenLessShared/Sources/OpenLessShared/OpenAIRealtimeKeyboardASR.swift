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

struct URLSessionRealtimeSocket: KeyboardRealtimeSocket, @unchecked Sendable {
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
    resample(samples: pcm.chunkedInt16())
  }

  static func waitForSessionUpdated(_ socket: any KeyboardRealtimeSocket) async throws {
    let deadline = Date().addingTimeInterval(15)
    while true {
      try Task.checkCancellation()
      guard Date() < deadline else { throw KeyboardCloudFailure.network }
      if (try await event(socket))["type"] as? String == "session.updated" { return }
    }
  }

  static func waitForTranscript(_ socket: any KeyboardRealtimeSocket) async throws -> String {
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

  static func event(_ socket: any KeyboardRealtimeSocket) async throws -> [String: Any] {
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

  static func send(_ socket: any KeyboardRealtimeSocket,
    _ object: [String: Any]
  ) async throws {
    let data = try JSONSerialization.data(withJSONObject: object)
    try await socket.send(String(decoding: data, as: UTF8.self))
  }

  static func sessionUpdate(model: String, prompt: String?) -> [String: Any] {
    var transcription: [String: Any] = ["model": model]
    if let prompt, !prompt.isEmpty { transcription["prompt"] = prompt }
    return [
      "type": "session.update",
      "session": ["type": "transcription", "audio": ["input": [
        "format": ["type": "audio/pcm", "rate": sessionRate],
        "transcription": transcription,
        "turn_detection": NSNull(),
      ]]],
    ]
  }
}

/// Emits the same 24 kHz samples as `resample` while PCM is still arriving.
/// Only the interpolation window is retained, so a 300 s session stays O(1)
/// in keyboard RAM and remains bit-identical to the batch path.
struct OpenAIRealtimeIncrementalResampler {
  private var window: [Int16] = []
  private var baseIndex = 0
  private var inputCount = 0
  private var emitted = 0

  var retainedSampleCount: Int { window.count }

  mutating func push(_ pcm: Data, finished: Bool) -> [Int16] {
    let samples = pcm.chunkedInt16()
    window.append(contentsOf: samples)
    inputCount += samples.count
    return emit(finished: finished)
  }

  private mutating func emit(finished: Bool) -> [Int16] {
    guard inputCount > 0 else { return [] }
    var output = [Int16]()
    var j = emitted
    while true {
      let position = j * OpenAIRealtimeKeyboardASR.inputRate
      if finished {
        guard position < inputCount * OpenAIRealtimeKeyboardASR.sessionRate else { break }
      }
      let index = position / OpenAIRealtimeKeyboardASR.sessionRate
      let remainder = position % OpenAIRealtimeKeyboardASR.sessionRate
      if !finished {
        if remainder == 0 {
          guard index < inputCount else { break }
        } else {
          guard index + 1 < inputCount else { break }
        }
      } else {
        guard index < inputCount else { break }
      }
      let local = index - baseIndex
      guard local >= 0, local < window.count else { break }
      let current = Int32(window[local])
      let next: Int32
      if index + 1 < inputCount, local + 1 < window.count {
        next = Int32(window[local + 1])
      } else {
        next = current
      }
      output.append(Int16(clamping: current + (next - current) * Int32(remainder)
        / Int32(OpenAIRealtimeKeyboardASR.sessionRate)))
      j += 1
    }
    emitted = j
    trimWindow()
    return output
  }

  private mutating func trimWindow() {
    guard inputCount > 0 else { return }
    let nextIndex = (emitted * OpenAIRealtimeKeyboardASR.inputRate)
      / OpenAIRealtimeKeyboardASR.sessionRate
    let keepFrom = min(nextIndex, inputCount - 1)
    let drop = keepFrom - baseIndex
    if drop > 0 {
      window.removeFirst(min(drop, window.count))
      baseIndex += drop
    }
  }
}

extension OpenAIRealtimeKeyboardASR {
  static func resample(samples input: [Int16]) -> [Int16] {
    guard !input.isEmpty else { return [] }
    var output = [Int16]()
    output.reserveCapacity(input.count * sessionRate / inputRate + 1)
    var j = 0
    while j * inputRate < input.count * sessionRate {
      let position = j * inputRate
      let index = position / sessionRate
      let remainder = position % sessionRate
      let current = Int32(input[index])
      let next = index + 1 < input.count ? Int32(input[index + 1]) : current
      output.append(Int16(clamping: current + (next - current) * Int32(remainder) / Int32(sessionRate)))
      j += 1
    }
    return output
  }
}

/// Live transcription: connect when capture starts, append PCM as it arrives,
/// commit only after the user stops talking.
actor OpenAIRealtimeLiveSession {
  private let socket: any KeyboardRealtimeSocket
  private let model: String
  private let prompt: String?
  private var resampler = OpenAIRealtimeIncrementalResampler()
  private var pending: [Int16] = []
  private var producedSamples = 0
  private var started = false
  private var closed = false

  init(socket: any KeyboardRealtimeSocket, model: String, prompt: String?) {
    self.socket = socket
    self.model = model
    self.prompt = prompt
  }

  func start() async throws {
    try await OpenAIRealtimeKeyboardASR.send(socket, OpenAIRealtimeKeyboardASR.sessionUpdate(model: model, prompt: prompt))
    try await OpenAIRealtimeKeyboardASR.waitForSessionUpdated(socket)
    started = true
  }

  func append(_ pcm: Data) async throws {
    guard started, !closed else { return }
    let samples = resampler.push(pcm, finished: false)
    producedSamples += samples.count
    pending.append(contentsOf: samples)
    try await flush(force: false)
  }

  func finish() async throws -> String {
    guard started, !closed else { throw KeyboardCloudFailure.network }
    let tail = resampler.push(Data(), finished: true)
    producedSamples += tail.count
    pending.append(contentsOf: tail)
    if producedSamples < OpenAIRealtimeKeyboardASR.minimumSamples {
      let pad = OpenAIRealtimeKeyboardASR.minimumSamples - producedSamples
      pending.append(contentsOf: [Int16](repeating: 0, count: pad))
      producedSamples += pad
    }
    try await flush(force: true)
    try await OpenAIRealtimeKeyboardASR.send(socket, ["type": "input_audio_buffer.commit"])
    closed = true
    return try await OpenAIRealtimeKeyboardASR.waitForTranscript(socket)
  }

  func cancel() {
    closed = true
    socket.cancel()
  }

  private func flush(force: Bool) async throws {
    while pending.count >= OpenAIRealtimeKeyboardASR.chunkSamples
      || (force && !pending.isEmpty) {
      let count = min(OpenAIRealtimeKeyboardASR.chunkSamples, pending.count)
      let chunk = pending.prefix(count).flatMap(\.littleEndianBytes)
      pending.removeFirst(count)
      try await OpenAIRealtimeKeyboardASR.send(socket, [
        "type": "input_audio_buffer.append",
        "audio": Data(chunk).base64EncodedString(),
      ])
    }
  }
}

extension Int16 {
  init(littleEndian bytes: (UInt8, UInt8)) {
    self.init(bitPattern: UInt16(bytes.0) | UInt16(bytes.1) << 8)
  }
  var littleEndianBytes: [UInt8] {
    [UInt8(truncatingIfNeeded: self), UInt8(truncatingIfNeeded: self >> 8)]
  }
}

extension Data {
  func chunkedInt16() -> [Int16] {
    var samples = [Int16]()
    samples.reserveCapacity(count / 2)
    var index = startIndex
    while index + 1 < endIndex {
      samples.append(Int16(littleEndian: (self[index], self[index + 1])))
      index += 2
    }
    return samples
  }
}
