import Foundation

public enum KeyboardSizing {
  public static let maximumWidth = 520.0
  public static let scaleRange = 0.9...1.3
  public static let minimumTarget = 44.0
  public static let toolSpacing = 2.0
  public static let horizontalInset = 6.0
  public static let recordingHeight = 112.0
  public static let statusHeight = 28.0
  public static let accessoryHeight = 44.0
  public static let verticalInset = 4.0
  public static let rowSpacing = 4.0

  public static func needsSecondToolRow(width: Double) -> Bool {
    width < 7 * minimumTarget + 7 * toolSpacing + 2 * horizontalInset
  }

  public static func validScale(_ value: Double) -> Double {
    value.isFinite ? min(scaleRange.upperBound, max(scaleRange.lowerBound, value)) : 1
  }

  public static func panelHeight(width: Double, scale: Double) -> Double {
    let secondRow = needsSecondToolRow(width: width) ? minimumTarget + rowSpacing : 0
    let minimum = 2 * verticalInset + 3 * rowSpacing + accessoryHeight + statusHeight
      + recordingHeight + minimumTarget + secondRow
    let travel = width >= 600 ? 42.0 : 100.0
    return minimum + travel * (validScale(scale) - scaleRange.lowerBound)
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
    guard let id, !id.isEmpty else { return nil }
    return id
  }
}

public enum VoiceWaveform {
  public static func damping(frameSeconds: Double) -> Double {
    guard frameSeconds.isFinite, frameSeconds > 0 else { return 0 }
    return 1 - exp(-min(frameSeconds, 0.1) / 0.043)
  }

  /// Convert real RMS to a speech-visible range. Below -55 dB remains silence;
  /// there is no synthetic oscillation when microphone samples are absent.
  public static func amplitude(rms: Float) -> Double {
    guard rms.isFinite, rms > 0 else { return 0 }
    let decibels = 20 * log10(Double(min(1, rms)))
    return pow(min(1, max(0, (decibels + 55) / 40)), 0.75)
  }
}
