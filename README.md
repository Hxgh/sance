# 相存（Sance）

面向 **macOS 15+ (Apple Silicon)** 与 **Windows 10/11 (x64)** 的极简截图、置顶贴图、轻量区域录制与自动过期图库工具。

基于 Rust、Tauri v2、纯 TypeScript（零前端框架）与 [tauri-kit](https://github.com/Hxgh/tauri-kit) 构建，零 FFmpeg 等外部多媒体二进制依赖。

## 核心设计

- **冷热分离**：截图、轻量区域录制（MP4 / GIF，调用系统原生硬件编码）与置顶贴图全部使用原生窗口（零常驻 WebView）；图库管理、详情预览、设置与更新弹窗复用 `tauri-kit` 冷路径，关闭主窗口即释放界面内存并保持托盘与全局热键常驻。
- **图库即首页**：默认打开「图库管理」，统一自管理截图、文本、色值与区域录制（分池自动过期与容量/数量预算，活跃贴图与已保留项免删），支持「全部 / 贴图中 / 已保留」筛选、来源应用自动筛选与 OCR/译文/来源搜索。
- **核心热键与动态托盘**：默认 `F1` 截图/框选即录（窗口/边缘/可选控件吸附、取色放大镜、毛玻璃/马赛克打码，macOS 另支持划字复制与原图叠加翻译）、`F3` 原位贴图或剪贴板多态贴图、`Shift+F3` 原位恢复最近关闭贴图；托盘提供最近记录与穿透贴图一键恢复。
- **克制边界**：专注截图、轻量区域 MP4/GIF 录制、置顶贴图、取色、旋转/翻转、拖出 PNG、离线 OCR/扫码与免 Key 降级翻译链（支持系统钥匙串存储自定义 API Key）；不做视频剪辑、多轨混音、摄像头合成、滚动长图、水印美化与云同步。

## 下载与首次打开说明

前往 [GitHub Releases](https://github.com/Hxgh/sance/releases) 下载对应平台安装包：

- **macOS 15+ (Apple Silicon)**：下载 `sance_<version>_macos-arm64-unsigned.dmg`，将 `Sance.app` 拖入「应用程序」。因未购买付费 Apple 开发者证书，首次打开如遇系统提示，请核验下载来源后在「系统设置 → 隐私与安全性」中选择「仍要打开」，并授予「屏幕录制」权限（开启控件级吸附时按需授予「辅助功能」）。
- **Windows 10/11 (x64)**：下载 `sance_<version>_windows-x64-setup.exe`（NSIS，支持应用内更新）或 `sance_<version>_x64_en-US.msi`；因未配置商业 Authenticode 证书，首次安装可能出现 SmartScreen 提示，核验签名与校验和后选择继续安装即可。

### 完整性与溯源校验

桌面更新包均强制使用 Minisign 签名（公钥见 [`src-tauri/update.key.pub`](src-tauri/update.key.pub)）并附带 `SHA256SUMS.txt` 与 GitHub 构建溯源证明：

```sh
sha256sum -c SHA256SUMS.txt
gh attestation verify FILE --repo Hxgh/sance --signer-workflow Hxgh/tauri-kit/.github/workflows/release-finalize.yml
gh release verify-asset vX.Y.Z FILE --repo Hxgh/sance
```

## 本地开发

需要 Node.js 24+、pnpm 11+、Rust 1.90+。

```sh
pnpm install --frozen-lockfile
pnpm test
pnpm build
cargo test --locked --manifest-path src-tauri/Cargo.toml
pnpm tauri dev
```

## 更多文档

- [更新日志](CHANGELOG.md)
- [发布与签名指南](RELEASING.md)
- [安全报告](SECURITY.md)
- [第三方组件与许可说明](THIRD_PARTY_NOTICES.md)

## 开源协议

[MIT](LICENSE)
