# 第三方组件与开源许可说明（Third-Party Notices）

相存（Sance）的原创源代码采用 [MIT 许可证](LICENSE)。本项目不分发任何商业专有 SDK、FFmpeg 或 GPL/AGPL 组件；下列开源组件与系统接口依其各自许可条款引入或调用。

## 核心开源基座与依赖

### Tauri Kit
- 来源：`https://github.com/Hxgh/tauri-kit`
- 许可：MIT（见 `src/kit/LICENSE` 与 `src-tauri/src/kit/LICENSE`）
- 用途：前端扁平主题/布局/设置弹窗基座，以及 Rust 窗口几何、生命周期、热键、平台适配与三层更新验签模块。

### Tauri v2
- 来源：`https://github.com/tauri-apps/tauri`
- 许可：MIT OR Apache-2.0
- 用途：桌面冷路径宿主壳（按需窗口、单实例、系统托盘、全局热键与自定义协议）。

### 更新验签（Minisign）
- `minisign-verify`（MIT，Copyright (c) 2019-2026 Frank Denis）
- `base64`（MIT OR Apache-2.0，Copyright (c) 2025 Alice Maz, Marshall Pierce）
- `sha2`（MIT OR Apache-2.0）

### 图像、二维码、录制与存储
- `rusqlite`（MIT）及其内嵌 `SQLite`（Public Domain）：本地图库索引与译文缓存。
- `image`（MIT OR Apache-2.0，仅启用 `png` 特性）：无损 PNG 编解码。
- `rqrr`（MIT OR Apache-2.0）：本地离线二维码识别。
- `gif`（MIT OR Apache-2.0，仅 Windows 目标）：本地流式 GIF 编码。
- `reqwest` / `rustls` / `ring` / `tokio` / `serde` / `uuid`：均采用 MIT / Apache-2.0 / ISC / BSD 等宽松许可。
- `objc2` 系列（MIT，仅 macOS 目标）与 `windows` / `windows-sys` / `webview2-com`（MIT OR Apache-2.0，仅 Windows 目标）：操作系统原生 API 绑定。

### 间接引入的 MPL-2.0 组件（未修改）
- 通过 Tauri 间接引入以下 5 个未修改的上游 Rust crate（文件级弱著佐权许可 **MPL-2.0**）：`cssparser`、`cssparser-macros`、`dtoa-short`、`option-ext`、`selectors`。其完整源码位于对应上游 crates.io / 仓库版本（固定于 `src-tauri/Cargo.lock`）。

## 依赖锁文件与分发要求
- Rust 与前端依赖版本分别由 `src-tauri/Cargo.lock` 与 `pnpm-lock.yaml` 完整固定。
- macOS 应用包在 `Sance.app/Contents/Resources/` 中随附 `LICENSE` 与本说明文件。
- 所有系统框架（macOS ScreenCaptureKit / Vision / AVFoundation / VideoToolbox / ImageIO / AppKit / Security；Windows GDI / DWM / Media Foundation / Windows.Media.Ocr / UI Automation / Credential Manager）均为运行期动态调用系统自带接口，不打包任何第三方闭源多媒体二进制。
