# VocaLoom 自有更新配置

## Mac 和 Android

用 Tauri CLI 生成 VocaLoom 的更新签名密钥。把公钥文件的完整内容放入 GitHub Actions 变量 `VOCALOOM_UPDATER_PUBKEY`。将对应的私钥和口令分别写入 Secrets `VOCALOOM_UPDATER_PRIVATE_KEY` 和 `VOCALOOM_UPDATER_PRIVATE_KEY_PASSWORD`。Mac 发布仍需原有 Apple Developer ID 签名和公证配置。

Android 沿用首装的发布签名证书。工作流通过 `ANDROID_KEYSTORE_BASE64`、`ANDROID_KEYSTORE_PASSWORD`、`ANDROID_KEY_ALIAS` 和 `ANDROID_KEY_PASSWORD` 读取 keystore。更新时，在 `openless-all/app/src-tauri/tauri.android.conf.json` 递增版本名和 `bundle.android.versionCode`，保持应用 ID `com.vocaloom.app`。发布 job 对四个签名 APK 逐个运行 `aapt dump badging`，按清单核对版本名与版本号，并比较最近一个已发布的 Android APK。首个交付包的 `2000003` 是无历史 Release 时的下限。客户端读取已安装 APK 的实际版本。用工作流摘要中的 SHA-256 签名证书指纹与上一安装包比对。

- Mac 桌面工作流从匹配版本的 `v<版本>-tauri` 标签产出 VocaLoom 安装包、`.app.tar.gz`、`.sig` 和 `latest-darwin-<arch>.json`。
- Android 使用独立的 `v<Android 版本>-android` 标签，产出各 ABI 的签名 APK、`.sig` 和 `latest-android-<arch>.json`。
- 检查草稿 Release 里的清单、目标架构、签名和制品，再发布该版本。

## 私有仓库和 HTTPS 镜像

应用内默认读取 `ppch53/VocaLoom` 的最新 Release。私有 Release 的下载需要 GitHub 认证。给私有构建配置可直接访问的 HTTPS 镜像，将以下值放入 Actions Variables 或本地构建环境。

| 变量 | 示例 |
| --- | --- |
| `VOCALOOM_MAC_UPDATE_MANIFEST_URL` | `https://updates.example.com/latest-darwin-{arch}.json` |
| `VOCALOOM_ANDROID_UPDATE_MANIFEST_URL` | `https://updates.example.com/latest-android-{arch}.json` |
| `VOCALOOM_UPDATE_ARTIFACT_BASE_URL` | `https://updates.example.com/releases` |

先将签名制品上传到镜像的 `releases/<tag>/<文件名>`，核对下载路径并发布对应架构的清单。清单面向同源镜像或 VocaLoom Release 资产。发布系统每次都使用同一把 VocaLoom 更新密钥签名。

私有仓库的签名发布使用独立的架构清单 URL。Android 独立标签不更新 GitHub 全局的 Latest 指针，客户端通过 Android 镜像的清单发现它。公开仓库的构建可用其 VocaLoom Release 资源作为更新源。

首次切换时手动安装带自有更新配置的 Mac 构建。Android 先核对已安装 APK 的应用 ID 与证书，适配同签名版本。旧 APK 使用另一签名时，先备份并按迁移方案安装。

## iPhone 和 iPad

用 iOS 构建产出的无签名 IPA 生成相应变体的订阅源。Full 和 SideStore 分别保留自己的源地址与发布产物。可以运行 `Generate VocaLoom iOS update source` 工作流，也可以在对应 iOS 分支执行下面的命令。

```sh
python3 openless-all/ios/scripts/generate-feather-source.py --verify-download \
  --variant full --ipa VocaLoom-full.ipa \
  --download-url https://updates.example.com/VocaLoom-full.ipa \
  --icon-url https://updates.example.com/icon.png \
  --notes 'VocaLoom update'
```

分别发布 `vocaloom-ios-full-source.json` 和 `vocaloom-ios-sidestore-source.json`，在签名工具中添加对应源。随后用与首装一致的签名身份和 App Group 覆盖。用同一变体确认主 App、键盘和 Full 的 Widget 可以互通，再确认数据保留。旧快捷指令版 `com.vocaloom.mobile` 按已有词库迁移流程切换。

生成器支持 Python 3.10 和 3.11。发布工作流校验已部署 IPA 的 `Content-Length` 和 SHA-256，通过后才上传订阅源。

## Windows、Linux 与 Homebrew

Windows 和 Linux 使用项目 Releases 的手动安装包。仓库已停用上游 Atom、CDN、公钥和 Homebrew Cask。只有配有专用公钥的 VocaLoom macOS 和 Android 构建启用应用内更新。
