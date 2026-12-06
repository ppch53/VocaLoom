import OpenLessShared
import XCTest
@testable import VocaLoom

nonisolated final class KeyboardDictationKeychainTests: XCTestCase {
  @MainActor
  func testSignedAccessGroupReadUpdateAndRevisionMismatch() throws {
    let service = "com.vocaloom.ios.tests.keyboard-keychain." + UUID().uuidString
    let writer = KeyboardDictationKeychain(service: service)
    let reader = KeyboardDictationKeychain(service: service)
    defer { try? writer.clear() }

    let original = KeyboardDictationCredentials(revision: UUID(), asrHeaders: ["Authorization": "fixture"],
      llmHeaders: ["x-api-key": "fixture"])
    try writer.save(original)
    XCTAssertEqual(try reader.load(revision: original.revision), original)

    let replacement = KeyboardDictationCredentials(revision: UUID(), asrHeaders: [:], llmHeaders: [:])
    try writer.save(replacement)
    XCTAssertThrowsError(try reader.load(revision: original.revision))
    XCTAssertEqual(try reader.load(revision: replacement.revision), replacement)
    try writer.clear()
    XCTAssertThrowsError(try reader.load(revision: replacement.revision))
  }
}
