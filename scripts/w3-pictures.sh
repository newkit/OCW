#!/usr/bin/env bash
# Before / after pictures of spec 4.8.10 W3 (the joint height solve): the
# test builds of scripts/w3-measure.sh (`--heights legacy` and `solve`),
# each golden place at rider height and from the side, on X11 and Wayland.
# The same rider look for a place's before and after; another look per place.
# TEST BUILDS only (never published, never on a kiosk).
#
#   scripts/w3-pictures.sh            all places
#   OCW_W3_OUT=DIR                    the packages' folder (w3-measure.sh's)
#
# The pictures are archived by drive.sh (OCW_TEST_OUTPUT, default
# test-output/).
set -euo pipefail
cd "$(dirname "$0")/.."
DATA=${DATA:-$HOME/src/OCW/data}
OUT=${OCW_W3_OUT:-$DATA/w3-test}
SHOTS=${OCW_W3_SHOTS:-$OUT/pictures}
mkdir -p "$SHOTS"
export OCW_PROFILE=release OCW_FPS=0 OCW_AUDIO=off
# place: area start(x,z) kit (jersey, second, helmet); OCW_W3_PLACES=REGEX
# limits the places by name.
PLACES=(
  "balzers-vertex liechtenstein -5473.0,10087.1 #1E6FB8 #F4C430 #F4C430"
  "triesen-bergstrasse liechtenstein -690.7,4555.1 #2E7D32 #FAFAFA #212121"
  "bf-vertex-52644 bf-north-buehl 18485.1,-86436.2 #8E24AA #FFB300 #FAFAFA"
  "bf-buehl-kink bf-north-buehl 16325.9,-81440.8 #C62828 #263238 #263238"
)
# view: name orbit
VIEWS=("rider 160 6 9" "side 90 40 4")
for p in "${PLACES[@]}"; do
  read -r name area start jersey second helmet <<<"$p"
  [[ $name =~ ${OCW_W3_PLACES:-.} ]] || continue
  for mode in ${OCW_W3_MODES:-legacy solve}; do
    pkg=$OUT/$area-$mode.ocwpkg
    [ -f "$pkg" ] || { echo "$pkg missing, skipped"; continue; }
    for v in "${VIEWS[@]}"; do
      read -r view yaw dist h <<<"$v"
      for ws in shot shot-wayland; do
        .claude/skills/run-ocw/drive.sh "$ws" "$SHOTS/$name-$view-$mode-${ws#shot}.jpg" 10 -- \
          --world "$pkg" --no-neighbours --free-ride --start "$start" --bots 0 --power 0 --no-audio \
          --at "0.5=time pause" --at "0.5=time 2026-06-20 14:00" --at "0.5=hud off" --at "0.5=hud.profile off" \
          --at "0.8=kit.design --pattern plain --jersey $jersey --second $second --helmet $helmet" \
          --at "1=camera.orbit $yaw $dist $h" >/dev/null 2>&1 || echo "$name $view $mode $ws: failed"
      done
    done
  done
done
ls "$SHOTS"
