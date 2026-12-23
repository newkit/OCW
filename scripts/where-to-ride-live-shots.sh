#!/usr/bin/env bash
# Wayland pictures and a short video of World -> Where to ride (spec 3.2.1):
# the globe over Europe with what the map server has, and a ride started
# at a point picked in the Black Forest. Fresh config / data / cache dirs,
# made-up riders, no sound; the live map server is only read.
#
#   scripts/where-to-ride-live-shots.sh APP LABEL [video]
set -euo pipefail
cd "$(dirname "$0")/.."
APP=${1:?usage: where-to-ride-live-shots.sh APP LABEL [video]}
LABEL=${2:?label}
OUT=test-output/$(date +%F)/where-to-ride-wayland
mkdir -p "$OUT"
S=${OCW_SCRATCH_DIR:-$HOME/.cache/ocw-scratch}
mkdir -p "$S"
T=$(mktemp -d "$S/wtr-shots.XXXXXX")
trap 'rm -rf "$T"' EXIT
fresh() { # NAME RIDER JERSEY
  mkdir -p "$T/$1"/{cfg,data,cache}
  printf 'active = "%s"\n\n[[rider]]\nname = "%s"\nweight_kg = 61.0\nheight_cm = 168.0\nbike = "road"\njersey_color = "%s"\n' \
    "$2" "$2" "$3" >"$T/$1/cfg/riders.toml"
  export OCW_CONFIG_DIR=$T/$1/cfg OCW_DATA_DIR=$T/$1/data OCW_WORLD_CACHE=$T/$1/cache OCW_AUDIO=off
}
export OCW_APP=$APP OCW_TEST_OUTPUT=off OCW_SIZE=1600x900
fresh globe "Cleo Sprinter" "#1E88E5"
.claude/skills/run-ocw/drive.sh shot-wayland "$OUT/$LABEL-globe-europe.png" 40 -- --no-args-file --virtual \
  --bots 0 --no-audio --route hills --record false --cmd "set display.quality low" \
  --at "6=menu worlds" --at "20=globe goto 45.5 6.0 2600"
fresh pick "Dora Downhill" "#8E24AA"
.claude/skills/run-ocw/drive.sh shot-wayland "$OUT/$LABEL-globe-blackforest-pick.png" 45 -- --no-args-file \
  --virtual --bots 0 --no-audio --route hills --record false --cmd "set display.quality low" \
  --at "6=menu worlds" --at "18=globe goto 48.7606 8.2702 12" --at "34=world.pick 48.7606 8.2702"
if [ "${3:-}" = video ]; then
  fresh ride "Ella Tempo" "#F4511E"
  .claude/skills/run-ocw/drive.sh video-wayland "$OUT/$LABEL-ride-from-the-pick.mp4" 8 -- --no-args-file \
    --virtual --bots 2 --no-audio --record false --cmd "set display.quality low" \
    --world "https://ocw-files.newk.it/worlds/grid/bf-north-20261220-p13/root.json#32N" \
    --free-ride --start-at 48.7606,8.2702
fi
ls -la "$OUT"
