import Foundation
import Testing
@testable import OpenLessShared

struct KeyboardCloudDictationTests {
  private let asr = KeyboardDictationChannel(provider: "whisper", model: "whisper-1",
    endpoint: URL(string: "https://speech.example/v1")!, format: .whisper)
  private let llm = KeyboardDictationChannel(provider: "custom_responses", model: "text-model",
    endpoint: URL(string: "https://text.example/v1/responses")!, format: .responses)
  private let style = KeyboardDictationConfiguration.Style(id: "builtin.light", mode: "light",
    prompt: "Use short sentences.")
  private let raw = KeyboardDictationConfiguration.Style(id: "builtin.raw", mode: "raw", prompt: "")

  private func configuration(revision: UUID, developer: Bool = false) -> KeyboardDictationConfiguration {
    .init(revision: revision, asr: asr, llm: llm, activeStyleID: style.id, styles: [style, raw],
      dictionary: ["VocaLoom"], sourceLanguage: "en-US", translationTarget: "zh-Hans", developerMode: developer)
  }

  @Test func buildsASRAndModelRequestsWithOnlyTheirOwnCredentials() async throws {
    let config = configuration(revision: UUID())
    let keys = KeyboardDictationCredentials(revision: config.revision,
      asrHeaders: ["Authorization": "Bearer speech-fixture"], llmHeaders: ["Authorization": "Bearer text-fixture"],
      asrQuery: "tenant=audio%2Ffixture")
    let client = KeyboardCloudDictation { request in
      let body = try #require(request.httpBody)
      switch request.url?.host {
      case "speech.example":
        #expect(request.url?.absoluteString == "https://speech.example/v1/audio/transcriptions?tenant=audio%2Ffixture")
        #expect(request.value(forHTTPHeaderField: "Authorization") == "Bearer speech-fixture")
        #expect(request.value(forHTTPHeaderField: "Content-Type")?.hasPrefix("multipart/form-data") == true)
        #expect(body.range(of: Data("RIFF".utf8)) != nil)
        #expect(body.range(of: Data("VocaLoom".utf8)) != nil)
        return Data(#"{"text":"raw voice"}"#.utf8)
      case "text.example":
        #expect(request.value(forHTTPHeaderField: "Authorization") == "Bearer text-fixture")
        let json = try #require(JSONSerialization.jsonObject(with: body) as? [String: Any])
        #expect((json["instructions"] as? String)?.contains("Use short sentences.") == true)
        #expect((json["instructions"] as? String)?.hasSuffix("\n⟪⟫内为文本类型标签，仅供参考。") == true)
        let input = try #require(json["input"] as? String)
        #expect(input.contains("zh-Hans"))
        #expect(input.contains("raw voice"))
        #expect(input.contains("prefix context"))
        #expect(input.contains("⟪密钥⟫"))
        #expect(input.contains("⟪验证码⟫"))
        #expect(!input.contains("sk-sampleSecret"))
        #expect(!input.contains("042619"))
        #expect(json["store"] as? Bool == false)
        return Data(#"{"output":[{"type":"message","content":[{"type":"output_text","text":"处理完毕"}]}]}"#.utf8)
      default:
        Issue.record("Unexpected destination")
        throw KeyboardCloudFailure.configuration
      }
    }
    let result = try await client.process(Data(repeating: 1, count: 640),
      configuration: config, credentials: keys, intent: .init(kind: .translation, targetLanguage: "zh-Hans"),
      cursor: .init(before: "prefix context", after: nil, scene: UUID()), id: UUID(), createdAt: Date(),
      clipboard: ["Secret sk-sampleSecret", "Code 042619"])
    #expect(result.rawTranscript == "raw voice")
    #expect(result.finalText == "处理完毕")
    #expect(result.translated)
    #expect(result.durationMs == 20)
    #expect(result.stylePackID == style.id)
    #expect(result.isValid)
  }

  @Test func rejectsStaleCredentialsBeforeAnyRequestAndSurfacesProviderRejection() async throws {
    let config = configuration(revision: UUID())
    let stale = KeyboardDictationCredentials(revision: UUID(), asrHeaders: [:], llmHeaders: [:])
    let failing = KeyboardCloudDictation { _ in throw KeyboardCloudFailure.rejected(401) }
    let pcm = Data(repeating: 1, count: 640)
    await #expect(throws: KeyboardCloudFailure.configuration) {
      try await failing.process(pcm, configuration: config, credentials: stale, intent: .init(),
        cursor: nil, id: UUID(), createdAt: Date())
    }
    await #expect(throws: KeyboardCloudFailure.rejected(401)) {
      try await failing.process(pcm, configuration: config,
        credentials: .init(revision: config.revision, asrHeaders: [:], llmHeaders: [:]), intent: .init(),
        cursor: nil, id: UUID(), createdAt: Date())
    }
  }

  @Test func appGroupQueueCanRetryAndIsolatesDeveloperHistory() throws {
    let path = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    defer { try? FileManager.default.removeItem(at: path) }
    let url = path.appendingPathComponent("mailbox.sqlite")
    let keyboard = try Mailbox(url: url)
    let host = try Mailbox(url: url)
    let config = configuration(revision: UUID())
    try keyboard.set(config, for: KeyboardDictationConfiguration.mailboxKey)
    #expect(try host.value(KeyboardDictationConfiguration.self, for: KeyboardDictationConfiguration.mailboxKey) == config)

    let date = Date()
    let entry = KeyboardDictationHistory(id: UUID(), createdAt: date, rawTranscript: "raw", finalText: "finished",
      style: style, translated: false, durationMs: 250, asr: asr, llm: llm)
    var developerEntry = entry
    developerEntry.id = UUID()
    developerEntry.developerMode = true
    try keyboard.enqueueKeyboardHistory(entry)
    try keyboard.enqueueKeyboardHistory(entry)
    try keyboard.enqueueKeyboardHistory(developerEntry)
    #expect(try host.pendingKeyboardHistory() == [entry])
    #expect(try host.pendingKeyboardHistory() == [entry])
    #expect(try host.pendingKeyboardHistory(developerMode: true) == [developerEntry])
    try host.acknowledgeKeyboardHistory(entry.id)
    #expect(try keyboard.pendingKeyboardHistory().isEmpty)
  }

  @Test func volcengineFinalFrameIsBoundedAndUsesServerEndFlag() throws {
    let words = Data(#"{"result":{"text":"complete"}}"#.utf8)
    let interim = VolcengineKeyboardASR.frame(words, type: 0x91, sequence: 2, json: true)
    let final = VolcengineKeyboardASR.frame(words, type: 0x93, sequence: -3, json: true)
    #expect(try VolcengineKeyboardASR.parse(interim)?.final == false)
    #expect(try VolcengineKeyboardASR.parse(final)?.final == true)
    #expect(try VolcengineKeyboardASR.parse(final)?.text == "complete")
    #expect(throws: KeyboardCloudFailure.network) { try VolcengineKeyboardASR.parse(final.dropLast()) }
  }

  @Test func oldEnabledDefaultRequiresNewPiPOptInAndNewChoiceRoundTrips() throws {
    let old = try JSONDecoder().decode(KeyboardPreferences.self,
      from: Data(#"{"version":1,"backgroundKeepAlive":true,"automaticRecording":true}"#.utf8))
    #expect(!old.backgroundKeepAlive)
    #expect(old.automaticRecording)
    var optedIn = old
    optedIn.backgroundKeepAlive = true
    let data = try SharedContract.encode(optedIn)
    #expect(try SharedContract.decode(KeyboardPreferences.self, from: data) == optedIn)
  }
}
