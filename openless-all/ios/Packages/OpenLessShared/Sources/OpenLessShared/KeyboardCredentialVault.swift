import CryptoKit
import Foundation
#if canImport(Security)
import Security
#endif

/// Minimal SecItem surface so the vault is testable without a keychain.
public protocol KeychainItemBackend: Sendable {
  func update(_ query: [String: Any], _ attributes: [String: Any]) -> OSStatus
  func add(_ item: [String: Any]) -> OSStatus
  func copy(_ query: [String: Any]) -> (OSStatus, Data?)
  func delete(_ query: [String: Any]) -> OSStatus
}

public struct SystemKeychainBackend: KeychainItemBackend {
  public init() {}
  public func update(_ query: [String: Any], _ attributes: [String: Any]) -> OSStatus {
    SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
  }
  public func add(_ item: [String: Any]) -> OSStatus {
    SecItemAdd(item as CFDictionary, nil)
  }
  public func copy(_ query: [String: Any]) -> (OSStatus, Data?) {
    var value: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &value)
    return (status, value as? Data)
  }
  public func delete(_ query: [String: Any]) -> OSStatus {
    SecItemDelete(query as CFDictionary)
  }
}

/// Shared Keychain write/read for keyboard dictation credentials with an
/// authenticated App Group file fallback for re-signed installs whose
/// keychain-access-groups do not authorize any candidate group.
public struct KeyboardCredentialVault: Sendable {
  public struct Failure: Error, Equatable, Sendable {
    public var status: OSStatus
    public var attempts: [KeyboardCredentialAttempt]
    public init(status: OSStatus, attempts: [KeyboardCredentialAttempt] = []) {
      self.status = status
      self.attempts = attempts
    }
  }

  private static let account = "cloud-credentials.v1"
  private static let directoryName = "ipc/keyboard-credentials"
  private static let keyFile = "credential.key"
  private static let sealedFile = "credentials.sealed"

  private let groups: [String]
  private let fallbackDirectory: URL?
  private let service: String
  private let backend: any KeychainItemBackend

  public init(groups: [String], fallbackDirectory: URL?,
    service: String = "com.vocaloom.ios.keyboard-dictation",
    backend: any KeychainItemBackend = SystemKeychainBackend()
  ) {
    self.groups = groups
    self.fallbackDirectory = fallbackDirectory
    self.service = service
    self.backend = backend
  }

  public func save(_ credentials: KeyboardDictationCredentials) throws
    -> (location: KeyboardCredentialLocation, attempts: [KeyboardCredentialAttempt])
  {
    let data = try SharedContract.encode(credentials)
    var attempts: [KeyboardCredentialAttempt] = []
    for group in groups {
      if let status = keychainSave(data, in: group) {
        attempts.append(KeyboardCredentialAttempt(group: group, status: status))
        continue
      }
      // A surviving copy in an unauthorized group must not shadow this one.
      for other in groups where other != group {
        _ = backend.delete(query(for: other))
      }
      removeFallbackFiles()
      return (.keychain(group: group), attempts)
    }
    guard let fallbackDirectory else {
      throw Failure(status: attempts.last?.status ?? errSecMissingEntitlement, attempts: attempts)
    }
    for group in groups { _ = backend.delete(query(for: group)) }
    try writeFallback(data, in: fallbackDirectory, revision: credentials.revision)
    return (.appGroupFile, attempts)
  }

  public func load(revision: UUID) throws
    -> (credentials: KeyboardDictationCredentials, location: KeyboardCredentialLocation)
  {
    var lastError: Error?
    var staleRevision = false
    for group in groups {
      var key = query(for: group)
      key[kSecMatchLimit as String] = kSecMatchLimitOne
      key[kSecReturnData as String] = true
      let (status, data) = backend.copy(key)
      guard status == errSecSuccess, let data else {
        if lastError == nil || status == errSecItemNotFound, status != errSecSuccess {
          lastError = Failure(status: status)
        }
        continue
      }
      guard let result = try? SharedContract.decode(KeyboardDictationCredentials.self, from: data) else {
        lastError = ContractError.invalidTransition
        continue
      }
      if result.revision == revision {
        return (result, .keychain(group: group))
      }
      staleRevision = true
    }
    if let fallback = fallbackDirectory {
      if let stored = try loadFallback(in: fallback, revision: revision) {
        return (stored, .appGroupFile)
      }
    }
    if staleRevision { throw ContractError.invalidTransition }
    throw lastError ?? Failure(status: errSecItemNotFound)
  }

  public func clear() throws {
    var lastError: Error?
    var clearedAny = false
    for group in groups {
      let status = backend.delete(query(for: group))
      if status == errSecSuccess || status == errSecItemNotFound {
        clearedAny = true
      } else if status != errSecMissingEntitlement {
        lastError = Failure(status: status)
      }
    }
    removeFallbackFiles()
    if !clearedAny, let lastError { throw lastError }
  }

  private func query(for group: String) -> [String: Any] {
    [kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: service, kSecAttrAccount as String: Self.account,
      kSecAttrAccessGroup as String: group, kSecAttrSynchronizable as String: false]
  }

  /// Returns the failing OSStatus, or nil on success (update → add → duplicate-update).
  private func keychainSave(_ data: Data, in group: String) -> OSStatus? {
    let key = query(for: group)
    let updated = backend.update(key, [kSecValueData as String: data])
    if updated == errSecSuccess { return nil }
    guard updated == errSecItemNotFound else { return updated }
    var item = key
    item[kSecValueData as String] = data
    item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
    let added = backend.add(item)
    if added == errSecDuplicateItem {
      let retry = backend.update(key, [kSecValueData as String: data])
      return retry == errSecSuccess ? nil : retry
    }
    return added == errSecSuccess ? nil : added
  }

  private static func directory(in root: URL) -> URL {
    root.appendingPathComponent(directoryName, isDirectory: true)
  }

  private func writeFallback(_ data: Data, in root: URL, revision: UUID) throws {
    let directory = Self.directory(in: root)
    let manager = FileManager.default
    try manager.createDirectory(at: directory, withIntermediateDirectories: true)
    try manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
    let keyURL = directory.appendingPathComponent(Self.keyFile)
    let sealedURL = directory.appendingPathComponent(Self.sealedFile)
    let key: SymmetricKey
    if let stored = try? Data(contentsOf: keyURL, options: .mappedIfSafe), stored.count == 32 {
      key = SymmetricKey(data: stored)
    } else {
      key = SymmetricKey(size: .bits256)
      try writeFile(key.withUnsafeBytes { Data($0) }, to: keyURL)
    }
    let sealed = try ChaChaPoly.seal(data, using: key,
      authenticating: Data(revision.uuidString.utf8))
    try writeFile(sealed.combined, to: sealedURL)
  }

  private func writeFile(_ data: Data, to url: URL) throws {
    try data.write(to: url, options: .atomic)
    let manager = FileManager.default
    try manager.setAttributes([
      .protectionKey: FileProtectionType.completeUntilFirstUserAuthentication,
      .posixPermissions: 0o600,
    ], ofItemAtPath: url.path)
    var values = URLResourceValues()
    values.isExcludedFromBackup = true
    var mutable = url
    try? mutable.setResourceValues(values)
  }

  /// `nil` only when no fallback was written; a present but unreadable or
  /// stale file fails closed as a revision mismatch.
  private func loadFallback(in root: URL, revision: UUID) throws
    -> KeyboardDictationCredentials?
  {
    let directory = Self.directory(in: root)
    let keyURL = directory.appendingPathComponent(Self.keyFile)
    let sealedURL = directory.appendingPathComponent(Self.sealedFile)
    let manager = FileManager.default
    guard manager.fileExists(atPath: keyURL.path) || manager.fileExists(atPath: sealedURL.path)
    else { return nil }
    guard let keyData = try? Data(contentsOf: keyURL, options: .mappedIfSafe), keyData.count == 32,
      let sealed = try? Data(contentsOf: sealedURL, options: .mappedIfSafe),
      let box = try? ChaChaPoly.SealedBox(combined: sealed),
      let data = try? ChaChaPoly.open(box, using: SymmetricKey(data: keyData),
        authenticating: Data(revision.uuidString.utf8)),
      let credentials = try? SharedContract.decode(KeyboardDictationCredentials.self, from: data),
      credentials.revision == revision
    else { throw ContractError.invalidTransition }
    return credentials
  }

  private func removeFallbackFiles() {
    guard let fallbackDirectory else { return }
    let directory = Self.directory(in: fallbackDirectory)
    try? FileManager.default.removeItem(at: directory.appendingPathComponent(Self.keyFile))
    try? FileManager.default.removeItem(at: directory.appendingPathComponent(Self.sealedFile))
  }
}
