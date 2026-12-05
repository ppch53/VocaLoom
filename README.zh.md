# VocaLoom

[English](README.md) · [下载](https://github.com/ppch53/VocaLoom/releases) · [发版手册](RELEASING.md)

VocaLoom 是面向 Apple Silicon Mac、arm64 Android 手机及 iPhone、iPad 的开源云端听写与文字润色工具。说出草稿，选择风格润色，再将结果写入输入框或复制。

## 主要功能

- **云端模型：** 自行配置服务商。流式语音识别支持 OpenAI `gpt-live-transcribe`、Google Gemini Live、火山引擎／豆包及阿里百炼的 `fun-asr-realtime`、`qwen3-asr-flash-realtime` 等。可选择 ASR＋LLM 或端到端 Omni 音频模型。词典学词使用独立 Decision 模型，支持专用协议和 OpenAI Chat 兼容协议（`openai_chat`）。服务可用性及所需凭据以提供商为准。
- **macOS：** 全局热键听写；可选光标及窗口可见内容上下文；五分钟内的编辑学词；个人词典清理及最多三个回滚快照。支持风格包与市场、划词问答和语音改写、独立翻译、可选端到端加密同步（可配置自定义服务）和 VocaLoom 自更新。
- **Android：** 语音专用输入法，搭配原有打字键盘使用。在无障碍集成支持时，可通过候选栏侧边的波形入口打开听写；已授权的 Shizuku 可免重复调出系统输入法选择器，自动开录可选。支持光标及窗口可见内容上下文、编辑学词、受支持设备上的学词徽章与撤销、可选加密同步，以及通过系统安装器应用签名更新。
- **iPhone 与 iPad：** SwiftUI／UIKit 原生 App 和单页语音键盘，🌐 切换输入法。实验性画中画可让键盘免跳转听写。光标上下文与近期多轮内容限定在同一编辑场景；剪贴板文字由用户在主 App 主动粘贴，经安全过滤后仅保存在内存，不写入键盘 SQLite WAL。切回时可确认或撤销学词建议。iPad 宽屏使用侧边栏，窄屏使用紧凑 Dock。iOS 正式版未开放同步。

## 下载与安装

安装包发布后可在 [GitHub Releases](https://github.com/ppch53/VocaLoom/releases) 下载。iOS / iPadOS 安装包**未签名**，需自行侧载。

| 平台 | 安装包 | 上手步骤 |
| --- | --- | --- |
| macOS · Apple Silicon | VocaLoom `.dmg` | 将 VocaLoom 拖入「应用程序」。已核对来源的未公证包若首次打开被阻止，请在「系统设置 → 隐私与安全性」阅读提示后决定是否允许。授予麦克风权限及跨 App 写入所需的辅助功能权限，再配置云端模型。 |
| Android · arm64 | `VocaLoom_<version>_arm64-v8a.apk` | 允许所选来源安装应用，授予麦克风权限并添加 VocaLoom 语音键盘；需要跨 App 集成时启用无障碍服务。推荐安装、启动 [Shizuku](https://shizuku.rikka.app/) 并授权 VocaLoom，以便在支持的设备上切回。 |
| iOS / iPadOS 18+ · Full | `VocaLoom-full-unsigned.ipa` | 在 [Feather](https://github.com/khcrysalis/Feather) 中使用合适的 P12 证书与描述文件自签。包含 App、键盘、录音 Widget，支持控制中心与实时活动（支持的设备可在灵动岛查看）。订阅源发布后选择 Full 源。 |
| iOS / iPadOS 18+ · SideStore | `VocaLoom-sidestore-unsigned.ipa` | 使用 Apple ID 通过 [SideStore](https://sidestore.io/) 自签。只有 App 与键盘，不含 Widget；通过「快捷指令」打开主 App 录音。 |

iPhone 和 iPad 首次使用时请打开 App、授权麦克风，然后在「设置 → 通用 → 键盘 → 键盘」添加 VocaLoom 并开启「允许完全访问」，用于共享录音状态和结果。只保留一个系统打字键盘和 VocaLoom，可用 🌐 一步往返；键盘连接失败时也可在主 App 录音后点「复制」。

## 从源码构建

**macOS：** 在 Apple Silicon Mac 上准备 Xcode 命令行工具、Rust、Node.js 22 和 Python 3。在仓库根目录执行：

```sh
cd openless-all/app
npm ci
INSTALL=0 bash scripts/build-mac.sh
```

**Android：** 准备带 `aarch64-linux-android` 目标的 Rust、Node.js 22、JDK 17 和含 NDK `26.1.10909125` 的 Android SDK。将 `ANDROID_HOME` 与 `NDK_HOME` 指向安装目录，然后在仓库根目录执行：

```sh
cd openless-all/app
npm ci
npm run tauri:android:init
OPENLESS_ANDROID_TARGETS=aarch64 npm run tauri:android:build:debug
```

**iPhone 与 iPad：** 在 macOS 上准备 Xcode 27.2 和 Rustup。初始化脚本会构建锁定版本的 XcodeGen 并安装 Rust 目标。在仓库根目录执行：

```sh
cd openless-all/ios
bash scripts/bootstrap.sh
bash scripts/build-core.sh simulator
VOCALOOM_IOS_VARIANT=full bash scripts/build.sh simulator Debug unsigned
# 构建不含 Widget 的变体：
VOCALOOM_IOS_VARIANT=sidestore bash scripts/build.sh simulator Debug unsigned
```

根目录 `vocaloom-ios/` 是归档的旧快捷指令版，不是当前语音键盘。签名、更新清单和设备安装包见[发版手册](RELEASING.md)。

## 致谢与许可证

VocaLoom 基于 [Open-Less/openless](https://github.com/Open-Less/openless) 分支开发，感谢原作者与贡献者。项目沿用上游的听写核心，并对平台集成、云模型支持、界面和分发做了大量裁剪与改造。保留上游提交历史与 [AGPL-3.0-only 许可证](LICENSE)。
