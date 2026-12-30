import Foundation

public struct KeyboardDictationChannel: Codable, Equatable, Sendable {
  public enum Format: String, Codable, Sendable {
    case whisper, whisperJSON, elevenLabs, audioChat, dashScope, dashScopeQwen, geminiAudio, volcengine
    case openAIRealtime
    case chatCompletions, responses, messages, geminiText
  }

  public var provider: String
  public var model: String
  public var endpoint: URL
  public var format: Format
  public var maxTokens: Int?
  public var temperature: Double?

  public init(provider: String, model: String, endpoint: URL, format: Format,
    maxTokens: Int? = nil, temperature: Double? = nil
  ) {
    self.provider = provider
    self.model = model
    self.endpoint = endpoint
    self.format = format
    self.maxTokens = maxTokens
    self.temperature = temperature
  }

  public var isSecure: Bool {
    let websocket = format == .volcengine || format == .openAIRealtime
    return endpoint.scheme?.lowercased() == (websocket ? "wss" : "https")
      && endpoint.host?.isEmpty == false && endpoint.user == nil && endpoint.password == nil
      && endpoint.fragment == nil
  }

  /// Keyboard-direct adapters that already speak a WebSocket protocol and can
  /// accept PCM while the user is still talking. HTTP/Omni/DashScope-flash
  /// routes stay batch-only; see `KeyboardStreamingASR`.
  public var supportsLiveStreaming: Bool { format.supportsLiveStreaming }
}

extension KeyboardDictationChannel.Format {
  /// Keyboard-direct adapters that already speak a WebSocket protocol and can
  /// accept PCM while the user is still talking. HTTP/Omni/DashScope-flash
  /// routes stay batch-only.
  public var supportsLiveStreaming: Bool {
    self == .volcengine || self == .openAIRealtime
  }
}

/// Only routing information and the prompt inputs live in the App Group.
public struct KeyboardDictationConfiguration: Codable, Equatable, Sendable {
  public struct Style: Codable, Equatable, Sendable {
    public var id: String
    public var mode: String
    public var prompt: String

    public init(id: String, mode: String, prompt: String) {
      self.id = id
      self.mode = mode
      self.prompt = prompt
    }
  }

  public static let mailboxKey = "keyboardDictationConfiguration.v1"
  public static let microphonePermissionKey = "keyboardDictationMicrophoneGranted.v1"
  // Bound audio and encoded request bodies independently of the host's capture limit.
  /// HTTP/batch adapters still assemble a WAV in keyboard RAM, so they keep the
  /// original 90 s cap. Live WebSocket adapters stream PCM as it arrives and
  /// spill the fallback copy to a temp file, so they can run longer.
  public static let recordingLimit = 90
  public static let streamingRecordingLimit = 300
  public static let pcmBytesPerSecond = 32_000
  public static var maxRecordingLimit: Int { streamingRecordingLimit }

  public static func captureLimitSeconds(for format: KeyboardDictationChannel.Format?) -> Int {
    format?.supportsLiveStreaming == true ? streamingRecordingLimit : recordingLimit
  }

  public static func captureLimitSeconds(for channel: KeyboardDictationChannel?) -> Int {
    captureLimitSeconds(for: channel?.format)
  }

  public let version: Int
  public let revision: UUID
  public let asr: KeyboardDictationChannel?
  public let llm: KeyboardDictationChannel?
  public let activeStyleID: String
  public let styles: [Style]
  public let dictionary: [String]
  public let sourceLanguage: String
  public let translationTarget: String?
  public let developerMode: Bool
  /// Why `asr`/`llm` is absent; payloads from earlier hosts simply have no key.
  public let asrUnavailableReason: String?
  public let llmUnavailableReason: String?
  /// Matches Core `polish_skip_max_chars`. `0` disables the short-text skip.
  public let polishSkipMaxChars: Int

  public init(revision: UUID, asr: KeyboardDictationChannel?, llm: KeyboardDictationChannel?,
    activeStyleID: String, styles: [Style], dictionary: [String],
    sourceLanguage: String, translationTarget: String? = nil, developerMode: Bool = false,
    asrUnavailableReason: String? = nil, llmUnavailableReason: String? = nil,
    polishSkipMaxChars: Int = 0
  ) {
    version = 1
    self.revision = revision
    self.asr = asr
    self.llm = llm
    self.activeStyleID = activeStyleID
    self.styles = styles
    self.dictionary = dictionary
    self.sourceLanguage = sourceLanguage
    self.translationTarget = translationTarget
    self.developerMode = developerMode
    self.asrUnavailableReason = asrUnavailableReason
    self.llmUnavailableReason = llmUnavailableReason
    self.polishSkipMaxChars = max(0, polishSkipMaxChars)
  }

  public init(from decoder: Decoder) throws {
    let values = try decoder.container(keyedBy: CodingKeys.self)
    version = try values.decode(Int.self, forKey: .version)
    revision = try values.decode(UUID.self, forKey: .revision)
    asr = try values.decodeIfPresent(KeyboardDictationChannel.self, forKey: .asr)
    llm = try values.decodeIfPresent(KeyboardDictationChannel.self, forKey: .llm)
    activeStyleID = try values.decode(String.self, forKey: .activeStyleID)
    styles = try values.decode([Style].self, forKey: .styles)
    dictionary = try values.decode([String].self, forKey: .dictionary)
    sourceLanguage = try values.decode(String.self, forKey: .sourceLanguage)
    translationTarget = try values.decodeIfPresent(String.self, forKey: .translationTarget)
    developerMode = try values.decodeIfPresent(Bool.self, forKey: .developerMode) ?? false
    asrUnavailableReason = try values.decodeIfPresent(String.self, forKey: .asrUnavailableReason)
    llmUnavailableReason = try values.decodeIfPresent(String.self, forKey: .llmUnavailableReason)
    polishSkipMaxChars = max(0, try values.decodeIfPresent(Int.self, forKey: .polishSkipMaxChars) ?? 0)
  }

  public func encode(to encoder: Encoder) throws {
    var values = encoder.container(keyedBy: CodingKeys.self)
    try values.encode(version, forKey: .version)
    try values.encode(revision, forKey: .revision)
    try values.encodeIfPresent(asr, forKey: .asr)
    try values.encodeIfPresent(llm, forKey: .llm)
    try values.encode(activeStyleID, forKey: .activeStyleID)
    try values.encode(styles, forKey: .styles)
    try values.encode(dictionary, forKey: .dictionary)
    try values.encode(sourceLanguage, forKey: .sourceLanguage)
    try values.encodeIfPresent(translationTarget, forKey: .translationTarget)
    try values.encode(developerMode, forKey: .developerMode)
    try values.encodeIfPresent(asrUnavailableReason, forKey: .asrUnavailableReason)
    try values.encodeIfPresent(llmUnavailableReason, forKey: .llmUnavailableReason)
    try values.encode(polishSkipMaxChars, forKey: .polishSkipMaxChars)
  }

  private enum CodingKeys: String, CodingKey {
    case version, revision, asr, llm, activeStyleID, styles, dictionary, sourceLanguage
    case translationTarget, developerMode, asrUnavailableReason, llmUnavailableReason
    case polishSkipMaxChars
  }

  /// Issue #1032: skip the LLM when the transcript is short, unless this is a
  /// translation (output language differs) or the threshold is 0.
  public func skipsPolish(for transcript: String, intent: KeyboardVoiceIntent) -> Bool {
    guard polishSkipMaxChars > 0, intent.kind != .translation else { return false }
    let chars = transcript.filter { !$0.isWhitespace }.count
    return chars <= polishSkipMaxChars
  }

  public func style(for intent: KeyboardVoiceIntent) -> Style? {
    let id = intent.stylePackID ?? activeStyleID
    return styles.first { $0.id == id }
  }

  public func allows(_ intent: KeyboardVoiceIntent) -> Bool {
    guard version == 1, asr?.isSecure == true,
      intent.kind != .helpWrite, let style = style(for: intent) else { return false }
    if intent.kind == .translation {
      return intent.targetLanguage?.isEmpty == false && llm?.isSecure == true
    }
    return style.mode == "raw" || llm?.isSecure == true
  }
}

/// This payload is transferred in memory from the app's Core and stored in
/// the shared Keychain. A configuration can only use credentials of its revision.
public struct KeyboardDictationCredentials: Codable, Equatable, Sendable {
  public let revision: UUID
  public let asrHeaders: [String: String]
  public let llmHeaders: [String: String]
  public let asrQuery: String?
  public let llmQuery: String?

  public init(revision: UUID, asrHeaders: [String: String], llmHeaders: [String: String],
    asrQuery: String? = nil, llmQuery: String? = nil
  ) {
    self.revision = revision
    self.asrHeaders = asrHeaders
    self.llmHeaders = llmHeaders
    self.asrQuery = asrQuery
    self.llmQuery = llmQuery
  }
}

public struct KeyboardDictationExport: Decodable, Sendable {
  public let configuration: KeyboardDictationConfiguration
  public let credentials: KeyboardDictationCredentials
}

public struct KeyboardDictationHistory: Codable, Equatable, Sendable {
  public var id: UUID
  public var createdAt: Date
  public var rawTranscript: String
  public var finalText: String
  public var mode: String
  public var stylePackID: String
  public var translated: Bool
  public var durationMs: Int
  public var asrProvider: String
  public var asrModel: String
  public var llmProvider: String?
  public var llmModel: String?
  public var developerMode: Bool
  public var editAnchorID: UUID?

  public init(id: UUID, createdAt: Date, rawTranscript: String, finalText: String,
    style: KeyboardDictationConfiguration.Style, translated: Bool, durationMs: Int,
    asr: KeyboardDictationChannel, llm: KeyboardDictationChannel?, developerMode: Bool = false
  ) {
    self.id = id
    self.createdAt = createdAt
    self.rawTranscript = rawTranscript
    self.finalText = finalText
    mode = style.mode
    stylePackID = style.id
    self.translated = translated
    self.durationMs = durationMs
    asrProvider = asr.provider
    asrModel = asr.model
    llmProvider = llm?.provider
    llmModel = llm?.model
    self.developerMode = developerMode
  }

  public var isValid: Bool {
    !rawTranscript.isEmpty && rawTranscript.utf8.count <= SharedContract.maxTextBytes
      && !finalText.isEmpty && finalText.utf8.count <= SharedContract.maxTextBytes
      && ["raw", "light", "structured", "formal"].contains(mode)
      && !stylePackID.isEmpty && stylePackID.utf8.count <= 128
      && (1...KeyboardDictationConfiguration.maxRecordingLimit * 1_000).contains(durationMs)
  }
}
