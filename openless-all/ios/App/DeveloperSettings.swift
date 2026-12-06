import Foundation
import Combine

struct DeveloperConfiguration: Decodable {
  struct Decision: Decodable, Equatable {
    let protocolID: String
    let baseUrl: String
    let model: String
    let supportsAudio: Bool?
    enum CodingKeys: String, CodingKey {
      case protocolID = "protocol"
      case baseUrl, model, supportsAudio
    }
  }
  struct Preferences: Decodable {
    let pipelineMode: String
    let multimodalPipelineEnabled: Bool
    let decisionSettings: Decision
  }
  struct Channels: Decodable { let asr: [DeveloperChannel]; let llm: [DeveloperChannel] }
  struct Active: Decodable { let asr: String; let llm: String; let omni: String }
  struct Credentials: Decodable { let asrConfigured: Bool; let llmConfigured: Bool; let omniConfigured: Bool }
  let developerMode: Bool
  let preferences: Preferences
  let polishEnabled: Bool
  let channels: Channels
  let active: Active
  let providerDescriptors: [DeveloperProvider]
  let omniConfigurations: [DeveloperChannel]
  let credentialsStatus: Credentials
  let decisionKeyConfigured: Bool
  var isOmni: Bool { preferences.multimodalPipelineEnabled && preferences.pipelineMode == "multimodal" }
  var cloudVoiceConfigured: Bool { isOmni ? credentialsStatus.omniConfigured : credentialsStatus.asrConfigured }
  var activeASR: DeveloperChannel? { channels.asr.first { $0.id == active.asr } }
}
struct DeveloperProvider: Decodable, Identifiable, Hashable {
  let kind: String
  let providerType: String
  let labelKey: String
  let defaultEndpoint: String?
  let defaultModel: String?
  let staticModels: [String]?
  let supported: Bool
  var id: String { kind + ":" + providerType }
  var title: String {
    switch providerType {
    case "custom", "openai-compatible": "自定义兼容 API"
    case "custom_responses": "自定义 Responses API"
    case "custom_messages": "自定义 Messages API"
    case "volcengine": "火山引擎"
    case "bailian", "dashscope-omni": "阿里云百炼"
    case "openai": "OpenAI"
    case "gemini": "Google Gemini"
    case "deepseek": "DeepSeek"
    default: providerType
    }
  }
}
struct DeveloperChannel: Decodable, Identifiable {
  let id: String
  let providerType: String
  let name: String?
  let endpoint: String
  let model: String
  let hasAPIKey: Bool
  let supported: Bool?
  var title: String { name.flatMap { $0.isEmpty ? nil : $0 } ?? providerType }
}

final class DeveloperSettings: ObservableObject {
  private weak var core: CoreBridge?
  @Published var configuration: DeveloperConfiguration?
  @Published var busy = false
  @Published var error: String?
  var onConfigurationChange: ((Bool) -> Void)?
  func connect(_ core: CoreBridge?) { self.core = core; configuration = nil; error = nil }
  func refresh() async {
    do { configuration = try await request(["action": "snapshot"]); error = nil }
    catch is CancellationError {}
    catch { configuration = nil; self.error = error.localizedDescription }
  }
  private func request<T: Decodable>(_ action: [String: Any]) async throws -> T {
    guard let core else { throw DeveloperError.unavailable }
    let data = try await core.control(action)
    guard self.core === core else { throw CancellationError() }
    return try JSONDecoder().decode(T.self, from: data)
  }
  func perform(_ action: [String: Any], changesRuntime: Bool = true) async -> Bool {
    guard !busy else { return false }
    let affectsSpeech = changesRuntime && Self.affectsSpeechPreparation(action, currentPipeline: configuration?.preferences.pipelineMode)
    busy = true; error = nil
    defer { busy = false }
    do {
      guard let core else { throw DeveloperError.unavailable }
      _ = try await core.control(action)
      await refresh()
      if changesRuntime { onConfigurationChange?(affectsSpeech) }
      return true
    } catch {
      let message = error.localizedDescription
      await refresh()
      if changesRuntime { onConfigurationChange?(affectsSpeech) }
      self.error = "配置可能部分保存，请核对刷新后的状态。\n" + message
      return false
    }
  }
  static func affectsSpeechPreparation(_ action: [String: Any], currentPipeline: String?) -> Bool {
    if let kind = action["kind"] as? String { return kind != "llm" }
    if action["action"] as? String == "updateSettings" {
      return action["pipelineMode"] as? String != currentPipeline
    }
    return true
  }
  func saveChannel(_ action: [String: Any]) async -> Result<String, DeveloperError> {
    struct SavedChannel: Decodable { let channelID: String }
    guard !busy else { return .failure(.rejected("另一个模型请求正在进行。")) }
    let affectsSpeech = Self.affectsSpeechPreparation(action, currentPipeline: configuration?.preferences.pipelineMode)
    busy = true; error = nil
    defer { busy = false }
    do {
      let saved: SavedChannel = try await request(action)
      await refresh()
      onConfigurationChange?(affectsSpeech)
      return .success(saved.channelID)
    } catch {
      let failure = DeveloperError.rejected(error.localizedDescription)
      await refresh()
      onConfigurationChange?(affectsSpeech)
      self.error = failure.localizedDescription
      return .failure(failure)
    }
  }
  func fetchModels(kind: String, channelID: String) async -> Result<[String], DeveloperError> {
    struct Models: Decodable { let models: [String] }
    do {
      let result: Models = try await request(["action": "listModels", "kind": kind, "channelID": channelID])
      return .success(result.models)
    } catch { return .failure(.rejected(error.localizedDescription)) }
  }
  func validateConnection(kind: String, channelID: String) async -> Result<Void, DeveloperError> {
    struct Check: Decodable { let ok: Bool }
    do {
      let result: Check = try await request(["action": "validate", "kind": kind, "channelID": channelID])
      guard result.ok else { return .failure(.rejected("服务未通过连接验证。")) }
      return .success(())
    } catch { return .failure(.rejected(error.localizedDescription)) }
  }
}

enum ProviderEndpointPreview {
  static func usesOpenAITranscription(_ provider: String) -> Bool {
    ["whisper", "openai-compatible"].contains(provider)
  }

  static func make(kind: String, provider: String, endpoint: String, model: String) -> String? {
    guard var url = URLComponents(string: endpoint.trimmingCharacters(in: .whitespacesAndNewlines)),
      let scheme = url.scheme, url.host != nil else { return nil }
    let base = url.path.replacingOccurrences(of: "/+$", with: "", options: .regularExpression)
    let realtime = usesOpenAITranscription(provider) && kind == "asr"
      && (model.trimmingCharacters(in: .whitespacesAndNewlines) == "gpt-live-transcribe"
        || (base.hasSuffix("/realtime") && (scheme.hasPrefix("ws")
          || url.queryItems?.contains(URLQueryItem(name: "intent", value: "transcription")) == true)))
    url.fragment = nil
    url.user = nil
    url.password = nil
    if realtime {
      url.scheme = ["https", "wss"].contains(scheme) ? "wss" : "ws"
      let root = base.hasSuffix("/audio/transcriptions") ? String(base.dropLast("/audio/transcriptions".count)) : base
      url.path = root.hasSuffix("/realtime") ? root : (root.isEmpty ? "/v1" : root) + "/realtime"
      let privateNames = ["intent", "model", "api_key", "key", "access_token"]
      url.queryItems = (url.queryItems ?? []).filter { !privateNames.contains($0.name) }
        + [URLQueryItem(name: "intent", value: "transcription")]
    } else if kind == "asr" && (usesOpenAITranscription(provider) || provider == "groq") {
      guard ["http", "https"].contains(scheme) else { return nil }
      url.path = base.hasSuffix("/audio/transcriptions") ? base : base + "/audio/transcriptions"
    } else if kind == "llm" && provider != "gemini" {
      let suffixes = ["/chat/completions", "/responses", "/messages"]
      let existing = suffixes.first(where: { base.hasSuffix($0) })
      let root = existing.map { String(base.dropLast($0.count)) } ?? base
      let suffix = provider == "custom_responses" ? "/responses"
        : ["custom_messages", "anthropic"].contains(provider) ? "/messages"
        : existing ?? "/chat/completions"
      url.path = root + suffix
    }
    return url.string
  }
}

enum DeveloperError: Error, LocalizedError {
  case unavailable, timedOut, rejected(String)
  var errorDescription: String? {
    switch self {
    case .unavailable: "共享核心未就绪，请稍后重试。"
    case .timedOut: "提供商请求超时，请检查地址、模型与网络。"
    case .rejected(let message): message
    }
  }
}
