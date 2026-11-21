import AVFoundation
import XCTest

@testable import VocaLoomCore

final class ContractTests: XCTestCase {
  struct Fixtures: Decodable {
    struct Sign: Decodable { let authorization: String }
    struct Rule: Decodable { let input, pattern, replacement, output: String }
    struct Context: Decodable {
      let text: String
      let tokens: Int
    }
    struct Guard: Decodable { let source, output: String }
    struct Merge: Decodable { let base, local, remote, expected: [Record] }
    let sigv4: Sign, correction: [Rule], context: Context, merge: Merge
    let guardCase: Guard
    enum CodingKeys: String, CodingKey {
      case sigv4, correction, context, merge
      case guardCase = "guard"
    }
    static func load() throws -> Self {
      var root = URL(fileURLWithPath: #filePath)
      for _ in 0..<5 { root.deleteLastPathComponent() }
      return try JSONDecoder().decode(
        Self.self, from: Data(contentsOf: root.appending(path: "fixtures/contracts.json")))
    }
  }
  func testSharedContract() throws {
    let f = try Fixtures.load()
    for r in f.correction {
      XCTAssertEqual(
        TextRules.correct(
          r.input, rules: [Record.new(["pattern": r.pattern, "replacement": r.replacement])]),
        r.output)
    }
    XCTAssertEqual(TextRules.estimate(f.context.text), f.context.tokens)
    var guardrail = OutputGuard(f.guardCase.source)
    XCTAssertThrowsError(try guardrail.accept(f.guardCase.output))
    var base = Envelope()
    base.items = f.merge.base
    var remote = Envelope()
    remote.items = f.merge.remote
    XCTAssertEqual(
      try Envelope.merge(
        base: base, local: f.merge.local, remote: remote, device: "phone", dictionary: true
      ).items, f.merge.expected)
    var config = TransportConfig()
    config.endpoint = "https://unit.r2.cloudflarestorage.com"
    config.bucket = "words"
    config.accessKey = "EXAMPLE"
    let request = try ObjectClient(config: config, secret: "example-not-a-secret").request(
      "PUT", object: "dictionary.json", body: Data("{}".utf8), conditions: ["if-none-match": "*"],
      date: Date("2026-11-21T04:00:00Z", strategy: .iso8601))
    XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), f.sigv4.authorization)
  }
  func testTombstonesAndConflictHistory() throws {
    let v = Record(["id": .string("a"), "phrase": .string("word")])
    var base = Envelope()
    base.items = [v]
    let removed = try Envelope.merge(
      base: base, local: [], remote: base, device: "phone", dictionary: true)
    XCTAssertTrue(
      try Envelope.merge(
        base: base, local: [v], remote: removed, device: "long-offline", dictionary: true
      ).items.isEmpty)
    var edited = v
    edited.fields["phrase"] = .string("edited")
    let conflict = try Envelope.merge(
      base: base, local: [edited], remote: removed, device: "ipad", dictionary: true)
    XCTAssertEqual(conflict.conflicts["a"], [edited])
  }
  func testVocabularySeatsAndSpelling() {
    var manual = (1...6).map { Record.new(["phrase": "word\($0)"]) }
    var learned = Record.new(["phrase": "WORD1", "note": TextRules.learnedNote])
    learned.fields["hits"] = .number(90)
    manual.insert(learned, at: 0)
    XCTAssertEqual(
      TextRules.hotwords(manual), ["WORD1", "word2", "word3", "word4", "word5", "word6"])
  }
  func testSilenceAndSignal() throws {
    let url = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString + ".wav")
    defer { try? FileManager.default.removeItem(at: url) }
    let format = try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: 16000, channels: 1))
    func make(_ amplitude: Float) throws {
      let buffer = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 800))
      buffer.frameLength = 800
      for i in 0..<800 { buffer.floatChannelData![0][i] = amplitude * sin(Float(i) * 0.1) }
      let file = try AVAudioFile(forWriting: url, settings: format.settings)
      try file.write(from: buffer)
    }
    try make(0)
    XCTAssertFalse(try SpeechFile.containsSignal(url))
    try make(0.4)
    XCTAssertTrue(try SpeechFile.containsSignal(url))
  }
  func testLegacySeed() throws {
    let seed = try Envelope.importLegacy(
      Data(
        #"{"schemaVersion":1,"items":[{"id":"a","phrase":"a"}],"tombstones":{"a":"2020-01-01T00:00:00Z"}}"#
          .utf8))
    XCTAssertTrue(seed.items.isEmpty)
    XCTAssertEqual(seed.conflicts["a"]?.first?.id, "a")
  }
}
