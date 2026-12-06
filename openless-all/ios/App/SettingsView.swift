import OpenLessShared
import SwiftUI
import UIKit

struct SettingsView: View {
  @ObservedObject var controller: AppController
  var onOpenStyles: (() -> Void)? = nil
  var onOpenRecording: (() -> Void)? = nil
  private enum ContextPermission: String, Identifiable {
    case cursor, clipboard, returnEdit, automaticClipboard, syncClipboard
    var id: String { rawValue }
  }
  @State private var contextPermission: ContextPermission?
  @State private var query = ""
  @State private var showDeveloperUnlock = false
  @StateObject private var profile: AccountSettings
  init(controller: AppController, onOpenStyles: (() -> Void)? = nil, onOpenRecording: (() -> Void)? = nil) {
    self.controller = controller
    self.onOpenStyles = onOpenStyles
    self.onOpenRecording = onOpenRecording
    _profile = StateObject(wrappedValue: AccountSettings(core: controller.styleLibraryCore))
  }
  @EnvironmentObject private var interfacePreferences: InterfacePreferences
  var body: some View {
    List {
      if matches("键盘 高度 添加 全部访问 自动开录 免跳转 后台保活 轻触反馈 keyboard height full access automatic recording background keep alive haptics") {
      Section("键盘") {
        NavigationLink {
          KeyboardInstallationView(controller: controller, onOpenRecording: onOpenRecording)
        } label: {
          SettingsLabel("添加 VocaLoom 键盘", symbol: "keyboard.badge.ellipsis")
        }
        VStack(alignment: .leading, spacing: 8) {
          HStack {
            SettingsLabel("键盘高度", symbol: "arrow.up.and.down")
            Spacer()
            Text("\(Int((KeyboardSizing.validScale(controller.preferences.keyboardScale) * 100).rounded()))%")
              .monospacedDigit().foregroundStyle(.secondary)
          }
          Slider(value: $controller.preferences.keyboardScale, in: KeyboardSizing.scaleRange, step: 0.05)
            .accessibilityLabel("键盘高度").accessibilityIdentifier("keyboardHeightSlider")
          Button("恢复推荐大小") { controller.preferences.keyboardScale = 1 }
            .font(.footnote).accessibilityIdentifier("resetKeyboardHeight")
        }
        Toggle(isOn: $controller.preferences.haptics) { SettingsLabel("轻触反馈", symbol: "hand.tap") }
        Toggle(isOn: $controller.preferences.automaticRecording) {
          SettingsLabel("切到语音键盘时自动开录", symbol: "mic.badge.plus")
        }.accessibilityIdentifier("automaticRecordingToggle")
        Text("需开启完全访问，并在普通输入框中切到 VocaLoom。")
          .font(.caption).foregroundStyle(.secondary)
        Toggle(isOn: $controller.preferences.backgroundKeepAlive) {
          SettingsLabel("画中画兼容模式", symbol: "pip")
        }.accessibilityIdentifier("backgroundKeepAliveToggle")
        Text("键盘无法直接录音时，可手动开启画中画兼容模式。")
          .font(.caption).foregroundStyle(.secondary)
          .fixedSize(horizontal: false, vertical: true)
        if controller.preferences.backgroundKeepAlive {
          Text(LocalizedStringKey(controller.keepAlive.explanation(preferenceEnabled: true)))
            .font(.caption).foregroundStyle(.secondary)
        }
      }
      }
      if matches("风格 翻译 界面语言 外观 主题 深色 style translation appearance language") {
      Section {
        if let onOpenStyles {
          Button(action: onOpenStyles) { SettingsLabel("风格与翻译", symbol: "sparkles") }
            .foregroundStyle(.primary).accessibilityIdentifier("openStyleLibrary")
        }
        NavigationLink { InterfacePreferencesView(preferences: interfacePreferences) } label: {
          SettingsLabel("界面语言与外观", symbol: "paintbrush")
        }.accessibilityIdentifier("openInterfacePreferences")
      }
      }
      if matches("上下文 光标 剪贴板 隐私 context cursor clipboard privacy") {
        Section("听写上下文") {
          Toggle("光标上下文", isOn: Binding(get: { controller.preferences.cursorContextEnabled }, set: { enabled in
            if enabled { contextPermission = .cursor }
            else { controller.preferences.cursorContextEnabled = false }
          })).accessibilityIdentifier("cursorContextToggle")
          Toggle("剪贴板上下文", isOn: Binding(get: { controller.clipboardContextEnabled }, set: { enabled in
            if enabled { contextPermission = .clipboard }
            else { controller.clipboardContextEnabled = false }
          })).accessibilityIdentifier("clipboardContextToggle")
          Toggle("切回时学习修正", isOn: Binding(get: { controller.preferences.returnEditLearning }, set: { enabled in
            if enabled { contextPermission = .returnEdit }
            else { controller.preferences.returnEditLearning = false }
          })).accessibilityIdentifier("returnEditLearningToggle")
        }
        Section("剪贴板历史") {
          Picker("文本保留条数", selection: $controller.clipboardHistorySettings.textLimit) {
            ForEach(ClipboardHistorySettings.textLimits, id: \.self) { count in
              Text(count.formatted()).tag(count)
            }
          }
          Picker("图片容量上限", selection: $controller.clipboardHistorySettings.photoLimitMB) {
            ForEach(ClipboardHistorySettings.photoLimitsMB, id: \.self) { size in
              Text(verbatim: "\(size) MB").tag(size)
            }
          }
          Toggle("打开键盘时收录", isOn: Binding(
            get: { controller.clipboardHistorySettings.automaticallyCapture },
            set: { enabled in
              if enabled { contextPermission = .automaticClipboard }
              else { controller.clipboardHistorySettings.automaticallyCapture = false }
            }
          ))
          Text("先在系统设置的 VocaLoom 页面将“从其他 App 粘贴”设为“允许”。也可在键盘剪贴板历史中手动点按粘贴。")
            .font(.caption).foregroundStyle(.secondary)
          Toggle("端到端加密同步文本", isOn: Binding(
            get: { controller.clipboardSyncEnabled },
            set: { enabled in
              if enabled { contextPermission = .syncClipboard }
              else { controller.clipboardSyncEnabled = false }
            }
          ))
        }
      }
      if matches("账户 账号 登录 GitHub 同步 account profile") {
      Section {
        NavigationLink { AccountSettingsDestination(controller: controller) } label: {
          AccountProfileHeader(status: profile.status, compact: true)
        }.accessibilityIdentifier("openAccountSettings")
      }
      }
      if matches(SystemRecordingInstructions.hasRecordingWidget
        ? "系统录音 其他 App 控制中心 recording control center"
        : "系统录音 其他 App 快捷指令 recording shortcuts") {
      Section("系统录音") {
        DisclosureGroup { SystemRecordingInstructions() } label: { SettingsLabel("在其他 App 中录音", symbol: "mic.badge.plus") }
      }
      }
      if matches("语音识别 识别方式 语音增强 降噪 增益 均衡器 speech recognition audio enhancement noise gain equalizer 云端服务与模型 cloud services and models ASR LLM Omni Decision openai_chat") {
      Section("语音识别") {
        NavigationLink { DeveloperSettingsView(controller: controller) } label: {
          SettingsLabel("云端服务与模型", symbol: "cloud")
        }.accessibilityIdentifier("openCloudModels")
        NavigationLink {
          NativeAudioSettingsView(core: controller.styleLibraryCore, blocked: controller.styleLibraryActivityBusy)
        } label: { SettingsLabel("语音增强", symbol: "waveform.path") }
          .accessibilityIdentifier("audioEnhancementSettings")
        DisclosureGroup {
          Text(controller.asrTitle)
            .font(.subheadline).foregroundStyle(.secondary)
        } label: { SettingsLabel("识别方式", symbol: "cpu") }
      }
      }
      if matches("帮助 关于 版本说明 隐私 数据 开源许可 开发者模式 诊断日志 help privacy license developer diagnostic log") {
      Section("帮助与关于") {
        NavigationLink { HelpView() } label: {
          SettingsLabel("帮助中心", symbol: "questionmark.circle")
        }.accessibilityIdentifier("openHelp")
        NavigationLink { ReleaseNotesView() } label: {
          SettingsLabel("版本说明", symbol: "list.bullet.rectangle")
        }.accessibilityIdentifier("openReleaseNotes")
        NavigationLink { PrivacyView() } label: {
          SettingsLabel("隐私与数据", symbol: "lock.shield")
        }.accessibilityIdentifier("openPrivacy")
        NavigationLink { DiagnosticLogView() } label: {
          SettingsLabel("诊断日志（优化期）", symbol: "stethoscope")
        }.accessibilityIdentifier("openDiagnosticLog")
        NavigationLink { LicenseView() } label: {
          SettingsLabel("开源许可", symbol: "doc.text")
        }.accessibilityIdentifier("openLicenses")
      }
      }
      if matches("版本 VocaLoom version") {
      Section {
        Button {
          if controller.registerVersionTap() { showDeveloperUnlock = true }
        } label: {
          Text("VocaLoom " + (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? ""))
            .font(.footnote).foregroundStyle(.secondary)
            .frame(maxWidth: .infinity, minHeight: 44)
        }.buttonStyle(.plain).accessibilityIdentifier("appVersion")
      }
      }
    }
    .listStyle(.insetGrouped).scrollContentBackground(.hidden).background(AppDesign.canvas)
    .accessibilityIdentifier("settingsList")
    .navigationTitle("设置").navigationBarTitleDisplayMode(.inline)
    .safeAreaInset(edge: .top, spacing: 0) {
      PinnedSearchBar(text: $query, placeholder: "搜索设置", identifier: "settingsSearch")
    }
    .task(id: controller.styleLibraryCore.map(ObjectIdentifier.init)) {
      profile.connect(controller.styleLibraryCore)
      await profile.load()
    }
    .onReceive(NotificationCenter.default.publisher(for: .coreAccountIdentityChanged)) { _ in
      Task { await profile.load() }
    }
    .alert(item: $contextPermission) { permission in
      let title: LocalizedStringKey
      let message: LocalizedStringKey
      switch permission {
      case .cursor:
        title = "允许光标上下文？"
        message = "在普通输入框听写时，光标附近的文字与同一输入框近期的听写可能发送给所选模型服务；密码框不读取这些内容。"
      case .clipboard:
        title = "允许剪贴板上下文？"
        message = "你选中的剪贴板文本仅用于下一次听写。发送给所选模型前，验证码、密钥等片段会替换为类型标签。"
      case .returnEdit:
        title = "允许切回学词？"
        message = "所选 Decision 服务将收到对上一段听写的局部修正。候选词须由你确认后才会入库。"
      case .automaticClipboard:
        title = "自动收录剪贴板？"
        message = "确认已在系统设置中允许 VocaLoom 从其他 App 粘贴。开启后，打开键盘会把当前文本或图片保存到本机历史。"
      case .syncClipboard:
        title = "同步剪贴板历史？"
        message = "剪贴板原文可能包含密钥和验证码。开启后，会使用同步口令加密文本并同步至已连接的设备。"
      }
      return Alert(title: Text(title), message: Text(message), primaryButton: .default(Text("允许")) {
        switch permission {
        case .cursor: controller.preferences.cursorContextEnabled = true
        case .clipboard: controller.clipboardContextEnabled = true
        case .returnEdit: controller.preferences.returnEditLearning = true
        case .automaticClipboard: controller.clipboardHistorySettings.automaticallyCapture = true
        case .syncClipboard: controller.clipboardSyncEnabled = true
        }
      }, secondaryButton: .cancel(Text("取消")))
    }
    .alert(controller.developerMode ? "退出开发者模式？" : "开启开发者模式？", isPresented: $showDeveloperUnlock) {
      Button("取消", role: .cancel) {}
      Button(controller.developerMode ? "重载并关闭" : "重载并开启") {
        Task { await controller.reloadDeveloperMode(!controller.developerMode) }
      }
    } message: {
      Text("切换开发者模式时会重新加载应用及其独立设置。")
    }
  }
  private func matches(_ keywords: String) -> Bool {
    let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
    return term.isEmpty || keywords.localizedStandardContains(term)
  }
}

private struct NativeAudioDsp: Codable {
  // Keep shared fields round-trippable even though iOS does not expose every host-specific control.
  var aecMode = "off"
  var androidAecEnabled = false
  var androidNoiseSuppressionEnabled = false
  var androidAgcEnabled = false
  var noiseReduction = "rnnoise"
  var noiseStrength = 80
  var gainDb = 0
  var agcEnabled = true
  var agcTarget = 35
  var agcAttack = 50
  var agcDecay = 50
  var vadEnabled = false
  var vadThresholdDb = -50
  var dereverbLevel = 0
  var equalizerEnabled = false
  var equalizerPreampDb = 0
  var equalizerBandsDb = Array(repeating: 0, count: 10)
  var processingOrder = ["noiseReduction", "dereverb", "equalizer", "amplifier", "agc", "vad"]
}

private struct NativeAudioSettings: Codable {
  var enabled = false
  var dsp = NativeAudioDsp()
}

private struct NativeAudioSettingsView: View {
  @EnvironmentObject private var interfacePreferences: InterfacePreferences
  let core: CoreBridge?
  let blocked: Bool
  @State private var value = NativeAudioSettings()
  @State private var loaded = false
  @State private var saving = false
  @State private var message: String?
  private let presets: [(String, [Int])] = [
    ("平直", Array(repeating: 0, count: 10)),
    ("明亮人声", [-2,-1,0,1,2,3,4,4,3,2]),
    ("低沉人声", [3,4,4,3,1,0,-1,-2,-2,-1]),
    ("播客", [2,3,2,0,-1,-1,1,2,3,2]),
    ("清晰人声", [-1,-1,0,1,2,3,4,3,2,1]),
    ("温暖人声", [1,2,3,2,1,0,-1,-1,0,1])
  ]
  var body: some View {
    Form {
      if let message {
        Section { Text(t(message)); Button("重新加载") { Task { await load() } }.disabled(saving || blocked) }
      }
      Group {
        Section {
          Toggle("语音增强", isOn: $value.enabled)
            .accessibilityIdentifier("nativeAudioEnhancementToggle")
        } footer: {
          Text("设置保存后在下一次录音生效。RNNoise 较轻量，PureVox 使用更多计算资源。默认保持原有音频效果。")
        }
        if value.enabled {
          Section("降噪与增益") {
            Picker("降噪算法", selection: $value.dsp.noiseReduction) {
              Text("关闭").tag("off"); Text("RNNoise").tag("rnnoise")
              Text("PureVox 6").tag("purevox"); Text("频谱减法").tag("spectral")
            }.accessibilityIdentifier("nativeAudioAlgorithmPicker")
            control("降噪强度", \.noiseStrength, 0...100)
            control("输入增益 dB", \.gainDb, -50...50)
            Toggle("自动增益", isOn: $value.dsp.agcEnabled)
            if value.dsp.agcEnabled {
              control("目标电平 %", \.agcTarget, 0...100)
              control("起音速度", \.agcAttack, 1...100)
              control("释放速度", \.agcDecay, 1...100)
            }
            Toggle("语音门限", isOn: $value.dsp.vadEnabled)
            if value.dsp.vadEnabled { control("门限 dB", \.vadThresholdDb, -100...0) }
          }
          Section {
            control("梳状滤波 %", \.dereverbLevel, 0...100)
            Toggle("十段均衡器", isOn: $value.dsp.equalizerEnabled)
            if value.dsp.equalizerEnabled {
              Menu("均衡器预设") {
                ForEach(presets.indices, id: \.self) { i in
                  Button(t(presets[i].0)) { value.dsp.equalizerBandsDb = presets[i].1 }
                }
              }
              control("前级增益 dB", \.equalizerPreampDb, -20...20)
              ForEach(value.dsp.equalizerBandsDb.indices, id: \.self) { i in
                VStack(alignment: .leading) {
                  Text("\(["31 Hz","63 Hz","125 Hz","250 Hz","500 Hz","1 kHz","2 kHz","4 kHz","8 kHz","16 kHz"][i]): \(value.dsp.equalizerBandsDb[i]) dB")
                  Slider(value: Binding(get: { Double(value.dsp.equalizerBandsDb[i]) }, set: { value.dsp.equalizerBandsDb[i] = Int($0.rounded()) }), in: -15...15, step: 1)
                }
              }
            }
          } header: { Text("音色与房间调整") } footer: {
            Text("梳状滤波可能改变音色，建议从 0 开始。语音门限不会自动停止录音，过高会丢失轻声。")
          }
          Section("处理顺序") {
            ForEach(value.dsp.processingOrder, id: \.self) { stage in
              HStack {
                Text(stageName(stage))
                Spacer()
                Button { move(stage, -1) } label: { Image(systemName: "arrow.up") }.buttonStyle(.borderless)
                  .accessibilityLabel("上移 \(stageName(stage))")
                Button { move(stage, 1) } label: { Image(systemName: "arrow.down") }.buttonStyle(.borderless)
                  .accessibilityLabel("下移 \(stageName(stage))")
              }
            }
          }
          Section { Button("恢复默认增强设置") { value.dsp = NativeAudioDsp() } }
        }
      }.disabled(!loaded || blocked || saving)
    }
    .navigationTitle("语音增强")
    .toolbar { Button(t(saving ? "保存中…" : "保存")) { Task { await save() } }.disabled(!loaded || blocked || saving || core == nil).accessibilityIdentifier("nativeAudioSave") }
    .task { await load() }
  }
  private func control(_ title: String, _ key: WritableKeyPath<NativeAudioDsp, Int>, _ range: ClosedRange<Int>) -> some View {
    VStack(alignment: .leading) {
      Text("\(t(title)): \(value.dsp[keyPath: key])")
      Slider(value: Binding(get: { Double(value.dsp[keyPath: key]) }, set: { value.dsp[keyPath: key] = Int($0.rounded()) }), in: Double(range.lowerBound)...Double(range.upperBound), step: 1)
    }
  }
  private func stageName(_ key: String) -> String {
    t(["noiseReduction":"降噪", "dereverb":"梳状滤波", "equalizer":"均衡器", "amplifier":"输入增益", "agc":"自动增益", "vad":"语音门限"][key] ?? key)
  }
  private func t(_ key: String) -> String { interfacePreferences.localizer.text(key) }
  private func move(_ stage: String, _ delta: Int) {
    guard let i = value.dsp.processingOrder.firstIndex(of: stage), value.dsp.processingOrder.indices.contains(i + delta) else { return }
    value.dsp.processingOrder.swapAt(i, i + delta)
  }
  private func load() async {
    guard let core else { message = "音频设置暂不可用，请稍后重试。"; return }
    saving = true
    defer { saving = false }
    do {
      value = try JSONDecoder().decode(NativeAudioSettings.self, from: await core.control(["action":"audioSettings"]))
      loaded = true; message = nil
    } catch { message = "无法读取音频设置，请重试。" }
  }
  private func save() async {
    guard let core, !blocked else { return }
    saving = true
    defer { saving = false }
    do {
      let dsp = try JSONSerialization.jsonObject(with: JSONEncoder().encode(value.dsp))
      let data = try await core.control(["action":"updateAudioSettings", "enabled":value.enabled, "dsp":dsp])
      value = try JSONDecoder().decode(NativeAudioSettings.self, from: data)
      message = "已保存，下次录音生效。"
    } catch { message = "保存失败，当前修改尚未应用。" }
  }
}

private struct AccountSettingsDestination: View {
  @ObservedObject var controller: AppController
  @ObservedObject var productLibrary: ProductLibrary
  @ObservedObject var developer: DeveloperSettings
  init(controller: AppController) {
    self.controller = controller
    self.productLibrary = controller.library
    self.developer = controller.developer
  }
  var body: some View {
    AccountSettingsView(core: controller.styleLibraryCore,
      isBusy: controller.styleLibraryActivityBusy || productLibrary.busy || developer.busy)
  }
}

/// One destination is shared by the bottom tab and the Settings shortcut.
struct StyleLibrarySettingsDestination: View {
  @ObservedObject var controller: AppController
  @ObservedObject var productLibrary: ProductLibrary
  @ObservedObject var developer: DeveloperSettings
  let section: Binding<StyleLibrarySection>?
  let showsSectionPicker: Bool
  @State private var localSection = StyleLibrarySection.library
  @State private var showModels = false
  @State private var loadingModels = false
  @State private var configurationRevision = 0
  init(controller: AppController, section: Binding<StyleLibrarySection>? = nil, showsSectionPicker: Bool = false) {
    self.controller = controller
    self.section = section
    self.showsSectionPicker = showsSectionPicker
    self.productLibrary = controller.library
    self.developer = controller.developer
  }
  var body: some View {
    StyleLibraryView(core: controller.styleLibraryCore,
      isBusy: controller.styleLibraryActivityBusy || productLibrary.busy || developer.busy,
      section: section ?? $localSection, configurationRevision: configurationRevision,
      onConfigureModels: { openModelsWithFreshSnapshot() })
      .safeAreaInset(edge: .top, spacing: 0) {
        if showsSectionPicker {
          Picker("风格与翻译", selection: section ?? $localSection) {
            ForEach(StyleLibrarySection.allCases) { item in
              Text(LocalizedStringKey(item.title)).tag(item)
            }
          }.pickerStyle(.segmented).padding(.horizontal, AppDesign.Space.page).padding(.vertical, 8)
            .accessibilityIdentifier("styleSectionPicker")
        }
      }
      .sheet(isPresented: $showModels, onDismiss: { configurationRevision += 1 }) {
        NavigationStack {
          DeveloperSettingsView(controller: controller)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("完成") { showModels = false } } }
        }
      }
  }
  private func openModelsWithFreshSnapshot() {
    guard !loadingModels else { return }
    loadingModels = true
    let epoch = controller.runtimeID
    Task {
      await developer.refresh()
      loadingModels = false
      guard controller.runtimeID == epoch, !controller.restarting else { return }
      showModels = true
    }
  }
}

struct KeyboardInstallationView: View {
  @ObservedObject var controller: AppController
  @Environment(\.dismiss) private var dismiss
  @Environment(\.scenePhase) private var scenePhase
  @Environment(\.openURL) private var openURL
  @State private var microphoneGranted = MicrophoneAccess.isGranted
  @State private var requestingMicrophone = false
  var onOpenRecording: (() -> Void)? = nil

  var body: some View {
    List {
      Section("1 · 麦克风") {
        Text("允许 VocaLoom 在你开始录音时使用麦克风。")
        if microphoneGranted {
          Label("已允许麦克风访问", systemImage: "checkmark.circle")
        } else {
          Button("允许麦克风访问") {
            if MicrophoneAccess.isDenied {
              openSystemSettings()
            } else {
              requestingMicrophone = true
              Task {
                microphoneGranted = await MicrophoneAccess.request()
                controller.refreshKeyboardDictationPermission()
                requestingMicrophone = false
              }
            }
          }.disabled(requestingMicrophone)
        }
      }.accessibilityIdentifier("setupMicrophone")
      Section("2 · 添加键盘并开启完全访问") {
        Text("打开系统设置 → 通用 → 键盘")
        Label("添加新键盘 → VocaLoom", systemImage: "2.circle")
        Text("点按 VocaLoom，开启「允许完全访问」。这让键盘与主 App 交换录音状态和结果，不会自行开始录音。")
        Text("只保留一个系统键盘和 VocaLoom，就能点一下 🌐 来回切换。系统键盘负责打字，VocaLoom 负责听写。")
        Button {
          openSystemSettings()
        } label: {
          Label("打开系统设置", systemImage: "arrow.up.right")
        }.accessibilityIdentifier("openSystemSettings")
        Text("若打开的是 VocaLoom 设置，请先返回设置首页，再进入「通用」。")
          .font(.footnote).foregroundStyle(.secondary)
        if !controller.groupAvailable {
          Text("键盘暂时无法与 VocaLoom 连接。你仍可在概览中录音，再点按「复制」使用结果。")
            .foregroundStyle(.secondary)
          Button("前往概览录音") {
            if let onOpenRecording { onOpenRecording() } else { dismiss() }
          }.accessibilityIdentifier("setupAppRecording")
        }
      }
      Section("3 · 可选：兼容模式与自动开录") {
        Toggle("画中画兼容模式", isOn: $controller.preferences.backgroundKeepAlive)
        Text("键盘无法直接录音时，可手动开启画中画兼容模式。")
          .foregroundStyle(.secondary)
        if controller.preferences.backgroundKeepAlive {
          Button(controller.keyboardVoiceEnabled ? "停用兼容录音" : "启动兼容录音") {
            Task { await controller.toggleKeyboardVoice() }
          }
        }
        Toggle("切到语音键盘时自动开录", isOn: $controller.preferences.automaticRecording)
        Text("自动开录默认关闭。开启后需要完全访问、麦克风权限和普通输入框。")
          .foregroundStyle(.secondary)
      }
      Section("4 · 配置云端模型") {
        Text("选择 ASR＋LLM，或用一个 Omni 模型完成听写。切回学词使用单独的 Decision 模型，也支持 openai_chat 兼容服务。")
          .foregroundStyle(.secondary)
        NavigationLink { DeveloperSettingsView(controller: controller) } label: {
          Label("云端服务与模型", systemImage: "cloud")
        }.accessibilityIdentifier("setupCloudModels")
      }
      Section("录音与插入") {
        SystemRecordingInstructions()
      }
    }
    .listStyle(.insetGrouped).navigationTitle("添加键盘").navigationBarTitleDisplayMode(.inline)
    .toolbar(.visible, for: .navigationBar)
    .onChange(of: scenePhase) { phase in
      if phase == .active { microphoneGranted = MicrophoneAccess.isGranted }
    }
  }

  private func openSystemSettings() {
    if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
  }
}

struct SettingsLabel: View {
  let title: String
  let symbol: String
  init(_ title: String, symbol: String) { self.title = title; self.symbol = symbol }
  var body: some View {
    HStack(spacing: 12) {
      IconTile(symbol: symbol, size: 28)
      Text(LocalizedStringKey(title))
    }.frame(minHeight: 36)
  }
}

/// Instructions only: adding a system control remains an explicit system action.
struct SystemRecordingInstructions: View {
  static let hasRecordingWidget = {
    #if VOCALOOM_RECORDING_WIDGET
    guard let plugins = Bundle.main.builtInPlugInsURL,
          let extensions = try? FileManager.default.contentsOfDirectory(
            at: plugins, includingPropertiesForKeys: nil, options: .skipsHiddenFiles
          ) else { return false }
    return extensions.contains { url in
      guard url.pathExtension == "appex",
            let info = Bundle(url: url)?.infoDictionary?["NSExtension"] as? [String: Any] else {
        return false
      }
      return info["NSExtensionPointIdentifier"] as? String == "com.apple.widgetkit-extension"
    }
    #else
    return false
    #endif
  }()

  var body: some View {
    if Self.hasRecordingWidget {
      Text("在控制中心添加录音控件。")
      Text("首次使用请在 App 中授权麦克风并准备语音。")
        .font(.subheadline).foregroundStyle(.secondary)
      Text("停止后，若原输入框仍可用，键盘会尝试插入；也可到 VocaLoom 复制结果。")
        .font(.subheadline).foregroundStyle(.secondary)
    } else {
      Text("在「快捷指令」或 Spotlight 中运行 VocaLoom 录音快捷指令，打开主 App 录音。完成后点按「复制」。")
        .accessibilityIdentifier("shortcutRecordingInstructions")
    }
    Text("后台会话不可用时，键盘可能打开 VocaLoom。若未自动返回，请手动切回原 App。")
      .font(.footnote).foregroundStyle(.secondary)
  }
}

private struct PrivacyView: View {
  var body: some View {
    Form {
      Section("声音") {
        Label("只在你主动录音时采集", systemImage: "mic")
        Label("识别未完成时保留可恢复录音", systemImage: "waveform")
        Text("录音保存在本机。识别成功后清理；未完成的录音可播放、导出或随历史删除，不参与词典同步。")
          .font(.footnote).foregroundStyle(.secondary)
      }
      Section("输入与文字") {
        Label("默认不自动读取剪贴板，可在设置中按需开启", systemImage: "doc.on.clipboard")
        Label("键盘不联网，不上传输入内容", systemImage: "keyboard")
        Text("录音与请求处理的文字会发送给你在云端服务与模型中选择的提供商。历史保存在本机；点击“复制”才写入剪贴板。")
          .font(.footnote).foregroundStyle(.secondary)
      }
      Section("系统限制") {
        Text("系统密码框和不支持第三方键盘的应用无法使用 VocaLoom。")
          .font(.subheadline)
      }
    }.navigationTitle("隐私与数据").navigationBarTitleDisplayMode(.inline)
  }
}

private struct LicenseView: View {
  let names = ["VocaLoom"]
  var body: some View {
    List(names, id: \.self) { name in
      NavigationLink(name) {
        ScrollView {
          let url = Bundle.main.url(forResource: name + "-LICENSE", withExtension: "txt", subdirectory: "Licenses")
          Text(url.flatMap { try? String(contentsOf: $0, encoding: .utf8) } ?? "请参阅工程中的许可文件。")
            .font(.body).textSelection(.enabled).padding()
        }.navigationTitle(name)
      }
    }.navigationTitle("开源许可").navigationBarTitleDisplayMode(.inline)
  }
}
