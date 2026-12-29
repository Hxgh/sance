#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

command -v magick >/dev/null 2>&1 || { echo "需要 ImageMagick magick 生成图标" >&2; exit 1; }
command -v node >/dev/null 2>&1 || { echo "需要 Node.js 校验图标" >&2; exit 1; }

src="native"
out="src-tauri/icons"
mkdir -p "$out"
tmp="$(mktemp -d "$out/.build-icons.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

# Rasterize each rounded plate once at 4x before deriving the small sizes.
png=(-depth 8 -define png:exclude-chunks=date,time,pHYs)
for icon in icon-mac icon-win; do
  magick -background none -density 384 "$src/$icon.svg" -filter box -resize 1024x1024 \
    "${png[@]}" "PNG32:$tmp/$icon.png"
done

render() {
  magick "$tmp/$1.png" -resize "${2}x${2}" "${png[@]}" "PNG32:$3"
}

for size in 32 128; do
  render icon-mac "$size" "$out/${size}x${size}.png"
done
render icon-mac 256 "$out/128x128@2x.png"
render icon-mac 512 "$out/icon.png"
# Sample the axis-aligned template at pixel centers, not both ends of each edge.
magick -background none -density 768 "$src/tray-template.svg" -filter point -resize 36x36 \
  "${png[@]}" "PNG32:$out/tray-template.png"

frames=()
for size in 16 24 32 48 64 128 256; do
  render icon-win "$size" "$tmp/$size.png"
  frames+=("$tmp/$size.png")
done
magick "${frames[@]}" "$out/icon.ico"

checker="../tauri-kit/.agents/skills/tauri-kit/scripts/check-icon.mjs"
if [[ -f "$checker" ]]; then
  node "$checker" "$out/icon.ico"
fi

if [[ "$(uname -s)" == "Darwin" ]]; then
  command -v iconutil >/dev/null 2>&1 || { echo "macOS 需要 iconutil 生成 icon.icns" >&2; exit 1; }
  mkdir "$tmp/icon.iconset"
  for size in 16 32 64 128 256 512; do
    render icon-mac "$size" "$tmp/icon.iconset/icon_${size}x${size}.png"
  done
  for size in 16 32 128 256 512; do
    render icon-mac "$((size * 2))" "$tmp/icon.iconset/icon_${size}x${size}@2x.png"
  done
  iconutil -c icns "$tmp/icon.iconset" -o "$out/icon.icns"
fi

echo "Icons written to $out"
