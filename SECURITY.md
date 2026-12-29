# 安全报告（Security Policy）

请勿在公开 Issue 中披露可利用的安全漏洞。请通过 GitHub 仓库的私密安全报告渠道（Private Vulnerability Reporting）联系维护者，并提供受影响版本、平台、复现步骤与修复建议，切勿附带真实 API 密钥、私钥、凭据或含敏感内容的截图日志。

## 安全与隐私设计边界

- **本地优先与零遥测**：截图、区域录制、离线 OCR 与二维码识别全部在本机完成，不上传遥测数据或用户媒体。
- **媒体协议隔离**：自定义 `sance-media://` 协议仅放行 `main` WebView 来源，强制单段 ID 校验、路径规范化与符号链接拒绝，防止任意本地文件读取。
- **凭据安全**：可选自定义翻译服务的 API 密钥仅保存在系统安全凭据库（macOS Keychain / Windows Credential Manager），不落盘至明文 `settings.json`。
- **更新强校验**：桌面端自动更新强制验证内嵌 Minisign 公钥（`src-tauri/update.key.pub`）、SHA-256 摘要及版本/文件名绑定，验签失败直接拒绝且不降级。
- **免 Key 翻译边界**：遇限流或人机验证时自动跳过并冷却 15 分钟，不尝试绕过验证。
