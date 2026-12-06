import Foundation

public struct ClipboardHistorySettings: Codable, Equatable, Sendable {
  public static let mailboxKey = "clipboard-history.settings.v1"
  public static let textLimits = [10, 20, 50, 100]
  public static let photoLimitsMB = [5, 10, 20]
  public var textLimit = 10
  public var photoLimitMB = 10
  public var automaticallyCapture = false
  public var contextEnabled = false

  public init() {}

  public var maximumTexts: Int { Self.textLimits.contains(textLimit) ? textLimit : 10 }
  public var maximumPhotoBytes: Int {
    (Self.photoLimitsMB.contains(photoLimitMB) ? photoLimitMB : 10) * 1_000_000
  }
}

public struct ClipboardHistoryText: Codable, Equatable, Sendable {
  public let id: UUID
  public let text: String
  public let copiedAtMs: Int64
  public let sourceDevice: String

  public init(id: UUID = UUID(), text: String, copiedAtMs: Int64, sourceDevice: String) {
    self.id = id
    self.text = text
    self.copiedAtMs = copiedAtMs
    self.sourceDevice = sourceDevice
  }
}

public struct ClipboardHistoryEntry: Equatable, Sendable {
  public static let maximumTextBytes = 256 * 1024
  public let id: UUID
  public let copiedAtMs: Int64
  public let preview: String
  public let imageType: String?

  public var isImage: Bool { imageType != nil }
}
