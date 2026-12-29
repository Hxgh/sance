# 发布指南

相存采用 [MIT 许可证](LICENSE) 开源，使用基于 `Hxgh/tauri-kit` 的 B+C 混合发布流程（[`.github/workflows/release.yml`](.github/workflows/release.yml)）。两个复用工作流与 CI 检出地址均固定到同一完整提交 SHA：`e9f9aaaea0e6451b22b6f09d97a966cd12d14f5b`。

## 版本与演练

1. 在本地更新 `CHANGELOG.md` 并同步以下四处版本，提交后等待 [CI](.github/workflows/ci.yml) 在 Guard、macOS 与 Windows 三路全绿（CI 不改写版本文件）：
   - `package.json`
   - `src-tauri/tauri.conf.json`
   - `src-tauri/Cargo.toml`（`[package]`）
   - `src-tauri/Cargo.lock`（`sance`）
2. 手动运行 Release 默认 `publish_release=false`（仅并行构建 Windows 与 macOS 安装包做演练，不签名、不创建 Release）。
3. 为已通过 CI 的提交创建带说明的 annotated tag（`git tag -a vX.Y.Z -m "..."`）并推送至远端，触发正式签名、溯源与 GitHub Release 发布；并发发布不自动取消，拒绝覆盖已有草稿或正式版本。

## 三层信任与客户端签名规范

与 `tauri-kit` 同生态项目保持一致，在 GitHub 启用 **Immutable Releases** 并创建受保护的 `release` Environment，仅在该环境配置以下 Secrets（私钥不入仓、不打印日志）：

- `TAURI_SIGNING_PRIVATE_KEY`（应用专属 Minisign 私钥，对应仓内公钥 `src-tauri/update.key.pub`）
- `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`（私钥口令）

1. **系统首次安装**：
   - **macOS 15+ (Apple Silicon)**：默认使用 `--unsigned`（从内到外 ad-hoc 签名并通过 `codesign --verify --deep --strict`、`Identifier=io.hxgh.sance` 与 `minos >= 15` 校验），产物带 `-unsigned` 后缀。如需 Developer ID 正式签名，需完整配置 `APPLE_SIGN_ID`、`APPLE_CERT_P12_BASE64`、`APPLE_CERT_PASSWORD`（0 或 3 项）；如需公证，另须完整配置 `APPLE_ID`、`APPLE_APP_PASSWORD`、`APPLE_TEAM_ID`（0 或 3 项，依赖签名）。
   - **Windows 10/11 (x64)**：生成无商业 Authenticode 签名的 NSIS（`sance_<version>_windows-x64-setup.exe`）与 MSI（`sance_<version>_x64_en-US.msi`）安装包，安装目录数据受卸载钩子保护。
2. **应用内自动更新（强制 Minisign）**：
   - 公钥 `src-tauri/update.key.pub` 编译进客户端；所有 4 个桌面产物均由 `release-finalize.yml` 生成 `.sig` 并在发布前逐项验签，客户端下载与安装前强制校验文件、SHA-256、签名与版本绑定，失败不降级。
3. **完整性与溯源**：
   - 公开仓自动生成 `SHA256SUMS.txt`、`latest.json` 与 GitHub OIDC 构建溯源证明（Attestation）。

## 本地打包

```sh
# macOS (ad-hoc)
bash scripts/build-macos.sh --unsigned --dmg --out-dir dist-release

# Windows (x64)
./scripts/build-windows.ps1
```

## 校验下载产物

```sh
sha256sum -c SHA256SUMS.txt
gh attestation verify FILE --repo Hxgh/sance --signer-workflow Hxgh/tauri-kit/.github/workflows/release-finalize.yml
gh release verify-asset vX.Y.Z FILE --repo Hxgh/sance
```
