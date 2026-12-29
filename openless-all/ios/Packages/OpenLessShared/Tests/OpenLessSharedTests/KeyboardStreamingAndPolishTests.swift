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
}
