# 相存（Sance）

面向 **macOS 15+ (Apple Silicon)** 与 **Windows 10/11 (x64)** 的极简截图、置顶贴图与自动过期图库工具。

基于 Rust、Tauri v2、TypeScript 与 [tauri-kit](https://github.com/Hxgh/tauri-kit) 构建。

## 核心设计

- **冷热分离**：截图、轻量区域录制（MP4 / GIF，调用系统原生硬件编码与零外部多媒体依赖）与置顶贴图走原生窗口（零常驻 WebView）；图库管理、详情预览、设置与更新弹窗复用 `tauri-kit` 冷路径，关闭即释放界面内存。
- **图库即首页**：默认打开「图库管理」，统一自管理截图、文本、色值与区域录制（分池自动过期与容量预算，活跃贴图与已保留项受保护），支持按「全部 / 贴图中 / 已保留」筛选与 OCR 文字/译文/来源应用搜索。
- **核心热键与动态托盘**：默认 `F1` 截图/框选即录（窗口/边缘/可选控件吸附与取色）、`F3` 原位贴图或剪贴板多态贴图、`Shift+F3` 原位恢复最近关闭贴图；托盘菜单提供最近记录与穿透贴图一键恢复入口。
- **克制边界**：专注截图、轻量区域 MP4/GIF 录制、贴图、取色、旋转/翻转、拖出 PNG、离线 OCR/扫码与免 Key 降级翻译链（支持系统钥匙串存储自定义 API Key）；不做视频编辑、摄像头合成、滚动长图、水印美化与复杂画笔栏。

## 本地开发

需要 Node.js 24+、pnpm 11+、Rust 1.90+。

```sh
pnpm install
pnpm test
pnpm build
cargo test --manifest-path src-tauri/Cargo.toml
pnpm tauri dev
```

## 开源协议

[MIT](LICENSE)
