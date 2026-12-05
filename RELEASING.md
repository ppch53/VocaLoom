# VocaLoom 三端发版与自更新手册

首版只推荐四个安装包：Apple Silicon Mac DMG、Android ARM64 APK、iOS/iPadOS Full IPA、iOS/iPadOS SideStore IPA。安装说明见 [README](README.md) / [中文 README](README.zh.md)。安装包及对应源文件须来自同一个已核验的版本；Actions 的无签名 IPA 不等于可直接安装的成品。

| 通道 | 工作流 | 首版提供的文件 |
| --- | --- | --- |
| macOS · Apple Silicon | [release-tauri.yml](.github/workflows/release-tauri.yml)；标签 `v<ver>-tauri` | VocaLoom `.dmg`、`VocaLoom_aarch64.app.tar.gz`、同名 `.sig`、`latest-darwin-aarch64.json` |
| Android · arm64 | [android-apk.yml](.github/workflows/android-apk.yml)；标签 `v<ver>-android` | `VocaLoom_<ver>_arm64-v8a.apk`、同名 `.sig`、`latest-android-aarch64.json` |
| iOS / iPadOS 18+ · Full | [check-ios.yml](.github/workflows/check-ios.yml) | `VocaLoom-full-unsigned.ipa`（App、键盘、录音 Widget），以及 Full Feather 订阅源 |
| iOS / iPadOS 18+ · SideStore | [check-ios.yml](.github/workflows/check-ios.yml) | `VocaLoom-sidestore-unsigned.ipa`（App、键盘）；此变体另有可选源，不与 Full 混用 |

Android 工作流使用上表带版本及 ABI 的资产名，不生成 `VocaLoom-arm64-release.apk` 或不带架构的 `latest-android.json`。公开说明只推荐上表三端，但现有标签工作流并不只构建这四个包：桌面还构建 Intel Mac 与 Windows，并会派发 Linux/HarmonyOS；Android 标签构建四个 ABI。不要把额外产物列为本次支持范围；管理员须在发布前审阅草稿资产，不要把未验收的附加产物一并公开。

## GitHub Secrets 与 Variables

- **macOS 和 Android 更新签名：** Secrets `VOCALOOM_UPDATER_PRIVATE_KEY`、`VOCALOOM_UPDATER_PRIVATE_KEY_PASSWORD`（私钥有密码时）；Variable `VOCALOOM_UPDATER_PUBKEY` 填对应公钥。保持同一把 Tauri updater（minisign）密钥；更换密钥会影响已安装版本对后续更新的验证。
- **macOS Developer ID 与公证：** `APPLE_CERTIFICATE`、`APPLE_CERTIFICATE_PASSWORD` 用于导入证书；公证配置读取 `APPLE_ID`、`APPLE_PASSWORD`、`APPLE_TEAM_ID`，还可读取 `APPLE_PROVIDER_SHORT_NAME`；`KEYCHAIN_PASSWORD` 可选。无相关凭据时不要声称已签名公证；未公证构建须明确标注。Apple 代码签名与 updater 签名是两回事。
- **Android APK 签名：** `ANDROID_KEYSTORE_BASE64`、`ANDROID_KEYSTORE_PASSWORD`、`ANDROID_KEY_ALIAS`、`ANDROID_KEY_PASSWORD`。升级必须保持同一个签名身份与应用 ID，并提高 `versionCode`。
- **更新地址（Variables）：** `VOCALOOM_MAC_UPDATE_MANIFEST_URL`、`VOCALOOM_ANDROID_UPDATE_MANIFEST_URL`（可含 `{arch}`）决定构建内置的清单地址；`VOCALOOM_UPDATE_ARTIFACT_BASE_URL` 可替换清单内的包下载根地址（工作流追加 `/<tag>/<filename>`）。无镜像时，客户端默认读 GitHub 全仓的 `releases/latest/download/`。Android 草稿设为 `make_latest: false`，因此 **签名前要为 Android 配置独立 HTTPS 清单地址**并实际验证；不要假设全仓 Latest 会指向 Android。
- **iOS / iPadOS：** 两个 CI 工作流不需要上传 P12 或描述文件；它们不为用户签名。自签材料留在本机或个人签名工具里，不提交到仓库。
- **不在本次发布范围内：** 桌面标签会派发 [HarmonyOS 工作流](.github/workflows/release-harmony.yml)。保持 `HARMONY_AUTO_CHANNEL` 的默认值 `none`，不要为本次发布配置其签名凭据（`HARMONY_KEYSTORE_BASE64`、`HARMONY_CERT_BASE64`、`HARMONY_PROFILE_BASE64`、`HARMONY_KEYSTORE_PASSWORD`、`HARMONY_KEY_ALIAS`）或 AppGallery 凭据（`APPGALLERY_CLIENT_ID`、`APPGALLERY_CLIENT_SECRET`、`APPGALLERY_APP_ID`）。

## 合入与首版操作清单（仅仓库管理员执行）

1. 将 `feat/open-source-docs-release` 审阅合入 `main`。如果 `main` 不存在，先由管理员从核验过的合流提交创建该分支；如已存在，通过 PR 合入。默认分支和简介可参考（不执行发布）：

   ```sh
   gh repo edit ppch53/VocaLoom --default-branch main --description "Open-source cloud dictation and text polishing for macOS, Android, iPhone, and iPad"
   ```

2. 在待发布提交核对桌面版本与标签一致；Android 标签须匹配 APK 实际 `versionName`，并与 `tauri.android.conf.json` 中显式配置的版本一致；`versionCode` 必须大于前一公开版本（无历史 Release 时也须大于工作流的首发基线）。核对两个 iOS 变体内 App 及扩展的版本和构建号、更新公钥与 HTTPS 镜像。做一次干净安装、一次从前版覆盖升级；首版可用同签名的前置测试包验证。

3. 只有审核者确认后，才在待发布提交上推送平台标签。两平台版本不必相同；先设置 `RELEASE_COMMIT` 为已核验的合流提交 SHA，`MAC_VERSION` 和 `ANDROID_VERSION` 为第 2 步核对过的实际版本：

   ```sh
   git tag -a "v${MAC_VERSION}-tauri" -m "VocaLoom macOS ${MAC_VERSION}" "$RELEASE_COMMIT"
   git push origin "refs/tags/v${MAC_VERSION}-tauri"
   git tag -a "v${ANDROID_VERSION}-android" -m "VocaLoom Android ${ANDROID_VERSION}" "$RELEASE_COMMIT"
   git push origin "refs/tags/v${ANDROID_VERSION}-android"
   ```

   标签工作流把资产上传到各自的 GitHub Release 草稿；从分支手动运行桌面或 Android 工作流不会自动公开发布。发布前核验两个草稿、目标平台签名、清单版本/签名/下载地址，以及管理员待发布的资产与说明。桌面自动生成的模板含旧安装文案；改为 VocaLoom 的实际签名与公证状态。对 Android，验收系统安装器能更新原 App、数据保留，镜像也能访问最终签名 APK。

4. 从同一发布提交的 `check-ios.yml` 成功运行下载两个 IPA；`main` 上的相关改动会自动触发，如需单独验收可运行：

   ```sh
   gh workflow run check-ios.yml --ref main
   gh run download "$IOS_RUN_ID" -n VocaLoom-full-unsigned -n VocaLoom-sidestore-unsigned
   ```

   CI 会给 IPA 文件名附加 run ID；对外上传时可重命名为上表名称，不修改实际字节。确认 Full 有 App、键盘和录音 Widget；SideStore 无 Widget。分别使用 P12 + Feather 和 SideStore 在真机自签验证键盘、App Group 及变体入口。把两个 IPA 上传到审核过的草稿，并在生成订阅源前通过最终公开 HTTPS 地址（或字节完全相同的 HTTPS 镜像）部署。

5. 用 [vocaloom-ios-update-source.yml](.github/workflows/vocaloom-ios-update-source.yml) 生成 Full 的 Feather JSON。将变量设为成功构建的 run ID、该 IPA 的公开 HTTPS 下载地址、公开 HTTPS 图标地址与更新说明：

   ```sh
   gh workflow run vocaloom-ios-update-source.yml --ref main \
     -f variant=full -f "ipa_run_id=$IOS_RUN_ID" -f ipa_artifact=VocaLoom-full-unsigned \
     -f "download_url=$FULL_IPA_URL" -f "icon_url=$ICON_URL" -f "notes=$RELEASE_NOTES"
   gh run download "$SOURCE_RUN_ID" -n vocaloom-ios-full-source
   ```

   工作流验证 HTTPS 所提供的 IPA 字节与 CI 产物完全相同，并上传 `vocaloom-ios-full-source.json`，不会自动发布。可将它部署为 Full 路径下的 `apps.json`，在 Feather 导入并验证安装及后续更新。若另建 SideStore 源，使用 `variant=sidestore`、`ipa_artifact=VocaLoom-sidestore-unsigned` 和该包的 URL，部署在独立路径下；不要用 Full 源替代。若只能使用尚未公开的 GitHub 资产 URL，先发布审核过的 IPA，再生成并发布订阅源。

6. 最后由管理员公开已验收的 Releases，并从无登录网络确认下载、架构清单及 Feather 订阅可用。附带版本说明、签名状态、对应源码链接和 [AGPL-3.0-only 许可证](LICENSE)；保留对 [Open-Less/openless](https://github.com/Open-Less/openless) 的致谢，不把未验证的生产同步或真机覆盖安装写成已完成。
