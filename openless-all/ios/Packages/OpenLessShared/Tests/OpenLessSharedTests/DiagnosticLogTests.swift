import Foundation
import Testing
@testable import OpenLessShared

struct DiagnosticLogTests {
  private func directory(_ name: String) -> URL {
    let url = FileManager.default.temporaryDirectory
      .appendingPathComponent("diagnostic-log-\(name)-\(UUID().uuidString)")
    try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    return url
  }

  private func dictation(_ id: String, polished: String? = nil) -> DiagnosticRecord {
    .dictation(.init(id: id, timestamp: "2026-12-06T13:16:46.917Z", platform: "ios",
      source: "keyboardDirect", polished: polished ?? "polished-\(id)"))
  }

  @Test func appendsNewestFirstAndSkipsMalformedLines() throws {
    let store = DiagnosticLogStore(directory: directory("append"))
    store.appendSync(dictation("first"))
    store.appendSync(dictation("second"))
    let records = store.entries()
    #expect(records.count == 2)
    guard case .dictation(let newest) = records[0] else { Issue.record(); return }
    #expect(newest.id == "second")
    // A malformed line is skipped, not fatal.
    let handle = try FileHandle(forWritingTo: store.fileURL!)
    handle.seekToEndOfFile(); try handle.write(contentsOf: Data("not json\n".utf8)); try handle.close()
    #expect(store.entries().count == 2)
  }

  @Test func trimsByCountKeepingNewest() {
    let store = DiagnosticLogStore(directory: directory("count"))
    for index in 0..<205 { store.appendSync(dictation("r\(index)")) }
    let records = store.entries()
    #expect(records.count == 200)
    guard case .dictation(let newest) = records[0], case .dictation(let oldest) = records.last
    else { Issue.record(); return }
    #expect(newest.id == "r204")
    #expect(oldest.id == "r5")
  }

  @Test func trimsByTotalSize() {
    let store = DiagnosticLogStore(directory: directory("size"))
    let fat = String(repeating: "字", count: 3_000)
    var written = 0
    while written < 900 {
      store.appendSync(dictation("s\(written)", polished: fat))
      written += 1
    }
    let size = (try? FileManager.default.attributesOfItem(atPath: store.fileURL!.path)[.size] as? Int) ?? 0
    #expect(size > 0 && size <= DiagnosticLogStore.maximumBytes)
    #expect(store.entries().count <= 200)
  }

  @Test func disabledStopsWritesAndReenableResumes() {
    let store = DiagnosticLogStore(directory: directory("toggle"))
    store.appendSync(dictation("on"))
    store.setEnabled(false)
    store.appendSync(dictation("off"))
    store.setEnabled(true)
    store.appendSync(dictation("on2"))
    #expect(store.entries().count == 2)
    #expect(store.isEnabled == true)
  }

  @Test func clearAndExport() throws {
    let store = DiagnosticLogStore(directory: directory("export"))
    store.appendSync(dictation("x"))
    let url = try #require(store.exportURL())
    #expect(url.lastPathComponent.hasPrefix("VocaLoom-diagnostic-logs-"))
    #expect(url.pathExtension == "jsonl")
    #expect((try? String(contentsOf: url))?.contains("\"kind\":\"dictation\"") == true)
    store.clear()
    #expect(store.entries().isEmpty)
    #expect(store.exportURL() == nil)
  }

  @Test func truncationNeverSplitsARedactionLabel() {
    let long = String(repeating: "a", count: 3_990) + " ⟪密钥⟫ tail"
    let clipped = DiagnosticRecord.truncate(long, limit: 4_000)
    #expect(clipped.count <= 4_000)
    #expect(!clipped.hasSuffix("⟪"))
    #expect(!clipped.contains("⟪密钥") || clipped.contains("⟪密钥⟫"))
    #expect(DiagnosticRecord.truncate("short", limit: 4_000) == "short")
  }

  /// The same JSONL line the Rust `diagnostic_log` tests produce.
  private let rustFixtureLine = """
    {"kind":"return_edit","id":"edit-parity","timestamp":"2026-12-06T13:16:46.917Z","platform":"ios","before":"use Vocalum","after":"use VocaLoom","diffSummary":"\\"Vocalum\\" → \\"VocaLoom\\""}
    """

  @Test func decodesTheRustFixtureWithIdenticalKeys() throws {
    let record = try JSONDecoder().decode(DiagnosticRecord.self, from: Data(rustFixtureLine.utf8))
    guard case .returnEdit(let edit) = record else { Issue.record("kind mismatch"); return }
    #expect(edit.kind == "return_edit")
    #expect(edit.id == "edit-parity")
    #expect(edit.timestamp == "2026-12-06T13:16:46.917Z")
    #expect(edit.platform == "ios")
    #expect(edit.before == "use Vocalum")
    #expect(edit.after == "use VocaLoom")
    #expect(edit.diffSummary == "\"Vocalum\" → \"VocaLoom\"")
    #expect(edit.skippedReason == nil)
  }

  @Test func signalGoldenVectors() {
    // 1 kHz sine at amplitude 16384 ≈ -9.0 dBFS; silence floors at -120.
    var pcm = Data()
    for frame in 0..<50 {
      for sample in 0..<320 {
        let t = Double(frame * 320 + sample) / 16_000
        var value = Int16(16384.0 * sin(2 * Double.pi * 1_000 * t))
        withUnsafeBytes(of: &value) { pcm.append(contentsOf: $0) }
      }
    }
    let stats = DiagnosticSignal.measure(pcm: pcm)
    #expect(stats != nil)
    #expect(abs((stats?.avgRmsDb ?? 0) - -9.0) < 0.11)
    #expect(abs((stats?.peakRmsDb ?? 0) - -9.0) < 0.11)
    #expect(DiagnosticSignal.measure(pcm: Data(count: 640 * 4))?.avgRmsDb == -120)
    #expect(DiagnosticSignal.measure(pcm: Data(count: 100)) == nil)
  }

  @Test func dictationRecordLogsOnlyRedactedClipboardText() async throws {
    let store = DiagnosticLogStore(directory: directory("privacy"))
    let trace = KeyboardCloudDictationTrace()
    let asr = KeyboardDictationChannel(provider: "whisper", model: "whisper-1",
      endpoint: URL(string: "https://speech.example/v1")!, format: .whisper)
    let llm = KeyboardDictationChannel(provider: "custom_responses", model: "text-model",
      endpoint: URL(string: "https://text.example/v1/responses")!, format: .responses)
    let config = KeyboardDictationConfiguration(revision: UUID(), asr: asr, llm: llm,
      activeStyleID: "builtin.light",
      styles: [.init(id: "builtin.light", mode: "light", prompt: "polish")],
      dictionary: ["VocaLoom"], sourceLanguage: "en-US")
    let keys = KeyboardDictationCredentials(revision: config.revision,
      asrHeaders: [:], llmHeaders: [:])
    let client = KeyboardCloudDictation { request in
      switch request.url?.host {
      case "speech.example": return Data(#"{"text":"call back"}"#.utf8)
      case "text.example": return Data(#"{"output_text":"done"}"#.utf8)
      default: throw KeyboardCloudFailure.configuration
      }
    }
    let secret = "sk-liveSecretKey123"
    let idNumber = "11010519491231002X"
    let code = "042619"
    let history = try await client.process(Data(repeating: 1, count: 640),
      configuration: config, credentials: keys, intent: .init(stylePackID: "builtin.light"),
      cursor: nil, id: UUID(), createdAt: Date(),
      clipboard: ["Token \(secret)", "ID \(idNumber)", "code \(code)"], trace: trace)
    store.appendSync(.dictation(.init(
      id: history.id.uuidString, timestamp: DiagnosticLogStore.timestamp(), platform: "ios",
      source: "keyboardDirect", asrProvider: asr.provider, asrModel: asr.model,
      llmProvider: llm.provider, llmModel: llm.model,
      context: .init(clipboard: trace.clipboardContext,
        clipboardItemCount: trace.clipboardContext == nil ? nil : 3,
        dictionaryCount: config.dictionary.count),
      asrRaw: trace.asrRaw, polished: history.finalText)))
    let bytes = try String(contentsOf: store.fileURL!, encoding: .utf8)
    #expect(bytes.contains("⟪密钥⟫"))
    #expect(bytes.contains("⟪身份证号⟫"))
    #expect(bytes.contains("⟪验证码⟫"))
    #expect(!bytes.contains(secret))
    #expect(!bytes.contains(idNumber))
    #expect(!bytes.contains(code))
  }

  @Test func storeTruncatesLongFieldsBeforeWriting() throws {
    let store = DiagnosticLogStore(directory: directory("sanitize"))
    store.appendSync(.dictation(.init(
      id: "long", timestamp: "2026-12-06T13:16:46.917Z", platform: "ios",
      asrRaw: String(repeating: "a", count: 10_000))))
    store.appendSync(.decision(.init(
      id: "long-decision", timestamp: "2026-12-06T13:16:46.917Z", platform: "ios",
      rawOutput: String(repeating: "b", count: 5_000))))
    let records = store.entries()
    guard case .decision(let decision) = records[0],
      case .dictation(let record) = records[1] else { Issue.record(); return }
    #expect(record.asrRaw?.count == DiagnosticLogStore.maximumTextChars)
    #expect(decision.rawOutput?.count == DiagnosticLogStore.maximumRawOutputChars)
  }

  @Test func storeRedactsARawClipboardHandedDirectly() throws {
    let store = DiagnosticLogStore(directory: directory("sanitize-clipboard"))
    let secret = "sk-liveSecretKey123"
    let idNumber = "110101199003071234"
    let code = "482913"
    store.appendSync(.dictation(.init(
      id: "raw-clipboard", timestamp: "2026-12-06T13:16:46.917Z", platform: "ios",
      context: .init(clipboard: "\(secret) \(idNumber) 验证码 \(code)"))))
    let bytes = try String(contentsOf: store.fileURL!, encoding: .utf8)
    #expect(bytes.contains("⟪密钥⟫"))
    #expect(bytes.contains("⟪身份证号⟫"))
    #expect(bytes.contains("⟪验证码⟫"))
    #expect(!bytes.contains(secret))
    #expect(!bytes.contains(idNumber))
    #expect(!bytes.contains(code))
  }
}
