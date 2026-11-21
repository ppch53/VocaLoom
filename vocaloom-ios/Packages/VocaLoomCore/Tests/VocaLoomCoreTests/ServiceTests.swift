import Foundation
import XCTest

@testable import VocaLoomCore

private final class WireFixture: URLProtocol, @unchecked Sendable {
  override class func canInit(with request: URLRequest) -> Bool { true }
  override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
  override func stopLoading() {}
  override func startLoading() {
    let url = request.url!
    let reply: String
    let code: Int
    if request.value(forHTTPHeaderField: "Authorization") != "Bearer test-only" {
      code = 401
      reply = "{}"
    } else if url.path.hasSuffix("/audio/transcriptions") {
      code = 200
      reply = #"{"text":"测试一二三"}"#
    } else if url.path.contains("truncated") {
      code = 200
      reply = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"残缺\"}\n\n"
    } else if url.path.hasSuffix("/responses") {
      code = 200
      reply =
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"完成\"}\n\ndata: {\"type\":\"response.completed\"}\n\n"
    } else {
      code = 200
      reply =
        "data: {\"choices\":[{\"delta\":{\"content\":\"完成\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"
    }
    let response = HTTPURLResponse(
      url: url, statusCode: code, httpVersion: "HTTP/1.1", headerFields: nil)!
    client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
    client?.urlProtocol(self, didLoad: Data(reply.utf8))
    client?.urlProtocolDidFinishLoading(self)
  }
}
final class ServiceTests: XCTestCase {
  func testWireFormatsAndTruncation() async throws {
    let cfg = URLSessionConfiguration.ephemeral
    cfg.protocolClasses = [WireFixture.self]
    let session = URLSession(configuration: cfg)
    defer { session.invalidateAndCancel() }
    var channel = Channel()
    let audio = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString + ".wav")
    try Data("fixture".utf8).write(to: audio)
    defer { try? FileManager.default.removeItem(at: audio) }
    let transcript = try await CloudService.transcribe(
      audio, channel: channel, key: "test-only", hotwords: ["VocaLoom"], session: session)
    XCTAssertEqual(transcript, "测试一二三")
    for kind in [WireFormat.chat, .responses] {
      channel.format = kind
      let result = try await CloudService.polish(
        "声音", prompt: "整理", channel: channel, key: "test-only", translation: false, session: session
      )
      XCTAssertEqual(result, "完成")
    }
    channel.baseURL += "/truncated"
    do {
      _ = try await CloudService.polish(
        "声音", prompt: "整理", channel: channel, key: "test-only", translation: false, session: session
      )
      XCTFail("A partial stream cannot be delivered")
    } catch let error as CoreFailure { XCTAssertNotNil(error.errorDescription) }
  }

  func testInstalledLocalRecognizerWithAudio() async throws {
    let env = ProcessInfo.processInfo.environment
    guard let path = env["VOCALOOM_TEST_SPEECH_FILE"] else { throw XCTSkip("未指定本地口语音频") }
    let language = env["VOCALOOM_TEST_SPEECH_LANGUAGE"] ?? "zh-CN"
    let install = env["VOCALOOM_TEST_INSTALL_SPEECH"] == "1"
    do { try await SpeechFile.prepare(language: language, install: install) } catch {
      if install { throw error }
      throw XCTSkip("本机未安装目标识别资源：\(error.localizedDescription)")
    }
    let result = try await SpeechFile.transcribe(URL(fileURLWithPath: path), language: language)
    XCTAssertFalse(result.trimmed.isEmpty)
    if let expected = env["VOCALOOM_TEST_SPEECH_WORD"] {
      XCTAssertTrue(result.localizedCaseInsensitiveContains(expected), result)
    }
    print("Local ASR fixture:", result)
  }
}
