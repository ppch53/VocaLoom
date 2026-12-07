import Foundation
import OpenLessShared
import Security

/// Thin platform wrapper over `KeyboardCredentialVault`: resolves the access
/// group candidates from the live provisioning profile and points the App
/// Group encrypted-file fallback at the resolved shared container.
struct KeyboardDictationKeychain {
  static var accessGroups: [String] {
    let configured = Bundle.main.object(forInfoDictionaryKey: "OLKeyboardKeychainAccessGroup") as? String
    return AppGroupResolution.keychainAccessGroupCandidates(
      configured: configured,
      appGroup: SharedContainer.identifier,
      teamPrefix: SharedContainer.provisionedTeamPrefix,
      provisioned: SharedContainer.provisionedKeychainAccessGroups)
  }

  private let vault: KeyboardCredentialVault

  init(groups: [String] = Self.accessGroups, service: String = "com.vocaloom.ios.keyboard-dictation") {
    vault = KeyboardCredentialVault(
      groups: groups.isEmpty ? [SharedContainer.identifier] : groups,
      fallbackDirectory: SharedContainer.directory, service: service)
  }

  init(group: String, service: String = "com.vocaloom.ios.keyboard-dictation") {
    vault = KeyboardCredentialVault(groups: [group],
      fallbackDirectory: SharedContainer.directory, service: service)
  }

  @discardableResult
  func save(_ credentials: KeyboardDictationCredentials) throws
    -> (location: KeyboardCredentialLocation, attempts: [KeyboardCredentialAttempt])
  {
    try vault.save(credentials)
  }

  func load(revision: UUID) throws -> KeyboardDictationCredentials {
    try vault.load(revision: revision).credentials
  }

  func loadWithLocation(revision: UUID) throws
    -> (credentials: KeyboardDictationCredentials, location: KeyboardCredentialLocation)
  {
    try vault.load(revision: revision)
  }

  func clear() throws {
    try vault.clear()
  }
}
