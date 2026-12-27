#!/usr/bin/env bash
# Renders scripts/colour-reference-scenes-new.toml (realism plan C1a, Q22) on a
# GPU build machine: OUT/NAME.png, the lossless 2560x1440 master, and
# OUT/NAME.jpg, the copy to send. Run it through scripts/remote.sh:
#   scripts/remote.sh leela run 'scripts/colour-reference-new.sh [--only NAME,GLOB]'
# OUT: OCW_COLOUR_OUT, default test-output/colour-reference-new. OCW_APP=PATH
# takes a built ocw-desktop. The streamed worlds stay in OCW_SCENES_WORLD_CACHE
# (default ~/.cache/ocw-look/worlds); a first run fills it, so a scene with
# missing tiles is rendered again.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${OCW_COLOUR_OUT:-test-output/colour-reference-new}
# The scenes save their pictures here (relative to the repository root).
RAW=test-output/colour-reference-new/raw
rm -rf "$RAW"
mkdir -p "$OUT" "$RAW"
export OCW_SCENES_WORLD_CACHE=${OCW_SCENES_WORLD_CACHE:-$HOME/.cache/ocw-look/worlds}
mkdir -p "$OCW_SCENES_WORLD_CACHE"
rc=0
OCW_AUDIO=off OCW_FPS=0 OCW_PROFILE=release OCW_TEST_OUTPUT=off OCW_FLASH_CHECK=off \
  scripts/render-scenes.sh --scenes scripts/colour-reference-scenes-new.toml --out "$RAW" "$@" || rc=$?
for f in "$RAW"/*.png; do
  [ -e "$f" ] || { echo "no pictures in $RAW" >&2; exit 1; }
  n=$(basename "$f" .png)
  # The stamp's and the build label's rows cut off.
  ffmpeg -loglevel error -y -i "$f" -vf crop=2560:1440:0:48 -pix_fmt rgb24 "$OUT/$n.png"
  ffmpeg -loglevel error -y -i "$OUT/$n.png" -pix_fmt yuvj444p -q:v 1 "$OUT/$n.jpg"
  echo "$OUT/$n.png"
done
exit "$rc"
