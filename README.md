# VocaLoom

[简体中文](README.zh.md) · [Releases](https://github.com/ppch53/VocaLoom/releases) · [Release guide](RELEASING.md)

VocaLoom is an open-source cloud dictation and text-polishing tool for Apple Silicon Macs, arm64 Android phones, and iPhone and iPad. Speak a draft, polish it in the style you prefer, and insert or copy the result.

## What it does

- **Cloud models:** Connect your own provider. Streaming speech adapters include OpenAI `gpt-live-transcribe`, Google Gemini Live, Volcengine/Doubao, and Alibaba Cloud Model Studio's `fun-asr-realtime` and `qwen3-asr-flash-realtime`. Configure speech recognition plus an LLM for polishing, or use an Omni audio model. Dictionary learning uses a separate Decision model, with dedicated Decision protocols or an OpenAI Chat-compatible endpoint (`openai_chat`). Provider availability and credentials vary.
- **macOS:** Global dictation hotkey; opt-in cursor and visible-window context; learning from edits within a five-minute window; dictionary cleanup with up to three rollback snapshots. Includes style packs and a marketplace, selected-text Q&A and voice rewriting, translation, optional end-to-end encrypted sync with a custom server option, and VocaLoom updates.
- **Android:** A voice-only input method alongside your existing typing keyboard. Where accessibility integration supports it, an edge waveform shortcut opens dictation. Authorized Shizuku enables switching without repeatedly opening the system input picker; auto-record is optional. Includes cursor and visible-window context, learning from edits, a learned-word badge with undo on supported devices, optional encrypted sync, and signed in-app updates through Android's installer.
- **iPhone and iPad:** A native SwiftUI/UIKit app and single-page voice keyboard. The globe key switches input methods; experimental Picture in Picture can keep keyboard dictation available without switching apps. Opt-in cursor context and recent turns are scoped to the same editing scene; clipboard context is explicitly pasted in the app, filtered, held in memory, and never written to the keyboard's SQLite WAL. Return-to-edit suggestions offer confirmation or undo. On iPad, wide windows use a sidebar and narrow windows use a compact dock. Production sync is disabled on iOS.

## Download and set up

Choose a package from [GitHub Releases](https://github.com/ppch53/VocaLoom/releases) when available. Apple mobile builds are **unsigned** and require sideloading.

| Platform | Package | First steps |
| --- | --- | --- |
| macOS · Apple Silicon | VocaLoom `.dmg` | Drag VocaLoom into Applications. If a verified, non-notarized build is blocked on first launch, review the warning in System Settings → Privacy & Security before allowing it. Grant microphone access and Accessibility for cross-app insertion, then configure a cloud model. |
| Android · arm64 | `VocaLoom_<version>_arm64-v8a.apk` | Allow installation from the chosen source, grant microphone permission, and add the VocaLoom voice keyboard. Enable its Accessibility service for cross-app integration. For supported switching, install and start [Shizuku](https://shizuku.rikka.app/), then authorize VocaLoom. |
| iOS / iPadOS 18+ · Full | `VocaLoom-full-unsigned.ipa` | Self-sign in [Feather](https://github.com/khcrysalis/Feather) with a suitable P12 certificate and provisioning profiles. Full includes the app, keyboard, and recording widget for Control Center and Live Activities (including Dynamic Island on supported hardware). Use the Full subscription source once published. |
| iOS / iPadOS 18+ · SideStore | `VocaLoom-sidestore-unsigned.ipa` | Use [SideStore](https://sidestore.io/) with your Apple ID. This variant includes only the app and keyboard; use its Shortcuts action for app recording instead of Control Center. |

On iPhone and iPad, open the app, allow microphone access, and add VocaLoom under Settings → General → Keyboard → Keyboards. Allow Full Access so the keyboard can exchange recording state and results with the app. Keep one system typing keyboard and VocaLoom for one-tap switching; if keyboard integration is unavailable, record in the app and tap Copy.

## Build from source

**macOS:** On Apple Silicon, use Xcode command-line tools, Rust, Node.js 22, and Python 3. From the repository root:

```sh
cd openless-all/app
npm ci
INSTALL=0 bash scripts/build-mac.sh
```

**Android:** Use Rust with the `aarch64-linux-android` target, Node.js 22, JDK 17, and an Android SDK with NDK `26.1.10909125`. Set `ANDROID_HOME` and `NDK_HOME` to their install paths, then run from the repository root:

```sh
cd openless-all/app
npm ci
npm run tauri:android:init
OPENLESS_ANDROID_TARGETS=aarch64 npm run tauri:android:build:debug
```

**iPhone and iPad:** Use macOS with Xcode 27.2 and Rustup. The bootstrap script builds the pinned XcodeGen and installs the Rust targets. Run from the repository root:

```sh
cd openless-all/ios
bash scripts/bootstrap.sh
bash scripts/build-core.sh simulator
VOCALOOM_IOS_VARIANT=full bash scripts/build.sh simulator Debug unsigned
# For the two-target variant:
VOCALOOM_IOS_VARIANT=sidestore bash scripts/build.sh simulator Debug unsigned
```

The root `vocaloom-ios/` directory is the archived Shortcuts-era app, not the current voice keyboard. See the [release guide](RELEASING.md) for signing, updater manifests, and device packages.

## Acknowledgments and license

VocaLoom is a fork of [Open-Less/openless](https://github.com/Open-Less/openless). Thanks to the original authors and contributors. VocaLoom adapts the upstream dictation core and substantially reworks platform integration, cloud model support, interface, and distribution. The upstream commit history and the [AGPL-3.0-only license](LICENSE) are retained.
