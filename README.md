# 相存（Sance）

面向 **macOS 15+ (Apple Silicon)** 与 **Windows 10/11 (x64)** 的极简截图、置顶贴图与自动过期图库工具。

基于 Rust、Tauri v2、TypeScript 与 [tauri-kit](https://github.com/Hxgh/tauri-kit) 构建。

## 核心设计

- **冷热分离**：截图与置顶贴图走原生窗口（零常驻 WebView）；图库管理、设置与更新弹窗复用 `tauri-kit` 冷路径，关闭即释放界面内存。
- **图库即首页**：默认打开「图库管理」，支持按「全部 / 贴图中 / 已保留」筛选与 OCR 文字/来源应用搜索；贴图双击关闭后进入自动过期队列（默认 7 天、500 MB 上限，活跃与已保留项目受保护）。
- **核心热键**：默认 `F1` 截图、`F3` 贴图、`Shift+F3` 原位恢复最近关闭贴图，支持冲突自动回退与自定义录入。
- **克制边界**：专注截图、贴图、取色、旋转/翻转、离线 OCR 与免 Key 降级翻译链；不做录屏、长图、水印美化与复杂标注栏。

## 当前状态

目前为 **V0 工程基座**，已完成桌面外壳、图库与设置界面、`tauri-kit` 自动更新与双平台 CI/发布骨架；原生截图覆层、置顶贴图窗、边缘磁吸、离线 OCR 与翻译请求执行器将在后续开发阶段接入（见 [AGENTS.md](AGENTS.md)）。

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
