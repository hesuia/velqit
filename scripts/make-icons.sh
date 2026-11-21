#!/usr/bin/env bash
# Regenerates the icon files in assets/ from assets/icon.svg (needs ImageMagick `convert`).
#   icon.ico       exe + Windows tray icon (embedded by build.rs)
#   icon-64.png    window icon (Slint)
#   icon-{32,64}.rgba  raw RGBA for the Linux tray (platform/linux/tray.rs)
set -euo pipefail
cd "$(dirname "$0")/../assets"
for s in 16 24 32 48 256; do
    convert -background none icon.svg -resize "${s}x${s}" "/tmp/velqit-icon-$s.png"
done
convert /tmp/velqit-icon-{16,24,32,48,256}.png icon.ico
convert -background none icon.svg -resize 64x64 icon-64.png
for s in 32 64; do
    convert -background none icon.svg -resize "${s}x${s}" -depth 8 "rgba:icon-$s.rgba"
done
rm -f /tmp/velqit-icon-*.png
