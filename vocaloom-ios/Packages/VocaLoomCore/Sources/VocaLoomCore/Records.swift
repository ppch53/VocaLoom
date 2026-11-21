import Foundation

/// Native rows can contain fields introduced by newer Mac builds.
public enum JSONValue: Codable, Equatable, Sendable {
  case null
  case bool(Bool)
  case number(Decimal)
  case string(String)
  case array([Self])
  case object([String: Self])
  public init(from decoder: Decoder) throws {
    let c = try decoder.singleValueContainer()
    if c.decodeNil() {
      self = .null
    } else if let x = try? c.decode(Bool.self) {
      self = .bool(x)
    } else if let x = try? c.decode(Decimal.self) {
      self = .number(x)
    } else if let x = try? c.decode(String.self) {
      self = .string(x)
    } else if let x = try? c.decode([Self].self) {
      self = .array(x)
    } else {
      self = .object(try c.decode([String: Self].self))
    }
  }
  public func encode(to encoder: Encoder) throws {
    var c = encoder.singleValueContainer()
    switch self {
    case .null: try c.encodeNil()
    case .bool(let x): try c.encode(x)
    case .string(let x): try c.encode(x)
    case .number(let x): try c.encode(x)
    case .array(let x): try c.encode(x)
    case .object(let x): try c.encode(x)
    }
  }
}
public struct Record: Codable, Equatable, Sendable, Identifiable {
  public var fields: [String: JSONValue]
  public init(_ fields: [String: JSONValue]) { self.fields = fields }
  public init(from decoder: Decoder) throws {
    fields = try decoder.singleValueContainer().decode([String: JSONValue].self)
    guard !id.isEmpty else { throw CoreFailure("数据缺少 id") }
  }
  public func encode(to encoder: Encoder) throws {
    var c = encoder.singleValueContainer()
    try c.encode(fields)
  }
  public func text(_ key: String, alias: String = "") -> String {
    if case .string(let value) = fields[key] ?? fields[alias] { return value }
    return ""
  }
  public var id: String { text("id") }
  public var enabled: Bool { fields["enabled"] != .bool(false) }
  public var hits: UInt64 {
    guard case .number(let n) = fields["hits"] ?? fields["hitCount"] else { return 0 }
    return NSDecimalNumber(decimal: n).uint64Value
  }
  public static func new(_ values: [String: String]) -> Record {
    var row = Record(values.mapValues { .string($0) })
    row.fields["id"] = .string(UUID().uuidString.lowercased())
    row.fields["createdAt"] = .string(Date().ISO8601Format())
    row.fields["enabled"] = .bool(true)
    return row
  }
}
