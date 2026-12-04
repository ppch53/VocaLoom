import Foundation

/// The pending paste belongs to one recording and expires based on monotonic time.
public struct ClipboardContext: Equatable, Sendable {
  public let text: String
  public let expiresAt: TimeInterval

  public init(text: String, uptime: TimeInterval) {
    self.text = text
    self.expiresAt = uptime + 60
  }

  public func remaining(at uptime: TimeInterval) -> TimeInterval? {
    let remaining = expiresAt - uptime
    return remaining > 0 && remaining <= 60 ? remaining : nil
  }
}

public enum ClipboardContextFilter {
  public static let limit = 2_400

  public static func text(from items: [String]) -> String? {
    guard items.count == 1, let input = items.first, input.utf8.count <= 256 * 1024 else { return nil }
    var seen = Set<String>()
    let lines = input.components(separatedBy: .newlines).compactMap { line -> String? in
      let visible = line.unicodeScalars.filter { $0 == "\t" || !CharacterSet.controlCharacters.contains($0) }
      let normalized = String(String.UnicodeScalarView(visible)).split(whereSeparator: \.isWhitespace).joined(separator: " ")
      return !normalized.isEmpty && seen.insert(normalized).inserted ? normalized : nil
    }
    let text = lines.joined(separator: "\n")
    guard !text.isEmpty, text.unicodeScalars.contains(where: CharacterSet.letters.contains),
      !containsSensitiveText(text) else { return nil }
    return String(text.unicodeScalars.prefix(limit))
  }

  private static func containsSensitiveText(_ text: String) -> Bool {
    let patterns = [
      #"^\d{4,8}$"#,
      #"(?i)(?:\bsk-|\bghp_|\bgithub_pat_|\bAIza)[A-Za-z0-9_-]{4,}"#,
      #"\beyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+"#,
      #"(?i)-----BEGIN"#,
      #"(?<![0-9])(?:[0-9][ -]?){12,18}[0-9](?![0-9])"#,
      #"(?i)^(?:[a-z][a-z0-9+.-]*://|www\.)\S+$"#
    ]
    return patterns.contains { text.range(of: $0, options: .regularExpression) != nil }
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
