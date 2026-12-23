#!/usr/bin/env bash
# Renders scripts/base-colour-scenes.toml (spec 4.6 *Base colours*, realism
# plan TX1c) on a GPU build machine: OUT/NAME.png, 2560x1440. Run it in the
# tree before and in the tree after (the scene file and this script copied
# into the first), and with OCW_MATERIALS=off for the flat look.
#   scripts/remote.sh leela run 'scripts/base-colour-shots.sh [--only NAME,GLOB]'
# OUT: OCW_SHOTS_OUT, default test-output/tx1c/after. OCW_APP=PATH takes a
# built ocw-desktop. The streamed worlds stay in OCW_SCENES_WORLD_CACHE
# (default ~/.cache/ocw-look/worlds). Fails without the material library
# unless it is off.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${OCW_SHOTS_OUT:-test-output/tx1c/after}
RAW=test-output/tx1c/raw
rm -rf "$RAW"
mkdir -p "$OUT" "$RAW"
export OCW_SCENES_WORLD_CACHE=${OCW_SCENES_WORLD_CACHE:-$HOME/.cache/ocw-look/worlds}
mkdir -p "$OCW_SCENES_WORLD_CACHE"
[ "${OCW_MATERIALS:-}" = off ] || scripts/fetch-materials.sh
rc=0
OCW_AUDIO=off OCW_FPS=0 OCW_PROFILE=release OCW_TEST_OUTPUT=off OCW_FLASH_CHECK=off \
  scripts/render-scenes.sh --scenes scripts/base-colour-scenes.toml --out "$RAW" "$@" || rc=$?
for f in "$RAW"/*.png; do
  [ -e "$f" ] || { echo "no pictures in $RAW" >&2; exit 1; }
  ffmpeg -loglevel error -y -i "$f" -vf crop=2560:1440:0:48 -pix_fmt rgb24 "$OUT/$(basename "$f")"
  echo "$OUT/$(basename "$f")"
done
cp "$RAW"/*.log "$OUT"/ 2>/dev/null || true
if [ "${OCW_MATERIALS:-}" != off ] && grep -l "material library off\|without textures" "$OUT"/*.log; then
  echo "rendered without the material library" >&2
  exit 1
fi
exit "$rc"
