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
    // A provisioning profile is a CMS envelope around an XML property list.
    // The list only supplies candidate names. The OS authorizes each container.
    guard let start = data.range(of: Data("<plist".utf8)),
      let end = data.range(of: Data("</plist>".utf8), in: start.upperBound..<data.endIndex),
      let profile = try? PropertyListSerialization.propertyList(
        from: data.subdata(in: start.lowerBound..<end.upperBound), options: [], format: nil),
      let dictionary = profile as? [String: Any],
      let entitlements = dictionary["Entitlements"] as? [String: Any]
    else { return [] }
    return entitlements["com.apple.security.application-groups"] as? [String] ?? []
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
