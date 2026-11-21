import AVFoundation
import Foundation
import Speech

public enum SpeechFile {
  private static func module(for language: String) async throws -> any SpeechModule {
    let requested = Locale(identifier: language)
    if SpeechTranscriber.isAvailable,
      let locale = await SpeechTranscriber.supportedLocale(equivalentTo: requested)
    {
      return SpeechTranscriber(locale: locale, preset: .transcription)
    }
    if let locale = await DictationTranscriber.supportedLocale(equivalentTo: requested) {
      return DictationTranscriber(locale: locale, preset: .longDictation)
    }
    throw CoreFailure("当前设备缺少此语言的本地识别支持")
  }

  public static func prepare(language: String, install: Bool) async throws {
    let module = try await module(for: language)
    if await AssetInventory.status(forModules: [module]) == .installed { return }
    if install,
      let installation = try await AssetInventory.assetInstallationRequest(supporting: [module])
    {
      try await installation.downloadAndInstall()
    }
    guard await AssetInventory.status(forModules: [module]) == .installed else {
      throw CoreFailure("请先在设置中安装离线语言资源")
    }
  }

  public static func transcribe(_ url: URL, language: String) async throws -> String {
    let module = try await module(for: language)
    guard await AssetInventory.status(forModules: [module]) == .installed else {
      throw CoreFailure("离线语音资源尚未安装")
    }
    let analyzer = SpeechAnalyzer(modules: [module])
    let file = try AVAudioFile(forReading: url)
    let collector = Task {
      var text = ""
      if let speech = module as? SpeechTranscriber {
        for try await result in speech.results where result.isFinal {
          text += String(result.text.characters)
        }
      } else if let speech = module as? DictationTranscriber {
        for try await result in speech.results where result.isFinal {
          text += String(result.text.characters)
        }
      }
      return text.trimmed
    }
    return try await withTaskCancellationHandler {
      do {
        try await analyzer.start(inputAudioFile: file, finishAfterFile: true)
        return try await collector.value
      } catch {
        collector.cancel()
        await analyzer.cancelAndFinishNow()
        throw error
      }
    } onCancel: {
      collector.cancel()
      Task { await analyzer.cancelAndFinishNow() }
    }
  }

  /// Only discard digital silence. Quiet speech stays recoverable even if ASR fails.
  public static func containsSignal(_ url: URL) throws -> Bool {
    let file = try AVAudioFile(forReading: url, commonFormat: .pcmFormatFloat32, interleaved: false)
    guard let buffer = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: 8192)
    else {
      throw CoreFailure("无法解码音频")
    }
    while file.framePosition < file.length {
      try Task.checkCancellation()
      try file.read(into: buffer)
      guard buffer.frameLength > 0, let channels = buffer.floatChannelData else { break }
      for channel in 0..<Int(buffer.format.channelCount) {
        if UnsafeBufferPointer(start: channels[channel], count: Int(buffer.frameLength)).contains(
          where: { abs($0) > 0.00001 })
        {
          return true
        }
      }
    }
    return false
  }
}
