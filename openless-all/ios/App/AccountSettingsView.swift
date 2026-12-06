import Combine
import SwiftUI
import UIKit

/// The parent owns Core/reloads and supplies all speech/control busy state.
/// Core owns authentication, server validation and encrypted document access.
struct AccountSettingsView: View {
  let core: CoreBridge?
  let isBusy: Bool
  @Environment(\.scenePhase) private var scenePhase
  @Environment(\.openURL) private var openURL
  @StateObject private var account: AccountSettings
  @State private var visible = false
  @State private var confirmingSignOut = false
  @State private var syncOrigin = ""
  @State private var syncToken = ""
  @State private var syncPassword = ""
  @State private var syncConfirmation = ""
  @State private var restoreChoices: [String: String] = [:]
  private let timer = Timer.publish(every: 1, on: .main, in: .common).autoconnect()

  init(core: CoreBridge?, isBusy: Bool) {
    self.core = core; self.isBusy = isBusy
    _account = StateObject(wrappedValue: AccountSettings(core: core))
  }
  var body: some View {
    List {
      Section {
        AccountProfileHeader(status: account.status)
      }.listRowInsets(EdgeInsets()).listRowBackground(Color.clear)
      if !account.ready {
        Section { Text("账户暂时无法载入。")
          .accessibilityIdentifier("accountUnavailable") }
      }
      Section("GitHub") {
        authentication
        if let code = account.userCode {
          HStack {
            Text(verbatim: code).font(.title2.monospaced().weight(.semibold))
              .fixedSize(horizontal: false, vertical: true)
              .textSelection(.enabled)
              .accessibilityLabel("GitHub 登录代码：" + code)
              .accessibilityIdentifier("accountUserCode")
            Spacer()
            Button { UIPasteboard.general.string = code } label: {
              Image(systemName: "doc.on.doc")
            }.accessibilityLabel("复制登录代码").accessibilityIdentifier("accountCopyCode")
          }
          Text("请在 GitHub 输入此代码；\(account.secondsRemaining) 秒后过期。")
            .font(.subheadline).foregroundStyle(.secondary)
          Button("打开 GitHub 授权网页") {
            // Never navigate to a server-supplied URL, even if it is HTTPS.
            if let url = URL(string: AccountAuthorization.trustedVerificationURL) { openURL(url) }
          }.accessibilityIdentifier("accountOpenGitHub")
        }
        if account.hasFlow {
          if account.pollingPaused {
            Text("登录检查已暂停。")
              .font(.subheadline).foregroundStyle(.secondary).accessibilityIdentifier("accountPollingPaused")
          }
          if account.needsPollRetry {
            Button("重试登录检查") { account.retryPolling() }
              .disabled(account.blocked).accessibilityIdentifier("accountRetryPoll")
          }
          Button("取消登录", role: .cancel) { Task { await account.cancelSignIn() } }
            .disabled(!account.canCancel).accessibilityIdentifier("accountCancelSignIn")
        } else if account.status?.authentication == .signedOut {
          Button("登录 GitHub") { Task { await account.beginSignIn() } }
            .disabled(account.blocked).accessibilityIdentifier("accountBeginSignIn")
        }
      }.buttonStyle(.borderless)
      scopedSyncSection
      if account.operation != nil || account.cancelRequested || account.signOutRequested || isBusy || account.error != nil || account.notice != nil {
        Section {
          if let operation = account.operation {
            ProgressView(LocalizedStringKey(operationTitle(operation))).accessibilityIdentifier("accountWorking")
          }
          if isBusy { Text("当前任务完成后即可继续。").font(.subheadline).foregroundStyle(.secondary) }
          if account.cancelRequested || account.signOutRequested {
            Text("正在等待当前操作结束…").font(.subheadline).foregroundStyle(.secondary)
          }
          if let error = account.error {
            Text(LocalizedStringKey(error))
              .font(.subheadline).foregroundStyle(.secondary).accessibilityIdentifier("accountError")
          }
          if let notice = account.notice {
            Text(LocalizedStringKey(notice)).font(.subheadline).foregroundStyle(.secondary)
              .accessibilityIdentifier("accountNotice")
          }
        }
      }
      if account.hasFlow || account.status?.authentication == .unverified || account.status?.profileLogin != nil {
        Section {
          Button("退出账户…", role: .destructive) { confirmingSignOut = true }
            .disabled(!account.ready || account.activityBusy || account.signOutRequested)
            .accessibilityIdentifier("accountSignOut")
        } footer: {
          Text("本地词典、历史和设置会保留。")
        }
      }
    }
    .listStyle(.insetGrouped).navigationTitle("我的主页").navigationBarTitleDisplayMode(.inline)
    .toolbar {
      ToolbarItem(placement: .navigationBarTrailing) {
        Button { Task { await account.load() } } label: { Image(systemName: "arrow.clockwise") }
          .disabled(account.blocked).accessibilityLabel("刷新账户状态").accessibilityIdentifier("accountRefresh")
      }
    }
    .task(id: core.map(ObjectIdentifier.init)) {
      account.connect(core); account.setActivityBusy(isBusy)
      account.setLifecycle(visible: visible, foreground: scenePhase == .active)
      await account.load()
    }
    .onReceive(NotificationCenter.default.publisher(for: .coreAccountIdentityChanged)) { _ in
      Task { await account.load() }
    }
    .onAppear { visible = true; account.setLifecycle(visible: true, foreground: scenePhase == .active) }
    .onDisappear {
      visible = false
      account.setLifecycle(visible: false, foreground: false)
      syncToken = ""; syncPassword = ""; syncConfirmation = ""
    }
    .onChange(of: scenePhase) { account.setLifecycle(visible: visible, foreground: $0 == .active) }
    .onChange(of: isBusy) { account.setActivityBusy($0) }
    .onReceive(timer) { _ in
      guard visible, scenePhase == .active else { return }
      // Independent operation task: cancelling a view task cannot imply that a
      // dispatched Core HTTP/persistence operation was cancelled.
      Task { await account.tick() }
    }
    .sheet(item: $account.syncPreview) { preview in
      NavigationStack {
        Form {
          Section("恢复范围") {
            LabeledContent("已确认词条", value: String(preview.counts["dictionary"] ?? 0))
            if let count = preview.counts["history"], count > 0 {
              LabeledContent("键盘听写历史", value: String(count))
            }
            LabeledContent("模式与风格引用", value: String(preview.counts["preferences"] ?? 0))
          }
          if !preview.conflicts.isEmpty {
            Section("冲突") {
              ForEach(preview.conflicts) { conflict in
                Picker(conflict.kind == "dictionary" ? "词条选择"
                  : conflict.kind == "history" ? "听写历史选择" : "风格引用选择",
                  selection: Binding(get: { restoreChoices[conflict.id] ?? "" }, set: { restoreChoices[conflict.id] = $0 })) {
                  Text("请选择").tag("")
                  Text("保留本地").tag("local")
                  Text("使用云端").tag("cloud")
                }
              }
            }
          }
          Button("合并并同步") {
            let choices = preview.conflicts.compactMap { conflict in
              restoreChoices[conflict.id].map { ["id": conflict.id, "side": $0] }
            }
            Task { await account.performSync("applyRestore", parameters: ["previewId": preview.id, "choices": choices]) }
          }.disabled(account.blocked || preview.conflicts.contains(where: { (restoreChoices[$0.id] ?? "").isEmpty }))
          if account.error != nil { Text("恢复未完成，请刷新后重试。").foregroundStyle(.secondary) }
        }
        .navigationTitle("恢复预览")
        .toolbar { Button("取消") { account.syncPreview = nil } }
        .onAppear { restoreChoices = [:] }
      }
    }
    .confirmationDialog("退出 GitHub 账户？", isPresented: $confirmingSignOut, titleVisibility: .visible) {
      Button("退出账户，保留本地数据", role: .destructive) { Task { await account.confirmSignOut() } }
      Button("取消", role: .cancel) {}
    } message: { Text("本地词典、历史和设置会保留。") }
  }
  private var scopedSyncSection: some View {
    Section {
      Text("加密同步包含已确认词条与模式、风格引用。")
        .font(.footnote).foregroundStyle(.secondary)
      if account.status?.sync.origin == nil {
        Text("默认服务器使用 GitHub 登录。").font(.footnote).foregroundStyle(.secondary)
      }
      if let status = account.syncStatus {
        Text(verbatim: status.serviceOrigin).font(.caption).textSelection(.enabled)
      }
      DisclosureGroup("自定义同步服务器（自建 VPS）") {
        TextField("HTTPS 同步服务器", text: $syncOrigin)
          .keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
          .accessibilityIdentifier("customSyncServer")
        Button("验证服务器") {
          Task { await account.performSync("probeServer", parameters: ["origin": syncOrigin]) }
        }.disabled(account.blocked || syncOrigin.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        if let verified = account.verifiedSyncOrigin {
          Text(verbatim: verified).font(.caption).textSelection(.enabled)
        }
        SecureField("同步服务器令牌", text: $syncToken).textContentType(.password)
        Button("连接自定义服务器") {
          let token = syncToken
          syncToken = ""
          Task { await account.performSync("configureServer", parameters: ["origin": syncOrigin, "token": token]) }
        }.disabled(account.blocked || syncToken.isEmpty || syncOrigin.isEmpty)
        if account.status?.sync.origin != nil {
          Button("使用默认同步服务器") {
            syncPassword = ""; syncConfirmation = ""; syncToken = ""
            Task { await account.performSync("useDefaultServer") }
          }.disabled(account.blocked)
        }
      }
      if let status = account.syncStatus, account.status?.sync.available == true {
        syncControls(status)
        Toggle("同步键盘内听写历史", isOn: Binding(
          get: { account.status?.sync.allowedDocuments.contains("keyboardHistory") == true },
          set: { enabled in Task { await account.performSync("setKeyboardHistorySync", parameters: ["enabled": enabled]) } }
        )).disabled(account.blocked || status.hasCloudSnapshot != true)
        Text("开启后，加密同步会包含键盘内听写的文字。")
          .font(.footnote).foregroundStyle(.secondary)
      }
    } header: {
      Text("加密同步")
    } footer: {
      Text("开启前请停用 Mac 的旧版 mac-sync，避免两条同步路径同时写入。")
    }
  }

  @ViewBuilder private func syncControls(_ status: ScopedSyncStatus) -> some View {
    Button("准备加密同步") {
      Task { await account.performSync("prepareEnable") }
    }.disabled(account.blocked)
    if account.syncStep == "create" || (status.keyState == "locked" && status.hasCloudSnapshot == true) {
      SecureField("加密口令", text: $syncPassword).textContentType(.password)
    }
    if account.syncStep == "create" {
      SecureField("确认加密口令", text: $syncConfirmation).textContentType(.newPassword)
      Button("创建加密保险库") {
        let password = syncPassword, confirmation = syncConfirmation
        syncPassword = ""; syncConfirmation = ""
        Task { await account.performSync("initialize", parameters: [
          "password": password, "confirmation": confirmation, "observedRevision": status.remoteRevision ?? "0"
        ]) }
      }.disabled(account.blocked || syncPassword.isEmpty || syncPassword != syncConfirmation)
    } else if status.keyState == "locked" && status.hasCloudSnapshot == true {
      Button("解锁加密同步") {
        let password = syncPassword
        syncPassword = ""
        Task { await account.performSync("unlock", parameters: ["password": password]) }
      }.disabled(account.blocked || syncPassword.isEmpty)
    } else if status.keyState == "unlocked" {
      Button("锁定加密同步") { Task { await account.performSync("lock") } }.disabled(account.blocked)
    }
    if let revision = status.remoteRevision, status.hasCloudSnapshot == true, status.keyState == "unlocked" {
      Button("查看恢复预览") {
        Task { await account.performSync("previewRestore", parameters: ["observedRevision": revision]) }
      }.disabled(account.blocked)
    }
    Toggle("开启加密同步", isOn: Binding(get: { status.enabled }, set: { enabled in
      Task { await account.performSync("setEnabled", parameters: ["enabled": enabled]) }
    })).disabled(account.blocked || (!status.enabled && status.keyState != "unlocked"))
    Button("立即同步") { Task { await account.performSync("syncNow") } }
      .disabled(account.blocked || !status.enabled)
  }

  @ViewBuilder private var authentication: some View {
    if let status = account.status {
      switch status.authentication {
      case .signedOut: Label("未登录", systemImage: "person.crop.circle").accessibilityIdentifier("accountSignedOut")
      case .unverified:
        Label("等待核验 GitHub 登录", systemImage: "person.crop.circle.badge.questionmark")
          .accessibilityIdentifier("accountUnverified")
      case .verifiedLogin(let login):
        Label { Text("已登录 · \(login)") } icon: { Image(systemName: "person.crop.circle.badge.checkmark") }
          .accessibilityIdentifier("accountVerifiedLogin")
      case .unsupported:
        Label("账户暂时不可用", systemImage: "questionmark.circle").accessibilityIdentifier("accountUnsupported")
      }
    } else { Text("正在载入…").accessibilityIdentifier("accountNotLoaded") }
  }
  private func operationTitle(_ operation: AccountSettings.Operation) -> String {
    switch operation {
    case .loading: "正在读取账户状态…"
    case .starting: "正在准备 GitHub 登录…"
    case .polling: "正在检查 GitHub 授权…"
    case .cancelling: "正在取消登录…"
    case .signingOut: "正在退出账户…"
    case .synchronizing: "正在处理同步请求…"
    }
  }
}
