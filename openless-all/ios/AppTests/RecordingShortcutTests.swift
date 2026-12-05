import UIKit
import XCTest
@testable import VocaLoom

nonisolated final class RecordingShortcutTests: XCTestCase {
  @MainActor
  func testCompletionLeavesClipboardUntilExplicitCopy() throws {
    let controller = AppController.shared
    let clipboard = UIPasteboard.general
    let previousItems = clipboard.items
    let previousResult = controller.resultText
    let previousSnapshot = controller.snapshot
    defer {
      clipboard.items = previousItems
      controller.resultText = previousResult
      controller.snapshot = previousSnapshot
    }

    clipboard.string = "Existing clipboard contents"
    let changeCount = clipboard.changeCount
    let transcript = "Shortcut recording transcript"
    try controller.receiveShortcutResultForTesting(transcript)

    XCTAssertFalse(controller.shortcutRecording)
    XCTAssertTrue(controller.shortcutResultReady)
    XCTAssertEqual(controller.resultText, transcript)
    XCTAssertEqual(clipboard.changeCount, changeCount)
    XCTAssertEqual(clipboard.string, "Existing clipboard contents")

    HomeView.copyResult(controller.resultText)
    XCTAssertEqual(clipboard.string, transcript)
  }
}
