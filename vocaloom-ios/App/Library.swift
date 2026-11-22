import Foundation
import Observation
import Security
import VocaLoomCore

enum CollectionName: String, CaseIterable, Identifiable, Codable {
  case dictionary
  case corrections = "correction-rules"
  case styles = "style-packs"
  var id: Self { self }
  var title: String {
    switch self {
    case .dictionary: "词库"
    case .corrections: "纠错"
    case .styles: "风格"
    }
  }
}
struct Options: Codable {
  var channels: [Channel] = []
  var asr = ""
  var llm = ""
  var style = ""
  var language = "zh-CN"
  var offlineFallback = true
  var context = false
  var trimKeyboard = true
}
struct Session: Codable, Identifiable, Sendable {
  var id: UUID
  var created = Date()
  var audio: String
  var app: String
  var context = ""
  var raw = ""
  var result = ""
  var note = ""
  var finished: Date?
}

enum Vault {
  private static func query(_ account: String) -> [String: Any] {
    [
      kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: "VocaLoom",
      kSecAttrAccount as String: account,
    ]
  }
  static func read(_ account: String) throws -> String {
    var q = query(account)
    q[kSecReturnData as String] = true
    var value: CFTypeRef?
    let status = SecItemCopyMatching(q as CFDictionary, &value)
    if status == errSecItemNotFound { return "" }
    guard status == errSecSuccess, let data = value as? Data,
      let key = String(data: data, encoding: .utf8)
    else {
      throw CoreFailure("无法读取钥匙串（\(status)）")
    }
    return key
  }
  static func set(_ value: String, _ account: String) throws {
    let q = query(account)
    if value.isEmpty {
      let status = SecItemDelete(q as CFDictionary)
      guard status == errSecSuccess || status == errSecItemNotFound else {
        throw CoreFailure("钥匙串删除失败")
      }
      return
    }
    let data = Data(value.utf8)
    var status = SecItemUpdate(q as CFDictionary, [kSecValueData as String: data] as CFDictionary)
    if status == errSecItemNotFound {
      var add = q
      add[kSecValueData as String] = data
      add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
      status = SecItemAdd(add as CFDictionary, nil)
    }
    guard status == errSecSuccess else { throw CoreFailure("钥匙串保存失败（\(status)）") }
  }
}

@MainActor @Observable final class Library {
  static let shared = Library()
  let root: URL
  var options = Options()
  var rows: [CollectionName: [Record]] = [:]
  var sessions: [Session] = []
  var running = Set<UUID>()
  var message = ""
  private(set) var loadFailure: String?

  init(root: URL = URL.applicationSupportDirectory.appending(path: "VocaLoom")) {
    self.root = root
    do {
      try FileManager.default.createDirectory(
        at: root.appending(path: "Sessions"), withIntermediateDirectories: true)
      options = try read("options.json", default: Options())
      for kind in CollectionName.allCases {
        rows[kind] = try read(kind.rawValue + ".json", default: [Record]())
      }
      for dir in try FileManager.default.contentsOfDirectory(
        at: root.appending(path: "Sessions"), includingPropertiesForKeys: nil,
        options: .skipsHiddenFiles)
      {
        let file = dir.appending(path: "session.json")
        sessions.append(try JSONDecoder().decode(Session.self, from: Data(contentsOf: file)))
      }
      sessions.sort { $0.created > $1.created }
    } catch {
      loadFailure = error.localizedDescription
      message = error.localizedDescription
    }
  }
  func ready() throws { if let loadFailure { throw CoreFailure("本地资料读取失败：\(loadFailure)") } }
  func read<T: Decodable>(_ path: String, default fallback: T) throws -> T {
    let url = root.appending(path: path)
    guard FileManager.default.fileExists(atPath: url.path) else { return fallback }
    return try JSONDecoder().decode(T.self, from: Data(contentsOf: url))
  }
  func save<T: Encodable>(_ value: T, to url: URL) throws {
    try ready()
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.sortedKeys, .prettyPrinted]
    try encoder.encode(value).write(
      to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
  }
  func setOptions(_ next: Options) throws {
    try save(next, to: root.appending(path: "options.json"))
    options = next
  }
  func replace(_ items: [Record], in kind: CollectionName) throws {
    try save(items, to: root.appending(path: kind.rawValue + ".json"))
    rows[kind] = items
    MobileSync.shared.scheduleIfConfigured()
  }
  func folder(_ id: UUID) -> URL { root.appending(path: "Sessions").appending(path: id.uuidString) }
  func importAudio(url: URL?, data: () -> Data, ext: String, app: String) throws -> Session {
    try ready()
    let session = Session(id: UUID(), audio: "audio." + ext, app: app)
    let fm = FileManager.default
    let target = folder(session.id)
    let staging = target.deletingLastPathComponent().appending(
      path: ".import-" + session.id.uuidString)
    try fm.createDirectory(at: staging, withIntermediateDirectories: false)
    defer { if fm.fileExists(atPath: staging.path) { try? fm.removeItem(at: staging) } }
    let file = staging.appending(path: session.audio)
    if let url {
      let access = url.startAccessingSecurityScopedResource()
      defer { if access { url.stopAccessingSecurityScopedResource() } }
      try fm.copyItem(at: url, to: file)
    } else {
      try data().write(to: file, options: .atomic)
    }
    try save(session, to: staging.appending(path: "session.json"))
    try fm.moveItem(at: staging, to: target)
    sessions.insert(session, at: 0)
    return session
  }
  func update(_ session: Session) throws {
    try save(session, to: folder(session.id).appending(path: "session.json"))
    if let i = sessions.firstIndex(where: { $0.id == session.id }) { sessions[i] = session }
  }
  func discard(_ session: Session) throws {
    try FileManager.default.removeItem(at: folder(session.id))
    sessions.removeAll { $0.id == session.id }
  }
  /// Keeps the newest 20 finished rows; unfinished recordings stay retryable for 30 days.
  func prune() {
    let cutoff = Date().addingTimeInterval(-30 * 86_400)
    let expired =
      Array(sessions.filter { $0.finished != nil }.dropFirst(20))
      + sessions.filter { $0.finished == nil && $0.created < cutoff }
    for row in expired where !running.contains(row.id) {
      do { try discard(row) } catch { message = error.localizedDescription }
    }
  }
}
