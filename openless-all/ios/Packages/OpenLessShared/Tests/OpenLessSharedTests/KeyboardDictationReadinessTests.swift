import Foundation
import XCTest
@testable import OpenLessShared

final class KeyboardDictationReadinessTests: XCTestCase {
  private let localizer = InterfaceLocalizer(language: .simplifiedChinese)

  private func channel(format: KeyboardDictationChannel.Format = .whisper) -> KeyboardDictationChannel {
    KeyboardDictationChannel(provider: "test", model: "m",
      endpoint: URL(string: "https://asr.example/v1")!, format: format)
  }

  private func configuration(asr: KeyboardDictationChannel? = nil,
    llm: KeyboardDictationChannel? = nil, activeStyleID: String = "builtin.raw",
    styles: [KeyboardDictationConfiguration.Style] = [Style(id: "builtin.raw", mode: "raw", prompt: "")],
    asrUnavailableReason: String? = nil, llmUnavailableReason: String? = nil
  ) -> KeyboardDictationConfiguration {
    KeyboardDictationConfiguration(revision: UUID(), asr: asr, llm: llm,
      activeStyleID: activeStyleID, styles: styles, dictionary: [],
      sourceLanguage: "zh", asrUnavailableReason: asrUnavailableReason,
      llmUnavailableReason: llmUnavailableReason)
  }

  private typealias Style = KeyboardDictationConfiguration.Style

  private func publish(_ stage: KeyboardDictationPublishStatus.Stage
  ) -> KeyboardDictationPublishStatus {
    KeyboardDictationPublishStatus(stage: stage, updatedAt: Date(), revision: nil,
      detail: nil, asrReady: false, llmReady: false, asrUnavailableReason: nil,
      llmUnavailableReason: nil, credentialLocation: nil, keychainAttempts: [],
      appGroup: nil, provisionedAppGroups: [], provisionedKeychainGroups: [],
      microphoneGranted: true)
  }

  private func message(configuration: KeyboardDictationConfiguration? = nil,
    publishStatus: KeyboardDictationPublishStatus? = nil,
    readerStatus: KeyboardDictationReaderStatus? = nil,
    intent: KeyboardVoiceIntent = KeyboardVoiceIntent(),
    microphoneGranted: Bool = true
  ) -> String? {
    KeyboardDictationReadiness.failureMessage(configuration: configuration,
      publishStatus: publishStatus, readerStatus: readerStatus, intent: intent,
      microphoneGranted: microphoneGranted, localizer: localizer)
  }

  func testMissingConfigurationWithoutStatusAsksToWait() {
    XCTAssertEqual(message(), "VocaLoom 正在准备键盘直采，请打开 VocaLoom 稍候再试。")
    for stage in [KeyboardDictationPublishStatus.Stage.refreshing, .coreUnavailable,
      .sessionActive, .revisionMismatch] {
      XCTAssertEqual(message(publishStatus: publish(stage)),
        "VocaLoom 正在准备键盘直采，请打开 VocaLoom 稍候再试。", "\(stage)")
    }
  }

  func testMissingConfigurationWithFailureUsesPublishFailureFormat() {
    // The test bundle has no Localizable.strings, so the format key renders as
    // itself; production resolves it to the Chinese sentence.
    XCTAssertEqual(message(publishStatus: publish(.snapshotFailed)),
      "interface.keyboardDictation.publishFailure.format")
  }

  func testReaderDecodeFailureHasDedicatedMessage() {
    let reader = KeyboardDictationReaderStatus(configuration: .decodeFailed,
      revision: nil, detail: "corrupt", credentialLocation: nil, credentialError: nil)
    XCTAssertEqual(message(readerStatus: reader),
      "键盘无法读取直采配置，请在 VocaLoom 中刷新配置。")
  }

  func testASRReasonMapping() {
    let cases: [(String, String)] = [
      ("noActiveChannel", "请先在 VocaLoom 中配置语音识别模型。"),
      ("missingModel", "请先在 VocaLoom 中配置语音识别模型。"),
      ("missingAPIKey", "请先在 VocaLoom 中配置语音识别模型。"),
      ("missingEndpoint", "请先在 VocaLoom 中配置语音识别模型。"),
      ("pipelineNotTraditional", "当前为多模态（Omni）模式，键盘直采仅支持传统 ASR + 文字模型，可使用兼容模式。"),
      ("streamingOnly", "当前语音识别模型暂不支持键盘直采，可使用兼容模式。"),
      ("unsupportedProvider", "当前语音识别模型暂不支持键盘直采，可使用兼容模式。"),
      ("invalidEndpoint", "语音识别配置无效，请在 VocaLoom 中检查。"),
      ("invalidCredentials", "语音识别配置无效，请在 VocaLoom 中检查。"),
      ("invalidConfiguration", "语音识别配置无效，请在 VocaLoom 中检查。"),
      ("other", "语音识别配置无效，请在 VocaLoom 中检查。"),
    ]
    for (reason, expected) in cases {
      let config = configuration(asrUnavailableReason: reason)
      XCTAssertEqual(message(configuration: config), expected, reason)
    }
  }

  func testLightStyleWithoutLLM() {
    let config = configuration(asr: channel(), activeStyleID: "builtin.light",
      styles: [Style(id: "builtin.light", mode: "light", prompt: "")],
      llmUnavailableReason: "noActiveChannel")
    XCTAssertEqual(message(configuration: config,
      intent: KeyboardVoiceIntent(stylePackID: "builtin.light")),
      "此风格需要文字模型，请在 VocaLoom 中配置。")
  }

  func testTranslationWithoutLLM() {
    let config = configuration(asr: channel(), llmUnavailableReason: "noActiveChannel")
    let intent = KeyboardVoiceIntent(kind: .translation, targetLanguage: "English")
    XCTAssertEqual(message(configuration: config, intent: intent),
      "翻译需要文字模型，请在 VocaLoom 中配置。")
  }

  func testMicrophoneDeniedStillUsesMicrophoneMessage() {
    XCTAssertEqual(message(configuration: configuration(asr: channel()),
      microphoneGranted: false), "请先在 VocaLoom 允许麦克风访问。")
  }

  func testReadyConfigurationReturnsNil() {
    let config = configuration(asr: channel())
    XCTAssertNil(message(configuration: config))
  }

  func testPresentConfigurationTakesPrecedenceOverStaleFailure() {
    let config = configuration(asr: channel())
    XCTAssertNil(message(configuration: config, publishStatus: publish(.credentialStoreFailed)))
  }
}
