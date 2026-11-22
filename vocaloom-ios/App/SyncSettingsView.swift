import CryptoKit
import Foundation
import SwiftUI
import VocaLoomCore

@MainActor @Observable final class MobileSync {
  static let shared = MobileSync()
  var busy = false
  var status = ""
  /// Reason the latest sync run failed; empty after a successful run.
  var failure = ""
  var savedConflicts: [CollectionName: [Record]] = [:]
  private var scheduled: Task<Void, Never>?
  func scheduleIfConfigured() {
    guard !busy,
      FileManager.default.fileExists(
        atPath: Library.shared.root.appending(path: "r2-account.json").path)
    else { return }
    scheduled?.cancel()
    scheduled = Task {
      do { try await Task.sleep(for: .seconds(3)) } catch { return }
      await sync()
    }
  }
  struct Account: Codable {
    var config = TransportConfig()
    var device = UUID().uuidString.lowercased()
  }
  func sync() async {
    guard !busy else { return }
    busy = true
    defer { busy = false }
    let library = Library.shared
    do {
      try library.ready()
      let account = try library.read("r2-account.json", default: Account())
      let config = account.config
      let secret = try Vault.read("sync.secret")
      let client = ObjectClient(config: config, secret: secret)
      // Bases are private to this destination, including the object prefix.
      let dest = try config.url("dictionary.json").absoluteString
      let hash = SHA256.hash(data: Data(dest.utf8)).map { String(format: "%02x", $0) }.joined()
      var count = 0
      for kind in CollectionName.allCases {
        let object = kind.rawValue + ".json"
        let path = "base-" + hash + "-" + object
        var base = try library.read(path, default: Envelope())
        var applied = false
        for attempt in 0..<5 {
          let remote: Envelope
          let tag: String?
          switch try await client.get(object) {
          case .absent:
            guard !FileManager.default.fileExists(atPath: library.root.appending(path: path).path)
            else { throw CoreFailure("已同步的远端对象消失，请检查或恢复 " + object) }
            remote = try await client.legacySeed(object)
            tag = nil
          case .found(let e, let t):
            remote = e
            tag = t
          }
          if kind == .styles,
            remote.items.contains(where: {
              $0.text("kind") == "builtin" || $0.id.hasPrefix("builtin.")
            })
          {
            throw CoreFailure("远端包含保留的内置风格，已暂停风格同步")
          }
          let local = library.rows[kind] ?? []
          let next = try Envelope.merge(
            base: base, local: local, remote: remote, device: account.device,
            dictionary: kind == .dictionary)
          if next != remote || tag == nil {
            guard try await client.put(next, object: object, etag: tag) else {
              try await Task.sleep(for: .milliseconds(100 * (attempt + 1)))
              continue
            }
          }
          // Persist the acknowledged local projection before reconciling newer edits.
          base = next
          base.items = local
          try library.save(base, to: library.root.appending(path: path))
          if (library.rows[kind] ?? []) != local { continue }
          if local != next.items { try library.replace(next.items, in: kind) }
          try library.save(next, to: library.root.appending(path: path))
          savedConflicts[kind] = next.conflicts.keys.sorted().flatMap { next.conflicts[$0] ?? [] }
          count += savedConflicts[kind]?.count ?? 0
          applied = true
          break
        }
        guard applied else { throw CoreFailure("检测到持续并发修改，请稍后重试") }
      }
      status = "同步完成 · 可恢复冲突版本 \(count)"
      failure = ""
    } catch {
      status = error.localizedDescription
      failure = status
    }
  }
}
struct SyncSettingsView: View {
  @Environment(Library.self) var library
  @State var account = MobileSync.Account()
  @State var secret = ""
  @State var syncer = MobileSync.shared
  @State var loaded = false
  var body: some View {
    Form {
      Section("存储") {
        Toggle("直连 Cloudflare R2", isOn: $account.config.direct)
        TextField("HTTPS 端点", text: $account.config.endpoint)
        if account.config.direct {
          TextField("桶名", text: $account.config.bucket)
          TextField("Access Key ID", text: $account.config.accessKey)
        }
        TextField("对象前缀", text: $account.config.prefix)
        SecureField(account.config.direct ? "Secret Access Key" : "Bearer Token", text: $secret)
      }.textInputAutocapitalization(.never).autocorrectionDisabled()
      Button("保存配置") {
        do {
          try save()
          syncer.status = "已保存"
        } catch { syncer.status = error.localizedDescription }
      }
      Button("测试连接") {
        Task {
          do {
            try save()
            _ = try await ObjectClient(config: account.config, secret: secret).get(
              "dictionary.json")
            syncer.status = "连接成功"
          } catch { syncer.status = error.localizedDescription }
        }
      }
      Button(syncer.busy ? "正在同步…" : "立即同步") {
        Task {
          do {
            try save()
            await syncer.sync()
          } catch { syncer.status = error.localizedDescription }
        }
      }
      if !syncer.status.isEmpty { Text(syncer.status) }
      ForEach(CollectionName.allCases) { kind in
        if let versions = syncer.savedConflicts[kind], !versions.isEmpty {
          Section(kind.title + "的冲突版本") {
            ForEach(Array(versions.enumerated()), id: \.offset) { _, version in
              NavigationLink {
                Form {
                  Text(
                    String(decoding: (try? JSONEncoder().encode(version)) ?? Data(), as: UTF8.self)
                  ).textSelection(.enabled)
                  Button("恢复此版本") {
                    do {
                      var rows = library.rows[kind] ?? []
                      if let i = rows.firstIndex(where: { $0.id == version.id }) {
                        rows[i] = version
                      } else {
                        var restored = version
                        restored.fields["id"] = .string(UUID().uuidString.lowercased())
                        restored.fields["createdAt"] = .string(Date().ISO8601Format())
                        rows.insert(restored, at: 0)
                      }
                      try library.replace(rows, in: kind)
                      syncer.status = "已恢复到本机"
                    } catch { syncer.status = error.localizedDescription }
                  }
                }.navigationTitle("冲突版本")
              } label: {
                Text(
                  version.text(
                    kind == .dictionary ? "phrase" : kind == .corrections ? "pattern" : "name"))
              }
            }
          }
        }
      }
    }.disabled(!loaded || syncer.busy).navigationTitle("R2 同步").task {
      do {
        account = try library.read("r2-account.json", default: MobileSync.Account())
        secret = try Vault.read("sync.secret")
        loaded = true
      } catch { syncer.status = error.localizedDescription }
    }
  }
  func save() throws {
    _ = try account.config.url("dictionary.json")
    try Vault.set(secret, "sync.secret")
    try library.save(account, to: library.root.appending(path: "r2-account.json"))
  }
}
