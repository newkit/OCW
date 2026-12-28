#!/usr/bin/env bash
# Fetches the material library (spec §4.6, Phase 8 T1): downloads the sources
# pinned in assets/materials.toml (URL + SHA-256) once into a cache, checks
# every hash, converts them to KTX2 and writes the git-ignored
# assets/materials/ (textures, manifest copy, CREDITS.md). Materials already
# converted from the same pins are skipped, so every build path can run it.
# The bark (spec 4.6 *Plant pictures*) is made from the pins in
# assets/plants.toml along with them, in both forms below.
#
#   scripts/fetch-materials.sh [--out DIR] [--only meadow,asphalt] [--cache DIR]
#   scripts/fetch-materials.sh --web [--out DIR] [--families astc,etc2,bc]
#       the browser app's texture set from the same pins into the
#       git-ignored assets/materials-web/ (spec 4.6 *The browser's texture
#       set*; index.json, the packs, CREDITS.md); scripts/build-web.sh puts
#       it into the page. Skipped when it is up to date.
#
# Cache: $OCW_MATERIAL_CACHE, else ~/.cache/ocw/material-sources (Windows:
# %LOCALAPPDATA%\ocw\material-sources). Windows without bash:
#   cargo run --release -p ocw-assets -- materials fetch
# OCW_MATERIALS_OPTIONAL=1: a failed fetch (no network) only warns; the app
# then draws the flat land-use colours.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
cmd=(materials fetch)
case "${1:-}" in
  --web) cmd=(materials web); shift ;;
esac
if ! cargo run -q --release -p ocw-assets -- "${cmd[@]}" "$@"; then
  if [ "${OCW_MATERIALS_OPTIONAL:-0}" = 1 ]; then
    echo "warning: material library not fetched; the app draws flat colours" >&2
    exit 0
  fi
  exit 1
fi
