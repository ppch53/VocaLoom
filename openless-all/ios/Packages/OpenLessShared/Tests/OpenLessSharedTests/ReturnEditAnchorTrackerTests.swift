import Foundation
import Testing
@testable import OpenLessShared

struct ReturnEditAnchorTrackerTests {
  private let document = UUID()
  private let receipt = UUID()
  private let left = "Planning: "
  private let right = " (end)"
  private let original = "Consider Vocal Room tomorrow."
  private let edited = "Consider VocaLoom tomorrow."

  private func armed(after: String? = nil) -> ReturnEditAnchorTracker {
    var tracker = ReturnEditAnchorTracker()
    tracker.arm(document: document, receipt: receipt, inserted: original,
      beforeInsertion: left, afterInsertion: right, visibleBefore: left + original,
      visibleAfter: after ?? right, uptime: 100)
    return tracker
  }

  @Test func onlyInteriorEditsSettleAndTheReceiptIsSingleUse() {
    var tracker = armed()
    let change = tracker.settle(document: document, before: left + edited, after: right,
      sensitive: false, hasSelection: false, uptime: 110)
    #expect(change == ReturnEdit(receipt: receipt, original: original, edited: edited))
    #expect(tracker.settle(document: document, before: left + edited, after: right,
      sensitive: false, hasSelection: false, uptime: 111) == nil)
  }

  @Test func ambiguousMissingTruncatedOrRewrittenFieldsAreDiscarded() {
    for (before, after) in [(nil, nil), (edited, right), (left + edited, " (en"),
      (left + left + edited, right), (left + "Rewritten completely.", right),
      (left + edited + right, right), (left + original, right), (left + edited, right + "!")] {
      var tracker = armed()
      #expect(tracker.settle(document: document, before: before, after: after,
        sensitive: false, hasSelection: false, uptime: 110) == nil)
    }
    var truncated = armed(after: " (")
    #expect(truncated.settle(document: document, before: left + edited, after: right,
      sensitive: false, hasSelection: false, uptime: 110) == nil)
  }

  @Test func authorizationFocusAndExpiryAreIndependentConditions() {
    for (doc, secure, selected, time) in [(UUID(), false, false, 110.0),
      (document, true, false, 110.0), (document, false, true, 110.0), (document, false, false, 400.0)] {
      var tracker = armed()
      #expect(tracker.settle(document: doc, before: left + edited, after: right,
        sensitive: secure, hasSelection: selected, uptime: time) == nil)
    }
  }
}
