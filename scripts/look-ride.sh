#!/usr/bin/env bash
# The ride video of the colour looks (spec 11.4.5 *Looks in the app*,
# realism plan C2b): scripts/look-ride-scenes.toml at "Vivid color mode" 0 % and
# with a table (`vivid`: the game's own at 100 %), on a GPU build machine (run it there, `scripts/remote.sh
# MACHINE run scripts/look-ride.sh TABLE.ktx2 OUT [FROM_S]`): 15 s from FROM_S
# on as OUT/SCENE-{today,table,joined}.mp4 without metadata.
set -euo pipefail
cd "$(dirname "$0")/.."
table=${1:?a table (KTX2) or vivid} out=${2:?an output folder} from=${3:-34}
[ "$table" = vivid ] || table=$(realpath "$table")
export OCW_PROFILE=release OCW_AUDIO=off OCW_TEST_OUTPUT=off OCW_FPS=0 OCW_SCENES_MATERIALS=on
export OCW_SCENES_WORLD_CACHE=${OCW_SCENES_WORLD_CACHE:-$HOME/.cache/ocw-look/worlds}
mkdir -p "$out" "$OCW_SCENES_WORLD_CACHE"
for look in today table; do
  cmds="look.vivid 0"
  [ $look = today ] || { [ "$table" = vivid ] && cmds="look.vivid 100" || cmds="look.table $table"; }
  OCW_SCENES_CMDS=$cmds scripts/render-scenes.sh --scenes scripts/look-ride-scenes.toml --out "$out/$look"
done
x264=(-an -c:v libx264 -preset slow -pix_fmt yuv420p -map_metadata -1 -map_chapters -1 -fflags +bitexact -flags:v +bitexact -movflags +faststart)
for f in "$out"/today/*.mp4; do
  n=$(basename "$f" .mp4)
  for look in today table; do
    ffmpeg -loglevel error -y -ss "$from" -t 15 -i "$out/$look/$n.mp4" -vf "crop=iw:ih-96:0:48" "${x264[@]}" -crf 23 "$out/$n-$look.mp4"
  done
  ffmpeg -loglevel error -y -i "$out/$n-today.mp4" -i "$out/$n-table.mp4" -filter_complex \
    "[0]scale=960:-2,pad=iw+4:ih:0:0:white[a];[1]scale=960:-2[b];[a][b]hstack" "${x264[@]}" -crf 21 "$out/$n-joined.mp4"
done
ls -l "$out"/*.mp4
