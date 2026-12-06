import Foundation
import OpenLessShared
import Security

struct KeyboardDictationKeychain {
  struct Failure: Error, Equatable {
    let status: OSStatus
  }

  private static let account = "cloud-credentials.v1"
  private let group: String
  private let service: String

  static var accessGroup: String {
    let configured = Bundle.main.object(forInfoDictionaryKey: "OLKeyboardKeychainAccessGroup") as? String
    // SideStore can rewrite App Group identifiers while preserving Info.plist.
    if let configured, !configured.isEmpty, !configured.hasPrefix("group.") {
      return configured
    }
    return SharedContainer.identifier
  }

  init(group: String = Self.accessGroup, service: String = "com.vocaloom.ios.keyboard-dictation") {
    self.group = group
    self.service = service
  }

  func save(_ credentials: KeyboardDictationCredentials) throws {
    let key = query
    let data = try SharedContract.encode(credentials)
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

  func load(revision: UUID) throws -> KeyboardDictationCredentials {
    var key = query
    key[kSecMatchLimit as String] = kSecMatchLimitOne
    key[kSecReturnData as String] = true
    var value: CFTypeRef?
    try Self.check(SecItemCopyMatching(key as CFDictionary, &value))
    guard let data = value as? Data else { throw ContractError.unavailable }
    let result = try SharedContract.decode(KeyboardDictationCredentials.self, from: data)
    guard result.revision == revision else { throw ContractError.invalidTransition }
    return result
  }

  func clear() throws {
    let status = SecItemDelete(query as CFDictionary)
    if status != errSecItemNotFound { try Self.check(status) }
  }

  private var query: [String: Any] {
    [kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: service, kSecAttrAccount as String: Self.account,
      kSecAttrAccessGroup as String: group, kSecAttrSynchronizable as String: false]
  }

  private static func check(_ status: OSStatus) throws {
    if status != errSecSuccess { throw Failure(status: status) }
  }
}
