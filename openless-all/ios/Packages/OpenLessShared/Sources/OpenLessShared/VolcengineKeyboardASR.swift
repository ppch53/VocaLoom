import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

enum VolcengineKeyboardASR {
  static func transcribe(_ pcm: Data, request: URLRequest, dictionary: [String]) async throws -> String {
    var request = request
    let connectID = UUID().uuidString
    request.setValue(connectID, forHTTPHeaderField: "X-Api-Connect-Id")
    request.setValue(UUID().uuidString, forHTTPHeaderField: "X-Api-Request-Id")
    request.setValue("-1", forHTTPHeaderField: "X-Api-Sequence")
    let socket = KeyboardCloudDictation.session.webSocketTask(with: request)
    socket.maximumMessageSize = 384 * 1024
    return try await withTaskCancellationHandler {
      let deadline = Task {
        do { try await Task.sleep(for: .seconds(45)) } catch { return }
        socket.cancel(with: .goingAway, reason: nil)
      }
      defer {
        deadline.cancel()
        socket.cancel(with: .normalClosure, reason: nil)
      }
      socket.resume()
      async let recognized = receive(socket)
      do {
        try await upload(pcm, to: socket, connectID: connectID, dictionary: dictionary)
        return try await recognized
      } catch {
        socket.cancel(with: .goingAway, reason: nil)
        throw error
      }
    } onCancel: { socket.cancel(with: .goingAway, reason: nil) }
  }

  private static func upload(_ pcm: Data, to socket: URLSessionWebSocketTask,
    connectID: String, dictionary: [String]
  ) async throws {
    try await socket.send(.data(firstFrame(connectID: connectID, dictionary: dictionary)))
    var offset = pcm.startIndex
    var sequence: Int32 = 2
    while offset < pcm.endIndex {
      try Task.checkCancellation()
      let next = min(offset + 6_400, pcm.endIndex)
      try await socket.send(.data(frame(pcm.subdata(in: offset..<next), type: 0x21, sequence: sequence)))
      sequence += 1
      offset = next
    }
    try await socket.send(.data(frame(Data(), type: 0x23, sequence: -sequence)))
  }

  static func frame(_ payload: Data, type: UInt8, sequence: Int32, json: Bool = false) -> Data {
    var data = Data([0x11, type, json ? 0x10 : 0, 0])
    data.appendBytes(sequence.bigEndian)
    data.appendBytes(UInt32(payload.count).bigEndian)
    data.append(payload)
    return data
  }

  static func receive(_ socket: URLSessionWebSocketTask) async throws -> String {
    var latest = ""
    while true {
      try Task.checkCancellation()
      let message = try await socket.receive()
      guard case .data(let data) = message else { continue }
      guard let result = try parse(data) else { continue }
      if !result.text.isEmpty { latest = result.text }
      if result.final { return latest }
    }
  }

  static func firstFrame(connectID: String, dictionary: [String]) throws -> Data {
    var options: [String: Any] = ["model_name": "bigmodel", "enable_itn": true, "enable_punc": true]
    if !dictionary.isEmpty {
      let vocabulary = dictionary.prefix(80).map { ["word": $0] }
      let data = try JSONSerialization.data(withJSONObject: ["hotwords": vocabulary])
      options["context"] = String(decoding: data, as: UTF8.self)
    }
    let payload = try JSONSerialization.data(withJSONObject: [
      "user": ["uid": connectID],
      "audio": ["format": "pcm", "rate": 16_000, "bits": 16, "channel": 1, "codec": "raw"],
      "request": options,
    ])
    return frame(payload, type: 0x11, sequence: 1, json: true)
  }

  static func parse(_ data: Data) throws -> (text: String, final: Bool)? {
    guard data.count >= 8, data[data.startIndex] >> 4 == 1 else { throw KeyboardCloudFailure.network }
    let header = Int(data[data.startIndex] & 0x0f) * 4
    let typeAndFlags = data[data.startIndex + 1]
    let type = typeAndFlags >> 4
    let flags = typeAndFlags & 0x0f
    if type == 0x0f { throw KeyboardCloudFailure.network }
    guard type == 9 else { return nil }
    guard header >= 4, data[data.startIndex + 2] & 0x0f == 0 else { throw KeyboardCloudFailure.network }
    let sizeOffset = header + (flags & 1 == 1 ? 4 : 0) + data.startIndex
    guard sizeOffset + 4 <= data.endIndex else { throw KeyboardCloudFailure.network }
    let size = data[sizeOffset..<(sizeOffset + 4)].reduce(0) { ($0 << 8) | Int($1) }
    let payload = sizeOffset + 4
    guard size <= data.endIndex - payload else { throw KeyboardCloudFailure.network }
    if size == 0 { return ("", flags & 2 == 2) }
    let object = try JSONSerialization.jsonObject(with: data[payload..<(payload + size)]) as? [String: Any]
    let result = object?["result"] as? [String: Any] ?? (object?["result"] as? [[String: Any]])?.first
    return (result?["text"] as? String ?? "", flags & 2 == 2)
  }
}

/// Live Volcengine session: the WebSocket opens with capture, 200 ms frames go
/// out while the user is speaking, and the final flag is sent on stop.
actor VolcengineLiveSession {
  static let chunkBytes = 6_400

  private let socket: URLSessionWebSocketTask
  private let connectID: String
  private let dictionary: [String]
  private var pending = Data()
  private var sequence: Int32 = 2
  private var started = false
  private var closed = false
  private var recognized: Task<String, Error>?
  private var deadline: Task<Void, Never>?

  init(socket: URLSessionWebSocketTask, connectID: String, dictionary: [String]) {
    self.socket = socket
    self.connectID = connectID
    self.dictionary = dictionary
  }

  func start() async throws {
    socket.maximumMessageSize = 384 * 1024
    socket.resume()
    deadline = Task {
      let limit = KeyboardDictationConfiguration.streamingRecordingLimit + 45
      do { try await Task.sleep(for: .seconds(limit)) } catch { return }
      socket.cancel(with: .goingAway, reason: nil)
    }
    recognized = Task { try await VolcengineKeyboardASR.receive(socket) }
    try await socket.send(.data(VolcengineKeyboardASR.firstFrame(connectID: connectID, dictionary: dictionary)))
    started = true
  }

  func append(_ pcm: Data) async throws {
    guard started, !closed else { return }
    pending.append(pcm)
    while pending.count >= Self.chunkBytes {
      let chunk = pending.prefix(Self.chunkBytes)
      pending.removeFirst(Self.chunkBytes)
      try await socket.send(.data(VolcengineKeyboardASR.frame(Data(chunk), type: 0x21, sequence: sequence)))
      sequence += 1
    }
  }

  func finish() async throws -> String {
    guard started, !closed else { throw KeyboardCloudFailure.network }
    if !pending.isEmpty {
      try await socket.send(.data(VolcengineKeyboardASR.frame(pending, type: 0x21, sequence: sequence)))
      sequence += 1
      pending.removeAll()
    }
    try await socket.send(.data(VolcengineKeyboardASR.frame(Data(), type: 0x23, sequence: -sequence)))
    closed = true
    defer {
      deadline?.cancel()
      socket.cancel(with: .normalClosure, reason: nil)
    }
    guard let recognized else { throw KeyboardCloudFailure.network }
    return try await recognized.value
  }

  func cancel() {
    closed = true
    recognized?.cancel()
    deadline?.cancel()
    socket.cancel(with: .goingAway, reason: nil)
  }
}
