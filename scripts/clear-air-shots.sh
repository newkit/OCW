#!/usr/bin/env bash
# Pictures of the weather's clear air (spec 4.7.4 Q13 (b)): the same camera
# 25 m above the Feldberg looking south towards the Alps on *very clear*
# (300 km), *clear* (150 km), *fair* (80 km) and *cloudy* (50 km) with a
# 250 km render distance, and from above the Teide looking west on *clear*;
# X11 and Wayland (drive.sh, release build), into OUT_DIR with index.md:
#
#   scripts/clear-air-shots.sh [OUT_DIR]     (default test-output/q13-clear-air)
#
# Needs the world packages and the far-view pyramids of the Q12 scenes
# (OCW_WORLD_DATA, default ~/src/OCW/data, as on marge: blackforest/,
# tenerife/, lod-test-q12/).
set -euo pipefail
export LC_ALL=C
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
out=${1:-test-output/q13-clear-air}
data=${OCW_WORLD_DATA:-$HOME/src/OCW/data}
mkdir -p "$out"
export OCW_PROFILE=${OCW_PROFILE:-release}
export OCW_SHOT_TIMEOUT=${OCW_SHOT_TIMEOUT:-600}
export OCW_AUDIO=off
drive=.claude/skills/run-ocw/drive.sh
printf '# The weather'"'"'s clear air (spec 4.7.4 Q13 (b))\n\n| Picture | What it shows |\n|---|---|\n' >"$out/index.md"
row() { printf '| [%s](%s) | %s |\n' "$1" "$1" "$2" >>"$out/index.md"; }
common=(--virtual --no-args-file --window 1600x900 --bots 0
  --at "0.5=time pause" --at "0.5=time 2026-06-21 11:00" --at "0.6=view 250")
bf=(--world "$data/blackforest/blackforest.ocwpkg" --far-view "$data/lod-test-q12/blackforest/lod.json"
  --no-neighbours --at "3=god on" --at "3.5=god.flight hover" --at "4=far.goto 47.8735 8.0040 25 170 -1")
tf=(--world "$data/tenerife/tenerife.ocwpkg" --far-view "$data/lod-test-q12/tenerife/lod.json"
  --at "3=god on" --at "3.5=god.flight hover" --at "4=far.goto 28.2724 -16.6425 40 255 -2")
shot() { # NAME SYSTEM WHAT ARGS...
  local name=$1 sys=$2 what=$3
  shift 3
  local mode=shot
  [ "$sys" = wayland ] && mode=shot-wayland
  "$drive" "$mode" "$out/$name-$sys.jpg" 45 -- "${common[@]}" "$@"
  row "$name-$sys.jpg" "$what ($sys)"
}
for sys in ${OCW_SYSTEMS:-x11 wayland}; do
  for w in very-clear clear fair cloudy; do
    case $w in
      very-clear) km="300 km clear air: the Alps clearest on the horizon" ;;
      clear) km="150 km clear air (the default): the far ranges paler than on very clear" ;;
      fair) km="80 km clear air: the far ranges hazier" ;;
      cloudy) km="50 km clear air: grey haze, the far ranges faint" ;;
    esac
    shot "feldberg-south-$w" "$sys" "Feldberg looking south, weather $w, render distance 250 km: $km" \
      "${bf[@]}" --at "0.6=weather $w"
  done
  shot "teide-west-clear" "$sys" "Above the Teide looking west, weather clear (150 km), render distance 250 km: La Gomera, La Palma (130 km) and El Hierro (145 km) at the edge of the clear air" \
    "${tf[@]}" --at "0.6=weather clear"
done
