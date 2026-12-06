import Foundation
import Testing
@testable import OpenLessShared

struct ClipboardHistoryTests {
  @Test func textAndPhotoCapsAreIndependentAndOversizedPhotosDoNotEvict() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let mailbox = try Mailbox(url: directory.appendingPathComponent("mailbox.sqlite"))
    let otherProcess = try Mailbox(url: directory.appendingPathComponent("mailbox.sqlite"))
    let picture = directory.appendingPathComponent("picture")
    try Data([0]).write(to: picture)
    let image = try FileHandle(forWritingTo: picture)
    try image.truncate(atOffset: 6_000_000)
    let now = Date(timeIntervalSince1970: 1_700_000_000)

    #expect(try mailbox.recordClipboardImage(from: picture, type: "public.jpeg", at: now))
    let first = try #require(try mailbox.clipboardHistory().first?.id)
    for index in 1...11 {
      let raw = "  sk-sampleKey https://example.com/042619\n\(index)\u{0000} "
      #expect(try mailbox.recordClipboardText(raw, at: now.addingTimeInterval(Double(index))))
    }
    #expect(try otherProcess.clipboardHistory().filter { !$0.isImage }.count == 10)
    let latest = try #require(try mailbox.clipboardHistory().first?.id)
    #expect(try otherProcess.clipboardText(id: latest) == "  sk-sampleKey https://example.com/042619\n11\u{0000} ")
    #expect(try mailbox.recordClipboardImage(from: picture, type: "public.jpeg", at: now.addingTimeInterval(12)))
    #expect(!FileManager.default.fileExists(atPath: mailbox.clipboardImageURL(id: first).path))
    try image.truncate(atOffset: 10_000_001)
    try image.close()
    #expect(try !mailbox.recordClipboardImage(from: picture, type: "public.jpeg"))
    let entries = try otherProcess.clipboardHistory()
    #expect(entries.count == 11)
    #expect(entries.first?.imageType == "public.jpeg")
    let lastImage = try #require(entries.first?.id)
    try mailbox.deleteClipboardEntry(latest)
    #expect(try otherProcess.clipboardText(id: latest) == nil)
    try mailbox.deleteClipboardEntry(nil)
    #expect(try otherProcess.clipboardHistory().isEmpty)
    #expect(!FileManager.default.fileExists(atPath: mailbox.clipboardImageURL(id: lastImage).path))
  }
}
