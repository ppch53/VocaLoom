import Foundation

public enum KeyboardSizing {
  public static let maximumWidth = 520.0
  public static let scaleRange = 0.9...1.2
  public static let minimumTarget = 44.0
  public static let toolSpacing = 2.0
  public static let horizontalInset = 6.0

  public static func needsSecondToolRow(width: Double) -> Bool {
    width < 7 * minimumTarget + 7 * toolSpacing + 2 * horizontalInset
  }

  public static func validScale(_ value: Double) -> Double {
    value.isFinite ? min(scaleRange.upperBound, max(scaleRange.lowerBound, value)) : 1
  }

  public static func panelHeight(width: Double, scale: Double) -> Double {
    let wide = width >= 600
    return (wide ? 160 : 184) * validScale(scale)
  }
}

public enum KeyboardInputPrivacy {
  private static let sensitiveContentTypes: Set<String> = [
    "password", "newPassword", "oneTimeCode", "creditCardNumber",
    "creditCardSecurityCode", "creditCardExpiration", "creditCardExpirationMonth",
    "creditCardExpirationYear", "birthdate", "birthdateDay", "birthdateMonth", "birthdateYear"
  ]

  public static func isSensitive(secure: Bool?, contentType: String?) -> Bool {
    secure == true || contentType.map(sensitiveContentTypes.contains) == true
  }

  public static func allowsAutomaticStart(enabled: Bool, hasFullAccess: Bool, hasContainer: Bool,
    audioReady: Bool, hasFocus: Bool, secure: Bool?, contentType: String?) -> Bool {
    enabled && hasFullAccess && hasContainer && audioReady && hasFocus && secure == false
      && !isSensitive(secure: secure, contentType: contentType)
  }
}

/// Keyboard-only preference. Keep it independent of host preferences so a
/// delayed host settings snapshot cannot overwrite the user's latest style.
public enum KeyboardStyleSelection {
  public static let key = "ol.keyboard.selectedStyleID"
  public static func load(from defaults: UserDefaults = .standard) -> String? {
    normalized(defaults.string(forKey: key))
  }
  public static func save(_ id: String?, to defaults: UserDefaults = .standard) {
    if let id = normalized(id) { defaults.set(id, forKey: key) }
    else { defaults.removeObject(forKey: key) }
  }
  private static func normalized(_ id: String?) -> String? {
    guard let id, !id.isEmpty, id != "builtin.raw" else { return nil }
    return id
  }
}

public enum VoiceWaveform {
  /// Convert real RMS to a speech-visible range. Below -55 dB remains silence;
  /// there is no synthetic oscillation when microphone samples are absent.
  public static func amplitude(rms: Float) -> Double {
    guard rms.isFinite, rms > 0 else { return 0 }
    let decibels = 20 * log10(Double(min(1, rms)))
    return pow(min(1, max(0, (decibels + 55) / 40)), 0.75)
  }
}
