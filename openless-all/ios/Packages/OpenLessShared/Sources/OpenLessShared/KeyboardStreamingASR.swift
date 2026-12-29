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
  private let injectedOpenAISocket: (any KeyboardRealtimeSocket)?
  private var openai: OpenAIRealtimeLiveSession?
  private var volcengine: VolcengineLiveSession?
  private var socketTask: URLSessionWebSocketTask?
  private var pending = Data()
  private var started = false
  private var ready = false
  private var failed = false
  private var closed = false
  private var startWaiters: [CheckedContinuation<Void, Never>] = []

  public static func supports(_ format: KeyboardDictationChannel.Format?) -> Bool {
    format?.supportsLiveStreaming == true
  }

  public init?(configuration: KeyboardDictationConfiguration,
    credentials: KeyboardDictationCredentials
  ) {
    self.init(configuration: configuration, credentials: credentials, openAISocket: nil)
  }

  init?(configuration: KeyboardDictationConfiguration,
    credentials: KeyboardDictationCredentials,
    openAISocket: (any KeyboardRealtimeSocket)?
  ) {
    guard configuration.revision == credentials.revision, configuration.asr?.supportsLiveStreaming == true
    else { return nil }
    self.configuration = configuration
    self.credentials = credentials
    injectedOpenAISocket = openAISocket
  }

  public var isFailed: Bool { failed }
  var isReady: Bool { ready }

  public func start() async {
    if ready || failed || closed { return }
    if started {
      await withCheckedContinuation { startWaiters.append($0) }
      return
    }
    started = true
    await performStart()
    let waiters = startWaiters
    startWaiters.removeAll()
    for waiter in waiters { waiter.resume() }
  }

  public func append(_ pcm: Data) async {
    guard !closed, !failed, !pcm.isEmpty else { return }
    guard ready else {
      pending.append(pcm)
      return
    }
    await send(pcm)
  }

  /// Returns the live transcript, or `nil` so the caller can fall back to the
  /// buffered batch path with the PCM collected during capture.
  public func finish() async -> String? {
    await start()
    guard !closed else { return nil }
    closed = true
    defer { cancelSockets() }
    guard !failed, ready else { return nil }
    await flushPending()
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
    ready = false
    pending.removeAll()
    let waiters = startWaiters
    startWaiters.removeAll()
    for waiter in waiters { waiter.resume() }
    if let openai { Task { await openai.cancel() } }
    if let volcengine { Task { await volcengine.cancel() } }
    cancelSockets()
  }

  private func performStart() async {
    guard !closed, let asr = configuration.asr else {
      failed = true
      return
    }
    do {
      if asr.format == .openAIRealtime {
        let socket: any KeyboardRealtimeSocket
        if let injectedOpenAISocket {
          socket = injectedOpenAISocket
        } else {
          let request = try KeyboardCloudDictation.request(channel: asr, query: credentials.asrQuery,
            headers: credentials.asrHeaders)
          let task = KeyboardCloudDictation.streamingSession.webSocketTask(with: request)
          task.maximumMessageSize = 384 * 1024
          task.resume()
          socketTask = task
          socket = URLSessionRealtimeSocket(task: task)
        }
        let prompt = configuration.dictionary.isEmpty ? nil
          : String(configuration.dictionary.joined(separator: ", ").prefix(1_024))
        let live = OpenAIRealtimeLiveSession(socket: socket, model: asr.model, prompt: prompt)
        openai = live
        try await live.start()
      } else if asr.format == .volcengine {
        var request = try KeyboardCloudDictation.request(channel: asr, query: credentials.asrQuery,
          headers: credentials.asrHeaders)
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
      guard !closed, !failed else { return }
      ready = true
      await flushPending()
    } catch {
      failed = true
      cancel()
    }
  }

  private func flushPending() async {
    guard ready, !failed, !pending.isEmpty else { return }
    let buffered = pending
    pending.removeAll()
    await send(buffered)
  }

  private func send(_ pcm: Data) async {
    do {
      if let openai { try await openai.append(pcm) }
      if let volcengine { try await volcengine.append(pcm) }
    } catch {
      failed = true
    }
  }

  private func cancelSockets() {
    socketTask?.cancel(with: .goingAway, reason: nil)
    socketTask = nil
  }
}

/// Serializes 20 ms PCM callbacks onto one consumer so finish can drain every
/// enqueued chunk after the handshake completes.
public final class KeyboardStreamingPCMPump: @unchecked Sendable {
  private let streaming: KeyboardStreamingASR
  private let lock = NSLock()
  private var continuation: AsyncStream<Data>.Continuation?
  private var consumer: Task<Void, Never>?

  public init(streaming: KeyboardStreamingASR) {
    self.streaming = streaming
  }

  public func start() {
    lock.lock()
    defer { lock.unlock() }
    guard consumer == nil else { return }
    let pair = AsyncStream<Data>.makeStream()
    continuation = pair.continuation
    let streaming = self.streaming
    consumer = Task {
      await streaming.start()
      for await chunk in pair.stream {
        await streaming.append(chunk)
      }
    }
  }

  public func yield(_ pcm: Data) {
    lock.lock()
    let continuation = self.continuation
    lock.unlock()
    continuation?.yield(pcm)
  }

  public func finish() async -> String? {
    lock.lock()
    continuation?.finish()
    continuation = nil
    let consumer = self.consumer
    lock.unlock()
    await consumer?.value
    return await streaming.finish()
  }

  public func cancel() {
    lock.lock()
    continuation?.finish()
    continuation = nil
    consumer?.cancel()
    consumer = nil
    lock.unlock()
    Task { await streaming.cancel() }
  }
}
