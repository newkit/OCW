#!/usr/bin/env bash
# Renders scripts/roof-scenes.toml (spec 4.6, realism plan TX1) on a GPU
# build machine: OUT/NAME.png, 2560x1440. Run it in the tree before and in
# the tree after (the scene file and this script copied into the first).
#   scripts/remote.sh leela run 'scripts/roof-shots.sh [--only NAME,GLOB]'
# OUT: OCW_ROOF_OUT, default test-output/tx1/after. OCW_APP=PATH takes a
# built ocw-desktop. The streamed worlds stay in OCW_SCENES_WORLD_CACHE
# (default ~/.cache/ocw-look/worlds). Fails without the material library.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${OCW_ROOF_OUT:-test-output/tx1/after}
RAW=test-output/tx1/raw
rm -rf "$RAW"
mkdir -p "$OUT" "$RAW"
export OCW_SCENES_WORLD_CACHE=${OCW_SCENES_WORLD_CACHE:-$HOME/.cache/ocw-look/worlds}
mkdir -p "$OCW_SCENES_WORLD_CACHE"
scripts/fetch-materials.sh
rc=0
OCW_AUDIO=off OCW_FPS=0 OCW_PROFILE=release OCW_TEST_OUTPUT=off OCW_FLASH_CHECK=off \
  scripts/render-scenes.sh --scenes scripts/roof-scenes.toml --out "$RAW" "$@" || rc=$?
for f in "$RAW"/*.png; do
  [ -e "$f" ] || { echo "no pictures in $RAW" >&2; exit 1; }
  ffmpeg -loglevel error -y -i "$f" -vf crop=2560:1440:0:48 -pix_fmt rgb24 "$OUT/$(basename "$f")"
  echo "$OUT/$(basename "$f")"
done
cp "$RAW"/*.log "$OUT"/ 2>/dev/null || true
if grep -l "material library off\|without textures" "$OUT"/*.log; then
  echo "rendered without the material library" >&2
  exit 1
fi
exit "$rc"
