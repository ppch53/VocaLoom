import Foundation

public enum ClipboardContextFilter {
  public static let limit = 2_400
  public static let prompt = "⟪⟫内为文本类型标签，仅供参考。"

  private static let keys = expression(
    #"(?is)-----BEGIN [^\r\n-]*PRIVATE KEY-----.*?(?:-----END [^\r\n-]*PRIVATE KEY-----|\z)|(?<![A-Za-z0-9_])(?:(?:sk-|ghp_|github_pat_|AIza)[A-Za-z0-9_-]{4,}|eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+)"#
  )
  private static let urls = expression(#"(?i)(?:[a-z][a-z0-9+.-]*://|www\.)[^\s<>\p{Han}]+"#)
  private static let numbers: [(NSRegularExpression, String)] = [
    (expression(#"(?<![0-9])[1-9][0-9]{5}(?:18|19|20)[0-9]{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12][0-9]|3[01])[0-9]{3}[0-9Xx](?![A-Za-z0-9])"#), "⟪身份证号⟫"),
    (expression(#"(?<![0-9])(?:(?:\+?86[ -]?)?1[3-9][0-9][ -]?[0-9]{4}[ -]?[0-9]{4}|(?:\(0[1-9][0-9]{1,2}\)[ -]?|0[1-9][0-9]{1,2}-)[1-9][0-9]{6,7}|(?:\+1[ -]?)?(?:\([2-9][0-9]{2}\)[ -]?|[2-9][0-9]{2}[ .-])[0-9]{3}[ .-][0-9]{4}|\+[1-9][0-9]{0,2}(?:[ -][0-9]{2,4}){2,4})(?![0-9])"#), "⟪电话号码⟫"),
    (expression(#"(?<![A-Za-z0-9])(?:[0-9][ -]?){12,18}[0-9](?![A-Za-z0-9])"#), "⟪银行卡号⟫"),
    (expression(#"(?<![A-Za-z0-9])[0-9]{4,8}(?![A-Za-z0-9])"#), "⟪验证码⟫")
  ]

  public static func text(from items: some Sequence<String>) -> String? {
    var output = ""
    for item in items where item.utf8.count <= ClipboardHistoryEntry.maximumTextBytes {
      let input = item.replacingOccurrences(of: "\u{0000}", with: "")
        .trimmingCharacters(in: .whitespacesAndNewlines)
      guard !input.isEmpty else { continue }
      let redacted = redact(input)
      if !output.isEmpty { output += "\n\n" }
      output += redacted
      if output.unicodeScalars.count >= limit { break }
    }
    var clipped = String(output.unicodeScalars.prefix(limit))
    if clipped.unicodeScalars.count < output.unicodeScalars.count,
      let opening = clipped.lastIndex(of: "⟪"), !clipped[opening...].contains("⟫") {
      clipped.removeSubrange(opening...)
    }
    return clipped.isEmpty ? nil : clipped
  }

  private static func redact(_ text: String) -> String {
    let range = NSRange(text.startIndex..., in: text)
    var replacements = keys.matches(in: text, range: range).map { ($0.range, "⟪密钥⟫") }
    var protected = IndexSet()
    for occupied in replacements.map(\.0) + urls.matches(in: text, range: range).map(\.range) {
      protected.insert(integersIn: occupied.location..<NSMaxRange(occupied))
    }
    for (pattern, label) in numbers {
      for match in pattern.matches(in: text, range: range) {
        let indices = match.range.location..<NSMaxRange(match.range)
        guard !protected.intersects(integersIn: indices) else { continue }
        protected.insert(integersIn: indices)
        replacements.append((match.range, label))
      }
    }
    let result = NSMutableString(string: text)
    for (range, label) in replacements.sorted(by: { $0.0.location > $1.0.location }) {
      result.replaceCharacters(in: range, with: label)
    }
    return result as String
  }

  private static func expression(_ pattern: String) -> NSRegularExpression {
    // All expressions are fixed and covered by the filter tests.
    try! NSRegularExpression(pattern: pattern)
  }
}

/// Coordinates a single recording. The key is unrelated to the host text.
public struct KeyboardCursorContext: Codable, Equatable, Sendable {
  public let before: String
  public let after: String
  public let scene: UUID

  public init(before: String?, after: String?, scene: UUID) {
    self.before = String((before ?? "").unicodeScalars.suffix(600))
    self.after = String((after ?? "").unicodeScalars.prefix(200))
    self.scene = scene
  }
}

/// Continuity requires a successful insertion and the same observed caret
/// boundaries within a short interval. An unverifiable edge starts a new scene.
public struct KeyboardContextContinuity: Sendable {
  private struct Receipt: Sendable {
    let document: UUID
    let scene: UUID
    let before: String
    let after: String
    let expiry: TimeInterval
  }

  private var receipt: Receipt?
  public init() {}

  public mutating func capture(document: UUID, before: String?, after: String?,
    uptime: TimeInterval) -> KeyboardCursorContext {
    let previous = receipt
    let same = previous.map {
      $0.document == document && uptime < $0.expiry && $0.before == before && $0.after == after
    } ?? false
    if !same { reset() }
    return KeyboardCursorContext(before: before, after: after, scene: same ? (previous?.scene ?? UUID()) : UUID())
  }

  public mutating func acknowledge(document: UUID, scene: UUID, before: String?, after: String?,
    uptime: TimeInterval) {
    guard let before, let after, before.utf8.count <= 2_400, after.utf8.count <= 800,
      !before.isEmpty, !after.isEmpty, before.unicodeScalars.count < 600, after.unicodeScalars.count < 200 else {
      reset()
      return
    }
    receipt = Receipt(document: document, scene: scene, before: before, after: after, expiry: uptime + 120)
  }

  public mutating func reset() { receipt = nil }
}

public struct VolatileContextEndpoint: Codable, Equatable, Sendable {
  public let port: UInt16
  public let key: Data

  public init(port: UInt16, key: Data) {
    self.port = port
    self.key = key
  }
}
