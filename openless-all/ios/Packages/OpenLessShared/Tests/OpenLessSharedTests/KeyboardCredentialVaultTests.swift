import Foundation
import XCTest
@testable import OpenLessShared

/// In-memory backend keyed by the query's access group; `failures` maps a group
/// to the status every operation returns for it (e.g. errSecMissingEntitlement).
private final class FakeKeychainBackend: KeychainItemBackend, @unchecked Sendable {
  var failures: [String: OSStatus]
  var store: [String: Data] = [:]

  init(failures: [String: OSStatus] = [:]) { self.failures = failures }

  private func group(of query: [String: Any]) -> String {
    query[kSecAttrAccessGroup as String] as? String ?? ""
  }

  func update(_ query: [String: Any], _ attributes: [String: Any]) -> OSStatus {
    let group = group(of: query)
    if let status = failures[group] { return status }
    guard store[group] != nil else { return errSecItemNotFound }
    store[group] = attributes[kSecValueData as String] as? Data
    return errSecSuccess
  }

  func add(_ item: [String: Any]) -> OSStatus {
    let group = group(of: item)
    if let status = failures[group] { return status }
    store[group] = item[kSecValueData as String] as? Data
    return errSecSuccess
  }

  func copy(_ query: [String: Any]) -> (OSStatus, Data?) {
    let group = group(of: query)
    if let status = failures[group] { return (status, nil) }
    if let data = store[group] { return (errSecSuccess, data) }
    return (errSecItemNotFound, nil)
  }

  func delete(_ query: [String: Any]) -> OSStatus {
    let group = group(of: query)
    if let status = failures[group] { return status }
    store.removeValue(forKey: group)
    return errSecSuccess
  }
}

final class KeyboardCredentialVaultTests: XCTestCase {
  private let groups = ["TEAM.first", "group.second"]

  private func directory() -> URL {
    FileManager.default.temporaryDirectory
      .appendingPathComponent("KeyboardCredentialVaultTests-\(UUID().uuidString)")
  }

  private func credentials(revision: UUID) -> KeyboardDictationCredentials {
    KeyboardDictationCredentials(revision: revision,
      asrHeaders: ["Authorization": "Bearer asr-secret"], llmHeaders: [:])
  }

  private func fallbackDirectory(_ base: URL) -> URL {
    base.appendingPathComponent("ipc/keyboard-credentials")
  }

  func testMissingEntitlementFallsBackToSealedAppGroupFile() throws {
    let dir = directory()
    defer { try? FileManager.default.removeItem(at: dir) }
    let backend = FakeKeychainBackend(failures: [
      groups[0]: errSecMissingEntitlement, groups[1]: errSecMissingEntitlement])
    let vault = KeyboardCredentialVault(groups: groups, fallbackDirectory: dir, backend: backend)
    let credentials = credentials(revision: UUID())

    let saved = try vault.save(credentials)
    XCTAssertEqual(saved.location, .appGroupFile)
    XCTAssertEqual(saved.attempts, groups.map { KeyboardCredentialAttempt(group: $0, status: -34018) })

    // A fresh vault instance (the keyboard process) loads the sealed file.
    let reader = KeyboardCredentialVault(groups: groups, fallbackDirectory: dir, backend: backend)
    let loaded = try reader.load(revision: credentials.revision)
    XCTAssertEqual(loaded.credentials, credentials)
    XCTAssertEqual(loaded.location, .appGroupFile)
    XCTAssertThrowsError(try reader.load(revision: UUID()))

    try vault.clear()
    let fallback = fallbackDirectory(dir)
    XCTAssertFalse(FileManager.default.fileExists(
      atPath: fallback.appendingPathComponent("credential.key").path))
    XCTAssertFalse(FileManager.default.fileExists(
      atPath: fallback.appendingPathComponent("credentials.sealed").path))
    XCTAssertThrowsError(try reader.load(revision: credentials.revision))
  }

  func testSecondGroupSucceedsSkipsFallback() throws {
    let dir = directory()
    defer { try? FileManager.default.removeItem(at: dir) }
    let backend = FakeKeychainBackend(failures: [groups[0]: errSecMissingEntitlement])
    let vault = KeyboardCredentialVault(groups: groups, fallbackDirectory: dir, backend: backend)
    let credentials = credentials(revision: UUID())

    let saved = try vault.save(credentials)
    XCTAssertEqual(saved.location, .keychain(group: groups[1]))
    XCTAssertEqual(saved.attempts, [KeyboardCredentialAttempt(group: groups[0], status: -34018)])
    XCTAssertFalse(FileManager.default.fileExists(atPath: fallbackDirectory(dir).path))

    let loaded = try vault.load(revision: credentials.revision)
    XCTAssertEqual(loaded.credentials, credentials)
    XCTAssertEqual(loaded.location, .keychain(group: groups[1]))
  }

  func testKeychainRecoveryRemovesFallbackFiles() throws {
    let dir = directory()
    defer { try? FileManager.default.removeItem(at: dir) }
    let backend = FakeKeychainBackend(failures: [
      groups[0]: errSecMissingEntitlement, groups[1]: errSecMissingEntitlement])
    let vault = KeyboardCredentialVault(groups: groups, fallbackDirectory: dir, backend: backend)
    let credentials = credentials(revision: UUID())

    XCTAssertEqual(try vault.save(credentials).location, .appGroupFile)
    XCTAssertTrue(FileManager.default.fileExists(atPath: fallbackDirectory(dir).path))

    backend.failures = [:]
    let saved = try vault.save(credentials)
    XCTAssertEqual(saved.location, .keychain(group: groups[0]))
    let fallback = fallbackDirectory(dir)
    XCTAssertFalse(FileManager.default.fileExists(
      atPath: fallback.appendingPathComponent("credential.key").path))
    XCTAssertFalse(FileManager.default.fileExists(
      atPath: fallback.appendingPathComponent("credentials.sealed").path))
  }

  func testSealedFallbackIsEncryptedAndExcludedFromBackup() throws {
    let dir = directory()
    defer { try? FileManager.default.removeItem(at: dir) }
    let backend = FakeKeychainBackend(failures: [
      groups[0]: errSecMissingEntitlement, groups[1]: errSecMissingEntitlement])
    let vault = KeyboardCredentialVault(groups: groups, fallbackDirectory: dir, backend: backend)
    let credentials = credentials(revision: UUID())
    _ = try vault.save(credentials)

    let sealedURL = fallbackDirectory(dir).appendingPathComponent("credentials.sealed")
    let sealed = try Data(contentsOf: sealedURL)
    XCTAssertFalse(sealed.range(of: Data("Bearer asr-secret".utf8)) != nil)
    XCTAssertFalse(sealed.range(of: Data(credentials.revision.uuidString.utf8)) != nil)

    let values = try sealedURL.resourceValues(forKeys: [.isExcludedFromBackupKey])
    XCTAssertEqual(values.isExcludedFromBackup, true)
  }
}
