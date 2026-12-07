import OpenLessShared
import SwiftUI
import UniformTypeIdentifiers

/// Optimization-phase diagnostic log viewer. The file lives in the App Group
/// shared container and is written by both the keyboard extension and Core;
/// it is never synced. See `DiagnosticLogStore` for the rolling-cap rules.
@MainActor
final class DiagnosticLogModel: ObservableObject {
  @Published private(set) var records: [DiagnosticRecord] = []
  @Published var enabled = true
  let store: DiagnosticLogStore
  private var observer: MailboxObserver?

  init(store: DiagnosticLogStore) {
    self.store = store
    enabled = store.isEnabled
    reload()
    observer = MailboxObserver(name: SharedContainer.keyboardHistoryNotification) { [weak self] in
      self?.reload()
    }
  }

  func reload() {
    records = store.entries()
    enabled = store.isEnabled
  }

  func setEnabled(_ enabled: Bool) {
    store.setEnabled(enabled)
    self.enabled = enabled
  }

  func clear() {
    store.clear()
    records = []
  }
}

/// Deferred export: the .jsonl copy is only made if the user actually shares,
/// never on render.
private struct DiagnosticLogExport: Transferable {
  let store: DiagnosticLogStore

  static var transferRepresentation: some TransferRepresentation {
    FileRepresentation(
      exportedContentType: UTType(filenameExtension: "jsonl") ?? .json
    ) { item in
      guard let url = item.store.exportURL() else { throw CocoaError(.fileNoSuchFile) }
      return SentTransferredFile(url)
    }
  }
}

@MainActor final class KeyboardDictationStatusModel: ObservableObject {
  @Published private(set) var publish: KeyboardDictationPublishStatus?
  @Published private(set) var reader: KeyboardDictationReaderStatus?
  private var observer: MailboxObserver?
  private let mailbox: Mailbox?

  init() {
    mailbox = try? SharedContainer.openMailbox()
    reload()
    observer = MailboxObserver(name: SharedContainer.stateNotification) { [weak self] in
      self?.reload()
    }
  }

  func reload() {
    guard let mailbox else {
      publish = nil; reader = nil; return
    }
    publish = try? mailbox.value(KeyboardDictationPublishStatus.self,
      for: KeyboardDictationPublishStatus.mailboxKey)
    reader = try? mailbox.value(KeyboardDictationReaderStatus.self,
      for: KeyboardDictationReaderStatus.mailboxKey)
  }
}

struct KeyboardDictationStatusSection: View {
  @StateObject private var model = KeyboardDictationStatusModel()

  private func row(_ label: String, _ value: String) -> some View {
    LabeledContent(label) { Text(value).multilineTextAlignment(.trailing) }
  }

  private func channelRow(_ label: String, ready: Bool?, reason: String?) -> some View {
    row(label, ready == true ? "就绪"
      : KeyboardDictationStatusSection.reasonText(reason))
  }

  static func reasonText(_ reason: String?) -> String {
    switch reason {
    case "noActiveChannel", "missingModel", "missingAPIKey", "missingEndpoint":
      "未配置或配置不完整"
    case "pipelineNotTraditional":
      "多模态（Omni）模式不支持"
    case "streamingOnly", "unsupportedProvider":
      "该模型不支持键盘直采"
    case "invalidEndpoint", "invalidCredentials", "invalidConfiguration":
      "配置无效"
    case nil: "不可用"
    default: "不可用"
    }
  }

  var body: some View {
    Section("键盘直采就绪状态") {
      let publish = model.publish
      row("配置状态", publish.map { publish in
        publish.isFailure ? "失败：\(publish.stage.failureLabel)\(publish.detail.map { "（\($0)）" } ?? "")"
          : publish.stage == .published ? "已发布" : publish.stage.failureLabel
      } ?? "刷新中")
      row("更新时间", publish.map { $0.updatedAt.formatted(date: .numeric, time: .standard) } ?? "—")
      channelRow("语音识别", ready: publish?.asrReady, reason: publish?.asrUnavailableReason)
      channelRow("文字模型", ready: publish?.llmReady, reason: publish?.llmUnavailableReason)
      row("凭据存储", publish?.credentialLocation?.label ?? "—")
      if let attempts = publish?.keychainAttempts, !attempts.isEmpty {
        VStack(alignment: .leading, spacing: 2) {
          Text("Keychain 尝试").foregroundStyle(.secondary)
          ForEach(attempts, id: \.group) { attempt in
            Text("\(attempt.group) → \(attempt.status)")
              .font(.caption).foregroundStyle(.secondary)
          }
        }
      }
      row("麦克风", publish.map { $0.microphoneGranted ? "已授权" : "未授权" } ?? "—")
      row("App Group", publish?.appGroup ?? SharedContainer.identifier)
      row("描述文件 App Groups",
        (publish?.provisionedAppGroups ?? SharedContainer.provisionedAppGroupIdentifiers)
          .joined(separator: ", "))
      row("描述文件 Keychain 组",
        (publish?.provisionedKeychainGroups ?? SharedContainer.provisionedKeychainAccessGroups)
          .joined(separator: ", "))
      row("键盘端读取", model.reader.map { reader in
        switch reader.configuration {
        case .present: "已读取配置\(reader.credentialLocation.map { "（\($0.label)）" } ?? "")"
        case .absent: "配置为空"
        case .decodeFailed: "配置解码失败"
        }
      } ?? "—")
      Button("刷新键盘直采配置") { AppController.shared.refreshKeyboardDictation() }
    }
  }
}

struct DiagnosticLogView: View {
  @StateObject private var model: DiagnosticLogModel
  @State private var confirmingClear = false

  init() {
    _model = StateObject(wrappedValue: DiagnosticLogModel(
      store: DiagnosticLogStore(directory: SharedContainer.directory)))
  }

  var body: some View {
    List {
      KeyboardDictationStatusSection()
      if model.store.directory == nil {
        Section {
          ContentUnavailableView("诊断日志不可用",
            systemImage: "externaldrive.badge.exclamationmark",
            description: Text("需要 App Group 共享容器；当前构建未授权该容器。"))
        }
      } else {
        Section {
          Toggle("记录诊断日志", isOn: Binding(
            get: { model.enabled }, set: { model.setEnabled($0) }))
        }
        Section {
          ForEach(model.records, id: \.id) { record in
            NavigationLink { DiagnosticLogDetail(record: record) } label: {
              DiagnosticLogRow(record: record)
            }
          }
        } header: {
          if model.records.isEmpty { Text("暂无记录") }
        }
        Section {
          ShareLink(item: DiagnosticLogExport(store: model.store),
            preview: SharePreview(Text("VocaLoom-diagnostic-logs.jsonl"))) {
            Label("导出分享（.jsonl）", systemImage: "square.and.arrow.up")
          }
          .disabled(model.records.isEmpty)
          Button(role: .destructive) { confirmingClear = true } label: {
            Label("清空日志", systemImage: "trash")
          }
        } footer: {
          Text("仅保存在本机，不参与云同步；最多保留最近 200 条（≤ 2 MB）。剪贴板仅记录脱敏后的文本。")
        }
      }
    }
    .refreshable { model.reload() }
    .navigationTitle("诊断日志（优化期）")
    .navigationBarTitleDisplayMode(.inline)
    .confirmationDialog("清空全部诊断日志？", isPresented: $confirmingClear, titleVisibility: .visible) {
      Button("清空", role: .destructive) { model.clear() }
      Button("取消", role: .cancel) {}
    }
    .onAppear { model.reload() }
  }
}

/// Record timestamps are RFC3339 UTC; present them in the device's local time.
private func diagnosticLocalTime(_ raw: String) -> String {
  let formatter = ISO8601DateFormatter()
  formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
  guard let date = formatter.date(from: raw) else { return raw }
  return date.formatted(date: .abbreviated, time: .standard)
}

private struct DiagnosticLogRow: View {
  let record: DiagnosticRecord

  var body: some View {
    VStack(alignment: .leading, spacing: 4) {
      HStack {
        Text(kindTitle).font(.caption.weight(.semibold))
          .padding(.horizontal, 6).padding(.vertical, 2)
          .background(kindColor.opacity(0.15), in: Capsule())
          .foregroundStyle(kindColor)
        Text(diagnosticLocalTime(record.timestamp)).font(.caption).foregroundStyle(.secondary)
        Spacer()
      }
      Text(summary).font(.subheadline).lineLimit(2)
    }.padding(.vertical, 2)
  }

  private var kindTitle: LocalizedStringKey {
    switch record {
    case .dictation: "听写"
    case .returnEdit: "手改"
    case .decision: "决策"
    }
  }

  private var kindColor: Color {
    switch record {
    case .dictation: .blue
    case .returnEdit: .orange
    case .decision: .purple
    }
  }

  private var summary: String {
    switch record {
    case .dictation(let r):
      var text = r.polished ?? r.asrRaw ?? r.fallbackOrError ?? "—"
      if let avg = r.avgRmsDb, let peak = r.peakRmsDb {
        text += "  (\(String(format: "%.1f", avg))/\(String(format: "%.1f", peak)) dB)"
      }
      return text
    case .returnEdit(let r):
      return r.diffSummary ?? r.skippedReason ?? "—"
    case .decision(let r):
      return r.acceptedTerms?.joined(separator: ", ") ?? r.rejectedReason ?? "—"
    }
  }
}

private extension DiagnosticRecord {
  var timestamp: String {
    switch self {
    case .dictation(let r): r.timestamp
    case .returnEdit(let r): r.timestamp
    case .decision(let r): r.timestamp
    }
  }

  var platform: String {
    switch self {
    case .dictation(let r): r.platform
    case .returnEdit(let r): r.platform
    case .decision(let r): r.platform
    }
  }
}

private struct DiagnosticLogDetail: View {
  let record: DiagnosticRecord

  var body: some View {
    List {
      Section("基本信息") {
        row("时间", diagnosticLocalTime(record.timestamp))
        row("平台", record.platform)
        switch record {
        case .dictation(let r):
          row("来源", r.source)
          row("ASR", [r.asrProvider, r.asrModel].compacted().joined(separator: " / "))
          row("LLM", [r.llmProvider, r.llmModel].compacted().joined(separator: " / "))
          row("风格", r.style)
          if let ms = r.durationMs { row("时长", "\(ms) ms") }
        case .decision(let r):
          row("提供商", r.provider)
          row("模型", r.model)
          if let ms = r.latencyMs { row("延迟", "\(ms) ms") }
        case .returnEdit: EmptyView()
        }
      }
      switch record {
      case .dictation(let r):
        if let context = r.context {
          Section("上下文") {
            row("光标前", context.cursorBefore)
            row("光标后", context.cursorAfter)
            row("光标跳过", context.cursorSkippedReason)
            row("窗口字符", context.windowRawChars.map(String.init))
            row("窗口文本", context.windowVisible)
            row("剪贴板", context.clipboard)
            row("剪贴板条数", context.clipboardItemCount.map(String.init))
            row("词典条数", context.dictionaryCount.map(String.init))
          }
        }
        if r.avgRmsDb != nil || r.peakRmsDb != nil {
          Section("音量") {
            if let v = r.avgRmsDb { row("平均", String(format: "%.1f dB", v)) }
            if let v = r.peakRmsDb { row("峰值", String(format: "%.1f dB", v)) }
          }
        }
        if let text = r.asrRaw { Section("ASR 原文") { Text(text).textSelection(.enabled) } }
        if let text = r.polished { Section("润色结果") { Text(text).textSelection(.enabled) } }
        if let text = r.fallbackOrError { Section("错误") { Text(text).textSelection(.enabled) } }
      case .returnEdit(let r):
        Section("手改对比") {
          if let text = r.before { row("改前", text) }
          if let text = r.after { row("改后", text) }
          row("差异", r.diffSummary)
          row("跳过原因", r.skippedReason)
        }
      case .decision(let r):
        Section("决策输出") {
          row("输入摘要", r.inputSummary)
          if let terms = r.acceptedTerms { row("采纳", terms.joined(separator: ", ")) }
          row("拒绝原因", r.rejectedReason)
          row("错误", r.error)
          if let text = r.rawOutput { Text(text).font(.footnote.monospaced()).textSelection(.enabled) }
        }
      }
    }
    .navigationTitle("记录详情")
    .navigationBarTitleDisplayMode(.inline)
  }

  private func row(_ title: LocalizedStringKey, _ value: String?) -> some View {
    HStack(alignment: .top) {
      Text(title).foregroundStyle(.secondary)
      Spacer()
      Text(value ?? "—").multilineTextAlignment(.trailing).textSelection(.enabled)
    }
  }
}

private extension Array where Element == String? {
  func compacted() -> [String] { compactMap { $0 } }
}
