param(
  [switch]$Debug,
  [switch]$SkipInstall,
  [string]$OutDir = "dist-release"
)
$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)
if (-not $SkipInstall) {
  pnpm install --frozen-lockfile
  if ($LASTEXITCODE) { exit $LASTEXITCODE }
}
$target = "x86_64-pc-windows-msvc"
$build = @("build", "--target", $target, "--bundles", "nsis,msi")
$profileName = "release"
if ($Debug) {
  $build += "--debug"
  $profileName = "debug"
}
pnpm exec tauri @build
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$nsis = @(Get-ChildItem -File "src-tauri/target/$target/$profileName/bundle/nsis" -Filter "*-setup.exe")
$msi = @(Get-ChildItem -File "src-tauri/target/$target/$profileName/bundle/msi" -Filter "*.msi")
if ($nsis.Count -ne 1 -or $msi.Count -ne 1) {
  throw "Expected exactly one NSIS and one MSI installer"
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
Copy-Item -LiteralPath $nsis[0].FullName -Destination $OutDir -Force
Copy-Item -LiteralPath $msi[0].FullName -Destination $OutDir -Force
