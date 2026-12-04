import Foundation
import OpenLessShared
import Testing
@testable import VocaLoom

@MainActor struct VolatileKeyboardContextTests {
  @Test func authenticatedBodyIsSingleUseAndBoundToTarget() throws {
    let receiver = try #require(VolatileKeyboardContext.Receiver<VolatileKeyboardContext.Packet>())
    let target = InputTarget(keyboardID: UUID(), documentID: UUID(), revision: 5)
    let session = UUID()
    let epoch = UUID()
    let packet = VolatileKeyboardContext.Packet(token: UUID(), session: session, epoch: epoch, target: target,
      expires: Date().addingTimeInterval(5), cursor: KeyboardCursorContext(before: "before", after: "after", scene: UUID()))
    #expect(VolatileKeyboardContext.send(packet, to: receiver.endpoint))
    let received = receiver.take(token: packet.token, session: session, epoch: epoch, target: target)
    #expect(received?.cursor == packet.cursor)
    #expect(receiver.take(token: packet.token, session: session, epoch: epoch, target: target) == nil)

    #expect(VolatileKeyboardContext.send(packet, to: receiver.endpoint))
    #expect(receiver.take(token: packet.token, session: session, epoch: epoch, target: target) == nil)
    let unrelated = VolatileKeyboardContext.Packet(token: UUID(), session: session, epoch: epoch,
      target: target, expires: Date().addingTimeInterval(5), cursor: packet.cursor)
    #expect(VolatileKeyboardContext.send(unrelated, to: receiver.endpoint))
    #expect(receiver.take(token: unrelated.token, session: session, epoch: UUID(), target: target) == nil)
    let wrongKey = VolatileContextEndpoint(port: receiver.endpoint.port, key: Data(repeating: 0, count: 32))
    #expect(VolatileKeyboardContext.send(packet, to: wrongKey))
    #expect(receiver.take(token: packet.token, session: session, epoch: epoch, target: target) == nil)
  }
}
