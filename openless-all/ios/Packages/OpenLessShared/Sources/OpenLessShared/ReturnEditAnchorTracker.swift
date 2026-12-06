import Foundation

public struct ReturnEdit: Codable, Equatable, Sendable {
  public let receipt: UUID
  public let original: String
  public let edited: String

  public init(receipt: UUID, original: String, edited: String) {
    self.receipt = receipt
    self.original = original
    self.edited = edited
  }
}

/// Owns at most one in-memory receipt and the complete boundaries observed on
/// either side of its insertion. Partial, transformed, and ambiguous reads fail closed.
public struct ReturnEditAnchorTracker: Sendable {
  private struct Anchor: Sendable {
    let document: UUID
    let receipt: UUID
    let left: String
    let right: String
    let text: String
    let expires: TimeInterval
  }

  private var anchor: Anchor?
  public init() {}
  public mutating func reset() { anchor = nil }

  @discardableResult
  public mutating func arm(document: UUID, receipt: UUID, inserted: String, beforeInsertion: String?,
    afterInsertion: String?, visibleBefore: String?, visibleAfter: String?, uptime: TimeInterval) -> Bool {
    reset()
    guard let left = beforeInsertion, let right = afterInsertion, left.count >= 2, right.count >= 2,
      let visibleBefore, visibleBefore == left + inserted, visibleAfter == right,
      visibleBefore.utf8.count + right.utf8.count <= 3_200, visibleBefore.count < 600, right.count < 200,
      inserted.count >= 4, inserted.unicodeScalars.count <= 500,
      Self.occursOnce(inserted, in: visibleBefore + right),
      Self.occursOnce(left, in: visibleBefore + right), Self.occursOnce(right, in: visibleBefore + right)
    else { return false }
    anchor = Anchor(document: document, receipt: receipt, left: left, right: right, text: inserted, expires: uptime + 300)
    return true
  }

  public mutating func settle(document: UUID, before: String?, after: String?, sensitive: Bool,
    hasSelection: Bool, uptime: TimeInterval) -> ReturnEdit? {
    guard let anchor else { return nil }
    reset()
    guard !sensitive, !hasSelection, document == anchor.document, uptime < anchor.expires,
      anchor.expires - uptime <= 300, let before, let after,
      before.utf8.count + after.utf8.count <= 3_200, before.count < 600, after.count < 600 else { return nil }
    let observed = before + after
    guard observed.hasPrefix(anchor.left), observed.hasSuffix(anchor.right),
      observed.count > anchor.left.count + anchor.right.count,
      Self.occursOnce(anchor.left, in: observed), Self.occursOnce(anchor.right, in: observed) else { return nil }
    let edited = String(observed.dropFirst(anchor.left.count).dropLast(anchor.right.count))
    guard edited != anchor.text, !edited.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
      edited.unicodeScalars.count <= 500 else { return nil }
    let unchangedStart = zip(anchor.text, edited).prefix(while: { $0.0 == $0.1 }).count
    let oldTail = anchor.text.dropFirst(unchangedStart)
    let newTail = edited.dropFirst(unchangedStart)
    let unchangedEnd = zip(oldTail.reversed(), newTail.reversed()).prefix(while: { $0.0 == $0.1 }).count
    let removed = oldTail.count - unchangedEnd
    let added = newTail.count - unchangedEnd
    guard unchangedStart > 0 || unchangedEnd > 0, removed > 0, added > 0,
      removed * 2 <= anchor.text.count, removed + added <= max(4, anchor.text.count) else { return nil }
    return ReturnEdit(receipt: anchor.receipt, original: anchor.text, edited: edited)
  }

  private static func occursOnce(_ needle: String, in text: String) -> Bool {
    guard let first = text.range(of: needle, options: .literal) else { return false }
    let next = text.index(after: first.lowerBound)
    return text.range(of: needle, options: .literal, range: next..<text.endIndex) == nil
  }
}

public struct KeyboardLearnedWord: Codable, Equatable, Sendable {
  public let id: String
  public let phrase: String
  public var added: Bool?

  public init(id: String, phrase: String, added: Bool? = nil) {
    self.id = id
    self.phrase = phrase
    self.added = added
  }
}

public struct KeyboardLearnedWordAction: Codable, Equatable, Sendable {
  public enum Operation: String, Codable, Sendable { case accept, undo }
  public let id: String
  public let operation: Operation

  public init(id: String, operation: Operation) {
    self.id = id
    self.operation = operation
  }
}
