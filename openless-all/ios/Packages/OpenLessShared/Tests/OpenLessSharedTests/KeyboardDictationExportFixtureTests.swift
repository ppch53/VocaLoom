import Foundation
import XCTest
@testable import OpenLessShared

/// Golden JSON written by `CoreHost` `keyboardDictationSnapshot`; the fixtures
/// pin the wire contract between the Rust core and this decoder.
final class KeyboardDictationExportFixtureTests: XCTestCase {
  private static let fixtureRevision = UUID(uuidString: "00000000-0000-4000-8000-000000000000")!

  private func export(_ name: String) throws -> KeyboardDictationExport {
    let url = try XCTUnwrap(Bundle.module.url(forResource: name,
      withExtension: "json", subdirectory: "Fixtures/KeyboardDictation"), name)
    return try JSONDecoder().decode(KeyboardDictationExport.self, from: Data(contentsOf: url))
  }

  private var dictation: KeyboardVoiceIntent { KeyboardVoiceIntent() }

  func testAllFixturesDecodeWithMatchingRevisions() throws {
    for name in ["asr-only", "chatcompletions-llm", "invalid-llm-headers",
      "multimodal-pipeline", "no-channels", "openai-compatible-asr",
      "openai-realtime-asr", "volcengine-asr"] {
      let export = try export(name)
      XCTAssertEqual(export.configuration.revision, Self.fixtureRevision, name)
      XCTAssertEqual(export.credentials.revision, Self.fixtureRevision, name)
    }
  }

  func testOpenAICompatibleASRFixture() throws {
    let export = try export("openai-compatible-asr")
    XCTAssertEqual(export.configuration.asr?.format, .whisper)
    XCTAssertEqual(export.configuration.llm?.format, .responses)
    XCTAssertEqual(export.credentials.asrQuery, "token=asr-query-fixture")
    XCTAssertTrue(export.configuration.allows(dictation))
  }

  func testASROnlyAllowsRawButRejectsLLMStyle() throws {
    let export = try export("asr-only")
    XCTAssertNotNil(export.configuration.asr)
    XCTAssertNil(export.configuration.llm)
    XCTAssertEqual(export.configuration.llmUnavailableReason, "noActiveChannel")
    XCTAssertTrue(export.configuration.allows(dictation)) // active style is builtin.raw
    let light = KeyboardVoiceIntent(stylePackID: "builtin.light")
    XCTAssertFalse(export.configuration.allows(light))
  }

  func testNoChannelsCarriesReasons() throws {
    let export = try export("no-channels")
    XCTAssertNil(export.configuration.asr)
    XCTAssertNil(export.configuration.llm)
    XCTAssertEqual(export.configuration.asrUnavailableReason, "noActiveChannel")
    XCTAssertEqual(export.configuration.llmUnavailableReason, "noActiveChannel")
    XCTAssertFalse(export.configuration.allows(dictation))
  }

  func testMultimodalPipelineReason() throws {
    let export = try export("multimodal-pipeline")
    XCTAssertNil(export.configuration.asr)
    XCTAssertEqual(export.configuration.asrUnavailableReason, "pipelineNotTraditional")
  }

  func testChatCompletionsLLMFixture() throws {
    let export = try export("chatcompletions-llm")
    let llm = try XCTUnwrap(export.configuration.llm)
    XCTAssertEqual(llm.format, .chatCompletions)
    XCTAssertEqual(llm.temperature ?? 0, 0.35, accuracy: 0.001)
    XCTAssertTrue(export.configuration.allows(KeyboardVoiceIntent(stylePackID: "builtin.light")))
  }

  func testInvalidLLMHeadersStillExportsSnapshot() throws {
    let export = try export("invalid-llm-headers")
    XCTAssertNotNil(export.configuration.asr)
    XCTAssertNil(export.configuration.llm)
    XCTAssertEqual(export.configuration.llmUnavailableReason, "invalidConfiguration")
    XCTAssertTrue(export.configuration.allows(dictation))
  }

  func testOpenAIRealtimeFixtureRoutesSecureWebSocket() throws {
    let export = try export("openai-realtime-asr")
    let asr = try XCTUnwrap(export.configuration.asr)
    XCTAssertEqual(asr.format, .openAIRealtime)
    XCTAssertEqual(asr.endpoint.absoluteString, "wss://relay.example/v1/realtime")
    XCTAssertTrue(asr.isSecure)
    XCTAssertEqual(export.credentials.asrQuery, "intent=transcription")
    XCTAssertEqual(export.credentials.asrHeaders["Authorization"], "Bearer asr-key-fixture")
    XCTAssertTrue(export.configuration.allows(dictation))
    XCTAssertTrue(export.configuration.allows(KeyboardVoiceIntent(stylePackID: "builtin.light")))
  }

  func testVolcengineFixture() throws {
    let export = try export("volcengine-asr")
    let asr = try XCTUnwrap(export.configuration.asr)
    XCTAssertEqual(asr.format, .volcengine)
    XCTAssertEqual(asr.endpoint.scheme, "wss")
    XCTAssertTrue(asr.isSecure)
    XCTAssertTrue(export.configuration.allows(dictation))
  }

  func testPayloadWithoutReasonKeysDecodes() throws {
    // Payload written by an older host: no *UnavailableReason keys.
    let json = """
      {"configuration":{"version":1,"revision":"00000000-0000-4000-8000-000000000000",
        "asr":null,"llm":null,"activeStyleID":"builtin.raw",
        "styles":[{"id":"builtin.raw","mode":"raw","prompt":""}],
        "dictionary":[],"sourceLanguage":"简体中文","developerMode":false},
       "credentials":{"revision":"00000000-0000-4000-8000-000000000000",
        "asrHeaders":{},"llmHeaders":{}}}
      """
    let export = try JSONDecoder().decode(KeyboardDictationExport.self, from: Data(json.utf8))
    XCTAssertNil(export.configuration.asrUnavailableReason)
    XCTAssertNil(export.configuration.llmUnavailableReason)
  }
}
