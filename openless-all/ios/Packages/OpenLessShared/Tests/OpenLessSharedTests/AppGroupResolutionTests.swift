import Foundation
import Testing
@testable import OpenLessShared

struct AppGroupResolutionTests {
  private let configured = "group.app.openless.ios"
  private let signedHost = "app.openless.ios.TESTTEAM01"

  @Test func resignedHostKeyboardAndControlUseTheSameMailbox() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let group = "group." + signedHost
    let roles: [(String, String?)] = [(signedHost, nil),
      (signedHost + ".keyboard", "com.apple.keyboard-service"),
      (signedHost + ".recording", "com.apple.widgetkit-extension")]
    let locations = try roles.map { id, point in
      try #require(AppGroupResolution.resolve(configured: configured, bundleIdentifier: id,
        extensionPoint: point, containerURL: { $0 == group ? directory : nil }))
    }
    #expect(locations.allSatisfy { $0.identifier == group && $0.directory == directory })
    let host = try Mailbox(url: locations[0].directory.appendingPathComponent("ipc/mailbox.sqlite"))
    try host.set("connected", for: "connection-probe")
    for location in locations.dropFirst() {
      let reader = try Mailbox(url: location.directory.appendingPathComponent("ipc/mailbox.sqlite"))
      #expect(try reader.value(String.self, for: "connection-probe") == "connected")
    }
    #expect(Set(locations.map { $0.identifier + ".commands.v2" }).count == 1)
    #expect(Set(locations.map { $0.identifier + ".state.v2" }).count == 1)
  }

  @Test func explicitAuthorizedGroupWinsForNormalXcodeSigning() {
    let location = AppGroupResolution.resolve(configured: "group.company.shared", bundleIdentifier: signedHost,
      extensionPoint: nil, containerURL: { URL(fileURLWithPath: "/tmp/" + $0) })
    #expect(location?.identifier == "group.company.shared")
    #expect(AppGroupResolution.candidates(configured: configured, bundleIdentifier: "app.openless.ios.keyboard",
      extensionPoint: "com.apple.keyboard-service") == [configured])
  }

  @Test func guessedNameNeverBypassesAnAbsentEntitlement() {
    let location = AppGroupResolution.resolve(configured: configured, bundleIdentifier: signedHost,
      extensionPoint: nil, containerURL: { _ in nil })
    #expect(location == nil)
  }

  @Test func unknownOrUnexpectedExtensionIDsDoNotChooseAnUnrelatedGroup() {
    for (id, point) in [(signedHost + ".other", "com.apple.keyboard-service"),
      (signedHost + ".keyboard", "unrecognized.extension")] {
      #expect(AppGroupResolution.candidates(configured: configured, bundleIdentifier: id,
        extensionPoint: point) == [configured])
    }
  }

  @Test func absentBundleIdentifierRetainsConfiguredGroup() {
    #expect(AppGroupResolution.candidates(configured: configured, bundleIdentifier: nil,
      extensionPoint: nil) == [configured])
  }

  @Test func readsGroupsFromCMSWrappedProfileButRejectsWildcardCandidates() throws {
    let plist = try PropertyListSerialization.data(fromPropertyList: [
      "Entitlements": ["com.apple.security.application-groups": ["group.*", "group.org.signer.shared"]],
    ], format: .xml, options: 0)
    let profile = Data([0x30, 0x82, 0xff, 0x00]) + plist + Data([0x00, 0xff])
    let injected = AppGroupResolution.provisionedIdentifiers(fromMobileProvisionData: profile)
    #expect(injected == ["group.*", "group.org.signer.shared"])
    #expect(AppGroupResolution.candidates(configured: "group.*", bundleIdentifier: nil,
      extensionPoint: nil, injected: injected) == ["group.org.signer.shared"])
    #expect(AppGroupResolution.resolve(configured: configured, bundleIdentifier: nil,
      extensionPoint: nil, injected: injected, containerURL: { _ in nil }) == nil)
    #expect(AppGroupResolution.provisionedIdentifiers(
      fromMobileProvisionData: Data("<plist><dict>".utf8)).isEmpty)
  }
  @Test func readsSignerHintsAndStillRequiresAnAuthorizedContainer() {
    let injected = AppGroupResolution.injectedIdentifiers(info: [
      "ALTAppGroups": ["group.vocaloom.signed", "not-a-group", "group.vocaloom.signed"],
      "AppGroupIdentifier": "group.fallback"
    ])
    let resolved = AppGroupResolution.resolve(configured: "group.com.vocaloom.ios",
      bundleIdentifier: "com.vocaloom.ios.renamedExtension", extensionPoint: "com.apple.keyboard-service",
      injected: injected, containerURL: { id in
        id == "group.vocaloom.signed" ? URL(fileURLWithPath: "/tmp/vocaloom-group") : nil
      })
    #expect(resolved?.identifier == "group.vocaloom.signed")
    #expect(AppGroupResolution.resolve(configured: "group.com.vocaloom.ios", bundleIdentifier: nil,
      extensionPoint: nil, injected: injected, containerURL: { _ in nil }) == nil)
  }

  @Test func resolvesKeychainCandidatesForUnsignedResignedAndSignedBuilds() throws {
    let plist = try PropertyListSerialization.data(fromPropertyList: [
      "ApplicationIdentifierPrefix": ["ABCDE12345"],
      "Entitlements": ["application-identifier": "ABCDE12345.com.resigned.app"],
    ], format: .xml, options: 0)
    let profile = Data([0x30, 0x82]) + plist + Data([0x00])
    let prefix = AppGroupResolution.provisionedTeamPrefix(fromMobileProvisionData: profile)
    #expect(prefix == "ABCDE12345")

    // Unsigned Full IPA re-signed via ESign/P12: prepends live Team ID and falls back to App Group.
    #expect(AppGroupResolution.keychainAccessGroupCandidates(
      configured: "com.vocaloom.ios.dictation",
      appGroup: "group.com.resigned.app",
      teamPrefix: prefix
    ) == ["ABCDE12345.com.vocaloom.ios.dictation", "group.com.resigned.app", "com.vocaloom.ios.dictation"])

    // Xcode / App Store signed Full IPA already carries its Team ID: never double-prefixes.
    #expect(AppGroupResolution.keychainAccessGroupCandidates(
      configured: "ABCDE12345.com.vocaloom.ios.dictation",
      appGroup: "group.com.vocaloom.ios",
      teamPrefix: prefix
    ) == ["ABCDE12345.com.vocaloom.ios.dictation", "group.com.vocaloom.ios"])

    // SideStore IPA uses the live resolved App Group directly.
    #expect(AppGroupResolution.keychainAccessGroupCandidates(
      configured: "group.com.vocaloom.ios",
      appGroup: "group.com.sidestore.app",
      teamPrefix: prefix
    ) == ["group.com.sidestore.app"])
  }

  @Test func esignEntitlementSetOffersWildcardLiteralAndAppGroupFallback() throws {
    // Real device entitlements: keychain-access-groups ["RE96XPS7GZ.*", "com.apple.token"],
    // app groups group.4585de141b4f6bbf.1...5, bundle RE96XPS7GZ.app.lion7543.sunset456.
    let plist = try PropertyListSerialization.data(fromPropertyList: [
      "ApplicationIdentifierPrefix": ["RE96XPS7GZ"],
      "Entitlements": [
        "application-identifier": "RE96XPS7GZ.app.lion7543.sunset456",
        "keychain-access-groups": ["RE96XPS7GZ.*", "com.apple.token"],
      ],
    ], format: .xml, options: 0)
    let profile = Data([0x30, 0x82]) + plist + Data([0x00])
    let provisioned = AppGroupResolution.provisionedKeychainAccessGroups(
      fromMobileProvisionData: profile)
    #expect(provisioned == ["RE96XPS7GZ.*", "com.apple.token"])
    #expect(AppGroupResolution.keychainAccessGroupCandidates(
      configured: "com.vocaloom.ios.dictation",
      appGroup: "group.4585de141b4f6bbf.1",
      teamPrefix: "RE96XPS7GZ",
      provisioned: provisioned
    ) == ["RE96XPS7GZ.com.vocaloom.ios.dictation", "group.4585de141b4f6bbf.1",
      "RE96XPS7GZ.*", "com.vocaloom.ios.dictation"])
  }
}
