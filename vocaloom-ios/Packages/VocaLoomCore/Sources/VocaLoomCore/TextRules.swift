import Foundation

public struct CoreFailure: LocalizedError, Sendable {
  public var errorDescription: String?
  public init(_ message: String) { errorDescription = message }
}

public enum TextRules {
  public static let learnedNote = "从手改中自动收集"

  public static func hotwords(_ entries: [Record]) -> [String] {
    var fresh: [Record] = []
    var ranked: [Record] = []
    for row in entries where row.enabled {
      if fresh.count < 5 && row.text("note", alias: "notes") != learnedNote {
        fresh.append(row)
      } else {
        ranked.append(row)
      }
    }
    var picked: [String: Record] = [:]
    var order: [String] = []
    for row in fresh + ranked.sorted(by: { $0.hits > $1.hits }) {
      let key = row.text("phrase").trimmed.lowercased()
      guard !key.isEmpty else { continue }
      if let prior = picked[key] {
        if row.hits > prior.hits { picked[key] = row }
      } else {
        order.append(key)
        picked[key] = row
      }
    }
    return order.compactMap { picked[$0]?.text("phrase") }
  }

  public static func correct(_ text: String, rules: [Record]) -> String {
    rules.filter(\.enabled).reduce(text) { input, rule in
      let pattern = rule.text("pattern").trimmed
      let replacement = rule.text("replacement")
      guard !pattern.isEmpty, pattern != replacement else { return input }
      let parts = pattern.components(separatedBy: "{num}")
      let escaped = NSRegularExpression.escapedPattern(for:)
      let expression: String
      if parts.count == 1 {
        guard !replacement.contains("{num}") else { return input }
        let body = pattern.unicodeScalars.map { scalar -> String in
          if (65...90).contains(scalar.value) || (97...122).contains(scalar.value) {
            let c = String(scalar)
            return "[" + c.lowercased() + c.uppercased() + "]"
          }
          return escaped(String(scalar))
        }.joined()
        func word(_ c: Unicode.Scalar?) -> Bool {
          guard let c else { return false }
          return c.isASCII && (CharacterSet.alphanumerics.contains(c) || c == "_")
        }
        expression =
          (word(pattern.unicodeScalars.first) ? "(?<![A-Za-z0-9_])" : "") + body
          + (word(pattern.unicodeScalars.last) ? "(?![A-Za-z0-9_])" : "")
      } else {
        guard parts.count == 2, !parts.allSatisfy(\.isEmpty) else { return input }
        expression = escaped(parts[0]) + "([0-9零〇一二两兩三四五六七八九十百千万萬亿億几幾]++)" + escaped(parts[1])
      }
      guard let regex = try? NSRegularExpression(pattern: expression) else { return input }
      let string = input as NSString
      var output = ""
      var offset = 0
      for match in regex.matches(in: input, range: NSRange(location: 0, length: string.length)) {
        output += string.substring(
          with: NSRange(location: offset, length: match.range.location - offset))
        output +=
          parts.count == 2
          ? replacement.replacingOccurrences(
            of: "{num}", with: string.substring(with: match.range(at: 1)))
          : replacement
        offset = NSMaxRange(match.range)
      }
      return output + string.substring(from: offset)
    }
  }

  public static func estimate(_ text: String) -> Int {
    let values = text.unicodeScalars
    guard !values.isEmpty else { return 0 }
    let ranges: [ClosedRange<UInt32>] = [
      0x3000...0x303f, 0x3040...0x30ff, 0x3400...0x4dbf, 0x4e00...0x9fff,
      0xac00...0xd7af, 0xf900...0xfaff, 0xff00...0xffef, 0x20000...0x2fa1f,
    ]
    let cjk = values.filter { s in ranges.contains { $0.contains(s.value) } }.count
    let count = Double(values.count)
    if Double(cjk) / count > 0.3 { return Int(ceil(count / 1.3)) }
    return Int(ceil(max(count / 4, Double(text.split(whereSeparator: \.isWhitespace).count) * 1.3)))
  }

  public static func fit(_ text: String, budget: Int = 1200, marker: String = "\n[…]\n") -> String {
    let scalars = Array(text.unicodeScalars.prefix(30_000))
    func string(_ slice: ArraySlice<Unicode.Scalar>) -> String {
      String(String.UnicodeScalarView(slice))
    }
    let clamped = string(scalars[...])
    if estimate(clamped) <= budget { return clamped }
    let remaining = budget - estimate(marker)
    if remaining <= 0 { return marker }
    var low = 0
    var high = scalars.count / 2
    var best = 0
    func candidate(_ keep: Int) -> String {
      string(scalars.prefix(keep)) + marker + string(scalars.suffix(keep))
    }
    for _ in 0..<10 where low <= high {
      let middle = (low + high) / 2
      if estimate(candidate(middle)) <= remaining {
        best = middle
        low = middle + 1
      } else {
        high = max(0, middle - 1)
      }
    }
    return candidate(best)
  }

  public static var builtinPrompt: String {
    guard let url = Bundle.module.url(forResource: "local-typeless", withExtension: "txt"),
      let prompt = try? String(contentsOf: url, encoding: .utf8)
    else { preconditionFailure("Missing bundled style") }
    return prompt.trimmingCharacters(in: .newlines)
  }
}

extension String {
  public var trimmed: String { trimmingCharacters(in: .whitespacesAndNewlines) }
}

public struct OutputGuard {
  private let source: [UInt32]
  private var counts: [[UInt32]: Int] = [:]
  private var normalized: [UInt32] = []
  private var count = 0
  private let limit: Int
  public init(_ input: String, translation: Bool = false) {
    source = input.unicodeScalars.compactMap(Self.normalize)
    let n = input.trimmed.unicodeScalars.count
    limit = translation ? max(320, n * 8 + 128) : max(64, n * 3 + 32)
  }
  private static func normalize(_ s: Unicode.Scalar) -> UInt32? {
    guard s.properties.isAlphabetic || s.properties.numericType != nil else { return nil }
    return (65...90).contains(s.value) ? s.value + 32 : s.value
  }
  public mutating func accept(_ delta: String) throws {
    for scalar in delta.unicodeScalars {
      count += 1
      guard count <= limit else { throw CoreFailure("润色超长") }
      guard let value = Self.normalize(scalar) else { continue }
      normalized.append(value)
      let n = normalized.count
      guard n >= 6 else { continue }
      for period in 2...min(64, n / 3) {
        let tail = normalized.suffix(period)
        guard tail.elementsEqual(normalized[n - 2 * period..<n - period]),
          tail.elementsEqual(normalized[n - 3 * period..<n - 2 * period]),
          tail.contains(where: { Unicode.Scalar($0)?.properties.isAlphabetic == true })
        else { continue }
        let key = Array(tail)
        if counts[key] == nil {
          counts[key] =
            source.count < period
            ? 0
            : (0...source.count - period).filter {
              source[$0..<$0 + period].elementsEqual(key)
            }.count
        }
        let allowed = counts[key] ?? 0
        var repeats = 3
        while repeats <= allowed, n >= (repeats + 1) * period,
          normalized[n - (repeats + 1) * period..<n - repeats * period].elementsEqual(key)
        { repeats += 1 }
        if repeats > allowed { throw CoreFailure("润色出现异常复读") }
      }
    }
  }
}
