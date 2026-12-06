import OpenLessShared
import SwiftUI
import UIKit

struct HomeView: View {
  @ObservedObject var controller: AppController
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @State private var copied = false

  private var phase: VoicePhase { controller.snapshot.phase }
  private var canRecord: Bool {
    controller.coreReady && controller.cloudVoiceConfigured && !controller.restarting
  }
  private var stateTitle: LocalizedStringKey {
    if controller.preparing { return "正在准备语音" }
    return switch phase {
    case .starting: "正在准备麦克风"
    case .recording: "正在聆听"
    case .processing: "正在处理…"
    case .awaitingInsertion: "正在输入"
    case .done: "转写完成"
    case .error: "录音出错"
    default: canRecord ? "可以开始了" : "先设置语音"
    }
  }
  private var hint: LocalizedStringKey {
    switch phase {
    case .starting: "还没开始录音，现在仍可取消。"
    case .recording: "轻点结束；按住说话时，松手结束、移出取消。"
    case .processing, .awaitingInsertion: "麦克风已释放，请稍候。"
    case .error: "请查看下方错误详情。"
    default: canRecord ? "轻点开始，再点结束。也可以按住说话。" : "请先配置云端语音服务。"
    }
  }
  private var output: String {
    controller.resultText.isEmpty ? controller.snapshot.preview : controller.resultText
  }

  static func copyResult(_ text: String, to clipboard: UIPasteboard = .general) {
    clipboard.string = text
  }

  private var recording: Bool { phase == .recording }
  private var levelScale: CGFloat { reduceMotion || !recording ? 1 : 1 + 0.12 * CGFloat(min(1, max(0, controller.snapshot.level))) }
  private var statusColor: Color { recording || phase == .error ? AppDesign.danger : canRecord ? AppDesign.accent : Color.secondary.opacity(0.45) }

  /// Primary action first: state, microphone control, hint and language live in one card.
  private var voiceCard: some View {
    VStack(spacing: 16) {
      HStack(spacing: 8) {
        Circle().fill(statusColor).frame(width: 7, height: 7).accessibilityHidden(true)
        Text(stateTitle).font(.subheadline.weight(.medium)).foregroundStyle(.primary)
          .contentTransition(.opacity)
        Spacer(minLength: 8)
        if phase.isBusy {
          Text(Duration.seconds(Double(controller.snapshot.elapsedMilliseconds) / 1000)
            .formatted(.time(pattern: .minuteSecond))).monospacedDigit()
            .font(.subheadline).foregroundStyle(.secondary)
        } else {
          Label("中英混合自动识别", systemImage: "globe")
            .font(.subheadline).foregroundStyle(.secondary)
        }
      }.frame(minHeight: 44)
      ZStack {
        if canRecord || phase.isBusy {
          NativeSpeakControl(
            phase: phase == .inactive ? .ready : phase, level: controller.snapshot.level,
            enabled: canRecord && (!controller.preparing || phase == .starting),
            onAction: { action in
              switch action {
              case .start: controller.start()
              case .stop: controller.stop()
              case .cancel: controller.cancel()
              }
            }
          ).frame(width: 230, height: 132)
        } else if !controller.coreReady && controller.errorMessage == nil { ProgressView() }
      }.frame(maxWidth: .infinity, minHeight: canRecord || phase.isBusy ? 132 : 12)
        .background {
          Circle().fill(AppDesign.accentSoft).frame(width: 164, height: 164)
            .scaleEffect(levelScale).opacity(recording ? 1 : 0)
            .animation(.easeOut(duration: 0.1), value: levelScale)
            .accessibilityHidden(true)
        }
      Text(hint).font(.footnote).foregroundStyle(.secondary)
        .multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true)
        .contentTransition(.opacity)
      if canRecord && !phase.isBusy {
        Button {
          Task { await controller.toggleKeyboardVoice() }
        } label: {
          Label(controller.keyboardVoiceEnabled ? "结束键盘语音会话" : "启用键盘语音",
            systemImage: controller.keyboardVoiceEnabled ? "keyboard.badge.checkmark" : "keyboard")
            .font(.footnote.weight(.medium)).frame(minHeight: 36)
        }.buttonStyle(.bordered).buttonBorderShape(.capsule)
          .disabled(controller.preparing || controller.restarting)
          .accessibilityIdentifier("toggleKeyboardVoice")
        if controller.keyboardVoiceReady {
          Text("可直接在其他应用录音，停止后释放麦克风。")
            .font(.caption).foregroundStyle(.secondary).multilineTextAlignment(.center)
        }
      }
      if phase.isBusy {
        Button("取消", role: .destructive) { controller.cancel() }
          .font(.footnote).frame(minHeight: 44).transition(.opacity)
      }
    }.frame(maxWidth: .infinity).productCard(padding: 16)
      .animation(ProductMotion.resolve(ProductMotion.quick, reduce: reduceMotion), value: phase)
  }

  var body: some View {
    ScrollView {
      VStack(alignment: .leading, spacing: AppDesign.Space.section) {
        HStack(spacing: 10) {
          VocaLoomMark(size: 34)
          Text("VocaLoom").font(.system(size: 22, weight: .semibold)).tracking(-0.6)
          Spacer()
          NavigationLink(value: HomeRoute.installation) {
            Image(systemName: "keyboard.badge.ellipsis")
              .font(.system(size: 19, weight: .regular))
              .foregroundStyle(AppDesign.accent).frame(width: 44, height: 44)
              .background(AppDesign.accentSoft, in: Circle())
          }.accessibilityLabel("添加与切换键盘").accessibilityIdentifier("keyboardSetup")
        }

        voiceCard

        if controller.coreReady && !phase.isBusy && (!controller.cloudVoiceConfigured || !controller.groupAvailable) {
          VStack(alignment: .leading, spacing: 8) {
            Text("使用前检查").font(.subheadline.weight(.semibold))
            if !controller.cloudVoiceConfigured {
              NavigationLink { DeveloperSettingsView(controller: controller) } label: {
                Label("云端服务与模型", systemImage: "cloud").frame(minHeight: 44)
              }.accessibilityIdentifier("configureCloudVoice")
            }
            if !controller.groupAvailable {
              Text("请核对重签描述文件的 App Group 权限。").font(.footnote)
              Text(verbatim: SharedContainer.diagnosticSummary)
                .font(.caption.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
              NavigationLink(value: HomeRoute.installation) {
                Label("添加与切换键盘", systemImage: "keyboard").frame(minHeight: 44)
              }
            }
          }.frame(maxWidth: .infinity, alignment: .leading).productCard()
        }

        if controller.clipboardContextEnabled {
          HStack(spacing: 12) {
            if let notice = controller.clipboardContextNotice {
              Text(LocalizedStringKey(notice)).font(.footnote).foregroundStyle(.secondary)
              Spacer(minLength: 4)
              Button("移除") { controller.clearClipboardContext() }.buttonStyle(.bordered)
            } else {
              Text("剪贴板上下文").font(.footnote)
              Spacer(minLength: 4)
              ClipboardContextPasteControl(onPaste: controller.acceptClipboardContext)
                .frame(width: 110, height: 44)
                .disabled(phase.isBusy)
            }
          }.productCard(padding: 12)
        }

        if let errorText = controller.errorMessage {
          VStack(alignment: .leading, spacing: 12) {
            Text(verbatim: errorText)
              .font(.footnote).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
              .accessibilityIdentifier("speechPreparationError")
            Button { Self.copyResult(errorText) } label: {
              Label("复制错误", systemImage: "doc.on.doc")
            }.font(.footnote.weight(.medium))
            NavigationLink { DeveloperSettingsView(controller: controller) } label: {
              Label("检查云端模型", systemImage: "cloud")
            }.font(.footnote.weight(.medium))
            if controller.speechAuthorizationDenied {
              Button {
                UIApplication.shared.open(URL(string: UIApplication.openSettingsURLString)!)
              } label: { Label("前往系统设置", systemImage: "arrow.up.right") }.font(.footnote.weight(.semibold)).accessibilityIdentifier("openSpeechSettings")
            }
          }.frame(maxWidth: .infinity, alignment: .leading).productCard()
            .transition(reduceMotion ? .opacity : .opacity.combined(with: .move(edge: .top)))
        }
        if !output.isEmpty {
          VStack(alignment: .leading, spacing: 16) {
            HStack {
              Text(phase.isBusy ? "实时转写" : "识别结果").font(.subheadline.weight(.semibold))
              Spacer()
              Button {
                Self.copyResult(output)
                copied = true
              } label: { Label(copied ? "已复制" : "复制", systemImage: copied ? "checkmark" : "doc.on.doc") }.font(.footnote.weight(.medium)).contentTransition(.opacity)
            }
            Text(output).font(.body).lineSpacing(5).textSelection(.enabled)
              .frame(maxWidth: .infinity, alignment: .leading)
          }.productCard().transition(reduceMotion ? .opacity : .opacity.combined(with: .move(edge: .top)))
        }

        OverviewMetricsView(library: controller.library)

        NavigationLink(value: HomeRoute.keyboard) {
          ProductRow(title: "试用键盘", subtitle: "试用语音键盘，打字可切回系统键盘", symbol: "keyboard")
            .productCard()
        }.buttonStyle(PressFeedbackStyle()).accessibilityIdentifier("openKeyboardTrial")
        HStack(alignment: .top, spacing: 9) {
          Image(systemName: "info.circle").padding(.top, 1)
          Text("启用键盘语音后，可在其他应用中录音")
            .fixedSize(horizontal: false, vertical: true)
        }.font(.footnote).foregroundStyle(.secondary).lineSpacing(3)
          .accessibilityElement(children: .combine).accessibilityIdentifier("keyboardVoiceBoundary")
      }.padding(.horizontal, AppDesign.Space.page).padding(.top, 12).padding(.bottom, 28)
    }.background(AppDesign.canvas).toolbar(.hidden, for: .navigationBar)
      .animation(ProductMotion.resolve(ProductMotion.standard, reduce: reduceMotion), value: controller.errorMessage != nil)
      .animation(ProductMotion.resolve(ProductMotion.standard, reduce: reduceMotion), value: output.isEmpty)
      .task(id: copied) {
        guard copied else { return }
        do { try await Task.sleep(for: .seconds(2)) } catch { return }
        copied = false
      }
    .onDisappear { controller.clearClipboardContext() }
  }
}
