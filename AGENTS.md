# 相存（Sance）工程规则

中文沟通。相存是面向 **macOS 15+ (Apple Silicon)** 与 **Windows 10/11 (x64)** 的极简桌面截图、置顶贴图与自动过期图库工具，基于 Rust、Tauri v2、TypeScript、Vite 与 `Hxgh/tauri-kit` 构建。

`README.md` 仅保留面向用户的简介与快速入口，工程约定维护在本文件。

## 产品与范围边界

- 默认主界面是**图库管理**（筛选：`全部 / 贴图中 / 已保留`，按 OCR 文本与来源应用搜索）；右上角齿轮进入精简设置面板。
- 热路径（区域截图、置顶贴图、窗口吸附、本地离线 OCR）保持原生窗口与零 WebView 常驻；冷路径（图库管理、设置、更新弹窗）复用 `tauri-kit` 公共基座，关闭主窗口后可释放 WebView 内存并保留托盘与全局热键。
- 翻译默认走免 Key 自动降级链（遇限流或验证自动跳过，译文随历史缓存），并预留可选自定义 HTTPS / localhost API。
- **明确不做**：录屏 / GIF、滚动长图、水印美化背景、复杂画笔工具栏、云同步。

## 目录职责（禁止跨层堆砌）

- `src/kit/` 与 `src-tauri/src/kit/`：由 `Hxgh/tauri-kit` 同步维护的公共基座，**严禁手工修改**，由 `tests/boundaries.test.mjs` 与 CI 离线校验全部 SHA-256 摘要。
- `src/{model,app,ui,views,dialogs,styles}`：纯 TypeScript + Vite 前端（不引入前端框架），单一语言即时切换（`相存` / `Sance`），全量使用 `--kit-*` 令牌，严禁渐变、玻璃模糊与外投影拟物装饰。
- `src-tauri/src/core/`：跨平台核心逻辑（`frame.rs` 像素缓冲/同源变换/缩略图/二维码解析、`storage.rs` SQLite WAL 与旧索引迁移、`media.rs` `sance-media://` 受限媒体协议、`history.rs` 自动过期与容量清理、`pin_state.rs` 活跃贴图/微错位/恢复最近关闭、`snap.rs` z-order 命中与纯 Rust Sobel 局部边缘磁吸、`translate.rs` 免 Key 降级链与源级熔断）。
- `src-tauri/src/platform/` 与 `src-tauri/native/macos/`：双端原生适配边界（`CaptureBackend` / `PinWindowBackend` / `OcrProvider` / `ClipboardProvider` / `SecretStore` / `PermissionService`），禁止平台坐标或系统 API 泄漏进 `core/`。
- `src-tauri/src/desktop.rs`：Tauri 2 宿主壳（单实例、动态托盘最近记录与穿透恢复、自启边界、三槽位全局热键 `F1` / `F3` / `Shift+F3` 直连原生层、强制 Minisign 校验的 `tauri-kit` 自动更新）。
- `scripts/`：图标生成（`build-icons.sh`）、双端打包（`build-macos.sh`、`build-windows.ps1`）与隐私门禁（`check-public.mjs`）。

## 现状与诚实验收

当前已完成 **V1 全功能代码实现**：
- 已完成：`tauri-kit` 动态托盘扩展同步与零漂移校验、A4 异或交叠品牌图标与 7 帧 Windows `icon.ico` / macOS `icon.icns`、SQLite WAL 持久化与 320px 缩略图管线、`sance-media://` 受限媒体协议、纯 Rust Sobel 边缘磁吸、免 Key 降级翻译链与源级熔断及系统钥匙串凭据、macOS 15+ Objective-C（ScreenCaptureKit / NSPanel / Vision OCR & QR / Keychain / AX 可选控件吸附）原生桥接、Windows 10/11（GDI / DWM / Win32 Layered 贴图 / `SHDoDragDrop` 拖出 / `Windows.Media.Ocr` / Credential Manager / UIA 可选控件吸附）原生层、冷路径图库/纯平大图详情弹窗/六分区设置面板与双端自动单测。
- 实机验证边界：macOS 已在 Apple Silicon 本机完成编译、全量单测、打包与启动烟雾验证（需本机授予录屏/辅助功能权限后方可体验完整交互）；Windows 已完成 `x86_64-pc-windows-msvc` 交叉 `clippy -D warnings` 与测试二进制编译链接，仍需在 Windows 10/11 实机验收混合 DPI 多屏、WinRT OCR 与拖放交互。

## 常用验证命令

```sh
node scripts/check-public.mjs
pnpm test
pnpm build
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml
```

所有新增代码与文档不得包含本机用户路径、密钥、凭据或非占位邮箱。
