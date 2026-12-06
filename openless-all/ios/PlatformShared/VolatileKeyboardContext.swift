import CryptoKit
import Darwin
import Foundation
import OpenLessShared

/// One-shot encrypted datagrams over loopback. The mailbox carries only the
/// endpoint and a rendezvous token. Packet bodies stay in sockets and memory.
enum VolatileKeyboardContext {
  protocol Message: Codable {
    var token: UUID { get }
    var session: UUID { get }
    var epoch: UUID { get }
    var target: InputTarget { get }
    var expires: Date { get }
  }

  nonisolated struct Packet: Message {
    let token: UUID
    let session: UUID
    let epoch: UUID
    let target: InputTarget
    let expires: Date
    let cursor: KeyboardCursorContext?
    var clipboard: String? = nil
    var returnEdit: ReturnEdit? = nil
    var replyEndpoint: VolatileContextEndpoint? = nil
  }

  nonisolated struct LearningReply: Message {
    let token: UUID
    let session: UUID
    let epoch: UUID
    let target: InputTarget
    let expires: Date
    let words: [KeyboardLearnedWord]
  }

  static let maximumPacket = 12 * 1024

  @MainActor final class Receiver<Payload: Message> {
    let endpoint: VolatileContextEndpoint
    private let descriptor: Int32
    private let source: DispatchSourceRead
    private var pending: [UUID: Payload] = [:]
    var onMessage: (() -> Void)?
    private var consumed: [UUID: Date] = [:]

    init?() {
      guard let descriptor = VolatileKeyboardContext.makeSocket() else { return nil }
      var local = VolatileKeyboardContext.address(port: 0)
      guard VolatileKeyboardContext.withAddress(&local, { bind(descriptor, $0, $1) }) == 0 else {
        Darwin.close(descriptor)
        return nil
      }
      var size = socklen_t(MemoryLayout<sockaddr_in>.size)
      guard withUnsafeMutablePointer(to: &local, { pointer in
        pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(descriptor, $0, &size) }
      }) == 0 else {
        Darwin.close(descriptor)
        return nil
      }
      let key = SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }
      endpoint = VolatileContextEndpoint(port: UInt16(bigEndian: local.sin_port), key: key)
      self.descriptor = descriptor
      source = DispatchSource.makeReadSource(fileDescriptor: descriptor, queue: .main)
      source.setEventHandler { [weak self] in
        MainActor.assumeIsolated {
          self?.drain()
          self?.onMessage?()
        }
      }
      source.setCancelHandler { Darwin.close(descriptor) }
      source.resume()
    }

    isolated deinit { source.cancel() }

    func take(token: UUID, session: UUID, epoch: UUID, target: InputTarget) -> Payload? {
      drain()
      guard let packet = pending.removeValue(forKey: token), packet.expires > Date() else { return nil }
      consumed[token] = packet.expires
      guard packet.session == session, packet.epoch == epoch, packet.target == target else { return nil }
      return packet
    }

    func takeMessages() -> [Payload] {
      drain()
      let messages = Array(pending.values)
      for message in messages { consumed[message.token] = message.expires }
      clear()
      return messages
    }

    func clear() { pending.removeAll(keepingCapacity: true) }

    private func drain() {
      var bytes = [UInt8](repeating: 0, count: maximumPacket)
      let now = Date()
      pending = pending.filter { $0.value.expires > now }
      consumed = consumed.filter { $0.value > now }
      for _ in 0..<16 {
        let count = bytes.withUnsafeMutableBytes {
          recv(descriptor, $0.baseAddress, $0.count, MSG_DONTWAIT)
        }
        guard count > 0 else { return }
        guard count < maximumPacket, pending.count < 8,
          let box = try? ChaChaPoly.SealedBox(combined: Data(bytes.prefix(count))),
          let body = try? ChaChaPoly.open(box, using: SymmetricKey(data: endpoint.key)),
          let packet = try? JSONDecoder().decode(Payload.self, from: body),
          consumed[packet.token] == nil, packet.expires > now,
          packet.expires.timeIntervalSince(now) <= 6 else { continue }
        pending[packet.token] = packet
        let token = packet.token
        let expiry = packet.expires
        Task { [weak self] in
          try? await Task.sleep(for: .seconds(6))
          guard let self, self.pending[token]?.expires == expiry else { return }
          self.pending.removeValue(forKey: token)
        }
      }
    }
  }

  static func send<Payload: Message>(_ packet: Payload, to endpoint: VolatileContextEndpoint) -> Bool {
    guard endpoint.port != 0, endpoint.key.count == 32,
      let body = try? JSONEncoder().encode(packet),
      let box = try? ChaChaPoly.seal(body, using: SymmetricKey(data: endpoint.key)),
      box.combined.count < maximumPacket,
      let descriptor = makeSocket() else { return false }
    defer { Darwin.close(descriptor) }
    var destination = address(port: endpoint.port)
    let written = withAddress(&destination) { address, size in
      box.combined.withUnsafeBytes { sendto(descriptor, $0.baseAddress, $0.count, MSG_DONTWAIT, address, size) }
    }
    return written == box.combined.count
  }

  private static func makeSocket() -> Int32? {
    let descriptor = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP)
    guard descriptor >= 0 else { return nil }
    if fcntl(descriptor, F_SETFD, FD_CLOEXEC) == -1 {
      Darwin.close(descriptor)
      return nil
    }
    return descriptor
  }

  private static func address(port: UInt16) -> sockaddr_in {
    var address = sockaddr_in()
    address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
    address.sin_family = sa_family_t(AF_INET)
    address.sin_port = port.bigEndian
    address.sin_addr = in_addr(s_addr: in_addr_t(INADDR_LOOPBACK).bigEndian)
    return address
  }

  private static func withAddress<T>(_ address: inout sockaddr_in,
    _ body: (UnsafePointer<sockaddr>, socklen_t) -> T) -> T {
    withUnsafePointer(to: &address) {
      $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
        body($0, socklen_t(MemoryLayout<sockaddr_in>.size))
      }
    }
  }
}
