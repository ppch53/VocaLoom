import Darwin
import Foundation

/// Optimization-phase local diagnostic log, shared by the keyboard extension
/// and the main app through the App Group directory. Layout and semantics are
/// identical to the Core's `diagnostic_log` module: one JSON object per line
/// in `diagnostic-logs.jsonl`, a separate `diagnostic-logs.lock` file that
/// every append/trim/clear/read flocks exclusively, and a
/// `diagnostic-logs-settings.json` master switch that is re-read on every
/// append. The log is local only — never synced, never given raw clipboard
/// text (only the `⟪...⟫`-redacted form produced by ClipboardContextFilter).
public enum DiagnosticRecord: Codable, Equatable, Sendable {
  case dictation(Dictation)
  case returnEdit(ReturnEdit)
  case decision(Decision)

  public var kind: String {
    switch self {
    case .dictation: "dictation"
    case .returnEdit: "return_edit"
    case .decision: "decision"
    }
  }

  public var id: String {
    switch self {
    case .dictation(let record): record.id
    case .returnEdit(let record): record.id
    case .decision(let record): record.id
    }
  }

  public init(from decoder: Decoder) throws {
    let container = try decoder.singleValueContainer()
    let probe = try container.decode(KindProbe.self)
    switch probe.kind {
    case "dictation": self = .dictation(try container.decode(Dictation.self))
    case "return_edit": self = .returnEdit(try container.decode(ReturnEdit.self))
    case "decision": self = .decision(try container.decode(Decision.self))
    default:
      throw DecodingError.dataCorruptedError(in: container, debugDescription: "unknown diagnostic kind")
    }
  }

  public func encode(to encoder: Encoder) throws {
    var container = encoder.singleValueContainer()
    switch self {
    case .dictation(let record): try container.encode(record)
    case .returnEdit(let record): try container.encode(record)
    case .decision(let record): try container.encode(record)
    }
  }

  public struct Dictation: Codable, Equatable, Sendable {
    public var kind = "dictation"
    public var id: String
    public var timestamp: String
    public var platform: String
    public var source: String?
    public var asrProvider: String?
    public var asrModel: String?
    public var llmProvider: String?
    public var llmModel: String?
    public var style: String?
    public var durationMs: Int?
    public var avgRmsDb: Double?
    public var peakRmsDb: Double?
    public var context: Context?
    public var asrRaw: String?
    public var polished: String?
    public var fallbackOrError: String?

    public init(id: String, timestamp: String, platform: String, source: String? = nil,
      asrProvider: String? = nil, asrModel: String? = nil, llmProvider: String? = nil,
      llmModel: String? = nil, style: String? = nil, durationMs: Int? = nil,
      avgRmsDb: Double? = nil, peakRmsDb: Double? = nil, context: Context? = nil,
      asrRaw: String? = nil, polished: String? = nil, fallbackOrError: String? = nil
    ) {
      self.id = id; self.timestamp = timestamp; self.platform = platform
      self.source = source; self.asrProvider = asrProvider; self.asrModel = asrModel
      self.llmProvider = llmProvider; self.llmModel = llmModel; self.style = style
      self.durationMs = durationMs; self.avgRmsDb = avgRmsDb; self.peakRmsDb = peakRmsDb
      self.context = context; self.asrRaw = asrRaw; self.polished = polished
      self.fallbackOrError = fallbackOrError
    }
  }

  public struct Context: Codable, Equatable, Sendable {
    public var cursorBefore: String?
    public var cursorAfter: String?
    public var cursorSkippedReason: String?
    public var windowRawChars: Int?
    public var windowVisible: String?
    public var clipboard: String?
    public var clipboardItemCount: Int?
    public var dictionaryCount: Int?

    public init(cursorBefore: String? = nil, cursorAfter: String? = nil,
      cursorSkippedReason: String? = nil, windowRawChars: Int? = nil,
      windowVisible: String? = nil, clipboard: String? = nil,
      clipboardItemCount: Int? = nil, dictionaryCount: Int? = nil
    ) {
      self.cursorBefore = cursorBefore; self.cursorAfter = cursorAfter
      self.cursorSkippedReason = cursorSkippedReason
      self.windowRawChars = windowRawChars; self.windowVisible = windowVisible
      self.clipboard = clipboard; self.clipboardItemCount = clipboardItemCount
      self.dictionaryCount = dictionaryCount
    }
  }

  public struct ReturnEdit: Codable, Equatable, Sendable {
    public var kind = "return_edit"
    public var id: String
    public var timestamp: String
    public var platform: String
    public var before: String?
    public var after: String?
    public var diffSummary: String?
    public var skippedReason: String?

    public init(id: String, timestamp: String, platform: String, before: String? = nil,
      after: String? = nil, diffSummary: String? = nil, skippedReason: String? = nil
    ) {
      self.id = id; self.timestamp = timestamp; self.platform = platform
      self.before = before; self.after = after; self.diffSummary = diffSummary
      self.skippedReason = skippedReason
    }
  }

  public struct Decision: Codable, Equatable, Sendable {
    public var kind = "decision"
    public var id: String
    public var timestamp: String
    public var platform: String
    public var provider: String?
    public var model: String?
    public var inputSummary: String?
    public var rawOutput: String?
    public var acceptedTerms: [String]?
    public var rejectedReason: String?
    public var latencyMs: Int?
    public var error: String?

    public init(id: String, timestamp: String, platform: String, provider: String? = nil,
      model: String? = nil, inputSummary: String? = nil, rawOutput: String? = nil,
      acceptedTerms: [String]? = nil, rejectedReason: String? = nil,
      latencyMs: Int? = nil, error: String? = nil
    ) {
      self.id = id; self.timestamp = timestamp; self.platform = platform
      self.provider = provider; self.model = model; self.inputSummary = inputSummary
      self.rawOutput = rawOutput; self.acceptedTerms = acceptedTerms
      self.rejectedReason = rejectedReason; self.latencyMs = latencyMs; self.error = error
    }
  }

  private struct KindProbe: Decodable { let kind: String }

  /// Truncate to at most `limit` characters on a character boundary, dropping a
  /// dangling `⟪...` tail so a redaction label is never cut in half — the same
  /// rule as the Core's `truncate_field` and `ClipboardContextFilter`.
  public static func truncate(_ text: String, limit: Int) -> String {
    var clipped = String(text.prefix(limit))
    if clipped.count < text.count,
      let opening = clipped.lastIndex(of: "⟪"), !clipped[opening...].contains("⟫") {
      clipped.removeSubrange(opening...)
    }
    return clipped
  }

  /// Store-side defense in depth applied before encoding: free-text fields are
  /// truncated to the shared caps, and `context.clipboard` is passed through
  /// `ClipboardContextFilter` again (idempotent on already-redacted text) so a
  /// record handed raw clipboard content never lands on disk unredacted.
  public func sanitized() -> DiagnosticRecord {
    let limit = DiagnosticLogStore.maximumTextChars
    func clip(_ value: String?) -> String? {
      value.map { Self.truncate($0, limit: limit) }
    }
    switch self {
    case .dictation(var record):
      record.asrRaw = clip(record.asrRaw)
      record.polished = clip(record.polished)
      record.fallbackOrError = clip(record.fallbackOrError)
      if var context = record.context {
        context.cursorBefore = clip(context.cursorBefore)
        context.cursorAfter = clip(context.cursorAfter)
        context.windowVisible = clip(context.windowVisible)
        context.clipboard = context.clipboard.flatMap {
          ClipboardContextFilter.text(from: [$0])
        }
        record.context = context
      }
      return .dictation(record)
    case .returnEdit(var record):
      record.before = clip(record.before)
      record.after = clip(record.after)
      record.diffSummary = clip(record.diffSummary)
      return .returnEdit(record)
    case .decision(var record):
      record.inputSummary = clip(record.inputSummary)
      record.rawOutput = record.rawOutput.map {
        Self.truncate($0, limit: DiagnosticLogStore.maximumRawOutputChars)
      }
      record.error = clip(record.error)
      return .decision(record)
    }
  }
}

/// Rolling JSONL store. A `nil` directory (App Group unavailable) disables
/// every operation. All failures are swallowed — diagnostics must never break
/// dictation.
public final class DiagnosticLogStore: Sendable {
  public static let maximumRecords = 200
  public static let maximumBytes = 2 * 1024 * 1024
  public static let maximumTextChars = 4_000
  public static let maximumRawOutputChars = 2_000

  public let directory: URL?
  private let queue = DispatchQueue(label: "com.vocaloom.diagnostic-log", qos: .utility)

  public init(directory: URL?) { self.directory = directory }

  public var fileURL: URL? { directory?.appendingPathComponent("diagnostic-logs.jsonl") }
  private var lockURL: URL? { directory?.appendingPathComponent("diagnostic-logs.lock") }
  private var settingsURL: URL? { directory?.appendingPathComponent("diagnostic-logs-settings.json") }

  public static func timestamp(_ date: Date = Date()) -> String {
    let formatter = ISO8601DateFormatter()
    formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    return formatter.string(from: date)
  }

  public var isEnabled: Bool {
    guard let settingsURL,
      let data = try? Data(contentsOf: settingsURL),
      let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
      let enabled = object["enabled"] as? Bool
    else { return true }
    return enabled
  }

  public func setEnabled(_ enabled: Bool) {
    guard let directory, let settingsURL else { return }
    queue.sync {
      locked {
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try? JSONSerialization.data(withJSONObject: ["enabled": enabled]).write(to: settingsURL)
      }
    }
  }

  /// Serialize + append + trim on the utility queue; never blocks the caller.
  public func append(_ record: DiagnosticRecord) {
    guard directory != nil else { return }
    queue.async { [self] in
      guard isEnabled else { return }
      locked { appendLocked(record) }
    }
  }

  /// Synchronous variant for tests and the settings toggle itself.
  public func appendSync(_ record: DiagnosticRecord) {
    guard directory != nil else { return }
    queue.sync {
      guard isEnabled else { return }
      locked { appendLocked(record) }
    }
  }

  private func appendLocked(_ record: DiagnosticRecord) {
    guard let fileURL else { return }
    let encoder = JSONEncoder()
    guard var line = try? encoder.encode(record.sanitized()) else { return }
    line.append(Data("\n".utf8))
    if let handle = try? FileHandle(forWritingTo: fileURL) {
      handle.seekToEndOfFile()
      try? handle.write(contentsOf: line)
      try? handle.synchronize()
      try? handle.close()
    } else {
      try? line.write(to: fileURL)
    }
    trimLocked()
  }

  /// Newest-first decoded entries; malformed lines are skipped.
  public func entries() -> [DiagnosticRecord] {
    guard directory != nil else { return [] }
    return queue.sync {
      locked {
        guard let fileURL, let body = try? String(contentsOf: fileURL, encoding: .utf8) else { return [] }
        return body.split(separator: "\n").reversed().compactMap { slice in
          try? JSONDecoder().decode(DiagnosticRecord.self, from: Data(slice.utf8))
        }
      }
    }
  }

  public func clear() {
    guard directory != nil else { return }
    queue.sync {
      locked {
        if let fileURL { try? FileManager.default.removeItem(at: fileURL) }
      }
    }
  }

  /// Copy of the log under a shareable name; `nil` when the file is missing.
  public func exportURL() -> URL? {
    guard let fileURL, FileManager.default.fileExists(atPath: fileURL.path) else { return nil }
    let stamp = Self.timestamp().replacingOccurrences(of: ":", with: "-")
    let target = FileManager.default.temporaryDirectory
      .appendingPathComponent("VocaLoom-diagnostic-logs-\(stamp).jsonl")
    try? FileManager.default.removeItem(at: target)
    return (try? FileManager.default.copyItem(at: fileURL, to: target)) == nil ? nil : target
  }

  // MARK: lock file + trim (same protocol as the Core side)

  private func locked<T>(_ body: () -> T) -> T {
    guard let lockURL else { return body() }
    try? FileManager.default.createDirectory(
      at: lockURL.deletingLastPathComponent(), withIntermediateDirectories: true)
    guard let descriptor = try? FileHandle(forWritingTo: ensured(lockURL)) else { return body() }
    flock(descriptor.fileDescriptor, LOCK_EX)
    defer {
      flock(descriptor.fileDescriptor, LOCK_UN)
      try? descriptor.close()
    }
    return body()
  }

  private func ensured(_ url: URL) -> URL {
    if !FileManager.default.fileExists(atPath: url.path) {
      FileManager.default.createFile(atPath: url.path, contents: nil)
    }
    return url
  }

  private func trimLocked() {
    guard let fileURL,
      let attributes = try? FileManager.default.attributesOfItem(atPath: fileURL.path),
      let size = attributes[.size] as? Int, size > 0
    else { return }
    guard let body = try? Data(contentsOf: fileURL) else { return }
    var lines = body.split(separator: UInt8(ascii: "\n"), omittingEmptySubsequences: false)
    if !lines.isEmpty, lines.last?.isEmpty == true { lines.removeLast() }
    guard lines.count > Self.maximumRecords || size > Self.maximumBytes else { return }
    var kept = lines
    if kept.count > Self.maximumRecords { kept.removeFirst(kept.count - Self.maximumRecords) }
    var out = Data()
    for line in kept { out.append(line); out.append(UInt8(ascii: "\n")) }
    while out.count > Self.maximumBytes, let newline = out.firstIndex(of: UInt8(ascii: "\n")) {
      out.removeSubrange(...newline)
    }
    let temporary = fileURL.deletingLastPathComponent().appendingPathComponent("diagnostic-logs.jsonl.tmp")
    do {
      try out.write(to: temporary)
      _ = try FileManager.default.replaceItemAt(fileURL, withItemAt: temporary)
    } catch {
      try? out.write(to: fileURL)
      try? FileManager.default.removeItem(at: temporary)
    }
  }
}

/// One-shot 16 kHz mono Int16-LE level meter matching the Core's `SignalMeter`:
/// 20 ms (320-sample) frames, average over all samples, peak over frames,
/// floored at -120 dBFS and rounded to one decimal.
public enum DiagnosticSignal {
  public static func measure(pcm: Data) -> (avgRmsDb: Double, peakRmsDb: Double)? {
    let frameBytes = 640
    var sumSquares = 0.0
    var peak = -Double.infinity
    var samples = 0
    pcm.withUnsafeBytes { buffer in
      guard let base = buffer.bindMemory(to: UInt8.self).baseAddress else { return }
      var offset = 0
      while offset + frameBytes <= buffer.count {
        var frameSquares = 0.0
        for index in stride(from: offset, to: offset + frameBytes, by: 2) {
          let sample = Double(Int16(bitPattern: UInt16(base[index]) | UInt16(base[index + 1]) << 8))
          frameSquares += sample * sample
        }
        sumSquares += frameSquares
        samples += 320
        peak = max(peak, dbfs((frameSquares / 320).squareRoot() / 32768))
        offset += frameBytes
      }
    }
    guard samples > 0 else { return nil }
    return (round1(dbfs((sumSquares / Double(samples)).squareRoot() / 32768)), round1(peak))
  }

  private static func dbfs(_ rmsOverFullScale: Double) -> Double {
    max(20 * log10(max(rmsOverFullScale, 1e-12)), -120)
  }

  private static func round1(_ value: Double) -> Double {
    (value * 10).rounded() / 10
  }
}
