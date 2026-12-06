import Foundation
import OpenLessShared
import Security

struct KeyboardDictationKeychain {
  struct Failure: Error, Equatable {
    let status: OSStatus
  }

  private static let account = "cloud-credentials.v1"
  private let groups: [String]
  private let service: String

  static var accessGroups: [String] {
    let configured = Bundle.main.object(forInfoDictionaryKey: "OLKeyboardKeychainAccessGroup") as? String
    return AppGroupResolution.keychainAccessGroupCandidates(
      configured: configured,
      appGroup: SharedContainer.identifier,
      teamPrefix: SharedContainer.provisionedTeamPrefix)
  }

  static var accessGroup: String {
    accessGroups.first ?? SharedContainer.identifier
  }

  init(groups: [String] = Self.accessGroups, service: String = "com.vocaloom.ios.keyboard-dictation") {
    self.groups = groups.isEmpty ? [SharedContainer.identifier] : groups
    self.service = service
  }

  init(group: String, service: String = "com.vocaloom.ios.keyboard-dictation") {
    self.groups = [group]
    self.service = service
  }

  func save(_ credentials: KeyboardDictationCredentials) throws {
    let data = try SharedContract.encode(credentials)
    var lastError: Error?
    for candidate in groups {
      do {
        try save(data, in: candidate)
        for other in groups where other != candidate {
          _ = SecItemDelete(query(for: other) as CFDictionary)
        }
        return
      } catch let failure as Failure where failure.status == errSecMissingEntitlement {
        lastError = failure
        continue
      }
    }
    throw lastError ?? Failure(status: errSecMissingEntitlement)
  }

  func load(revision: UUID) throws -> KeyboardDictationCredentials {
    var lastError: Error?
    for candidate in groups {
      var key = query(for: candidate)
      key[kSecMatchLimit as String] = kSecMatchLimitOne
      key[kSecReturnData as String] = true
      var value: CFTypeRef?
      let status = SecItemCopyMatching(key as CFDictionary, &value)
      if status == errSecMissingEntitlement || status == errSecItemNotFound {
        if lastError == nil || status == errSecItemNotFound { lastError = Failure(status: status) }
        continue
      }
      try Self.check(status)
      guard let data = value as? Data else { throw ContractError.unavailable }
      let result = try SharedContract.decode(KeyboardDictationCredentials.self, from: data)
      if result.revision == revision { return result }
      lastError = ContractError.invalidTransition
    }
    throw lastError ?? Failure(status: errSecItemNotFound)
  }

  func clear() throws {
    var lastError: Error?
    var clearedAny = false
    for candidate in groups {
      let status = SecItemDelete(query(for: candidate) as CFDictionary)
      if status == errSecSuccess || status == errSecItemNotFound {
        clearedAny = true
      } else if status == errSecMissingEntitlement {
        lastError = Failure(status: status)
      } else {
        throw Failure(status: status)
      }
    }
    if !clearedAny, let lastError { throw lastError }
  }

  private func save(_ data: Data, in group: String) throws {
    let key = query(for: group)
    let updated = SecItemUpdate(key as CFDictionary, [kSecValueData as String: data] as CFDictionary)
    if updated == errSecSuccess { return }
    guard updated == errSecItemNotFound else { throw Failure(status: updated) }
    var item = key
    item[kSecValueData as String] = data
    item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
    let added = SecItemAdd(item as CFDictionary, nil)
    if added == errSecDuplicateItem {
      try Self.check(SecItemUpdate(key as CFDictionary, [kSecValueData as String: data] as CFDictionary))
    } else {
      try Self.check(added)
    }
  }

  private func query(for group: String) -> [String: Any] {
    [kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: service, kSecAttrAccount as String: Self.account,
      kSecAttrAccessGroup as String: group, kSecAttrSynchronizable as String: false]
  }

  private static func check(_ status: OSStatus) throws {
    if status != errSecSuccess { throw Failure(status: status) }
  }
}
