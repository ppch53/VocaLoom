import Speech
import SwiftUI
import UIKit
import VocaLoomCore

@main struct VocaLoomApp: App {
  var body: some Scene { WindowGroup { RootView() } }
}

enum SectionTab: String, CaseIterable, Identifiable {
  case history = "听写"
  case dictionary = "词库"
  case settings = "设置"
  var id: Self { self }
  var symbol: String {
    switch self {
    case .history: "waveform"
    case .dictionary: "text.book.closed"
    case .settings: "gearshape"
    }
  }
}
struct RootView: View {
  @Environment(\.horizontalSizeClass) var size
  @Environment(\.scenePhase) var phase
  @State private var selection: SectionTab? = .history
  @State private var library = Library.shared
  @ViewBuilder func content(_ page: SectionTab) -> some View {
    switch page {
    case .history: HistoryView()
    case .dictionary: RecordsView()
    case .settings: SettingsView()
    }
  }
  var body: some View {
    Group {
      if size == .regular {
        NavigationSplitView {
          List(SectionTab.allCases, selection: $selection) { tab in
            Label(tab.rawValue, systemImage: tab.symbol).tag(tab)
          }
          .navigationTitle("VocaLoom")
        } detail: {
          NavigationStack { content(selection ?? .history) }
        }
      } else {
        TabView {
          ForEach(SectionTab.allCases) { tab in
            NavigationStack { content(tab) }.tabItem {
              Label(tab.rawValue, systemImage: tab.symbol)
            }
          }
        }
      }
    }
    .environment(library)
    .onChange(of: phase, initial: true) { _, value in
      if value == .active { MobileSync.shared.scheduleIfConfigured() }
    }
    .alert(
      "VocaLoom",
      isPresented: Binding(
        get: { !library.message.isEmpty }, set: { if !$0 { library.message = "" } })
    ) {
      Button("好") { library.message = "" }
    } message: {
      Text(library.message)
    }
  }
}

struct HistoryView: View {
  @Environment(Library.self) private var library
  @State private var sync = MobileSync.shared
  var body: some View {
    List {
      if !sync.failure.isEmpty {
        Section {
          Button {
            Task { await sync.sync() }
          } label: {
            Label("词库同步失败，轻点重试：" + sync.failure, systemImage: "exclamationmark.icloud")
          }.disabled(sync.busy)
        }
      }
      if library.sessions.isEmpty {
        Section("第一次听写") {
          Text("在设置中准备中文语音资源。打开快捷指令，把“录制音频”的结果交给“处理听写录音”，再添加“拷贝至剪贴板”。")
        }
      }
      ForEach(library.sessions) { row in
        NavigationLink {
          HistoryDetail(id: row.id)
        } label: {
          SessionRow(row: row, running: library.running.contains(row.id))
        }
      }.onDelete { offsets in
        for row in offsets.map({ library.sessions[$0] }) {
          guard !library.running.contains(row.id) else {
            library.message = "这条录音正在处理中"
            continue
          }
          do { try library.discard(row) } catch { library.message = error.localizedDescription }
        }
      }
    }.navigationTitle("听写")
  }
}
struct SessionRow: View {
  let row: Session
  let running: Bool
  var body: some View {
    VStack(alignment: .leading, spacing: 6) {
      if running {
        HStack {
          ProgressView()
          Text("正在处理…")
        }
      } else if row.finished == nil {
        Text(row.note.isEmpty ? "待处理录音" : "未完成：" + row.note).lineLimit(2)
      } else {
        Text(row.result).lineLimit(2)
        if !row.note.isEmpty {
          Text(row.note).font(.caption).foregroundStyle(.orange).lineLimit(1)
        }
      }
      Text(row.created.formatted()).font(.caption).foregroundStyle(.secondary)
    }
  }
}
struct HistoryDetail: View {
  let id: UUID
  @Environment(Library.self) private var library
  @Environment(\.dismiss) private var dismiss
  @State private var edit: CollectionName?
  func process(_ row: Session, renewASR: Bool = false) {
    Task {
      do { _ = try await Dictation.run(row, renewASR: renewASR) } catch {
        library.message = error.localizedDescription
      }
    }
  }
  var body: some View {
    if let row = library.sessions.first(where: { $0.id == id }) {
      let running = library.running.contains(id)
      Form {
        if running {
          Section {
            HStack {
              ProgressView()
              Text("正在处理…")
            }
          }
        }
        if !row.result.isEmpty {
          Section("结果") {
            Text(row.result).textSelection(.enabled)
            Button("复制结果") { UIPasteboard.general.string = row.result }
          }
        }
        if !row.raw.isEmpty { Section("原始转写") { Text(row.raw).textSelection(.enabled) } }
        if !row.note.isEmpty { Section { Text(row.note) } }
        if !row.context.isEmpty {
          Section("当时的屏幕上下文") { Text(row.context).textSelection(.enabled) }
        }
        Section {
          Button(row.finished == nil ? "重试" : "按当前风格重新润色") { process(row) }.disabled(running)
          if !row.raw.isEmpty {
            Button("按当前设置重新识别") { process(row, renewASR: true) }.disabled(running)
          }
          Button("加入词库") { edit = .dictionary }
          Button("创建纠错规则") { edit = .corrections }
          ShareLink("导出录音", item: library.folder(row.id).appending(path: row.audio))
        }
        Section {
          Button("删除这条听写", role: .destructive) {
            do {
              try library.discard(row)
              dismiss()
            } catch { library.message = error.localizedDescription }
          }.disabled(running)
        }
      }.navigationTitle("听写详情").sheet(item: $edit) { kind in
        RecordEditor(kind: kind, existing: nil, seed: row.raw)
      }
    }
  }
}

struct RecordsView: View {
  @Environment(Library.self) private var library
  @State private var kind = CollectionName.dictionary
  @State private var editing: Record?
  @State private var adding = false
  var body: some View {
    List {
      Picker("分类", selection: $kind) {
        ForEach(CollectionName.allCases) { k in Text(k.title).tag(k) }
      }.pickerStyle(.segmented)
      if kind == .styles { Label("本地无损整理 · 内置", systemImage: "text.quote") }
      ForEach(library.rows[kind] ?? []) { row in
        Button {
          editing = row
        } label: {
          VStack(alignment: .leading) {
            Text(row.text(kind == .styles ? "name" : kind == .corrections ? "pattern" : "phrase"))
            if kind == .corrections { Text(row.text("replacement")).font(.caption) }
          }.foregroundStyle(row.enabled ? Color.primary : Color.secondary)
        }
      }.onDelete { offsets in
        var items = library.rows[kind] ?? []
        items.remove(atOffsets: offsets)
        do { try library.replace(items, in: kind) } catch {
          library.message = error.localizedDescription
        }
      }
    }.navigationTitle("词库与风格").toolbar {
      Button("添加", systemImage: "plus") { adding = true }
    }.sheet(isPresented: $adding) { RecordEditor(kind: kind, existing: nil) }
      .sheet(item: $editing) { RecordEditor(kind: kind, existing: $0) }
  }
}
struct RecordEditor: View {
  let kind: CollectionName
  let existing: Record?
  @Environment(Library.self) var library
  @Environment(\.dismiss) var dismiss
  @State var first: String
  @State var second: String
  @State var enabled: Bool
  init(kind: CollectionName, existing: Record?, seed: String = "") {
    self.kind = kind
    self.existing = existing
    _first = State(
      initialValue: existing?.text(
        kind == .dictionary ? "phrase" : kind == .corrections ? "pattern" : "name") ?? seed)
    _second = State(
      initialValue: existing?.text(
        kind == .dictionary ? "note" : kind == .corrections ? "replacement" : "prompt") ?? "")
    _enabled = State(initialValue: existing?.enabled ?? true)
  }
  var body: some View {
    NavigationStack {
      Form {
        TextField(kind == .corrections ? "匹配文字" : "名称或词条", text: $first)
        TextField(
          kind == .styles ? "系统提示词" : kind == .corrections ? "替换为" : "备注", text: $second,
          axis: .vertical)
        Toggle("启用", isOn: $enabled)
      }.navigationTitle(kind.title).toolbar {
        Button("取消") { dismiss() }
        Button("保存") {
          var row = existing ?? Record.new([:])
          row.fields["enabled"] = .bool(enabled)
          switch kind {
          case .dictionary:
            row.fields["phrase"] = .string(first.trimmed)
            row.fields["note"] = .string(second)
          case .corrections:
            row.fields["pattern"] = .string(first.trimmed)
            row.fields["replacement"] = .string(second)
            if existing == nil { row.fields["source"] = .string("manual") }
          case .styles:
            row.fields["name"] = .string(first.trimmed)
            row.fields["prompt"] = .string(second)
            row.fields["kind"] = .string("imported")
            row.fields["updatedAt"] = .string(Date().ISO8601Format())
            if existing == nil { row.fields["baseMode"] = .string("light") }
          }
          var items = library.rows[kind] ?? []
          if let i = items.firstIndex(where: { $0.id == row.id }) {
            items[i] = row
          } else {
            items.insert(row, at: 0)
          }
          do {
            try library.replace(items, in: kind)
            dismiss()
          } catch { library.message = error.localizedDescription }
        }.disabled(first.trimmed.isEmpty || (kind == .styles && second.trimmed.isEmpty))
      }
    }
  }
}
