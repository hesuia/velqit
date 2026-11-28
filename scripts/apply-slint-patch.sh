#!/bin/sh
# Downloads i-slint-core from crates.io into vendor/ and applies patches/i-slint-core-<ver>.patch.
# Run once after cloning, and again when the slint version changes (update VER and the patch).
# Cargo.toml's [patch.crates-io] points at vendor/i-slint-core. vendor/ is not tracked.
set -eu
cd "$(dirname "$0")/.."
VER=1.19.0
patch_file="patches/i-slint-core-$VER.patch"
[ -f "$patch_file" ] || { echo "missing $patch_file" >&2; exit 1; }
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "https://static.crates.io/crates/i-slint-core/i-slint-core-$VER.crate" | tar xz -C "$tmp"
rm -rf vendor/i-slint-core
mkdir -p vendor
mv "$tmp/i-slint-core-$VER" vendor/i-slint-core
# Patch paths start with "i-slint-core-<ver>/", so strip that component.
(cd vendor/i-slint-core && patch -p1 < "../../$patch_file")
echo "patched vendor/i-slint-core ($VER)"
