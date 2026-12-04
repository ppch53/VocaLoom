import Foundation
import Testing
@testable import OpenLessShared

struct ClipboardContextFilterTests {
  @Test(arguments: ["1234", "87654321", "For staging sk-123456789", "ghp_documentationKey012345",
    "github_pat_123456", "AIzaABCDE01234567", "header eyJhbGciOiJ9.eyJzdWIiOiIxIn0.signature",
    "-----BEGIN PRIVATE KEY-----\ntext", "Card: 4111 1111 1111 1111", "https://example.com/path", "!!! 🎤"])
  func excludesSensitiveAndInvalidValues(_ input: String) {
    #expect(ClipboardContextFilter.text(from: [input]) == nil)
  }

  @Test func keepsSingleDeduplicatedBoundedText() {
    #expect(ClipboardContextFilter.text(from: ["first", "second"]) == nil)
    #expect(ClipboardContextFilter.text(from: ["  测试\t项目\n测试 项目\n  notes\u{0000} "]) == "测试 项目\nnotes")
    let long = String(repeating: "字", count: 3_001)
    #expect(ClipboardContextFilter.text(from: [long])?.count == 2_400)
    #expect(ClipboardContextFilter.text(from: [long + "\nsk-validSensitiveKey"]) == nil)
  }

  @Test func expiryUsesMonotonicTime() {
    let value = ClipboardContext(text: "Notes for product demo", uptime: 100)
    #expect(value.remaining(at: 100) == 60)
    #expect(value.remaining(at: 159) == 1)
    #expect(value.remaining(at: 160) == nil)
    #expect(value.remaining(at: 99) == nil)
  }

  @Test func layersFollowOnlyReceiptAndVerifiedBoundaries() {
    var continuity = KeyboardContextContinuity()
    let id = UUID()
    let first = continuity.capture(document: id, before: "prefix", after: "suffix", uptime: 0)
    #expect(continuity.capture(document: id, before: "prefix", after: "suffix", uptime: 1).scene != first.scene)
    continuity.acknowledge(document: id, scene: first.scene, before: "prefix inserted",
      after: "suffix", uptime: 2)
    #expect(continuity.capture(document: id, before: "prefix inserted", after: "suffix", uptime: 3).scene == first.scene)
    #expect(continuity.capture(document: UUID(), before: "prefix inserted", after: "suffix", uptime: 3).scene != first.scene)
    continuity.acknowledge(document: id, scene: first.scene, before: "prefix inserted",
      after: "suffix", uptime: 2)
    #expect(continuity.capture(document: id, before: "prefix inserted", after: "suffix", uptime: 123).scene != first.scene)
  }
}
