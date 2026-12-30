# 更新日志

## 0.2.0

Windows 端托盘图标修复与原生交互/功能全面对齐：

- **Windows 托盘图标**：新增跨 DPI 矢量光栅化模块（`src-tauri/src/tray_icon.rs`），按系统 `SM_CXSMICON` 动态渲染精确像素尺寸并读取 `SystemUsesLightTheme` 自动适配深/浅色任务栏（深色纯白 `#FFFFFF`、浅色深墨 `#111315`），监听 `WM_SETTINGCHANGE` 与 `WM_DISPLAYCHANGE` 实时刷新；macOS 模板图保持不变。
- **Windows 原生 UI 迁移 Direct2D + DirectWrite**：新增共享绘制层（`windows/ui.rs`），统一圆角半透明胶囊、矢量图标、Hover/Active/Disabled 态、Tooltip 与全显示器 DPI 缩放，替换旧 GDI 实心黑块文字标签。
- **截图覆层对齐（`windows/overlay.rs`）**：补齐 14 按钮工具栏与二级浮条（矩形/箭头/画笔/三样式打码与框选涂抹/文字、撤销重做、`MP4 / GIF` 录制入口与不可录制提示），接入 `options.tools` 工具记忆、全 DPI 放大镜与 `Esc` 分级退出。
- **原位 OCR / 二维码 / 叠加翻译（`windows/recognition.rs` + `core/frame.rs` + `desktop.rs`）**：WinRT OCR 提取词级几何框与单调字符边界，`rqrr` 输出二维码包围盒，打通 Windows 截图与贴图内的划字复制、二维码胶囊与原图叠加翻译（含 `CapturePreview` / `CaptureTools` 跨平台开放）。
- **贴图与录屏对齐（`windows/pin.rs` + `windows/recording.rs` + `src/dialogs/detail.ts`）**：贴图改为独立悬浮胶囊工具栏（小图不再撑宽窗口）、D2D 线性平滑缩放、圆角文本/色值卡、主题框色、完整快捷键与缩放/透明度 HUD；录屏升级 DPI 缩放胶囊控制条与双语提示、4×4 Bayer 有序抖动 GIF 量化，并基于 Media Foundation `IMFSourceReader` 实现 Windows 端 MP4 转 GIF（同步开放详情页「转为 GIF」按钮）。
- **缺陷修复**：修复 `windows/inspector.rs` 控件 ID 错位导致结果丢失、切换贴图串数据、`CreateFontW` 泄漏及 `GetDpiForWindow(NULL)` 问题；修复 `windows/capture.rs` 来源应用名保留 `.exe` 与辅助窗口过滤。

## 0.1.0

首个公开发行版本，覆盖 **macOS 15+ (Apple Silicon)** 与 **Windows 10/11 (x64)**：

- **热路径截图（`F1`）**：原生零 WebView 冻结帧覆层，支持窗口级吸附、纯 Rust Sobel 局部边缘磁吸与可选控件级吸附（AX / UIA）、取色放大镜（`C` / `Shift+C`）、毛玻璃/马赛克/纯色遮盖打码（默认 32% 毛玻璃框选）、框选/箭头/画笔/文字标注与撤销重做，以及 macOS 划字复制、二维码识别与原图叠加翻译。
- **轻量区域录制（MP4 / GIF）**：截图工具栏直接选择 `MP4` 或 `GIF` 录制，零 FFmpeg / 零外部二进制，调用系统原生硬件编码（macOS `SCStream` + `AVAssetWriter` / `ImageIO`，Windows GDI + Media Foundation / 流式 GIF）；支持暂停续录、帧率与清晰度配置、4 种录制后动作（打开预览 / 复制并打开 / 仅复制 / 静默入库 + 轻提示）及 macOS 详情页一键 MP4 转 GIF。
- **置顶贴图（`F3` / `Shift+F3`）**：剪贴板图片、纯文本与色值多态贴图，GPU 顺滑缩放、旋转/翻转同源变换、滚轮调透明、拖出 PNG、鼠标穿透与托盘一键恢复、防重叠错位与显示器变更自动夹紧，以及 `Shift+F3` 原位复活最近关闭。
- **冷路径图库与双池自管理存储**：SQLite WAL 持久化与 `sance-media://` 受限 Range 媒体协议，截图/文本与视频/GIF 独立过期与容量/数量预算，支持按全部/贴图中/已保留筛选、自动生成来源应用下拉筛选与 OCR/译文/来源搜索；关闭主窗口释放 WebView 内存并保持托盘与全局热键常驻。
- **翻译与设置生态对齐**：内置免 Key 自动降级翻译链（Google → MyMemory → 可选 LibreTranslate，源级 15 分钟冷却）及可选 OpenAI 兼容（含自定义模型名）/ DeepL（密钥存系统钥匙串）；完整复用 `Hxgh/tauri-kit` 纯平界面、`.kit-menu` 下拉、统一权限中心（macOS）与强制 Minisign 自动更新。
