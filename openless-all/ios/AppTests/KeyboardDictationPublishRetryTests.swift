import Foundation
import OpenLessShared
import XCTest
@testable import VocaLoom

nonisolated final class KeyboardDictationPublishRetryTests: XCTestCase {
  private let revision = UUID()
  private let now = Date()

  private func status(_ stage: KeyboardDictationPublishStatus.Stage,
    revision: UUID? = nil, updatedAt: Date? = nil
  ) -> KeyboardDictationPublishStatus {
    KeyboardDictationPublishStatus(stage: stage, updatedAt: updatedAt ?? now,
      revision: revision ?? self.revision)
  }

  @MainActor private func needsRetry(_ status: KeyboardDictationPublishStatus?,
    capabilitiesReady: Bool = true, revision: UUID? = nil
  ) -> Bool {
    AppController.keyboardDictationPublishNeedsRetry(capabilitiesReady: capabilitiesReady,
      status: status, revision: revision ?? self.revision, now: now)
  }

  @MainActor
  func testRetryDecisions() {
    XCTAssertTrue(needsRetry(nil))
    XCTAssertTrue(needsRetry(status(.published), capabilitiesReady: false))
    XCTAssertTrue(needsRetry(status(.published, revision: UUID())))
    XCTAssertFalse(needsRetry(status(.published)))

    // Transient stages for the live revision retry immediately.
    for stage in [KeyboardDictationPublishStatus.Stage.refreshing,
      .coreUnavailable, .sessionActive] {
      XCTAssertTrue(needsRetry(status(stage)), "\(stage)")
    }

    // Failures back off for 30 seconds.
    for stage in [KeyboardDictationPublishStatus.Stage.capabilityFailed,
      .snapshotFailed, .decodeFailed, .revisionMismatch, .credentialStoreFailed,
      .mailboxWriteFailed] {
      XCTAssertFalse(needsRetry(status(stage)), "\(stage)")
      XCTAssertFalse(needsRetry(status(stage, updatedAt: now.addingTimeInterval(-29))), "\(stage)")
      XCTAssertTrue(needsRetry(status(stage, updatedAt: now.addingTimeInterval(-30))), "\(stage)")
    }
  }
}
