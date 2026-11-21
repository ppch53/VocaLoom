# VocaLoom for iPhone and iPad

基于 `mac-private` 的独立 Swift 实现。系统快捷指令负责录音和复制，VocaLoom 接收音频后执行本地或云端转写、字面纠错和可选流式润色。最低系统版本 26.0。首次试用请阅读 [快捷指令配置](docs/shortcuts-setup.md) 和 [SideStore 安装](docs/sidestore-auto-refresh.md)。

## 构建和测试

在本目录执行以下命令。需要 Xcode、XcodeGen、Rust 和 Python 3。

```sh
swift test --package-path Packages/VocaLoomCore
cargo test --locked --manifest-path mac-sync/Cargo.toml
cargo clippy --locked --manifest-path mac-sync/Cargo.toml --all-targets -- -D warnings
./scripts/build-sidestore-ipa.sh
```

IPA 默认生成在 `.build-output/VocaLoom.ipa`。Swift/Rust 共享 `fixtures/contracts.json`。可通过 `VOCALOOM_TEST_SPEECH_FILE`、`VOCALOOM_TEST_SPEECH_LANGUAGE`、`VOCALOOM_TEST_SPEECH_WORD` 用本机已安装的识别资源运行音频转写测试。

## R2 词库同步

在移动端“设置 → R2 词库同步”填写端点、桶和凭据，可测试连接或立即同步。云服务和 R2 密钥在 Keychain 中。保存 R2 配置后，回到前台或编辑词库会触发同步。三个 v2 对象分别存词条、纠错、用户风格。每次写入用 ETag 或仅首次创建的条件请求，冲突时重读重合并。使用默认前缀时，首次写 v2 前读取同名 v1 对象；旧前缀保留。自定义 HTTPS 端点必须提供强 ETag、原子条件写和 HTTP 412。冲突副本和永久删除记录保存在同步信封中。内置风格与凭据、历史及音频均不上传到 R2。

Mac 侧运行 `./scripts/install-mac-sync.sh` 生成权限为 0600 的配置，填写后再运行以注册 launchd。也可用 `VOCALOOM_SYNC_CONFIG`、`VOCALOOM_OPENLESS_DIR` 指向测试目录。同步 3 个原生 JSON 前请避免让 OpenLess 内置云同步同时写入同一批文件。同步工具不会更改 Mac 主程序。

- `vocaloom-sync sync` 合并推送，把需要写回 Mac 的差异持久化。launchd 在文件变更及每 15 分钟触发。命令行 `watch` 可独立轮询。
- `push` 读取并合并上传；`pull` 仅读远端并登记本地差异。`test-connection` 检查远端读取能力，首次写入另行检验条件写支持。
- 在 OpenLess 已退出且可保证独占写入的维护窗口运行 `vocaloom-sync apply-pending --exclusive`。工具重读本地和远端，核对文件哈希，备份并原子替换。未取得维护窗口时，移动端新词保留在队列内。
- 旁路状态位于配置文件旁的 `state/<目的地摘要>/`，保存逐项基线、待合入信封和备份。任何无法解析的既有数据都会报错。读取冲突副本后可显式恢复为新的词条。
