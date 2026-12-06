import Foundation
import Testing
@testable import OpenLessShared

struct ClipboardContextFilterTests {
  @Test func redactsInPlaceAndPreservesOrdinaryUrls() {
    let notes = "登录码 87654321，请拨 138 0013 8000，卡 4111 1111 1111 1111，身份证 11010519491231002X。"
    let keys = "sk-123456789, ghp_documentationKey012345, github_pat_123456, AIzaABCDE01234567, eyJhbGciOiJ9.eyJzdWIiOiIxIn0.signature"
    #expect(ClipboardContextFilter.text(from: [notes]) ==
      "登录码 ⟪验证码⟫，请拨 ⟪电话号码⟫，卡 ⟪银行卡号⟫，身份证 ⟪身份证号⟫。")
    #expect(ClipboardContextFilter.text(from: [keys]) == Array(repeating: "⟪密钥⟫", count: 5).joined(separator: ", "))
    let url = "https://example.com/123456?q=9000"
    #expect(ClipboardContextFilter.text(from: [url]) == url)
    #expect(ClipboardContextFilter.text(from: ["\(url)&key=sk-sampleKEY12", "1234"]) ==
      "\(url)&key=⟪密钥⟫\n\n⟪验证码⟫")
    #expect(ClipboardContextFilter.text(from: ["before\n-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----\nafter"])
      == "before\n⟪密钥⟫\nafter")
  }

  @Test func mergesSelectedTextAndBoundsOutput() {
    #expect(ClipboardContextFilter.text(from: ["first", "second"]) == "first\n\nsecond")
    #expect(ClipboardContextFilter.text(from: ["   "]) == nil)
    let long = String(repeating: "字", count: 3_001)
    #expect(ClipboardContextFilter.text(from: [long])?.count == 2_400)
    let prefix = String(repeating: "字", count: 2_396)
    #expect(ClipboardContextFilter.text(from: [prefix + " sk-validSensitiveKey"]) == prefix + " ")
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
