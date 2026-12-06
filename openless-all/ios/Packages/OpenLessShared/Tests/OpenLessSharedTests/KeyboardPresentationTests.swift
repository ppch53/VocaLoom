import Foundation
import Testing
@testable import OpenLessShared

struct KeyboardPresentationTests {
  @Test func ignoresRemovedPreferencesAndDefaultsAutomaticRecordingToOff() throws {
    let old = Data(#"{"appearance":"typingFirst","spaceHold":"cursor","experience":"singleKeyboard","keySound":true}"#.utf8)
    var preferences = try JSONDecoder().decode(KeyboardPreferences.self, from: old)
    #expect(!preferences.automaticRecording)
    preferences.automaticRecording = true
    let reopened = try JSONDecoder().decode(KeyboardPreferences.self, from: JSONEncoder().encode(preferences))
    #expect(reopened.automaticRecording)
  }

  @Test func automaticStartRequiresEveryAdmissionCondition() {
    func permitted(enabled: Bool = true, access: Bool = true, container: Bool = true,
      ready: Bool = true, focus: Bool = true, secure: Bool? = false, field: String? = nil) -> Bool {
      KeyboardInputPrivacy.allowsAutomaticStart(enabled: enabled, hasFullAccess: access,
        hasContainer: container, audioReady: ready, hasFocus: focus, secure: secure, contentType: field)
    }
    #expect(permitted())
    #expect(!permitted(enabled: false))
    #expect(!permitted(access: false))
    #expect(!permitted(container: false))
    #expect(!permitted(ready: false))
    #expect(!permitted(focus: false))
    #expect(!permitted(secure: nil))
    #expect(!permitted(secure: true))
    for type in ["password", "newPassword", "oneTimeCode", "creditCardNumber"] {
      #expect(!permitted(field: type))
    }
  }

  @Test func singleOutputRequiresAvailableChoiceAndFreezesForRecording() throws {
    func capabilities(targets: [String], enabled: Bool = true) -> KeyboardVoiceCapabilities {
      .init(revision: UUID(), sourceLanguage: "auto", translationTargets: targets.map { .init(id: $0, title: $0) },
        styles: [], canTranslate: enabled, canHelpWrite: false)
    }
    var preferences = KeyboardPreferences()
    let available = capabilities(targets: ["English", "日本語"])
    #expect(preferences.translationOutput(in: available) == nil)
    preferences.translationOutputLanguage = "English"
    let frozen = try #require(preferences.translationOutput(in: available))
    preferences.translationOutputLanguage = "日本語"
    var delivery = SpaceVoiceDeliveryState()
    #expect((delivery.choose(.init(.chooseTranslation))) == true)
    #expect((delivery.choose(.init(.translate, targetLanguage: frozen.id))) == true)
    delivery.recognized("你好")
    let work = delivery.takeWork()
    let output = try #require(work)
    #expect(output.0.targetLanguage == "English")
    #expect(delivery.takeWork() == nil)
    #expect(preferences.translationOutput(in: capabilities(targets: ["English"])) == nil)
    #expect(preferences.translationOutput(in: capabilities(targets: ["日本語"], enabled: false)) == nil)
    #expect(preferences.translationOutput(in: nil) == nil)
  }
  @Test func oldPreferencesUseReferenceSizeAndScaleRoundTrips() throws {
    let old = try JSONDecoder().decode(KeyboardPreferences.self, from: Data("{\"version\":1}".utf8))
    #expect(old.keyboardScale == 1)
    #expect(KeyboardSizing.panelHeight(width: 390, scale: old.keyboardScale) == 258)
    var saved = old
    saved.keyboardScale = 1.15
    let reopened = try JSONDecoder().decode(KeyboardPreferences.self, from: JSONEncoder().encode(saved))
    #expect(reopened.keyboardScale == saved.keyboardScale)
    #expect(KeyboardSizing.panelHeight(width: 430, scale: reopened.keyboardScale) > 258)
    #expect((255...290).contains(KeyboardSizing.panelHeight(width: 390, scale: 1.3)))
    #expect(KeyboardSizing.panelHeight(width: 800, scale: 1) < 258)
    #expect(KeyboardSizing.maximumWidth == 520)
  }
  @Test func toolbarWrapsBeforeSevenTargetsAndMarginsStopFitting() {
    #expect(KeyboardSizing.needsSecondToolRow(width: 280))
    #expect(KeyboardSizing.needsSecondToolRow(width: 320))
    #expect(KeyboardSizing.needsSecondToolRow(width: 333))
    #expect(!KeyboardSizing.needsSecondToolRow(width: 334))
    #expect(!KeyboardSizing.needsSecondToolRow(width: 390))
    #expect(!KeyboardSizing.needsSecondToolRow(width: 650))
  }
  @Test func malformedHeightCannotCollapseOrExplodeKeyboard() throws {
    #expect(KeyboardSizing.validScale(.nan) == 1)
    #expect(KeyboardSizing.validScale(.infinity) == 1)
    #expect(KeyboardSizing.validScale(-4) == 0.9)
    #expect(KeyboardSizing.validScale(999) == 1.3)
    let tooLarge = try JSONDecoder().decode(KeyboardPreferences.self,
      from: Data("{\"keyboardScale\":999}".utf8))
    #expect(tooLarge.keyboardScale == 1.3)
  }
  @Test func styleSurvivesNewDefaultsReaderAndExplicitRawSelection() throws {
    let suite = "OpenLess-style-test-" + UUID().uuidString
    let first = try #require(UserDefaults(suiteName: suite))
    defer { first.removePersistentDomain(forName: suite) }
    KeyboardStyleSelection.save("style.polish", to: first)
    let reopened = try #require(UserDefaults(suiteName: suite))
    #expect(KeyboardStyleSelection.load(from: reopened) == "style.polish")
    // Reading unrelated host settings does not mutate the keyboard-only choice.
    _ = try JSONDecoder().decode(KeyboardPreferences.self, from: Data("{}".utf8))
    #expect(KeyboardStyleSelection.load(from: reopened) == "style.polish")
    KeyboardStyleSelection.save(nil, to: reopened)
    #expect(KeyboardStyleSelection.load(from: first) == nil)
    KeyboardStyleSelection.save("builtin.raw", to: reopened)
    #expect(KeyboardStyleSelection.load(from: first) == "builtin.raw")
  }
  @Test func speechLevelIsVisibleWithoutInventingAudioAtSilence() {
    #expect(VoiceWaveform.amplitude(rms: 0) == 0)
    #expect(VoiceWaveform.amplitude(rms: 0.001) == 0)
    #expect(VoiceWaveform.amplitude(rms: .nan) == 0)
    #expect(VoiceWaveform.amplitude(rms: 0.01) > 0.4)
    #expect(VoiceWaveform.amplitude(rms: 0.1) > VoiceWaveform.amplitude(rms: 0.01))
    #expect(VoiceWaveform.amplitude(rms: 10) == 1)
    let frame = VoiceWaveform.damping(frameSeconds: 1.0 / 60)
    let halfFrame = VoiceWaveform.damping(frameSeconds: 1.0 / 120)
    #expect(frame > 0 && frame < 1)
    #expect(abs(frame - (1 - pow(1 - halfFrame, 2))) < 0.000_001)
  }
}
