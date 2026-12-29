# 更新日志

## 0.1.0

首个公开发行版本，覆盖 **macOS 15+ (Apple Silicon)** 与 **Windows 10/11 (x64)**：

- **热路径截图（`F1`）**：原生零 WebView 冻结帧覆层，支持窗口级吸附、纯 Rust Sobel 局部边缘磁吸与可选控件级吸附（AX / UIA）、取色放大镜（`C` / `Shift+C`）、毛玻璃/马赛克/纯色遮盖打码（默认 32% 毛玻璃框选）、框选/箭头/画笔/文字标注与撤销重做，以及 macOS 划字复制、二维码识别与原图叠加翻译。
- **轻量区域录制（MP4 / GIF）**：截图工具栏直接选择 `MP4` 或 `GIF` 录制，零 FFmpeg / 零外部二进制，调用系统原生硬件编码（macOS `SCStream` + `AVAssetWriter` / `ImageIO`，Windows GDI + Media Foundation / 流式 GIF）；支持暂停续录、帧率与清晰度配置、4 种录制后动作（打开预览 / 复制并打开 / 仅复制 / 静默入库 + 轻提示）及 macOS 详情页一键 MP4 转 GIF。
- **置顶贴图（`F3` / `Shift+F3`）**：剪贴板图片、纯文本与色值多态贴图，GPU 顺滑缩放、旋转/翻转同源变换、滚轮调透明、拖出 PNG、鼠标穿透与托盘一键恢复、防重叠错位与显示器变更自动夹紧，以及 `Shift+F3` 原位复活最近关闭。
- **冷路径图库与双池自管理存储**：SQLite WAL 持久化与 `sance-media://` 受限 Range 媒体协议，截图/文本与视频/GIF 独立过期与容量/数量预算，支持按全部/贴图中/已保留筛选、自动生成来源应用下拉筛选与 OCR/译文/来源搜索；关闭主窗口释放 WebView 内存并保持托盘与全局热键常驻。
- **翻译与设置生态对齐**：内置免 Key 自动降级翻译链（Google → MyMemory → 可选 LibreTranslate，源级 15 分钟冷却）及可选 OpenAI 兼容（含自定义模型名）/ DeepL（密钥存系统钥匙串）；完整复用 `Hxgh/tauri-kit` 纯平界面、`.kit-menu` 下拉、统一权限中心（macOS）与强制 Minisign 自动更新。
