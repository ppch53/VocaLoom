import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// Connects a live ASR session for keyboard-direct adapters that already speak
/// WebSocket. HTTP, DashScope flash, Gemini audio and Omni stay batch-only:
/// those keyboard routes never received a streaming protocol.
public actor KeyboardStreamingASR {
  private let configuration: KeyboardDictationConfiguration
  private let credentials: KeyboardDictationCredentials
  private var openai: OpenAIRealtimeLiveSession?
  private var volcengine: VolcengineLiveSession?
  private var socketTask: URLSessionWebSocketTask?
  private var pending = Data()
  private var started = false
  private var failed = false
  private var closed = false

  public static func supports(_ format: KeyboardDictationChannel.Format?) -> Bool {
    format?.supportsLiveStreaming == true
  }

  public init?(configuration: KeyboardDictationConfiguration,
    credentials: KeyboardDictationCredentials
  ) {
    guard configuration.revision == credentials.revision, configuration.asr?.supportsLiveStreaming == true
    else { return nil }
    self.configuration = configuration
    self.credentials = credentials
  }

  public var isFailed: Bool { failed }

  public func start() async {
    guard !started, !closed, let asr = configuration.asr else {
      failed = true
      return
    }
    started = true
    do {
      var request = try KeyboardCloudDictation.request(channel: asr, query: credentials.asrQuery,
        headers: credentials.asrHeaders)
      if asr.format == .openAIRealtime {
        let task = KeyboardCloudDictation.streamingSession.webSocketTask(with: request)
        task.maximumMessageSize = 384 * 1024
        task.resume()
        socketTask = task
        let prompt = configuration.dictionary.isEmpty ? nil
          : String(configuration.dictionary.joined(separator: ", ").prefix(1_024))
        let live = OpenAIRealtimeLiveSession(socket: URLSessionRealtimeSocket(task: task),
          model: asr.model, prompt: prompt)
        openai = live
        try await live.start()
      } else if asr.format == .volcengine {
        let connectID = UUID().uuidString
        request.setValue(connectID, forHTTPHeaderField: "X-Api-Connect-Id")
        request.setValue(UUID().uuidString, forHTTPHeaderField: "X-Api-Request-Id")
        request.setValue("-1", forHTTPHeaderField: "X-Api-Sequence")
        let task = KeyboardCloudDictation.streamingSession.webSocketTask(with: request)
        socketTask = task
        let live = VolcengineLiveSession(socket: task, connectID: connectID,
          dictionary: configuration.dictionary)
        volcengine = live
        try await live.start()
      } else {
        throw KeyboardCloudFailure.configuration
      }
      let buffered = pending
      pending.removeAll()
      if !buffered.isEmpty { await append(buffered) }
    } catch {
      failed = true
      cancel()
    }
  }

  public func append(_ pcm: Data) async {
    guard !closed, !failed, !pcm.isEmpty else { return }
    guard openai != nil || volcengine != nil else {
      pending.append(pcm)
      return
    }
    do {
      if let openai { try await openai.append(pcm) }
      if let volcengine { try await volcengine.append(pcm) }
    } catch {
      failed = true
    }
  }

  /// Returns the live transcript, or `nil` so the caller can fall back to the
  /// buffered batch path with the PCM collected during capture.
  public func finish() async -> String? {
    guard !closed else { return nil }
    closed = true
    defer { cancelSockets() }
    guard !failed else { return nil }
    do {
      if let openai { return try await openai.finish() }
      if let volcengine { return try await volcengine.finish() }
      return nil
    } catch {
      failed = true
      return nil
    }
  }

  public func cancel() {
    closed = true
    pending.removeAll()
    if let openai { Task { await openai.cancel() } }
    if let volcengine { Task { await volcengine.cancel() } }
    cancelSockets()
  }

  private func cancelSockets() {
    socketTask?.cancel(with: .goingAway, reason: nil)
    socketTask = nil
  }
}
