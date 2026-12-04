import AppIntents
import Foundation

struct StartVocaLoomRecording: AppIntent {
  static let title: LocalizedStringResource = "用 VocaLoom 录音"
  static let description = IntentDescription("打开 VocaLoom 开始录音。录音结束后可查看并复制转写。")
  static var openAppWhenRun: Bool { true }

  @MainActor
  func perform() async throws -> some IntentResult {
    try await AppController.shared.startShortcutRecording()
    return .result()
  }
}

struct VocaLoomAppShortcuts: AppShortcutsProvider {
  static var appShortcuts: [AppShortcut] {
    AppShortcut(intent: StartVocaLoomRecording(),
      phrases: ["Record with \(.applicationName)", "用 \(.applicationName) 录音"],
      shortTitle: "开始录音", systemImageName: "mic.fill")
  }
}

enum ShortcutRecordingError: LocalizedError {
  case busy, unavailable

  var errorDescription: String? {
    switch self {
    case .busy: String(localized: "请先结束当前录音或任务。")
    case .unavailable: String(localized: "请先在 VocaLoom 配置云端语音并授权麦克风。")
    }
  }
}
