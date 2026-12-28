#!/usr/bin/env bash
# Builds the two server-side assets every GitHub release carries (spec 11.3
# *Releases*: production installs only published release files) on a Linux
# build machine:
#
#   scripts/release-site.sh [OUT_DIR]     (default: ~/ocw-release-<version>)
#
# run through `scripts/remote.sh MACHINE run 'scripts/release-site.sh'` from
# a checkout of the "Release X.Y.Z" commit. Writes
#   OUT_DIR/OpenCyclingWorld-<version>-<sha>-site.zip
#       the whole browser site of `make web-preview web-preview-xr
#       workshop-web-preview web-preview-site` (target/web-preview-site/ as
#       it is, its contents at the zip's root: the ride page, xr/,
#       workshop/, credits.html, licenses/, worlds/, site.txt; no
#       precompressed copies)
#   OUT_DIR/ocw-portrait-<version>-<sha>-linux-x86_64
#       the portrait worker with its models embedded (OCW_REQUIRE_MODELS=1)
#
# PREVIEW_WORLDS: the preview's signed worlds (default: the main checkout's
# target/web-preview-worlds/release, then this checkout's). The commit comes
# from OCW_SHA or OCW_BUILD_ID (scripts/remote.sh passes it), else git.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
export OCW_REQUIRE_MODELS=1
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' Cargo.toml)
sha=${OCW_SHA:-${OCW_BUILD_ID:-$(git rev-parse --short HEAD 2>/dev/null || echo nogit)}}
case $sha in *-dirty) echo "refusing a release from a dirty tree ($sha)" >&2; exit 1 ;; esac
out=${1:-$HOME/ocw-release-$version}
mkdir -p "$out"
out=$(cd "$out" && pwd)
worlds=${PREVIEW_WORLDS:-}
if [ -z "$worlds" ]; then
  for d in "$HOME/src/OCW/target/web-preview-worlds/release" target/web-preview-worlds/release; do
    [ -f "$d/preview-worlds.json" ] && { worlds=$d; break; }
  done
fi
[ -n "$worlds" ] || { echo "no preview worlds (PREVIEW_WORLDS, or gh release download web-preview-worlds)" >&2; exit 1; }
rm -rf target/web-preview-site
make web-preview
make web-preview-xr
make workshop-web-preview
make web-preview-site PREVIEW_WORLDS="$worlds"
[ -f target/web-preview-site/materials/index.json ] || { echo "the site has no texture set (materials/)" >&2; exit 1; }
zip=$out/OpenCyclingWorld-$version-$sha-site.zip
rm -f "$zip"
(cd target/web-preview-site && zip -qr -9 "$zip" .)
cargo build --release -p ocw-portrait
install -m 755 target/release/ocw-portrait "$out/ocw-portrait-$version-$sha-linux-x86_64"
(cd "$out" && sha256sum "$(basename "$zip")" "ocw-portrait-$version-$sha-linux-x86_64" && unzip -l "$(basename "$zip")" | tail -1)
