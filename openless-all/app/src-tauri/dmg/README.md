# Apple Silicon 安装界面

背景为本次 VocaLoom 安装界面生成的摄影风格图像，不包含模拟的应用或文件夹图标。构图是浅色海岸、清晨日光及中央留白，标题、双语安装说明和箭头位于背景中；真正的 `VocaLoom.app` 和 `Applications` 别名由 Finder 展示，支持原生拖动安装。

- `installer-background@2x.png`：1536 × 1024，生成图像的交付资源。
- `installer-background.tiff`：包含 768 × 512（72 dpi）和 1536 × 1024（144 dpi）两种表示，供 Finder Retina 背景使用。
- `layout.json`：真实图标 128 pt、文字 14 pt；窗口及图标位置以 `../tauri.macos.conf.json` 为准。

通过 `INSTALL=0 ./scripts/build-mac.sh` 打包。ARM 构建使用 `scripts/macos-dmg-layout.py` 在 Tauri 压缩和签名之前写入 Finder 布局，不依赖 CI 上的 Finder 或 AppleScript。最终镜像必须通过 helper 的 `verify` 检查；图像只用于安装盘，不进入应用运行时。

海岸摄影背景源于 2026-09-26 的双图标安装设计。VocaLoom 版沿用该布局，使用内置图像生成工具更新标题和英文安装提示。
