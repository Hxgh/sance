# 相存（Sance）

面向 **macOS 15+ (Apple Silicon)** 与 **Windows 10/11 (x64)** 的极简截图、置顶贴图与自动过期图库工具。

基于 Rust、Tauri v2、TypeScript 与 [tauri-kit](https://github.com/Hxgh/tauri-kit) 构建。

## 核心设计

- **冷热分离**：截图与置顶贴图走原生窗口（零常驻 WebView）；图库管理、大图详情弹窗、设置与更新弹窗复用 `tauri-kit` 冷路径，关闭即释放界面内存。
- **图库即首页**：默认打开「图库管理」，支持缩略图网格、同窗详情预览、按「全部 / 贴图中 / 已保留」筛选与 OCR 文字/译文/来源应用搜索；贴图双击关闭后进入 SQLite 自动过期队列（默认 7 天、500 MB 上限，活跃与已保留项目受保护）。
- **核心热键与动态托盘**：默认 `F1` 截图（窗口/边缘/可选控件吸附与取色）、`F3` 原位贴图或剪贴板多态贴图、`Shift+F3` 原位恢复最近关闭贴图；托盘菜单提供最近记录与穿透贴图一键恢复入口。
- **克制边界**：专注截图、贴图、取色、旋转/翻转、拖出 PNG、离线 OCR/扫码与免 Key 降级翻译链（支持系统钥匙串存储自定义 API Key）；不做录屏、长图、水印美化与复杂标注栏。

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
