import Foundation
import Testing
@testable import OpenLessShared

struct KeyboardStreamingAndPolishTests {
  @Test func liveStreamingIsLimitedToExistingWebSocketAdapters() {
    #expect(KeyboardDictationChannel.Format.volcengine.supportsLiveStreaming)
    #expect(KeyboardDictationChannel.Format.openAIRealtime.supportsLiveStreaming)
    #expect(!KeyboardDictationChannel.Format.whisper.supportsLiveStreaming)
    #expect(!KeyboardDictationChannel.Format.dashScope.supportsLiveStreaming)
    #expect(!KeyboardDictationChannel.Format.dashScopeQwen.supportsLiveStreaming)
    #expect(!KeyboardDictationChannel.Format.geminiAudio.supportsLiveStreaming)
    #expect(!KeyboardDictationChannel.Format.audioChat.supportsLiveStreaming)
    #expect(KeyboardDictationConfiguration.captureLimitSeconds(for: .whisper) == 90)
    #expect(KeyboardDictationConfiguration.captureLimitSeconds(for: .openAIRealtime) == 300)
    #expect(KeyboardDictationConfiguration.captureLimitSeconds(for: .volcengine) == 300)
  }

  @Test func oldSnapshotsDefaultPolishSkipOffAndShortTextSkipMatchesCore() throws {
    let json = """
      {"configuration":{"version":1,"revision":"00000000-0000-4000-8000-000000000000",
        "asr":null,"llm":null,"activeStyleID":"builtin.raw",
        "styles":[{"id":"builtin.raw","mode":"raw","prompt":""}],
        "dictionary":[],"sourceLanguage":"zh","developerMode":false},
       "credentials":{"revision":"00000000-0000-4000-8000-000000000000",
        "asrHeaders":{},"llmHeaders":{}}}
      """
    let export = try JSONDecoder().decode(KeyboardDictationExport.self, from: Data(json.utf8))
    #expect(export.configuration.polishSkipMaxChars == 0)
    #expect(!export.configuration.skipsPolish(for: "你好", intent: .init()))

    let asr = KeyboardDictationChannel(provider: "whisper", model: "whisper-1",
      endpoint: URL(string: "https://speech.example/v1")!, format: .whisper)
    let llm = KeyboardDictationChannel(provider: "custom", model: "text",
      endpoint: URL(string: "https://text.example/v1/chat/completions")!, format: .chatCompletions)
    let style = KeyboardDictationConfiguration.Style(id: "builtin.light", mode: "light", prompt: "polish")
    let config = KeyboardDictationConfiguration(revision: UUID(), asr: asr, llm: llm,
      activeStyleID: style.id, styles: [style], dictionary: [], sourceLanguage: "zh",
      polishSkipMaxChars: 4)
    #expect(config.skipsPolish(for: "你好 呀", intent: .init()))
    #expect(!config.skipsPolish(for: "今天天气不错", intent: .init()))
    #expect(!config.skipsPolish(for: "你好", intent: .init(kind: .translation, targetLanguage: "en")))
  }

  @Test func streamedPolishAcceptsSSEAndFallsBackToJSON() throws {
    let sse = Data("""
      data: {"choices":[{"delta":{"content":"你"}}]}

      data: {"choices":[{"delta":{"content":"好"}}]}

      data: [DONE]

      """.utf8)
    #expect(try KeyboardCloudDictation.completion(from: sse, format: .chatCompletions) == "你好")
    #expect(try KeyboardCloudDictation.completion(from: Data(#"{"choices":[{"message":{"content":"完整"}}]}"#.utf8),
      format: .chatCompletions) == "完整")

    let responses = Data("""
      event: response.output_text.delta
      data: {"type":"response.output_text.delta","delta":"润色"}

      data: [DONE]

      """.utf8)
    #expect(try KeyboardCloudDictation.completion(from: responses, format: .responses) == "润色")
  }

  @Test func shortTranscriptSkipAvoidsTheLLMCall() async throws {
    let asr = KeyboardDictationChannel(provider: "whisper", model: "whisper-1",
      endpoint: URL(string: "https://speech.example/v1")!, format: .whisper)
    let llm = KeyboardDictationChannel(provider: "custom", model: "text",
      endpoint: URL(string: "https://text.example/v1/chat/completions")!, format: .chatCompletions)
    let style = KeyboardDictationConfiguration.Style(id: "builtin.light", mode: "light", prompt: "polish")
    let raw = KeyboardDictationConfiguration.Style(id: "builtin.raw", mode: "raw", prompt: "")
    let config = KeyboardDictationConfiguration(revision: UUID(), asr: asr, llm: llm,
      activeStyleID: style.id, styles: [style, raw], dictionary: [], sourceLanguage: "en",
      polishSkipMaxChars: 8)
    let client = KeyboardCloudDictation { request in
      if request.url?.host == "speech.example" { return Data(#"{"text":"hello"}"#.utf8) }
      Issue.record("polish should have been skipped")
      throw KeyboardCloudFailure.network
    }
    // Default dictation intents pin builtin.raw. Select the light pack so this
    // exercises skip-polish on a style that would otherwise call the LLM.
    let result = try await client.process(Data(repeating: 1, count: 640), configuration: config,
      credentials: .init(revision: config.revision, asrHeaders: [:], llmHeaders: [:]),
      intent: .init(stylePackID: style.id), cursor: nil, id: UUID(), createdAt: Date())
    #expect(result.rawTranscript == "hello")
    #expect(result.finalText == "hello")
  }

  @Test func streamedTranscriptSkipsASecondASRPass() async throws {
    let asr = KeyboardDictationChannel(provider: "openai-compatible", model: "gpt-live-transcribe",
      endpoint: URL(string: "wss://relay.example/v1/realtime")!, format: .openAIRealtime)
    let raw = KeyboardDictationConfiguration.Style(id: "builtin.raw", mode: "raw", prompt: "")
    let config = KeyboardDictationConfiguration(revision: UUID(), asr: asr, llm: nil,
      activeStyleID: raw.id, styles: [raw], dictionary: [], sourceLanguage: "zh")
    let client = KeyboardCloudDictation { _ in
      Issue.record("live transcript should skip HTTP ASR")
      throw KeyboardCloudFailure.network
    }
    let pcm = Data(repeating: 1, count: 32_000 * 120)
    let result = try await client.process(pcm, configuration: config,
      credentials: .init(revision: config.revision, asrHeaders: [:], llmHeaders: [:]),
      intent: .init(), cursor: nil, id: UUID(), createdAt: Date(), transcript: "已经流式识别")
    #expect(result.rawTranscript == "已经流式识别")
    #expect(result.durationMs == 120_000)
    #expect(result.isValid)
  }

  @Test func httpAdaptersStillRejectAudioPastNinetySeconds() async throws {
    let asr = KeyboardDictationChannel(provider: "whisper", model: "whisper-1",
      endpoint: URL(string: "https://speech.example/v1")!, format: .whisper)
    let raw = KeyboardDictationConfiguration.Style(id: "builtin.raw", mode: "raw", prompt: "")
    let config = KeyboardDictationConfiguration(revision: UUID(), asr: asr, llm: nil,
      activeStyleID: raw.id, styles: [raw], dictionary: [], sourceLanguage: "zh")
    let client = KeyboardCloudDictation { _ in Data(#"{"text":"no"}"#.utf8) }
    await #expect(throws: KeyboardCloudFailure.noAudio) {
      try await client.process(Data(repeating: 1, count: 32_000 * 91), configuration: config,
        credentials: .init(revision: config.revision, asrHeaders: [:], llmHeaders: [:]),
        intent: .init(), cursor: nil, id: UUID(), createdAt: Date())
    }
  }

  @Test func incrementalResamplerMatchesTheBatchPath() {
    var pcm = Data()
    for sample in [Int16](arrayLiteral: 0, 1000, -1000, 500, 250, -250) {
      pcm.append(UInt8(truncatingIfNeeded: sample))
      pcm.append(UInt8(truncatingIfNeeded: sample >> 8))
    }
    var resampler = OpenAIRealtimeIncrementalResampler()
    var streamed = resampler.push(pcm.prefix(4), finished: false)
    streamed.append(contentsOf: resampler.push(pcm.suffix(from: 4), finished: true))
    #expect(streamed == OpenAIRealtimeKeyboardASR.resample(pcm))
  }

  @Test func incrementalResamplerKeepsOnlyASlidingWindow() {
    var resampler = OpenAIRealtimeIncrementalResampler()
    var streamed = [Int16]()
    var pcm = Data()
    for i in 0..<4_000 {
      let sample = Int16(i % 200)
      pcm.append(UInt8(truncatingIfNeeded: sample))
      pcm.append(UInt8(truncatingIfNeeded: sample >> 8))
      streamed.append(contentsOf: resampler.push(Data(pcm.suffix(2)), finished: false))
      #expect(resampler.retainedSampleCount <= 4)
    }
    streamed.append(contentsOf: resampler.push(Data(), finished: true))
    #expect(streamed == OpenAIRealtimeKeyboardASR.resample(pcm))
    #expect(resampler.retainedSampleCount <= 4)
  }

  @Test func handshakeBuffersEarlyPCMUntilTheSessionIsReady() async throws {
    let socket = GatedLiveSocket(incoming: [
      ["type": "session.updated"],
      ["type": "conversation.item.input_audio_transcription.completed", "transcript": "开头保住"],
    ])
    let streaming = try makeOpenAIStreaming(socket: socket)
    let start = Task { await streaming.start() }
    try await socket.waitUntilReceiveStarted()
    let early = patternedPCM(samples: 800, seed: 3)
    await streaming.append(early)
    #expect(socket.appendedSampleCount == 0)
    socket.releaseHandshake()
    await start.value
    #expect(await streaming.isReady)
    let transcript = await streaming.finish()
    #expect(transcript == "开头保住")
    #expect(socket.appendedPCM() == padded(OpenAIRealtimeKeyboardASR.resample(early)).flatMap(\.littleEndianBytes))
  }

  @Test func finishWaitsForHandshakeAndDrainsQueuedPCMInOrder() async throws {
    let socket = GatedLiveSocket(incoming: [
      ["type": "session.updated"],
      ["type": "conversation.item.input_audio_transcription.completed", "transcript": "顺序完整"],
    ])
    let streaming = try makeOpenAIStreaming(socket: socket)
    let pump = KeyboardStreamingPCMPump(streaming: streaming)
    pump.start()
    try await socket.waitUntilReceiveStarted()
    let first = patternedPCM(samples: 640, seed: 1)
    let second = patternedPCM(samples: 640, seed: 9)
    pump.yield(first)
    pump.yield(second)
    socket.releaseHandshake()
    let transcript = await pump.finish()
    #expect(transcript == "顺序完整")
    var pcm = first
    pcm.append(second)
    #expect(socket.appendedPCM() == padded(OpenAIRealtimeKeyboardASR.resample(pcm)).flatMap(\.littleEndianBytes))
  }

  @Test func finishDuringHandshakeStillUploadsAudioCapturedBeforeReady() async throws {
    let socket = GatedLiveSocket(incoming: [
      ["type": "session.updated"],
      ["type": "conversation.item.input_audio_transcription.completed", "transcript": "收尾"],
    ])
    let streaming = try makeOpenAIStreaming(socket: socket)
    let start = Task { await streaming.start() }
    try await socket.waitUntilReceiveStarted()
    let early = patternedPCM(samples: 320, seed: 5)
    await streaming.append(early)
    socket.releaseHandshake()
    let transcript = await streaming.finish()
    await start.value
    #expect(transcript == "收尾")
    #expect(socket.appendedPCM() == padded(OpenAIRealtimeKeyboardASR.resample(early)).flatMap(\.littleEndianBytes))
  }
}

private func makeOpenAIStreaming(socket: any KeyboardRealtimeSocket) throws -> KeyboardStreamingASR {
  let asr = KeyboardDictationChannel(provider: "openai-compatible", model: "gpt-live-transcribe",
    endpoint: URL(string: "wss://relay.example/v1/realtime")!, format: .openAIRealtime)
  let raw = KeyboardDictationConfiguration.Style(id: "builtin.raw", mode: "raw", prompt: "")
  let config = KeyboardDictationConfiguration(revision: UUID(), asr: asr, llm: nil,
    activeStyleID: raw.id, styles: [raw], dictionary: [], sourceLanguage: "zh")
  return try #require(KeyboardStreamingASR(configuration: config,
    credentials: .init(revision: config.revision, asrHeaders: [:], llmHeaders: [:]),
    openAISocket: socket))
}

private func patternedPCM(samples: Int, seed: Int16) -> Data {
  var data = Data()
  for i in 0..<samples {
    let sample = Int16(truncatingIfNeeded: Int(seed) * 17 + i)
    data.append(UInt8(truncatingIfNeeded: sample))
    data.append(UInt8(truncatingIfNeeded: sample >> 8))
  }
  return data
}

private func padded(_ samples: [Int16]) -> [Int16] {
  guard samples.count < OpenAIRealtimeKeyboardASR.minimumSamples else { return samples }
  return samples + [Int16](repeating: 0, count: OpenAIRealtimeKeyboardASR.minimumSamples - samples.count)
}

private final class GatedLiveSocket: KeyboardRealtimeSocket, @unchecked Sendable {
  private let lock = NSLock()
  private var incoming: [[String: Any]]
  private var sent: [[String: Any]] = []
  private var receiveStarted = false
  private var receiveWaiters: [CheckedContinuation<Void, Never>] = []
  private var handshakeGate: CheckedContinuation<Void, Never>?
  private var handshakeReleased = false

  init(incoming: [[String: Any]]) { self.incoming = incoming }

  var appendedSampleCount: Int { appendedPCM().count / 2 }

  func appendedPCM() -> [UInt8] {
    lock.lock()
    let events = sent
    lock.unlock()
    return events.compactMap { event -> [UInt8]? in
      guard event["type"] as? String == "input_audio_buffer.append",
        let audio = event["audio"] as? String,
        let data = Data(base64Encoded: audio) else { return nil }
      return Array(data)
    }.flatMap { $0 }
  }

  func waitUntilReceiveStarted() async throws {
    await withCheckedContinuation { continuation in
      lock.lock()
      if receiveStarted {
        lock.unlock()
        continuation.resume()
      } else {
        receiveWaiters.append(continuation)
        lock.unlock()
      }
    }
  }

  func releaseHandshake() {
    lock.lock()
    handshakeReleased = true
    let gate = handshakeGate
    handshakeGate = nil
    lock.unlock()
    gate?.resume()
  }

  func send(_ text: String) async throws {
    let event = try JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any] ?? [:]
    lock.lock()
    sent.append(event)
    lock.unlock()
  }

  func receive() async throws -> String {
    lock.lock()
    receiveStarted = true
    let waiters = receiveWaiters
    receiveWaiters.removeAll()
    let shouldWait = !handshakeReleased && incoming.first?["type"] as? String == "session.updated"
    lock.unlock()
    for waiter in waiters { waiter.resume() }
    if shouldWait {
      await withCheckedContinuation { continuation in
        lock.lock()
        if handshakeReleased {
          lock.unlock()
          continuation.resume()
        } else {
          handshakeGate = continuation
          lock.unlock()
        }
      }
    }
    lock.lock()
    guard !incoming.isEmpty else {
      lock.unlock()
      throw KeyboardCloudFailure.network
    }
    let event = incoming.removeFirst()
    lock.unlock()
    return String(decoding: try JSONSerialization.data(withJSONObject: event), as: UTF8.self)
  }

  func cancel() {}
}

private final class ScriptedLiveSocket: KeyboardRealtimeSocket, @unchecked Sendable {
  var sent: [[String: Any]] = []
  var incoming: [[String: Any]]
  init(incoming: [[String: Any]]) { self.incoming = incoming }
  func send(_ text: String) async throws {
    sent.append(try JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any] ?? [:])
  }
  func receive() async throws -> String {
    guard !incoming.isEmpty else { throw KeyboardCloudFailure.network }
    return String(decoding: try JSONSerialization.data(withJSONObject: incoming.removeFirst()), as: UTF8.self)
  }
  func cancel() {}
}

struct OpenAIRealtimeLiveSessionTests {
  @Test func liveSessionAppendsDuringCaptureThenCommits() async throws {
    let socket = ScriptedLiveSocket(incoming: [
      ["type": "session.updated"],
      ["type": "conversation.item.input_audio_transcription.completed", "transcript": "边说边识别"],
    ])
    let session = OpenAIRealtimeLiveSession(socket: socket, model: "gpt-live-transcribe", prompt: nil)
    try await session.start()
    try await session.append(Data(repeating: 0, count: 2_000))
    let transcript = try await session.finish()
    #expect(transcript == "边说边识别")
    #expect(socket.sent.first?["type"] as? String == "session.update")
    #expect(socket.sent.contains { $0["type"] as? String == "input_audio_buffer.append" })
    #expect(socket.sent.last?["type"] as? String == "input_audio_buffer.commit")
  }

  @Test func liveSessionPadsOnlyWhenTotalAudioIsShorterThanOneHundredMilliseconds() async throws {
    let short = ScriptedLiveSocket(incoming: [
      ["type": "session.updated"],
      ["type": "conversation.item.input_audio_transcription.completed", "transcript": "短"],
    ])
    let shortSession = OpenAIRealtimeLiveSession(socket: short, model: "gpt-live-transcribe", prompt: nil)
    try await shortSession.start()
    try await shortSession.append(Data(repeating: 1, count: 2_000))
    _ = try await shortSession.finish()
    let shortBytes = short.sent.compactMap { $0["audio"] as? String }.compactMap { Data(base64Encoded: $0)?.count }
    #expect(shortBytes.reduce(0, +) == OpenAIRealtimeKeyboardASR.minimumSamples * 2)

    let long = ScriptedLiveSocket(incoming: [
      ["type": "session.updated"],
      ["type": "conversation.item.input_audio_transcription.completed", "transcript": "长"],
    ])
    let longSession = OpenAIRealtimeLiveSession(socket: long, model: "gpt-live-transcribe", prompt: nil)
    try await longSession.start()
    // 8 000 samples at 16 kHz -> 12 000 samples at 24 kHz, enough to flush one
    // half-second chunk and leave a tail shorter than minimumSamples.
    let pcm = Data(repeating: 2, count: 16_000)
    try await longSession.append(pcm)
    _ = try await longSession.finish()
    let longBytes = long.sent.compactMap { $0["audio"] as? String }.compactMap { Data(base64Encoded: $0)?.count }
    #expect(longBytes.reduce(0, +) == OpenAIRealtimeKeyboardASR.resample(pcm).count * 2)
  }
}
