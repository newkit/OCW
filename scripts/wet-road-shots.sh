#!/usr/bin/env bash
# Renders scripts/wet-road-scenes.toml (spec 14 Phase 9, S4 *Wet surfaces*, realism plan
# L10a) on a GPU build machine: OUT/NAME.png, 2560x1440.
#   scripts/remote.sh leela run 'scripts/wet-road-shots.sh [--only NAME,GLOB]'
# OUT: OCW_WET_OUT, default test-output/wet-road/after. OCW_APP=PATH takes a
# built ocw-desktop, OCW_WET_QUALITY=low another preset. The streamed worlds
# stay in OCW_SCENES_WORLD_CACHE (default ~/.cache/ocw-look/worlds).
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${OCW_WET_OUT:-test-output/wet-road/after}
RAW=test-output/wet-road/raw
rm -rf "$RAW"
mkdir -p "$OUT" "$RAW"
export OCW_SCENES_WORLD_CACHE=${OCW_SCENES_WORLD_CACHE:-$HOME/.cache/ocw-look/worlds}
mkdir -p "$OCW_SCENES_WORLD_CACHE"
SCENES=$RAW/scenes.toml
sed "s/set display.quality high/set display.quality ${OCW_WET_QUALITY:-high}/" scripts/wet-road-scenes.toml > "$SCENES"
rc=0
OCW_AUDIO=off OCW_FPS=0 OCW_PROFILE=release OCW_TEST_OUTPUT=off OCW_FLASH_CHECK=off \
  scripts/render-scenes.sh --scenes "$SCENES" --out "$RAW" "$@" || rc=$?
for f in "$RAW"/*.png; do
  [ -e "$f" ] || { echo "no pictures in $RAW" >&2; exit 1; }
  ffmpeg -loglevel error -y -i "$f" -vf crop=2560:1440:0:48 -pix_fmt rgb24 "$OUT/$(basename "$f")"
  echo "$OUT/$(basename "$f")"
done
exit "$rc"
