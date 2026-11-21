import CryptoKit
import Foundation

public struct Revision: Codable, Equatable, Sendable, Comparable {
  public var counter: UInt64
  public var device: String
  public static func < (lhs: Self, rhs: Self) -> Bool {
    lhs.counter == rhs.counter ? lhs.device < rhs.device : lhs.counter < rhs.counter
  }
  static let zero = Self(counter: 0, device: "")
}
public struct Envelope: Codable, Equatable, Sendable {
  public var schemaVersion = 2
  public var items: [Record] = []
  public var itemMeta: [String: Revision] = [:]
  public var tombstones: [String: Revision] = [:]
  public var conflicts: [String: [Record]] = [:]
  public init() {}
  public static func decode(_ data: Data) throws -> Self {
    let value = try JSONDecoder().decode(Self.self, from: data)
    guard value.schemaVersion == 2 else { throw CoreFailure("同步数据版本不兼容") }
    _ = try index(value.items)
    return value
  }
  public static func importLegacy(_ data: Data) throws -> Self {
    struct Legacy: Decodable {
      let schemaVersion: Int
      let items: [Record]
      let tombstones: [String: String]
    }
    let old = try JSONDecoder().decode(Legacy.self, from: data)
    guard old.schemaVersion == 1 else { throw CoreFailure("旧版同步信封格式错误") }
    _ = try index(old.items)
    var out = Self()
    let stamp = Revision(counter: 1, device: "v1-import")
    out.tombstones = old.tombstones.mapValues { _ in stamp }
    for row in old.items {
      if out.tombstones[row.id] != nil {
        out.preserve(row)
      } else {
        out.items.append(row)
        out.itemMeta[row.id] = stamp
      }
    }
    return out
  }
  static func index(_ rows: [Record]) throws -> [String: Record] {
    var result: [String: Record] = [:]
    for row in rows {
      guard !row.id.isEmpty, result.updateValue(row, forKey: row.id) == nil else {
        throw CoreFailure("检测到重复或空 ID，同步已暂停")
      }
    }
    return result
  }
  mutating func preserve(_ row: Record) {
    if conflicts[row.id]?.contains(row) != true { conflicts[row.id, default: []].append(row) }
  }

  public static func merge(
    base: Self, local: [Record], remote: Self, device: String, dictionary: Bool
  ) throws -> Self {
    let prior = try index(base.items)
    let here = try index(local)
    var there = try index(remote.items)
    var next = remote
    for id in Set(prior.keys).union(here.keys).sorted() {
      let b = prior[id]
      let l = here[id]
      let r = there[id]
      guard l != b else { continue }
      let previous = max(base.itemMeta[id] ?? .zero, base.tombstones[id] ?? .zero)
      guard previous.counter < UInt64.max else { throw CoreFailure("同步版本已耗尽") }
      let stamp = Revision(counter: previous.counter + 1, device: device)
      let remoteStamp = remote.itemMeta[id] ?? .zero
      if let l {
        if next.tombstones[id] != nil {
          next.preserve(l)
          continue
        }
        guard let r, r != b, r != l else {
          there[id] = l
          next.itemMeta[id] = max(stamp, remoteStamp)
          continue
        }
        var merged = r
        var conflict = false
        for key in Set(l.fields.keys).union(r.fields.keys).union(b?.fields.keys.map { $0 } ?? []) {
          let old = b?.fields[key]
          let mine = l.fields[key]
          let theirs = r.fields[key]
          if mine == old || mine == theirs { continue }
          if theirs == old {
            merged.fields[key] = mine
          } else if key == "hits" || key == "hitCount", case .number(let a) = mine,
            case .number(let b) = theirs
          {
            merged.fields[key] = .number(max(a, b))
          } else {
            conflict = true
            if stamp > remoteStamp { merged.fields[key] = mine }
          }
        }
        if conflict {
          next.preserve(l)
          next.preserve(r)
        }
        there[id] = merged
        next.itemMeta[id] = max(stamp, remoteStamp)
      } else {
        if let r, r != b { next.preserve(r) }
        there.removeValue(forKey: id)
        next.itemMeta.removeValue(forKey: id)
        next.tombstones[id] = max(stamp, max(remoteStamp, next.tombstones[id] ?? .zero))
      }
    }
    if dictionary {
      let groups = Dictionary(grouping: there.values) { $0.text("phrase").trimmed.lowercased() }
      for (key, group) in groups where !key.isEmpty && group.count > 1 {
        let ranked = group.sorted { $0.hits == $1.hits ? $0.id < $1.id : $0.hits > $1.hits }
        for loser in ranked.dropFirst() {
          next.preserve(loser)
          next.tombstones[loser.id] = next.itemMeta.removeValue(forKey: loser.id) ?? .zero
          there.removeValue(forKey: loser.id)
        }
      }
    }
    // Preserve established native order. Prepend new local rows in their native order.
    let oldIDs = Set(remote.items.map(\.id))
    let order = local.filter { !oldIDs.contains($0.id) }.map(\.id) + remote.items.map(\.id)
    next.items = order.compactMap { there[$0] }
    return next
  }
}

public struct TransportConfig: Codable, Equatable, Sendable {
  public var endpoint = ""
  public var bucket = ""
  public var prefix = "vocaloom/sync/v2"
  public var accessKey = ""
  public var direct = true
  public init() {}
  public func url(_ object: String) throws -> URL {
    guard var url = URL(string: endpoint.trimmed), url.scheme == "https", url.host != nil,
      url.user == nil, url.password == nil, url.fragment == nil, url.query == nil
    else { throw CoreFailure("需要有效的 HTTPS 存储地址") }
    let parts = (direct ? [bucket] : []) + prefix.split(separator: "/").map(String.init) + [object]
    for part in parts {
      guard !part.isEmpty, part != ".", part != "..", !part.contains("/"),
        part.utf8.allSatisfy({
          (65...90).contains($0) || (97...122).contains($0) || (48...57).contains($0)
            || [45, 46, 95, 126].contains($0)
        })
      else { throw CoreFailure("桶、前缀和对象名须为有效的 URL 路径段") }
      url.appendPathComponent(part)
    }
    return url
  }
}
public enum ObjectResult: Sendable {
  case absent
  case found(Envelope, String)
}
public struct ObjectClient: Sendable {
  public let config: TransportConfig
  public let secret: String
  public init(config: TransportConfig, secret: String) {
    self.config = config
    self.secret = secret
  }

  public func request(
    _ method: String, object: String, body: Data, conditions: [String: String], date: Date
  ) throws -> URLRequest {
    let url = try config.url(object)
    var request = URLRequest(url: url)
    request.cachePolicy = .reloadIgnoringLocalAndRemoteCacheData
    request.httpMethod = method
    request.timeoutInterval = 30
    var headers = conditions
    if config.direct {
      guard !config.accessKey.isEmpty, !secret.isEmpty else { throw CoreFailure("缺少 R2 访问密钥") }
      let f = DateFormatter()
      f.locale = Locale(identifier: "en_US_POSIX")
      f.timeZone = TimeZone(secondsFromGMT: 0)
      f.dateFormat = "yyyyMMdd'T'HHmmss'Z'"
      let timestamp = f.string(from: date)
      let day = String(timestamp.prefix(8))
      let scope = day + "/auto/s3/aws4_request"
      func digest(_ body: Data) -> String {
        SHA256.hash(data: body).map { String(format: "%02x", $0) }.joined()
      }
      func hmac(_ key: Data, _ msg: String) -> Data {
        Data(HMAC<SHA256>.authenticationCode(for: Data(msg.utf8), using: SymmetricKey(data: key)))
      }
      headers["host"] = (url.host ?? "") + (url.port.map { ":\($0)" } ?? "")
      headers["x-amz-content-sha256"] = digest(body)
      headers["x-amz-date"] = timestamp
      let keys = headers.keys.sorted()
      let signed = keys.joined(separator: ";")
      let canonical = [
        method, url.path(percentEncoded: true), "",
        keys.map { $0 + ":" + headers[$0]! + "\n" }.joined(), signed, digest(body),
      ].joined(separator: "\n")
      let signingKey = hmac(
        hmac(hmac(hmac(Data(("AWS4" + secret).utf8), day), "auto"), "s3"), "aws4_request")
      let message = ["AWS4-HMAC-SHA256", timestamp, scope, digest(Data(canonical.utf8))].joined(
        separator: "\n")
      let signature = hmac(signingKey, message).map { String(format: "%02x", $0) }.joined()
      headers["Authorization"] =
        "AWS4-HMAC-SHA256 Credential=\(config.accessKey)/\(scope), SignedHeaders=\(signed), Signature=\(signature)"
    } else if !secret.isEmpty {
      headers["Authorization"] = "Bearer " + secret
    }
    for (key, value) in headers { request.setValue(value, forHTTPHeaderField: key) }
    return request
  }

  public func get(_ object: String) async throws -> ObjectResult {
    let req = try request("GET", object: object, body: Data(), conditions: [:], date: Date())
    let (data, response) = try await URLSession.shared.data(for: req)
    guard let http = response as? HTTPURLResponse else { throw CoreFailure("存储响应无效") }
    if http.statusCode == 404 { return .absent }
    guard http.statusCode == 200, let etag = http.value(forHTTPHeaderField: "ETag"),
      etag.hasPrefix("\""), etag.hasSuffix("\"")
    else {
      throw CoreFailure("读取同步对象失败或缺少强 ETag（HTTP \(http.statusCode)）")
    }
    return .found(try Envelope.decode(data), etag)
  }
  public func legacySeed(_ object: String) async throws -> Envelope {
    guard config.prefix == "vocaloom/sync/v2" else { return Envelope() }
    var old = config
    old.prefix = "vocaloom/sync/v1"
    let req = try ObjectClient(config: old, secret: secret).request(
      "GET", object: object, body: Data(), conditions: [:], date: Date())
    let (bytes, response) = try await URLSession.shared.data(for: req)
    guard let http = response as? HTTPURLResponse else { throw CoreFailure("旧版对象响应无效") }
    if http.statusCode == 404 { return Envelope() }
    guard http.statusCode == 200 else { throw CoreFailure("旧版对象读取失败") }
    return try Envelope.importLegacy(bytes)
  }
  public func put(_ value: Envelope, object: String, etag: String?) async throws -> Bool {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.sortedKeys]
    let data = try encoder.encode(value)
    let req = try request(
      "PUT", object: object, body: data,
      conditions: etag.map { ["if-match": $0] } ?? ["if-none-match": "*"], date: Date())
    let (_, response) = try await URLSession.shared.upload(for: req, from: data)
    guard let http = response as? HTTPURLResponse else { throw CoreFailure("存储响应无效") }
    if http.statusCode == 412 { return false }
    guard (200..<300).contains(http.statusCode) else {
      throw CoreFailure("同步写入失败（HTTP \(http.statusCode)）")
    }
    return true
  }
}
