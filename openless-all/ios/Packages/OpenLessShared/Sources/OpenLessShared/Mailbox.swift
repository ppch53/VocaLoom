import CSQLite
import Foundation

/// Cross-process persistence. This lock protects the SQLite handle; SQLite WAL
/// transactions provide the separate, process-to-process consistency boundary.
public final class Mailbox: @unchecked Sendable {
  private let lock = NSRecursiveLock()
  private var db: OpaquePointer?
  private let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
  private let clipboardImages: URL

  public init(url: URL) throws {
    clipboardImages = url.deletingLastPathComponent().appendingPathComponent("clipboard-images", isDirectory: true)
    try FileManager.default.createDirectory(
      at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
    guard
      sqlite3_open_v2(
        url.path, &db, SQLITE_OPEN_CREATE | SQLITE_OPEN_READWRITE | SQLITE_OPEN_FULLMUTEX, nil)
        == SQLITE_OK
    else {
      if let db { sqlite3_close(db) }
      db = nil
      throw ContractError.database("open")
    }
    do {
      try execute(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA secure_delete=ON; PRAGMA busy_timeout=1000;"
      )
      try execute(
        """
        CREATE TABLE IF NOT EXISTS state (key TEXT PRIMARY KEY, value BLOB NOT NULL);
        CREATE TABLE IF NOT EXISTS commands (
            sequence INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT UNIQUE NOT NULL,
            payload BLOB NOT NULL, consumed INTEGER NOT NULL DEFAULT 0, deadline REAL NOT NULL);
        CREATE TABLE IF NOT EXISTS insertions (
            id TEXT PRIMARY KEY, payload BLOB NOT NULL, state TEXT NOT NULL, created REAL NOT NULL);
        CREATE TABLE IF NOT EXISTS keyboard_dictation_history (
            id TEXT PRIMARY KEY, payload BLOB NOT NULL, created REAL NOT NULL, developer_mode INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS clipboard_history (
            id TEXT PRIMARY KEY, copied_ms INTEGER NOT NULL, device TEXT NOT NULL,
            text BLOB, image_type TEXT, image_bytes INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS clipboard_history_dismissed (
            id TEXT PRIMARY KEY, deleted_ms INTEGER NOT NULL);
        """)
    } catch {
      sqlite3_close(db)
      db = nil
      throw error
    }
  }
  deinit { if let db { sqlite3_close(db) } }

  public func clipboardHistorySettings() -> ClipboardHistorySettings {
    (try? value(ClipboardHistorySettings.self, for: ClipboardHistorySettings.mailboxKey)) ?? ClipboardHistorySettings()
  }

  public func clipboardHistory() throws -> [ClipboardHistoryEntry] {
    try locked {
      let stmt = try prepare("""
        SELECT id, copied_ms, substr(CAST(text AS TEXT), 1, 120), image_type
        FROM clipboard_history ORDER BY copied_ms DESC, id DESC
        """)
      defer { sqlite3_finalize(stmt) }
      var entries: [ClipboardHistoryEntry] = []
      while true {
        let result = sqlite3_step(stmt)
        if result == SQLITE_DONE { return entries }
        guard result == SQLITE_ROW, let id = UUID(uuidString: string(stmt, column: 0)) else {
          throw ContractError.database("clipboard-history")
        }
        entries.append(.init(id: id, copiedAtMs: sqlite3_column_int64(stmt, 1),
          preview: string(stmt, column: 2), imageType: sqlite3_column_type(stmt, 3) == SQLITE_NULL
            ? nil : string(stmt, column: 3)))
      }
    }
  }

  public func clipboardText(id: UUID) throws -> String? {
    try locked {
      let stmt = try prepare("SELECT text FROM clipboard_history WHERE id=? AND text IS NOT NULL")
      defer { sqlite3_finalize(stmt) }
      bind(id.uuidString, to: stmt, at: 1)
      switch sqlite3_step(stmt) {
      case SQLITE_DONE: return nil
      case SQLITE_ROW: return String(decoding: blob(stmt, column: 0), as: UTF8.self)
      default: throw ContractError.database("clipboard-text")
      }
    }
  }

  public func clipboardImageURL(id: UUID) -> URL {
    clipboardImages.appendingPathComponent(id.uuidString)
  }

  /// Imported entries are never re-uploaded under another account or device ID.
  public func localClipboardTextsForSync() throws -> [ClipboardHistoryText] {
    try locked {
      guard let device = try value(String.self, for: "clipboard-history.device.v1") else { return [] }
      let stmt = try prepare("""
        SELECT id, text, copied_ms FROM clipboard_history WHERE device=? AND text IS NOT NULL
        ORDER BY copied_ms DESC, id DESC
        """)
      defer { sqlite3_finalize(stmt) }
      bind(device, to: stmt, at: 1)
      let encoder = JSONEncoder()
      var records: [ClipboardHistoryText] = []
      var bytes = 2
      while true {
        let result = sqlite3_step(stmt)
        if result == SQLITE_DONE { return records }
        guard result == SQLITE_ROW, let id = UUID(uuidString: string(stmt, column: 0)) else {
          throw ContractError.database("clipboard-sync")
        }
        let entry = ClipboardHistoryText(id: id, text: String(decoding: blob(stmt, column: 1), as: UTF8.self),
          copiedAtMs: sqlite3_column_int64(stmt, 2), sourceDevice: device)
        let size = try encoder.encode(entry).count + 1
        if bytes + size <= 512 * 1024 {
          records.append(entry)
          bytes += size
        }
      }
    }
  }

  public func mergeClipboardTexts(_ entries: [ClipboardHistoryText]) throws {
    try transaction {
      for entry in entries where !entry.text.isEmpty && entry.text.utf8.count <= ClipboardHistoryEntry.maximumTextBytes {
        let stmt = try prepare("SELECT 1 FROM clipboard_history_dismissed WHERE id=?")
        defer { sqlite3_finalize(stmt) }
        bind(entry.id.uuidString, to: stmt, at: 1)
        switch sqlite3_step(stmt) {
        case SQLITE_DONE: try putClipboardText(entry)
        case SQLITE_ROW: continue
        default: throw ContractError.database("clipboard-dismissed")
        }
      }
      try pruneClipboardTexts()
    }
  }

  public func recordClipboardText(_ text: String, at date: Date = Date()) throws -> Bool {
    guard !text.isEmpty, text.utf8.count <= ClipboardHistoryEntry.maximumTextBytes else { return false }
    try transaction {
      let device = try clipboardSourceDevice()
      try putClipboardText(.init(text: text, copiedAtMs: Int64(date.timeIntervalSince1970 * 1_000), sourceDevice: device))
      try pruneClipboardTexts()
    }
    return true
  }

  public func recordClipboardImage(from source: URL, type: String, at date: Date = Date()) throws -> Bool {
    let attributes = try FileManager.default.attributesOfItem(atPath: source.path)
    let bytes = (attributes[.size] as? NSNumber)?.intValue ?? 0
    guard bytes > 0, bytes <= clipboardHistorySettings().maximumPhotoBytes else { return false }
    let id = UUID()
    let destination = clipboardImageURL(id: id)
    do {
      let removed = try transaction {
        guard bytes <= clipboardHistorySettings().maximumPhotoBytes else { return [id] }
        try removeOrphanedClipboardImages()
        let device = try clipboardSourceDevice()
        let stmt = try prepare("""
          INSERT INTO clipboard_history(id, copied_ms, device, image_type, image_bytes) VALUES(?,?,?,?,?)
          """)
        defer { sqlite3_finalize(stmt) }
        bind(id.uuidString, to: stmt, at: 1)
        sqlite3_bind_int64(stmt, 2, Int64(date.timeIntervalSince1970 * 1_000))
        bind(device, to: stmt, at: 3)
        bind(type, to: stmt, at: 4)
        sqlite3_bind_int64(stmt, 5, Int64(bytes))
        try done(stmt)
        try FileManager.default.createDirectory(at: clipboardImages, withIntermediateDirectories: true)
        #if os(iOS)
        var directory = clipboardImages
        var resources = URLResourceValues()
        resources.isExcludedFromBackup = true
        try directory.setResourceValues(resources)
        #endif
        try FileManager.default.copyItem(at: source, to: destination)
        #if os(iOS)
        try FileManager.default.setAttributes([.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
          ofItemAtPath: destination.path)
        #endif
        return try pruneClipboardImages()
      }
      removeClipboardFiles(removed)
      return !removed.contains(id)
    } catch {
      try? FileManager.default.removeItem(at: destination)
      throw error
    }
  }

  public func saveClipboardHistorySettings(_ settings: ClipboardHistorySettings) throws {
    let removed = try transaction {
      try set(settings, for: ClipboardHistorySettings.mailboxKey)
      try pruneClipboardTexts()
      return try pruneClipboardImages()
    }
    removeClipboardFiles(removed)
  }

  /// A nil identifier clears the complete local history.
  public func deleteClipboardEntry(_ id: UUID?) throws {
    let removed = try transaction {
      let images = try clipboardHistory().filter { $0.isImage && (id == nil || $0.id == id) }.map(\.id)
      let now = Int64(Date().timeIntervalSince1970 * 1_000)
      let dismiss = try prepare("""
        INSERT OR REPLACE INTO clipboard_history_dismissed(id, deleted_ms)
          SELECT id, ? FROM clipboard_history WHERE text IS NOT NULL AND (? IS NULL OR id=?)
        """)
      defer { sqlite3_finalize(dismiss) }
      sqlite3_bind_int64(dismiss, 1, now)
      if let id { bind(id.uuidString, to: dismiss, at: 2); bind(id.uuidString, to: dismiss, at: 3) }
      try done(dismiss)
      try execute("""
        DELETE FROM clipboard_history_dismissed WHERE id IN (
          SELECT id FROM clipboard_history_dismissed ORDER BY deleted_ms DESC, id DESC LIMIT -1 OFFSET 400)
        """)
      if let id {
        let stmt = try prepare("DELETE FROM clipboard_history WHERE id=?")
        defer { sqlite3_finalize(stmt) }
        bind(id.uuidString, to: stmt, at: 1)
        try done(stmt)
      } else {
        try removeOrphanedClipboardImages()
        try execute("DELETE FROM clipboard_history")
      }
      return images
    }
    removeClipboardFiles(removed)
  }

  private func clipboardSourceDevice() throws -> String {
    let key = "clipboard-history.device.v1"
    if let device = try value(String.self, for: key) { return device }
    let device = UUID().uuidString.lowercased()
    try set(device, for: key)
    return device
  }

  private func putClipboardText(_ entry: ClipboardHistoryText) throws {
    let data = Data(entry.text.utf8)
    let discard = try prepare("""
      DELETE FROM clipboard_history WHERE text=? AND
         (copied_ms < ? OR (copied_ms = ? AND (device, id) < (?, ?)))
      """)
    defer { sqlite3_finalize(discard) }
    bind(data, to: discard, at: 1)
    sqlite3_bind_int64(discard, 2, entry.copiedAtMs)
    sqlite3_bind_int64(discard, 3, entry.copiedAtMs)
    bind(entry.sourceDevice, to: discard, at: 4)
    bind(entry.id.uuidString, to: discard, at: 5)
    try done(discard)
    let stmt = try prepare("""
      INSERT OR IGNORE INTO clipboard_history(id, copied_ms, device, text)
      SELECT ?,?,?,? WHERE NOT EXISTS(SELECT 1 FROM clipboard_history WHERE text=?)
      """)
    defer { sqlite3_finalize(stmt) }
    bind(entry.id.uuidString, to: stmt, at: 1)
    sqlite3_bind_int64(stmt, 2, entry.copiedAtMs)
    bind(entry.sourceDevice, to: stmt, at: 3)
    bind(data, to: stmt, at: 4)
    bind(data, to: stmt, at: 5)
    try done(stmt)
  }

  private func pruneClipboardTexts() throws {
    let limit = clipboardHistorySettings().maximumTexts
    try execute("""
      DELETE FROM clipboard_history WHERE id IN (
        SELECT id FROM clipboard_history WHERE text IS NOT NULL
        ORDER BY copied_ms DESC, id DESC LIMIT -1 OFFSET \(limit))
      """)
  }

  private func pruneClipboardImages() throws -> [UUID] {
    let limit = clipboardHistorySettings().maximumPhotoBytes
    let stmt = try prepare("""
      SELECT id FROM (SELECT id, SUM(image_bytes) OVER (ORDER BY copied_ms DESC, id DESC) AS bytes
        FROM clipboard_history WHERE image_type IS NOT NULL) WHERE bytes > ?
      """)
    defer { sqlite3_finalize(stmt) }
    sqlite3_bind_int64(stmt, 1, Int64(limit))
    var removed: [UUID] = []
    while true {
      let result = sqlite3_step(stmt)
      if result == SQLITE_DONE { break }
      guard result == SQLITE_ROW, let id = UUID(uuidString: string(stmt, column: 0)) else {
        throw ContractError.database("clipboard-images")
      }
      removed.append(id)
    }
    let delete = try prepare("DELETE FROM clipboard_history WHERE id=?")
    defer { sqlite3_finalize(delete) }
    for id in removed {
      sqlite3_reset(delete)
      bind(id.uuidString, to: delete, at: 1)
      try done(delete)
    }
    return removed
  }

  private func removeClipboardFiles(_ ids: [UUID]) {
    for id in ids { try? FileManager.default.removeItem(at: clipboardImageURL(id: id)) }
  }

  private func removeOrphanedClipboardImages() throws {
    guard FileManager.default.fileExists(atPath: clipboardImages.path) else { return }
    let stored = try Set(clipboardHistory().filter(\.isImage).map(\.id))
    for file in try FileManager.default.contentsOfDirectory(at: clipboardImages, includingPropertiesForKeys: nil) {
      if let id = UUID(uuidString: file.lastPathComponent), !stored.contains(id) {
        try? FileManager.default.removeItem(at: file)
      }
    }
  }

  public func set<T: Encodable>(_ value: T, for key: String) throws {
    let data = try SharedContract.encode(value)
    try locked {
      let stmt = try prepare(
        "INSERT INTO state(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value"
      )
      defer { sqlite3_finalize(stmt) }
      bind(key, to: stmt, at: 1)
      bind(data, to: stmt, at: 2)
      try done(stmt)
    }
  }
  public func value<T: Decodable>(_ type: T.Type, for key: String) throws -> T? {
    try locked {
      let stmt = try prepare("SELECT value FROM state WHERE key=?")
      defer { sqlite3_finalize(stmt) }
      bind(key, to: stmt, at: 1)
      let result = sqlite3_step(stmt)
      if result == SQLITE_DONE { return nil }
      guard result == SQLITE_ROW else { throw ContractError.database("read") }
      return try SharedContract.decode(type, from: blob(stmt, column: 0))
    }
  }
  public func enqueue(_ command: VoiceCommand, now: Date = Date()) throws {
    let payload = try SharedContract.encode(command)
    try transaction {
      // Match VoiceCommand.rejection's strict deadline boundary. Reclaim stale
      // unclaimed commands even when the host has not run to claim/prune them.
      let prune = try prepare("DELETE FROM commands WHERE consumed=0 AND deadline<?")
      defer { sqlite3_finalize(prune) }
      sqlite3_bind_double(prune, 1, now.timeIntervalSince1970)
      try done(prune)
      let count = try scalar("SELECT count(*) FROM commands WHERE consumed=0")
      guard count < 256 else { throw ContractError.database("queue-full") }
      let stmt = try prepare("INSERT OR IGNORE INTO commands(id,payload,deadline) VALUES(?,?,?)")
      defer { sqlite3_finalize(stmt) }
      bind(command.requestID.uuidString, to: stmt, at: 1)
      bind(payload, to: stmt, at: 2)
      sqlite3_bind_double(stmt, 3, command.deadline.timeIntervalSince1970)
      try done(stmt)
    }
  }
  /// Claims a batch before dispatch. A host crash must lead to a client timeout,
  /// not blind replay of an operation which may already have opened the mic.
  public func claimCommands(now: Date = Date()) throws -> [VoiceCommand] {
    try transaction {
      let stmt = try prepare(
        "SELECT id,payload FROM commands WHERE consumed=0 ORDER BY sequence LIMIT 64")
      defer { sqlite3_finalize(stmt) }
      var rows: [(String, VoiceCommand?)] = []
      while true {
        let result = sqlite3_step(stmt)
        if result == SQLITE_DONE { break }
        guard result == SQLITE_ROW else { throw ContractError.database("commands") }
        rows.append(
          (
            string(stmt, column: 0),
            try? SharedContract.decode(VoiceCommand.self, from: blob(stmt, column: 1))
          ))
      }
      for (id, _) in rows {
        let update = try prepare("UPDATE commands SET consumed=1 WHERE id=?")
        defer { sqlite3_finalize(update) }
        bind(id, to: update, at: 1)
        try done(update)
      }
      let prune = try prepare("DELETE FROM commands WHERE deadline<?")
      defer { sqlite3_finalize(prune) }
      sqlite3_bind_double(prune, 1, now.addingTimeInterval(-60).timeIntervalSince1970)
      try done(prune)
      return rows.compactMap(\.1)
    }
  }
  public func storeInsertion(_ insertion: InsertionRequest) throws {
    guard insertion.text.utf8.count <= SharedContract.maxTextBytes else {
      throw ContractError.tooLarge
    }
    let data = try SharedContract.encode(insertion)
    try locked {
      let stmt = try prepare(
        "INSERT OR IGNORE INTO insertions(id,payload,state,created) VALUES(?,?,?,?)")
      defer { sqlite3_finalize(stmt) }
      bind(insertion.id.uuidString, to: stmt, at: 1)
      bind(data, to: stmt, at: 2)
      bind(InsertionState.pending.rawValue, to: stmt, at: 3)
      sqlite3_bind_double(stmt, 4, insertion.createdAt.timeIntervalSince1970)
      try done(stmt)
    }
  }
  public func insertion(_ id: UUID) throws -> InsertionRequest? {
    try locked {
      let stmt = try prepare("SELECT payload,state FROM insertions WHERE id=?")
      defer { sqlite3_finalize(stmt) }
      bind(id.uuidString, to: stmt, at: 1)
      let result = sqlite3_step(stmt)
      if result == SQLITE_DONE { return nil }
      guard result == SQLITE_ROW else { throw ContractError.database("insertion") }
      var item = try SharedContract.decode(InsertionRequest.self, from: blob(stmt, column: 0))
      item.state = InsertionState(rawValue: string(stmt, column: 1)) ?? .uncertain
      return item
    }
  }
  /// Commits 'attempting' BEFORE UIKit is called. Retrying an uncertain write
  /// requires a separate explicit user action, never the same delivery ID.
  public func claimInsertion(_ id: UUID, target: InputTarget, now: Date = Date()) throws
    -> InsertionRequest?
  {
    try transaction {
      guard var item = try insertion(id), item.state == .pending else { return nil }
      guard item.target == target, now.timeIntervalSince(item.createdAt) <= 300,
        item.createdAt <= now.addingTimeInterval(2)
      else {
        try setInsertionState(id, .targetChanged)
        return nil
      }
      try setInsertionState(id, .attempting)
      item.state = .attempting
      return item
    }
  }
  public func acknowledgeInsertion(_ id: UUID) throws {
    try transaction {
      guard try insertion(id)?.state == .attempting else { throw ContractError.invalidTransition }
      try setInsertionState(id, .submitted)
    }
  }
  /// Revoke an offer without erasing evidence of a write already attempted.
  public func revokeInsertion(_ id: UUID) throws {
    try transaction {
      guard let item = try insertion(id) else { return }
      switch item.state {
      case .pending: try setInsertionState(id, .targetChanged)
      case .attempting: try setInsertionState(id, .uncertain)
      case .submitted, .uncertain, .targetChanged: break
      }
    }
  }
  public func recoverUncertainInsertions() throws {
    try locked { try execute("UPDATE insertions SET state='uncertain' WHERE state='attempting'") }
  }
  public func pendingInsertions(now: Date = Date()) throws -> [InsertionRequest] {
    try locked {
      let prune = try prepare("DELETE FROM insertions WHERE created<?")
      defer { sqlite3_finalize(prune) }
      sqlite3_bind_double(prune, 1, now.addingTimeInterval(-86_400).timeIntervalSince1970)
      try done(prune)
      let stmt = try prepare(
        "SELECT id FROM insertions WHERE state!='submitted' ORDER BY created DESC LIMIT 100")
      defer { sqlite3_finalize(stmt) }
      var ids: [UUID] = []
      while sqlite3_step(stmt) == SQLITE_ROW {
        if let id = UUID(uuidString: string(stmt, column: 0)) { ids.append(id) }
      }
      return try ids.compactMap { try insertion($0) }
    }
  }
  public func clearDeliveredInsertions() throws {
    try locked { try execute("DELETE FROM insertions WHERE state='submitted'") }
  }
  public func requestHostVoice(_ request: HostVoiceActivation, now: Date = Date(), replacingUnresponsiveHost: Bool = false) throws {
    guard request.phase == .requested, request.isValid(at: now) else { throw ContractError.invalidTransition }
    try transaction {
      if let current = try value(HostVoiceActivation.self, for: HostVoiceActivation.mailboxKey),
        current.isValid(at: now), [.starting, .recording, .processing].contains(current.phase) {
        // A terminated host cannot finish its old request. Only a caller that
        // already tried the live IPC handshake may replace it, and a renewed
        // host snapshot wins this race inside the same SQLite transaction.
        let snapshot = try value(VoiceSnapshot.self, for: SharedContract.snapshotKey)
        guard replacingUnresponsiveHost, snapshot?.isFresh(at: now) != true else {
          throw ContractError.invalidTransition
        }
      }
      try set(request, for: HostVoiceActivation.mailboxKey)
    }
  }
  public func updateHostVoice(_ value: HostVoiceActivation) throws {
    try transaction {
      guard let current = try self.value(HostVoiceActivation.self, for: HostVoiceActivation.mailboxKey),
        current.id == value.id, current.phase != .consumed else { throw ContractError.invalidTransition }
      try set(value, for: HostVoiceActivation.mailboxKey)
    }
  }
  /// Bind a completed result to the currently attached input. One result can
  /// create at most one durable delivery even if the extension restarts.
  public func prepareHostVoiceInsertion(_ id: UUID, target: InputTarget, now: Date = Date()) throws -> InsertionRequest {
    try transaction {
      guard var handoff = try value(HostVoiceActivation.self, for: HostVoiceActivation.mailboxKey),
        handoff.id == id, handoff.isValid(at: now) else { throw ContractError.invalidTransition }
      if let existing = handoff.insertionID, let record = try insertion(existing) {
        guard record.target == target else { throw ContractError.invalidTransition }
        return record
      }
      guard handoff.phase == .ready, let text = handoff.text,
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw ContractError.invalidTransition }
      let request = InsertionRequest(sessionID: id, target: target, text: text, now: now)
      try storeInsertion(request)
      handoff.phase = .consumed; handoff.insertionID = request.id
      try set(handoff, for: HostVoiceActivation.mailboxKey)
      return request
    }
  }
  public func discardInsertion(_ id: UUID) throws {
    try locked {
      let stmt = try prepare("DELETE FROM insertions WHERE id=?")
      defer { sqlite3_finalize(stmt) }
      bind(id.uuidString, to: stmt, at: 1)
      try done(stmt)
    }
  }

  public func enqueueKeyboardHistory(_ record: KeyboardDictationHistory) throws {
    guard record.isValid else { throw ContractError.invalidTransition }
    let payload = try SharedContract.encode(record)
    try transaction {
      let stmt = try prepare("""
        INSERT OR IGNORE INTO keyboard_dictation_history(id,payload,created,developer_mode) SELECT ?,?,?,?
        WHERE (SELECT count(*) FROM keyboard_dictation_history)<128
        """)
      defer { sqlite3_finalize(stmt) }
      bind(record.id.uuidString, to: stmt, at: 1)
      bind(payload, to: stmt, at: 2)
      sqlite3_bind_double(stmt, 3, record.createdAt.timeIntervalSince1970)
      sqlite3_bind_int(stmt, 4, record.developerMode ? 1 : 0)
      try done(stmt)
      if sqlite3_changes(db) == 0 {
        let existing = try prepare("SELECT 1 FROM keyboard_dictation_history WHERE id=?")
        defer { sqlite3_finalize(existing) }
        bind(record.id.uuidString, to: existing, at: 1)
        guard sqlite3_step(existing) == SQLITE_ROW else { throw ContractError.database("history-queue-full") }
      }
    }
  }

  public func pendingKeyboardHistory(developerMode: Bool = false) throws -> [KeyboardDictationHistory] {
    try locked {
      let stmt = try prepare("""
        SELECT payload FROM keyboard_dictation_history WHERE developer_mode=? ORDER BY created,id LIMIT 16
        """)
      defer { sqlite3_finalize(stmt) }
      sqlite3_bind_int(stmt, 1, developerMode ? 1 : 0)
      var records: [KeyboardDictationHistory] = []
      while true {
        let result = sqlite3_step(stmt)
        if result == SQLITE_DONE { return records }
        guard result == SQLITE_ROW else { throw ContractError.database("history-queue-read") }
        records.append(try SharedContract.decode(KeyboardDictationHistory.self, from: blob(stmt, column: 0)))
      }
    }
  }

  public func acknowledgeKeyboardHistory(_ id: UUID) throws {
    try locked {
      let stmt = try prepare("DELETE FROM keyboard_dictation_history WHERE id=?")
      defer { sqlite3_finalize(stmt) }
      bind(id.uuidString, to: stmt, at: 1)
      try done(stmt)
    }
  }

  private func setInsertionState(_ id: UUID, _ state: InsertionState) throws {
    let stmt = try prepare("UPDATE insertions SET state=? WHERE id=?")
    defer { sqlite3_finalize(stmt) }
    bind(state.rawValue, to: stmt, at: 1)
    bind(id.uuidString, to: stmt, at: 2)
    try done(stmt)
  }
  private func transaction<T>(_ body: () throws -> T) throws -> T {
    try locked {
      try execute("BEGIN IMMEDIATE")
      do {
        let value = try body()
        try execute("COMMIT")
        return value
      } catch {
        try? execute("ROLLBACK")
        throw error
      }
    }
  }
  private func locked<T>(_ body: () throws -> T) rethrows -> T {
    lock.lock()
    defer { lock.unlock() }
    return try body()
  }
  private func execute(_ sql: String) throws {
    guard sqlite3_exec(db, sql, nil, nil, nil) == SQLITE_OK else {
      throw ContractError.database("execute")
    }
  }
  private func prepare(_ sql: String) throws -> OpaquePointer {
    var stmt: OpaquePointer?
    guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK, let stmt else {
      throw ContractError.database("prepare")
    }
    return stmt
  }
  private func done(_ stmt: OpaquePointer) throws {
    guard sqlite3_step(stmt) == SQLITE_DONE else { throw ContractError.database("write") }
  }
  private func scalar(_ sql: String) throws -> Int {
    let stmt = try prepare(sql)
    defer { sqlite3_finalize(stmt) }
    guard sqlite3_step(stmt) == SQLITE_ROW else { throw ContractError.database("count") }
    return Int(sqlite3_column_int64(stmt, 0))
  }
  private func bind(_ string: String, to stmt: OpaquePointer, at index: Int32) {
    _ = string.withCString { sqlite3_bind_text(stmt, index, $0, -1, transient) }
  }
  private func bind(_ data: Data, to stmt: OpaquePointer, at index: Int32) {
    _ = data.withUnsafeBytes {
      sqlite3_bind_blob(stmt, index, $0.baseAddress, Int32($0.count), transient)
    }
  }
  private func blob(_ stmt: OpaquePointer, column: Int32) -> Data {
    guard let pointer = sqlite3_column_blob(stmt, column) else { return Data() }
    return Data(bytes: pointer, count: Int(sqlite3_column_bytes(stmt, column)))
  }
  private func string(_ stmt: OpaquePointer, column: Int32) -> String {
    guard let pointer = sqlite3_column_text(stmt, column) else { return "" }
    return String(cString: pointer)
  }
}
