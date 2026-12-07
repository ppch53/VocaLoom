import Foundation

/// Explains, in user-facing copy, why the keyboard cannot start direct
/// dictation. Returned strings are localization keys; pass the interface
/// localizer so format messages are assembled in the active language.
public enum KeyboardDictationReadiness {
  public static func failureMessage(configuration: KeyboardDictationConfiguration?,
    publishStatus: KeyboardDictationPublishStatus?,
    readerStatus: KeyboardDictationReaderStatus?,
    intent: KeyboardVoiceIntent, microphoneGranted: Bool,
    localizer: InterfaceLocalizer? = nil
  ) -> String? {
    let text = { (key: String) in localizer?.text(key) ?? key }
    guard let configuration else {
      if let publishStatus, publishStatus.isFailure {
        return localizer?.keyboardDictationPublishFailure(publishStatus.stage.failureLabel)
          ?? "键盘直采配置失败：\(publishStatus.stage.failureLabel)。请在 VocaLoom「设置 → 诊断日志」查看详情。"
      }
      if readerStatus?.configuration == .decodeFailed {
        return text("键盘无法读取直采配置，请在 VocaLoom 中刷新配置。")
      }
      return text("VocaLoom 正在准备键盘直采，请打开 VocaLoom 稍候再试。")
    }
    guard configuration.asr?.isSecure == true else {
      switch configuration.asrUnavailableReason {
      case "noActiveChannel", "missingModel", "missingAPIKey", "missingEndpoint":
        return text("请先在 VocaLoom 中配置语音识别模型。")
      case "pipelineNotTraditional":
        return text("当前为多模态（Omni）模式，键盘直采仅支持传统 ASR + 文字模型，可使用兼容模式。")
      case "streamingOnly", "unsupportedProvider":
        return text("当前语音识别模型暂不支持键盘直采，可使用兼容模式。")
      default:
        return text("语音识别配置无效，请在 VocaLoom 中检查。")
      }
    }
    let llmReady = configuration.llm?.isSecure == true
    if intent.kind == .translation {
      guard llmReady else { return text("翻译需要文字模型，请在 VocaLoom 中配置。") }
    } else if let style = configuration.style(for: intent), style.mode != "raw", !llmReady {
      return text("此风格需要文字模型，请在 VocaLoom 中配置。")
    }
    guard configuration.allows(intent) else { return text("请先在 VocaLoom 中完成设置。") }
    guard microphoneGranted else { return text("请先在 VocaLoom 允许麦克风访问。") }
    return nil
  }
}
