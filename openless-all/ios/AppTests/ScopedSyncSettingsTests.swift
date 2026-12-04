import Foundation
import Testing
@testable import VocaLoom

@MainActor struct ScopedSyncSettingsTests {
  @Test func serverChangeClearsTheOldPreviewAndUsesTheExactRequestedOrigin() async throws {
    var requests: [[String: Any]] = []
    let model = AccountSettings(request: { call in
      let request = try #require(call["request"] as? [String: Any])
      requests.append(request)
      return try JSONSerialization.data(withJSONObject: ["origin": "https://scoped-b.example", "verified": true])
    })
    model.syncPreview = ScopedSyncPreview(previewId: "stale-preview", counts: [:], conflicts: [])
    await model.performSync("probeServer", parameters: ["origin": "https://scoped-b.example"])
    #expect(model.syncPreview == nil)
    #expect(model.verifiedSyncOrigin == "https://scoped-b.example")
    #expect(requests.first?["command"] as? String == "probeServer")
    #expect(requests.first?["origin"] as? String == "https://scoped-b.example")
    #expect(requests.first?["token"] == nil)
  }

  @Test func prepareEnablePreservesTheRestoreReviewGate() async throws {
    let model = AccountSettings(request: { call in
      let request = try #require(call["request"] as? [String: Any])
      #expect(request["command"] as? String == "prepareEnable")
      #expect(request["confirmedLocalCutover"] as? Bool == true)
      return Data(#"{"nextStep":"restore_review","status":{"enabled":false,"keyState":"unlocked","syncState":"conflict","remoteRevision":"7","hasCloudSnapshot":true,"serviceOrigin":"https://scoped.example"}}"#.utf8)
    })
    await model.performSync("prepareEnable", parameters: ["confirmedLocalCutover": true])
    #expect(model.syncStep == "restore_review")
    #expect(model.syncStatus?.enabled == false)
    #expect(model.syncStatus?.remoteRevision == "7")
  }
}
