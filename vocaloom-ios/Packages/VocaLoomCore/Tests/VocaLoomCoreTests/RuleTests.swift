import XCTest

@testable import VocaLoomCore

final class RuleTests: XCTestCase {
  func testCorrections() {
    let r = [
      Record.new(["pattern": "app", "replacement": "App!"]),
      Record.new(["pattern": "第{num}次", "replacement": "No.{num}"]),
    ]
    XCTAssertEqual(TextRules.correct("pineapple APP第兩百次", rules: r), "pineapple App!No.兩百")
  }
  func testGuardAndContext() throws {
    var guardrail = OutputGuard("字")
    try guardrail.accept("苹果，苹果")
    XCTAssertThrowsError(try guardrail.accept("苹果"))
    XCTAssertEqual(TextRules.estimate(String(repeating: "界", count: 13)), 10)
    XCTAssertTrue(TextRules.fit(String(repeating: "甲乙", count: 3000), budget: 24).hasSuffix("乙"))
    XCTAssertTrue(TextRules.builtinPrompt.contains("{{HOTWORDS}}"))
  }
  func testLegacyAndUnknownKeys() throws {
    let src = Data(
      #"{"id":"1","phrase":"API","notes":"旧记录","hitCount":18446744073709551615,"extra":{"x":true}}"#
        .utf8)
    let entry = try JSONDecoder().decode(Record.self, from: src)
    XCTAssertEqual(entry.hits, UInt64.max)
    XCTAssertEqual(try JSONDecoder().decode(Record.self, from: JSONEncoder().encode(entry)), entry)
  }
}
