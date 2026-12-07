import Foundation

/// A re-signer can change the containing app ID and grant group.<new app ID>
/// without rewriting custom Info.plist keys. Only the OS may authorize a candidate.
public enum AppGroupResolution {
  public static func injectedIdentifiers(info: [String: Any]) -> [String] {
    let keys = ["VocaLoomResignedAppGroups", "ALTAppGroups", "AppGroupIdentifiers",
      "AppGroupIdentifier", "com.apple.security.application-groups"]
    return keys.flatMap { key -> [String] in
      if let list = info[key] as? [String] { return list }
      if let identifier = info[key] as? String { return [identifier] }
      return []
    }
  }

  public static func provisionedIdentifiers(fromMobileProvisionData data: Data) -> [String] {
    guard let dictionary = mobileProvisionDictionary(from: data),
      let entitlements = dictionary["Entitlements"] as? [String: Any]
    else { return [] }
    return entitlements["com.apple.security.application-groups"] as? [String] ?? []
  }

  public static func provisionedKeychainAccessGroups(fromMobileProvisionData data: Data) -> [String] {
    guard let dictionary = mobileProvisionDictionary(from: data),
      let entitlements = dictionary["Entitlements"] as? [String: Any]
    else { return [] }
    return entitlements["keychain-access-groups"] as? [String] ?? []
  }

  public static func provisionedTeamPrefix(fromMobileProvisionData data: Data) -> String? {
    guard let dictionary = mobileProvisionDictionary(from: data) else { return nil }
    if let prefixes = dictionary["ApplicationIdentifierPrefix"] as? [String],
      let first = prefixes.first, isTeamPrefix(first) {
      return first
    }
    if let entitlements = dictionary["Entitlements"] as? [String: Any],
      let appID = entitlements["application-identifier"] as? String,
      let prefix = appID.split(separator: ".", maxSplits: 1).first.map(String.init),
      isTeamPrefix(prefix) {
      return prefix
    }
    return nil
  }

  /// Resolve shared Keychain access group candidates across App Store, Xcode,
  /// SideStore and third-party P12 re-signers (e.g. ESign / 轻松签).
  /// Unsigned Full IPAs expand `$(AppIdentifierPrefix)` to empty, leaving a
  /// teamless `com.vocaloom.ios.dictation` in Info.plist; prepending the live
  /// provisioning profile's Team ID prefix and falling back to the authorized
  /// App Group avoids `-34018` (`errSecMissingEntitlement`) after re-signing.
  public static func keychainAccessGroupCandidates(configured: String?, appGroup: String,
    teamPrefix: String?, provisioned: [String] = []) -> [String] {
    var raw: [String] = []
    let configured = configured?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    let usable = !configured.isEmpty && !configured.contains("$") && !configured.contains("*")
      && !configured.hasPrefix("group.")
    if usable {
      if hasTeamPrefix(configured) {
        raw.append(configured)
      } else if let teamPrefix, isTeamPrefix(teamPrefix) {
        raw.append("\(teamPrefix).\(configured)")
      }
    }
    let normalizedAppGroup = appGroup.trimmingCharacters(in: .whitespacesAndNewlines)
    if !normalizedAppGroup.isEmpty, !normalizedAppGroup.contains("$"), !normalizedAppGroup.contains("*") {
      raw.append(normalizedAppGroup)
    }
    // Entitled literal groups (including wildcard entries like "TEAMID.*") are
    // exact string matches for securityd; only the token pseudo-group is skipped.
    for group in provisioned {
      let literal = group.trimmingCharacters(in: .whitespacesAndNewlines)
      if !literal.isEmpty, literal != "com.apple.token" { raw.append(literal) }
    }
    if usable { raw.append(configured) }
    var seen = Set<String>()
    return raw.filter { seen.insert($0).inserted }
  }

  private static func mobileProvisionDictionary(from data: Data) -> [String: Any]? {
    // A provisioning profile is a CMS envelope around an XML property list.
    // The list only supplies candidate names. The OS authorizes each container.
    guard let start = data.range(of: Data("<plist".utf8)),
      let end = data.range(of: Data("</plist>".utf8), in: start.upperBound..<data.endIndex),
      let profile = try? PropertyListSerialization.propertyList(
        from: data.subdata(in: start.lowerBound..<end.upperBound), options: [], format: nil),
      let dictionary = profile as? [String: Any]
    else { return nil }
    return dictionary
  }

  private static func isTeamPrefix(_ value: String) -> Bool {
    value.count == 10 && value.unicodeScalars.allSatisfy {
      ($0.value >= 48 && $0.value <= 57) || ($0.value >= 65 && $0.value <= 90)
    }
  }

  private static func hasTeamPrefix(_ value: String) -> Bool {
    guard let dot = value.firstIndex(of: ".") else { return false }
    return isTeamPrefix(String(value[..<dot]))
  }

  public static func candidates(configured: String, bundleIdentifier: String?,
    extensionPoint: String?, injected: [String] = []) -> [String] {
    var values = [configured]
    if let bundleIdentifier, !bundleIdentifier.isEmpty {
      switch extensionPoint {
      case nil:
        values.append("group." + bundleIdentifier)
      case "com.apple.keyboard-service" where bundleIdentifier.hasSuffix(".keyboard"):
        values.append("group." + bundleIdentifier.dropLast(".keyboard".count))
      case "com.apple.widgetkit-extension" where bundleIdentifier.hasSuffix(".recording"):
        values.append("group." + bundleIdentifier.dropLast(".recording".count))
      default:
        break
      }
    }
    var seen = Set<String>()
    return (values + injected).filter { identifier in
      !identifier.contains("$") && !identifier.contains("*") && identifier.count > "group.".count
        && identifier.hasPrefix("group.") && seen.insert(identifier).inserted
    }
  }

  public static func resolve(configured: String, bundleIdentifier: String?, extensionPoint: String?,
    injected: [String] = [], containerURL: (String) -> URL?) -> Location? {
    for identifier in candidates(configured: configured, bundleIdentifier: bundleIdentifier,
                                 extensionPoint: extensionPoint, injected: injected) {
      if let directory = containerURL(identifier) { return Location(identifier: identifier, directory: directory) }
    }
    return nil
  }

  public struct Location: Equatable, Sendable {
    public let identifier: String
    public let directory: URL
  }
}
