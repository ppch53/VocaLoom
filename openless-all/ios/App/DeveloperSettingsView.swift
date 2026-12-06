import SwiftUI

struct DeveloperSettingsView: View {
  @ObservedObject var controller: AppController
  @State private var pipeline = "traditional"
  @State private var polish = false
  @ObservedObject private var settings: DeveloperSettings
  init(controller: AppController) {
    self.controller = controller
    self.settings = controller.developer
  }
  var body: some View {
    Form {
      if let configuration = settings.configuration {
        Section("处理方式") {
          Picker("模式", selection: $pipeline) {
            Text("语音转写").tag("traditional")
            Text("音频模型").tag("multimodal")
          }.pickerStyle(.segmented).accessibilityIdentifier("pipelinePicker")
          Text(pipeline == "traditional" ? "先转成文字，再按需要润色。" : "由音频模型直接识别和整理声音。")
            .font(.footnote).foregroundStyle(.secondary)
          if pipeline == "traditional" { Toggle("自动润色", isOn: $polish).accessibilityIdentifier("enablePolish") }
          Button("保存处理方式") {
            Task { _ = await settings.perform(["action": "updateSettings", "pipelineMode": pipeline, "polishEnabled": polish]) }
          }.accessibilityIdentifier("savePipeline")
        }
        if pipeline == "traditional" {
          channelSection("语音识别", kind: "asr", channels: configuration.channels.asr, active: configuration.active.asr)
          channelSection("文字处理", kind: "llm", channels: configuration.channels.llm, active: configuration.active.llm)
        } else {
          channelSection("音频模型", kind: "omni", channels: configuration.omniConfigurations, active: configuration.active.omni)
        }
        Section("自动学词模型") {
          NavigationLink {
            DecisionModelEditor(settings: settings, configuration: configuration.preferences.decisionSettings)
          } label: {
            Label("Decision 模型", systemImage: "text.badge.checkmark")
          }
        }
        Section("数据与认证") {
          Text("密钥仅保存在此设备。")
            .font(.footnote).foregroundStyle(.secondary)
        }
      } else {
        ProgressView("读取提供商配置…")
        Button("重试") { Task { await settings.refresh() } }
      }
      if let error = settings.error {
        Section { Text(verbatim: error).foregroundStyle(.red).font(.footnote).textSelection(.enabled).accessibilityIdentifier("developerError") }
      }
      if controller.developerMode {
        Section {
          Button("重载并退出开发者模式", role: .destructive) { Task { await controller.reloadDeveloperMode(false) } }
            .accessibilityIdentifier("exitDeveloperMode")
        }
      }
    }
    .disabled(settings.busy || controller.restarting)
    .navigationTitle("云端服务与模型").navigationBarTitleDisplayMode(.inline)
    .onAppear { syncDraft() }
    .onChange(of: settings.configuration?.preferences.pipelineMode) { _ in syncDraft() }
    .onChange(of: settings.configuration?.polishEnabled) { _ in syncDraft() }
  }
  private func syncDraft() {
    guard let configuration = settings.configuration else { return }
    pipeline = configuration.preferences.pipelineMode
    polish = configuration.polishEnabled
  }
  @ViewBuilder private func channelSection(_ title: String, kind: String, channels: [DeveloperChannel], active: String) -> some View {
    Section(title) {
      ForEach(channels) { channel in
        HStack(spacing: 12) {
          NavigationLink {
            ProviderEditor(settings: settings, kind: kind, channel: channel)
          } label: {
            VStack(alignment: .leading, spacing: 5) {
              Text(channel.title).font(.body)
              Text(channel.model.isEmpty ? channel.providerType : channel.model).font(.caption).foregroundStyle(.secondary)
            }
          }
          Button(channel.id == active ? "已选用" : "使用") {
            Task { _ = await settings.perform(["action": "setActive", "kind": kind, "channelID": channel.id]) }
          }.font(.caption).buttonStyle(.bordered).disabled(channel.id == active || channel.supported == false)
        }
      }
      if kind != "omni" {
        NavigationLink("添加提供商") { ProviderEditor(settings: settings, kind: kind, channel: nil) }
          .accessibilityIdentifier("addProvider-" + kind)
      }
      if channels.isEmpty { Text("尚未添加").font(.footnote).foregroundStyle(.secondary) }
    }
  }
}

private struct ProviderEditor: View {
  @ObservedObject var settings: DeveloperSettings
  let kind: String
  let channel: DeveloperChannel?
  @Environment(\.dismiss) private var dismiss
  @State private var providerType = ""
  @State private var name = ""
  @State private var endpoint = ""
  @State private var model = ""
  @State private var apiKey = ""
  @State private var extra: [String: String] = [:]
  @State private var modelOptions: [String] = []
  @State private var savedChannelID: String?
  @State private var hasStoredKey = false
  @State private var activateOnSave = true
  @State private var initialized = false
  @State private var isSaving = false
  @State private var isListingModels = false
  @State private var isTestingConnection = false
  @State private var modelListResult: Result<Int, DeveloperError>?
  @State private var connectionResult: Result<Void, DeveloperError>?
  @State private var saveError: DeveloperError?
  private var providers: [DeveloperProvider] {
    settings.configuration?.providerDescriptors.filter { $0.kind == kind && $0.supported } ?? []
  }
  private var selected: DeveloperProvider? { providers.first { $0.providerType == providerType } }
  private var canSave: Bool {
    selected != nil && !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
  }
  private var networkBusy: Bool { isSaving || isListingModels || isTestingConnection || settings.busy }
  var body: some View {
    Form {
      Section("提供商") {
        Picker("协议", selection: $providerType) {
          ForEach(providers) { Text($0.title).tag($0.providerType) }
        }.disabled(savedChannelID != nil).accessibilityIdentifier("providerType")
        TextField("名称", text: $name).accessibilityIdentifier("providerName")
      }
      Section("连接配置") {
        TextField("API 地址", text: $endpoint).keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
          .accessibilityIdentifier("providerEndpoint")
        endpointHelp
        TextField("模型 ID", text: $model).textInputAutocapitalization(.never).autocorrectionDisabled()
          .accessibilityIdentifier("providerModel")
        SecureField(hasStoredKey ? "API Key（已保存，留空保留）" : "API Key", text: $apiKey)
          .textInputAutocapitalization(.never).autocorrectionDisabled().accessibilityIdentifier("providerAPIKey")
        if !modelOptions.isEmpty {
          Picker("可用模型", selection: $model) {
            if !modelOptions.contains(model) { Text(verbatim: model.isEmpty ? "—" : model).tag(model) }
            ForEach(modelOptions, id: \.self) { Text(verbatim: $0).tag($0) }
          }
        }
      }
      if !credentialFields.isEmpty {
        Section("额外认证字段") {
          ForEach(credentialFields, id: \.0) { account, title in
            SecureField(title + "（留空保留）", text: Binding(get: { extra[account] ?? "" }, set: { extra[account] = $0 }))
              .textInputAutocapitalization(.never).autocorrectionDisabled()
          }
        }
      }
      Section {
        Button {
          Task { await listModels() }
        } label: {
          HStack {
            Text("获取模型列表")
            if isListingModels { Spacer(); ProgressView() }
          }
        }.disabled(!canSave).accessibilityIdentifier("fetchProviderModels")
        if let modelListResult {
          switch modelListResult {
          case .success(0): Text("服务未返回模型列表，可以手动输入模型 ID。").foregroundStyle(.secondary)
          case .success(let count): Text("已获取 \(count) 个模型").foregroundStyle(.green)
          case .failure(let failure): errorText(failure)
          }
        }
        Button {
          Task { await testConnection() }
        } label: {
          HStack {
            Text("测试连接")
            if isTestingConnection { Spacer(); ProgressView() }
          }
        }.disabled(!canSave).accessibilityIdentifier("testProviderConnection")
        if let connectionResult {
          switch connectionResult {
          case .success: Text("连接成功").foregroundStyle(.green)
          case .failure(let failure): errorText(failure)
          }
        }
      }
      Section {
        Toggle("保存后立即启用", isOn: $activateOnSave)
        Button("保存") { Task { await save() } }.disabled(!canSave)
          .accessibilityIdentifier("saveProvider")
        if let saveError { errorText(saveError) }
        if let savedChannelID, kind != "omni" {
          Button("删除提供商与密钥", role: .destructive) {
            Task {
              if await settings.perform(["action": "deleteChannel", "kind": kind, "channelID": savedChannelID]) { dismiss() }
              else { saveError = .rejected(settings.error ?? "删除提供商失败。") }
            }
          }
        }
      }
    }.disabled(networkBusy)
      .navigationTitle(channel == nil ? "添加提供商" : "提供商配置").navigationBarTitleDisplayMode(.inline)
      .onAppear {
        guard !initialized else { return }
        initialized = true
        savedChannelID = channel?.id
        hasStoredKey = channel?.hasAPIKey == true
        activateOnSave = channel == nil
        providerType = channel?.providerType ?? providers.first?.providerType ?? ""
        name = channel?.title ?? selected?.title ?? ""
        endpoint = channel?.endpoint ?? selected?.defaultEndpoint ?? ""
        model = channel?.model ?? selected?.defaultModel ?? ""
        modelOptions = selected?.staticModels ?? []
      }
      .onChange(of: providerType) { _ in
        guard savedChannelID == nil, channel == nil else { return }
        name = selected?.title ?? providerType
        endpoint = selected?.defaultEndpoint ?? ""
        model = selected?.defaultModel ?? ""
        modelOptions = selected?.staticModels ?? []
        modelListResult = nil; connectionResult = nil; saveError = nil
        apiKey = ""; extra = [:]
      }
      .onDisappear { apiKey = ""; extra = [:] }
  }
  @ViewBuilder private var endpointHelp: some View {
    if kind == "asr" && ProviderEndpointPreview.usesOpenAITranscription(providerType) {
      Text("OpenAI 兼容地址通常填到 /v1，无需加 /audio/transcriptions。")
      Text("gpt-live-transcribe 等实时模型需要支持 /v1/realtime 的 WebSocket 服务。普通中转（例如 newAPI）可选 whisper-1 或 gpt-4o-transcribe 走 HTTP。")
    } else if kind == "llm" && providerType != "gemini" {
      Text("OpenAI 兼容地址通常填到 /v1，无需加 /chat/completions。")
    } else {
      Text("请按提供商协议填写服务地址和模型 ID。")
    }
    if let url = ProviderEndpointPreview.make(kind: kind, provider: providerType,
      endpoint: endpoint.isEmpty ? (selected?.defaultEndpoint ?? "") : endpoint, model: model) {
      LabeledContent("实际请求") { Text(verbatim: url).textSelection(.enabled) }
        .font(.footnote).foregroundStyle(.secondary)
    }
  }
  private func errorText(_ failure: DeveloperError) -> some View {
    Text(verbatim: failure.localizedDescription).font(.footnote).foregroundStyle(.red).textSelection(.enabled)
  }
  private func persist(activate: Bool) async -> Result<String, DeveloperError> {
    let address = endpoint.trimmingCharacters(in: .whitespacesAndNewlines)
    let schemes = kind == "asr" && ProviderEndpointPreview.usesOpenAITranscription(providerType)
      ? ["http", "https", "ws", "wss"] : ["http", "https"]
    guard address.isEmpty || (URLComponents(string: address).map {
      schemes.contains($0.scheme ?? "") && $0.host != nil && $0.user == nil && $0.password == nil
    } ?? false) else {
      return .failure(.rejected("请输入有效的 API 地址，地址中不要包含账号或密码。"))
    }
    var value: [String: Any] = ["action": "saveChannel", "kind": kind, "providerType": providerType,
      "name": name, "endpoint": address, "model": model, "activate": activate,
      "credentialFields": extra.filter { !$0.value.isEmpty }]
    if let savedChannelID { value["channelID"] = savedChannelID }
    if !apiKey.isEmpty { value["apiKey"] = apiKey }
    let result = await settings.saveChannel(value)
    if case .success(let id) = result {
      savedChannelID = id
      hasStoredKey = hasStoredKey || !apiKey.isEmpty
      apiKey = ""; extra = [:]
    }
    return result
  }
  private func listModels() async {
    guard !networkBusy else { return }
    isListingModels = true; modelListResult = nil; saveError = nil
    defer { isListingModels = false }
    switch await persist(activate: kind == "omni") {
    case .failure(let failure): modelListResult = .failure(failure)
    case .success(let id):
      let result = await settings.fetchModels(kind: kind, channelID: id)
      if case .success(let models) = result { modelOptions = models }
      modelListResult = result.map(\.count)
    }
  }
  private func testConnection() async {
    guard !networkBusy else { return }
    isTestingConnection = true; connectionResult = nil; saveError = nil
    defer { isTestingConnection = false }
    switch await persist(activate: kind == "omni") {
    case .failure(let failure): connectionResult = .failure(failure)
    case .success(let id): connectionResult = await settings.validateConnection(kind: kind, channelID: id)
    }
  }
  private func save() async {
    guard !networkBusy else { return }
    isSaving = true; saveError = nil
    defer { isSaving = false }
    switch await persist(activate: activateOnSave) {
    case .success: dismiss()
    case .failure(let failure): saveError = failure
    }
  }
  private var credentialFields: [(String, String)] {
    switch providerType {
    case "volcengine": [("volcengine.app_key", "App Key"), ("volcengine.access_key", "Access Key"), ("volcengine.resource_id", "Resource ID"), ("volcengine.service", "Service"), ("volcengine.auth_mode", "Auth Mode"), ("volcengine.api_key", "API Key")]
    case "iflytek": [("xfyun.app_id", "App ID"), ("xfyun.api_key", "API Key")]
    case "tencent-cloud": [("tencent_cloud.app_id", "App ID"), ("tencent_cloud.secret_id", "Secret ID"), ("tencent_cloud.secret_key", "Secret Key")]
    default: []
    }
  }
}


private struct DecisionModelEditor: View {
  @ObservedObject var settings: DeveloperSettings
  let configuration: DeveloperConfiguration.Decision
  @Environment(\.dismiss) private var dismiss
  @State private var protocolID = "gemini"
  @State private var endpoint = ""
  @State private var model = ""
  @State private var apiKey = ""

  var body: some View {
    Form {
      Section("Decision 模型") {
        Picker("协议", selection: $protocolID) {
          Text("Google Gemini").tag("gemini")
          Text("OpenRouter").tag("openrouter")
          Text("TypeSafe").tag("typesafe")
          Text("OpenAI Decisions").tag("openai")
          Text("通用 OpenAI Chat 兼容").tag("openai_chat")
        }
        if protocolID == "openai_chat" {
          Text("纯文本。可填豆包、百炼、DeepSeek 等兼容服务的 API 地址和模型 ID。")
            .font(.footnote).foregroundStyle(.secondary)
        }
        TextField("API 地址", text: $endpoint)
          .keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
        TextField("模型 ID", text: $model).textInputAutocapitalization(.never).autocorrectionDisabled()
        SecureField(settings.configuration?.decisionKeyConfigured == true
          ? "API Key（已保存，留空保留）" : "API Key", text: $apiKey)
          .textInputAutocapitalization(.never).autocorrectionDisabled()
      }
      Section {
        Button("保存") {
          Task {
            var config: [String: Any] = ["protocol": protocolID, "baseUrl": endpoint, "model": model]
            if protocolID != "openai_chat", protocolID == configuration.protocolID,
               let supportsAudio = configuration.supportsAudio {
              config["supportsAudio"] = supportsAudio
            }
            var action: [String: Any] = ["action": "saveDecision", "settings": config]
            if !apiKey.isEmpty { action["apiKey"] = apiKey }
            if await settings.perform(action, changesRuntime: false) {
              apiKey = ""
              dismiss()
            }
          }
        }
        .disabled(protocolID == "openai_chat" && model.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        if let error = settings.error {
          Text(error).font(.footnote).foregroundStyle(.secondary)
        }
      }
    }
    .disabled(settings.busy)
    .navigationTitle("Decision 模型").navigationBarTitleDisplayMode(.inline)
    .onAppear {
      protocolID = configuration.protocolID
      endpoint = configuration.baseUrl
      model = configuration.model
    }
    .onDisappear { apiKey = "" }
  }
}
