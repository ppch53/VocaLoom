import Foundation
import UniformTypeIdentifiers

public enum WireFormat: String, Codable, Sendable, CaseIterable {
  case transcription, responses, chat
}
public struct Channel: Identifiable, Codable, Equatable, Sendable {
  public var id = UUID().uuidString
  public var name = ""
  public var baseURL = "https://api.openai.com/v1"
  public var model = "whisper-1"
  public var format: WireFormat = .transcription
  public var timeout = 45.0
  public var reasoningEffort = ""
  public var acceptsHotwords = true
  public init() {}
  public func endpoint(_ suffix: String) throws -> URL {
    guard let u = URL(string: baseURL.trimmed), u.scheme == "https", u.host != nil,
      u.user == nil, u.password == nil, u.query == nil, u.fragment == nil
    else {
      throw CoreFailure("服务地址需要是完整的 HTTPS API 根路径")
    }
    return u.appendingPathComponent(suffix)
  }
}
public enum CloudService {
  private static func request(_ channel: Channel, key: String, path: String) throws -> URLRequest {
    var req = URLRequest(url: try channel.endpoint(path))
    req.timeoutInterval = max(1, min(channel.timeout, 300))
    if !key.isEmpty { req.setValue("Bearer " + key, forHTTPHeaderField: "Authorization") }
    return req
  }
  private static func check(_ response: URLResponse) throws {
    guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
      throw CoreFailure("服务请求失败（HTTP \((response as? HTTPURLResponse)?.statusCode ?? 0)）")
    }
  }

  public static func test(_ channel: Channel, key: String) async throws {
    let req = try request(channel, key: key, path: "models")
    let (_, response) = try await URLSession.shared.data(for: req)
    try check(response)
  }

  public static func transcribe(
    _ url: URL, channel: Channel, key: String, hotwords: [String], session: URLSession = .shared
  ) async throws -> String {
    var req = try request(channel, key: key, path: "audio/transcriptions")
    let boundary = UUID().uuidString
    req.httpMethod = "POST"
    req.setValue("multipart/form-data; boundary=" + boundary, forHTTPHeaderField: "Content-Type")
    var body = Data()
    func add(_ value: String) { body.append(contentsOf: value.utf8) }
    func field(_ name: String, _ value: String) {
      add("--\(boundary)\r\nContent-Disposition: form-data; name=\"\(name)\"\r\n\r\n\(value)\r\n")
    }
    field("model", channel.model)
    if channel.acceptsHotwords && !hotwords.isEmpty {
      field("prompt", hotwords.prefix(80).joined(separator: "、"))
    }
    let ext = url.pathExtension.lowercased()
    let mime = UTType(filenameExtension: ext)?.preferredMIMEType ?? "application/octet-stream"
    add(
      "--\(boundary)\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.\(ext)\"\r\nContent-Type: \(mime)\r\n\r\n"
    )
    body.append(try Data(contentsOf: url, options: .mappedIfSafe))
    add("\r\n--\(boundary)--\r\n")
    let (data, response) = try await session.upload(for: req, from: body)
    try check(response)
    struct Reply: Decodable { let text: String }
    return try JSONDecoder().decode(Reply.self, from: data).text.trimmed
  }

  public static func polish(
    _ input: String, prompt: String, channel: Channel, key: String, translation: Bool,
    session: URLSession = .shared
  ) async throws -> String {
    let responses = channel.format == .responses
    var req = try request(channel, key: key, path: responses ? "responses" : "chat/completions")
    req.httpMethod = "POST"
    req.setValue("application/json", forHTTPHeaderField: "Content-Type")
    req.setValue("text/event-stream", forHTTPHeaderField: "Accept")
    var payload: [String: Any] = ["stream": true, "model": channel.model]
    if responses {
      payload["instructions"] = prompt
      payload["input"] = input
      if !channel.reasoningEffort.isEmpty {
        payload["reasoning"] = ["effort": channel.reasoningEffort]
      }
    } else {
      payload["messages"] = [
        ["role": "system", "content": prompt], ["role": "user", "content": input],
      ]
    }
    req.httpBody = try JSONSerialization.data(withJSONObject: payload)
    let (bytes, response) = try await session.bytes(for: req)
    defer { bytes.task.cancel() }
    try check(response)
    var guardrail = OutputGuard(input, translation: translation)
    var output = ""
    var complete = false
    let deadline = Date().addingTimeInterval(req.timeoutInterval)
    for try await line in bytes.lines {
      try Task.checkCancellation()
      guard Date() < deadline else { throw CoreFailure("润色超时") }
      guard line.hasPrefix("data:") else { continue }
      let data = String(line.dropFirst(5)).trimmed
      if data == "[DONE]" {
        if !responses { break }
        continue
      }
      guard let event = try JSONSerialization.jsonObject(with: Data(data.utf8)) as? [String: Any],
        event["error"] == nil
      else { throw CoreFailure("流式响应错误") }
      var delta: String?
      if responses {
        switch event["type"] as? String {
        case "response.output_text.delta": delta = event["delta"] as? String
        case "response.completed": complete = true
        case "response.incomplete", "response.failed", "error": throw CoreFailure("润色未完成")
        default: break
        }
      } else if let choice = (event["choices"] as? [[String: Any]])?.first {
        delta = (choice["delta"] as? [String: Any])?["content"] as? String
        if let reason = choice["finish_reason"] as? String {
          guard reason == "stop" else { throw CoreFailure("润色响应截断") }
          complete = true
        }
      }
      if let delta {
        try guardrail.accept(delta)
        output += delta
      }
      if complete { break }
    }
    guard complete, !output.trimmed.isEmpty else { throw CoreFailure("润色未返回完整文本") }
    return output.trimmed
  }
}
