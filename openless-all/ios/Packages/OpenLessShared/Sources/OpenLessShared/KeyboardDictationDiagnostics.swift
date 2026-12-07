import Foundation

public struct KeyboardCredentialAttempt: Codable, Equatable, Sendable {
  public var group: String
  public var status: Int32

  public init(group: String, status: Int32) {
    self.group = group
    self.status = status
  }
}

public enum KeyboardCredentialLocation: Codable, Equatable, Sendable {
  case keychain(group: String)
  case appGroupFile

  /// The label doubles as a Localizable.strings key in the host app.
  public var label: String {
    switch self {
    case .keychain(let group): "Keychain: \(group)"
    case .appGroupFile: "App Group 加密文件"
    }
  }
}

/// Published by the host app on every exit of the keyboard dictation publish
/// flow so the keyboard and the diagnostics page can explain silent failures.
public struct KeyboardDictationPublishStatus: Codable, Equatable, Sendable {
  public enum Stage: String, Codable, Sendable {
    case refreshing, published, coreUnavailable, sessionActive, capabilityFailed
    case snapshotFailed, decodeFailed, revisionMismatch, credentialStoreFailed, mailboxWriteFailed

    /// Chinese labels double as localization keys at the callsite.
    public var failureLabel: String {
      switch self {
      case .capabilityFailed: "读取能力失败"
      case .snapshotFailed: "导出模型配置失败"
      case .decodeFailed: "配置解码失败"
      case .credentialStoreFailed: "保存凭据失败"
      case .mailboxWriteFailed: "写入共享配置失败"
      case .refreshing, .published, .coreUnavailable, .sessionActive, .revisionMismatch: "刷新中"
      }
    }
  }

  public static let mailboxKey = "keyboardDictationPublishStatus.v1"

  public var stage: Stage
  public var updatedAt: Date
  public var revision: UUID?
  public var detail: String?
  public var asrReady: Bool
  public var llmReady: Bool
  public var asrUnavailableReason: String?
  public var llmUnavailableReason: String?
  public var credentialLocation: KeyboardCredentialLocation?
  public var keychainAttempts: [KeyboardCredentialAttempt]
  public var appGroup: String?
  public var provisionedAppGroups: [String]
  public var provisionedKeychainGroups: [String]
  public var microphoneGranted: Bool

  public init(stage: Stage, updatedAt: Date = Date(), revision: UUID? = nil, detail: String? = nil,
    asrReady: Bool = false, llmReady: Bool = false,
    asrUnavailableReason: String? = nil, llmUnavailableReason: String? = nil,
    credentialLocation: KeyboardCredentialLocation? = nil,
    keychainAttempts: [KeyboardCredentialAttempt] = [], appGroup: String? = nil,
    provisionedAppGroups: [String] = [], provisionedKeychainGroups: [String] = [],
    microphoneGranted: Bool = false
  ) {
    self.stage = stage
    self.updatedAt = updatedAt
    self.revision = revision
    if let detail, detail.count > 300 {
      self.detail = String(detail.prefix(300))
    } else {
      self.detail = detail
    }
    self.asrReady = asrReady
    self.llmReady = llmReady
    self.asrUnavailableReason = asrUnavailableReason
    self.llmUnavailableReason = llmUnavailableReason
    self.credentialLocation = credentialLocation
    self.keychainAttempts = keychainAttempts
    self.appGroup = appGroup
    self.provisionedAppGroups = provisionedAppGroups
    self.provisionedKeychainGroups = provisionedKeychainGroups
    self.microphoneGranted = microphoneGranted
  }

  public var isFailure: Bool {
    switch stage {
    case .capabilityFailed, .snapshotFailed, .decodeFailed, .credentialStoreFailed, .mailboxWriteFailed:
      true
    case .refreshing, .published, .coreUnavailable, .sessionActive, .revisionMismatch:
      false
    }
  }
}

/// Written by the keyboard so the host diagnostics page can see what the
/// extension actually read from the shared mailbox and credential store.
public struct KeyboardDictationReaderStatus: Codable, Equatable, Sendable {
  public enum Configuration: String, Codable, Sendable {
    case present, absent, decodeFailed
  }

  public static let mailboxKey = "keyboardDictationReaderStatus.v1"

  public var updatedAt: Date
  public var configuration: Configuration
  public var revision: UUID?
  public var detail: String?
  public var credentialLocation: KeyboardCredentialLocation?
  public var credentialError: String?

  public init(updatedAt: Date = Date(), configuration: Configuration, revision: UUID? = nil,
    detail: String? = nil, credentialLocation: KeyboardCredentialLocation? = nil,
    credentialError: String? = nil
  ) {
    self.updatedAt = updatedAt
    self.configuration = configuration
    self.revision = revision
    self.detail = detail
    self.credentialLocation = credentialLocation
    self.credentialError = credentialError
  }

  /// Change detection for write suppression: `updatedAt` is ignored.
  public var signature: String {
    "\(configuration.rawValue)|\(revision?.uuidString ?? "")|\(detail ?? "")"
      + "|\(credentialLocation?.label ?? "")|\(credentialError ?? "")"
  }
}
