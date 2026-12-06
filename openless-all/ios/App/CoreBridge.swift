import Foundation

extension Notification.Name {
  static let coreAccountIdentityChanged = Notification.Name("VocaLoom.coreAccountIdentityChanged")
}
import OpenLessShared

private nonisolated let delivery = NativeDelivery()
private nonisolated struct CallbackKind: Decodable { let kind: String }
struct NativePayload: Decodable { var text: String? }
struct CoreResult: Decodable {
  let rawText: String
  let polishedText: String
  let durationMs: UInt64
  let inserted: String
}
struct CoreGeneratedPreview: Decodable {
  let sessionID: String
  let text: String
  let providerType: String
  let model: String?
  let promptKind: String
}
struct CoreEvent: Decodable {
  let kind: String
  let requestID: String?
  let operation: String?
  let sessionID: String?
  let clientSessionID: String?
  let payload: NativePayload?
  let result: CoreResult?
  let entries: [CoreHistoryEntry]?
  let level: Float?
  let elapsedMs: UInt64?
  let message: String?
  let ok: Bool?
  let json: String?
  let text: String?
  let stage: String?
  let intent: KeyboardVoiceIntent?
  let outputDisposition: String?
  let preview: CoreGeneratedPreview?
  let learnedWords: [KeyboardLearnedWord]?
}

private nonisolated let eventCallback: OLCoreEvent = { token, bytes, length in
  guard let bytes, length > 0, length <= 2 * 1024 * 1024 else { return }
  let data = Data(bytes: bytes, count: length)
  if (try? JSONDecoder().decode(CallbackKind.self, from: data).kind) == "level" {
    guard delivery.offerLevel(token: token, data: data) else { return }
    DispatchQueue.main.async {
      guard let latest = delivery.takeLevel(token: token) else { return }
      MainActor.assumeIsolated { CoreBridge.receivers[token]?.receive(latest) }
    }
  } else {
    DispatchQueue.main.async {
      MainActor.assumeIsolated { CoreBridge.receivers[token]?.receive(data) }
    }
  }
}
// Core owns cloud PCM streaming. Keep the callback slot for the C ABI.
private nonisolated let pcmCallback: OLCorePCM = { _, _, _, _ in }

final class CoreBridge {
  fileprivate static var receivers: [UInt64: CoreBridge] = [:]
  private static var nextToken: UInt64 = 1
  nonisolated let handle: UInt64
  private let token: UInt64
  private var controls: [String: CheckedContinuation<Data, any Error>] = [:]
  private var controlTimeouts: [String: Task<Void, Never>] = [:]
  private var queuedControls: [(id: String, command: [String: Any])] = []
  private var activeControlID: String?
  private var closed = false
  private var mutationRequests: Set<String> = []
  var hasPendingControls: Bool { !controls.isEmpty }
  var onConfigurationMutation: (() -> Void)?
  var onEvent: ((CoreEvent) -> Void)?
  var onTransportFailure: ((String) -> Void)?
  private init(handle: UInt64, token: UInt64) {
    self.handle = handle
    self.token = token
  }
  static func open(directory: URL, developerMode: Bool) async throws -> CoreBridge {
    let token = nextToken
    nextToken += 1
    var fields: [String: Any] = ["dataDir": directory.path, "developerMode": developerMode]
    // Core's diagnostic writer shares the App Group file with the keyboard.
    if let shared = SharedContainer.directory {
      fields["diagnosticLogDirectory"] = shared.path
    }
    let config = try JSONSerialization.data(withJSONObject: fields)
    let handle = await Task.detached {
      config.withUnsafeBytes { bytes in
        ol_ios_create(
          bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count, eventCallback, pcmCallback,
          token)
      }
    }.value
    guard handle != 0 else {
      throw NSError(
        domain: "OpenLessCore", code: 1, userInfo: [NSLocalizedDescriptionKey: "共享业务核心初始化失败"])
    }
    let bridge = CoreBridge(handle: handle, token: token)
    receivers[token] = bridge
    return bridge
  }
  fileprivate func receive(_ data: Data) {
    guard let event = try? JSONDecoder().decode(CoreEvent.self, from: data) else { return }
    if event.kind == "controlResult", let id = event.requestID {
      if event.ok == true, let data = event.json?.data(using: .utf8) {
        completeControl(id, result: .success(data))
      } else {
        completeControl(id, result: .failure(DeveloperError.rejected(event.message ?? "核心请求未成功")))
      }
      return
    }
    onEvent?(event)
  }
  private func completeControl(_ id: String, result: Result<Data, any Error>) {
    controlTimeouts.removeValue(forKey: id)?.cancel()
    let continuation = controls.removeValue(forKey: id)
    // Multi-field Host operations may partially commit before failure/timeout.
    // Invalidate consumers on every terminal mutation result, not success only.
    if mutationRequests.remove(id) != nil { onConfigurationMutation?() }
    if activeControlID == id { activeControlID = nil; sendNextControl() }
    continuation?.resume(with: result)
  }
  private func sendNextControl() {
    guard !closed, activeControlID == nil, !queuedControls.isEmpty else { return }
    let next = queuedControls.removeFirst()
    activeControlID = next.id
    controlTimeouts[next.id] = Task { [weak self] in
      do { try await Task.sleep(for: .seconds(75)) } catch { return }
      self?.completeControl(next.id, result: .failure(DeveloperError.timedOut))
    }
    if !command(next.command) { completeControl(next.id, result: .failure(DeveloperError.unavailable)) }
  }
  func control(_ action: [String: Any]) async throws -> Data {
    try Task.checkCancellation()
    guard !closed, controls.count < 32 else { throw DeveloperError.unavailable }
    let id = UUID().uuidString
    return try await withCheckedThrowingContinuation { continuation in
      controls[id] = continuation
      let reads: Set<String> = ["audioSettings", "snapshot", "library", "searchHistory", "historyDetail", "audioAsset", "vocabulary", "styleLibrary", "styleDetail", "capabilitySnapshot", "vocabularyMaintenanceStatus", "translationConfiguration", "marketplaceList", "marketplaceDetail", "listModels", "validate"]
      if let name = action["action"] as? String {
        let nested = (action["request"] as? [String: Any])?["command"] as? String
        let localRead = (name == "vocabularyBridge" && ["snapshot", "proposals"].contains(nested ?? ""))
          || (name == "accountSync" && nested == "status")
          || ["rewrite", "keyboardDictationSnapshot", "archiveKeyboardHistory", "clipboardSync"].contains(name)
        if !reads.contains(name), !localRead { mutationRequests.insert(id) }
      }
      var command = action
      command["operation"] = "control"
      command["requestID"] = id
      queuedControls.append((id, command))
      sendNextControl()
    }
  }
  @discardableResult func command(_ object: [String: Any]) -> Bool {
    guard let data = try? JSONSerialization.data(withJSONObject: object) else { return false }
    return data.withUnsafeBytes { bytes in
      ol_ios_command(handle, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count) == 0
    }
  }
  func reply(_ request: String, value: [String: Any] = [:], error: String? = nil) {
    var object: [String: Any] = ["requestID": request, "ok": error == nil, "value": value]
    if let error { object["error"] = error }
    guard let data = try? JSONSerialization.data(withJSONObject: object) else { return }
    _ = data.withUnsafeBytes { bytes in
      ol_ios_reply(handle, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
    }
  }
  nonisolated func feed(_ data: Data, session: String) -> Int32 {
    session.withCString { id in
      data.withUnsafeBytes { bytes in
        ol_ios_feed_pcm(handle, id, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
      }
    }
  }
  func close() async {
    closed = true
    queuedControls.removeAll()
    for id in Array(controls.keys) { completeControl(id, result: .failure(CancellationError())) }
    Self.receivers[token] = nil
    let handle = handle
    await Task.detached { ol_ios_destroy(handle) }.value
    delivery.remove(token: token)
  }
}
