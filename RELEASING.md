# 发布指南

相存采用基于 `Hxgh/tauri-kit` 的 B+C 混合发布流程（`.github/workflows/release.yml`）。两个复用工作流与 CI 校验均固定到同一完整提交 SHA：`e96768cf42a546c00f48cdc80547987eb0e97d87`。

## 版本与演练

1. 在本地同步更新以下四处版本，提交并等待 CI 通过（CI 不改写版本文件）：
   - `package.json`
   - `src-tauri/tauri.conf.json`
   - `src-tauri/Cargo.toml`（`[package]`）
   - `src-tauri/Cargo.lock`（`sance`）
2. 手动运行 Release 默认 `publish_release=false`（仅执行构建检查，不签名、不发布）。
3. 推送与版本一致的 `vX.Y.Z` 标签触发正式签名、溯源与发布；并发发布不自动取消，拒绝覆盖已有草稿或正式 Release。

## 三层信任与 Secrets

在 GitHub 仓库启用 **Immutable Releases** 并创建受保护的 `release` Environment，仅在该环境配置以下 Secrets：

- `TAURI_SIGNING_PRIVATE_KEY`（桌面 Minisign 私钥，对应仓内公钥 `src-tauri/update.key.pub`）
- `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`（私钥口令）

macOS 默认采用 ad-hoc 签名并标记 `-unsigned`（如需签名/公证，可按 0/3 全有或全无配置 `APPLE_*` Secrets）。Windows 默认生成无商业 Authenticode 签名的 NSIS 与 MSI 安装包。

## 校验下载产物

```sh
sha256sum -c SHA256SUMS.txt
gh attestation verify FILE --repo Hxgh/sance --signer-workflow Hxgh/tauri-kit/.github/workflows/release-finalize.yml
gh release verify-asset vX.Y.Z FILE --repo Hxgh/sance
```
