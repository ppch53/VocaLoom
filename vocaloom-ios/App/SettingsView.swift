import Speech
import SwiftUI
import VocaLoomCore

struct SettingsView: View {
  @Environment(Library.self) var library
  @State private var busy = false
  @State private var editing: Channel?
  @State private var sync = MobileSync.shared
  func option<T>(_ key: WritableKeyPath<Options, T>) -> Binding<T> {
    Binding(
      get: { library.options[keyPath: key] },
      set: { value in
        var next = library.options
        next[keyPath: key] = value
        do { try library.setOptions(next) } catch { library.message = error.localizedDescription }
      })
  }
  var body: some View {
    Form {
      Section("语音与润色") {
        Picker("语音识别", selection: option(\.asr)) {
          Text("Apple 本地识别").tag("")
          ForEach(library.options.channels.filter { $0.format == .transcription }) {
            Text($0.name).tag($0.id)
          }
        }
        Picker("润色", selection: option(\.llm)) {
          Text("原文直出").tag("")
          ForEach(library.options.channels.filter { $0.format != .transcription }) {
            Text($0.name).tag($0.id)
          }
        }
        Picker("风格", selection: option(\.style)) {
          Text("本地无损整理").tag("")
          ForEach((library.rows[.styles] ?? []).filter(\.enabled)) {
            Text($0.text("name")).tag($0.id)
          }
        }
        Toggle("云端失败时改用离线识别", isOn: option(\.offlineFallback))
        TextField("离线语言，如 zh-CN", text: option(\.language)).textInputAutocapitalization(.never)
        Button(busy ? "正在准备语言资源…" : "检查并安装离线语言资源") {
          busy = true
          Task {
            defer { busy = false }
            do {
              try await SpeechFile.prepare(language: library.options.language, install: true)
              library.message = "离线语言资源已就绪"
            } catch { library.message = error.localizedDescription }
          }
        }.disabled(busy)
      }
      Section("服务渠道") {
        ForEach(library.options.channels) { channel in Button(channel.name) { editing = channel } }
        Button("添加渠道", systemImage: "plus") { editing = Channel() }
      }
      Section {
        Toggle("使用屏幕上下文", isOn: option(\.context))
        Toggle("裁掉屏幕键盘区域", isOn: option(\.trimKeyboard))
      } footer: {
        Text("启用云端润色时，识别出的屏幕文字会发送至所选渠道。请在快捷指令截图前过滤敏感应用，使用外接键盘时可关闭底部裁剪。")
      }
      Section {
        NavigationLink {
          SyncSettingsView()
        } label: {
          LabeledContent("R2 词库同步") {
            if !sync.failure.isEmpty { Text("同步失败").foregroundStyle(.orange) }
          }
        }
      }
    }.navigationTitle("设置").sheet(item: $editing) { ChannelEditor(channel: $0) }
  }
}
struct ChannelEditor: View {
  @State var channel: Channel
  @State var key = ""
  @State var testing = false
  @Environment(Library.self) var library
  @Environment(\.dismiss) var dismiss
  var body: some View {
    NavigationStack {
      Form {
        TextField("渠道名称", text: $channel.name)
        Picker("协议", selection: $channel.format) {
          Text("音频转写").tag(WireFormat.transcription)
          Text("Responses").tag(WireFormat.responses)
          Text("Chat Completions").tag(WireFormat.chat)
        }
        TextField("API 根路径（含 /v1）", text: $channel.baseURL).textInputAutocapitalization(.never)
          .autocorrectionDisabled()
        TextField("模型 ID", text: $channel.model).textInputAutocapitalization(.never)
          .autocorrectionDisabled()
        SecureField("API Key", text: $key).textInputAutocapitalization(.never)
        if channel.format == .responses { TextField("推理强度（选填）", text: $channel.reasoningEffort) }
        if channel.format == .transcription {
          Toggle("支持热词 prompt", isOn: $channel.acceptsHotwords)
        }
        Stepper("超时 \(Int(channel.timeout)) 秒", value: $channel.timeout, in: 5...300, step: 5)
        Menu("套用转写预设") {
          Button("OpenAI Whisper") {
            preset("OpenAI Whisper", "https://api.openai.com/v1", "whisper-1", true)
          }
          Button("Groq Whisper") {
            preset("Groq Whisper", "https://api.groq.com/openai/v1", "whisper-large-v3", true)
          }
          Button("SiliconFlow SenseVoice") {
            preset(
              "SiliconFlow SenseVoice", "https://api.siliconflow.cn/v1",
              "FunAudioLLM/SenseVoiceSmall", false)
          }
        }
        Button(testing ? "检测中…" : "测试模型列表接口") {
          testing = true
          Task {
            defer { testing = false }
            do {
              try await CloudService.test(channel, key: key)
              library.message = "已连通模型列表接口"
            } catch { library.message = error.localizedDescription }
          }
        }.disabled(testing)
        if library.options.channels.contains(where: { $0.id == channel.id }) {
          Button("删除渠道", role: .destructive) {
            var next = library.options
            next.channels.removeAll { $0.id == channel.id }
            if next.asr == channel.id { next.asr = "" }
            if next.llm == channel.id { next.llm = "" }
            do {
              try library.setOptions(next)
              try Vault.set("", channel.id)
              dismiss()
            } catch { library.message = error.localizedDescription }
          }
        }
      }.navigationTitle("渠道").task {
        do { key = try Vault.read(channel.id) } catch {
          library.message = error.localizedDescription
        }
      }.toolbar {
        Button("取消") { dismiss() }
        Button("保存") {
          do {
            _ = try channel.endpoint("models")
            var next = library.options
            if let i = next.channels.firstIndex(where: { $0.id == channel.id }) {
              next.channels[i] = channel
            } else {
              next.channels.append(channel)
            }
            if next.asr == channel.id, channel.format != .transcription { next.asr = "" }
            if next.llm == channel.id, channel.format == .transcription { next.llm = "" }
            try Vault.set(key, channel.id)
            try library.setOptions(next)
            dismiss()
          } catch { library.message = error.localizedDescription }
        }.disabled(channel.name.trimmed.isEmpty || channel.model.trimmed.isEmpty)
      }
    }
  }
  func preset(_ name: String, _ base: String, _ model: String, _ hotwords: Bool) {
    channel.name = name
    channel.baseURL = base
    channel.model = model
    channel.format = .transcription
    channel.acceptsHotwords = hotwords
  }
}
