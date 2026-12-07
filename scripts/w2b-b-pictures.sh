#!/usr/bin/env bash
# Before / after pictures of spec 4.8.10 W2b part B: a grade-separated
# crossing from below (the clearance rows, (4)), the dual carriageway's link
# in Liechtenstein and Black Forest north's vertex 52644 (the seams, (5)),
# on X11 and Wayland. Before: test builds from main before W2b part B
# (scripts/w3-measure.sh into data/w2b-b-base) drawn by OCW_APP_BEFORE (an
# ocw-desktop built from the same commit); after: this branch's test
# builds (OCW_W2B_OUT) drawn by this checkout's release build. The same
# rider look for a place's before and after, another look per place. TEST
# BUILDS only (never published, never on a kiosk).
#
#   OCW_APP_BEFORE=PATH scripts/w2b-b-pictures.sh
#   OCW_W2B_PLACES=REGEX limits the places by name.
set -euo pipefail
cd "$(dirname "$0")/.."
DATA=${DATA:-$HOME/src/OCW/data}
BEFORE=${OCW_W2B_BEFORE:-$DATA/w2b-b-base}
AFTER=${OCW_W2B_OUT:-$DATA/w2b-b-test}
SHOTS=${OCW_W2B_SHOTS:-$AFTER/pictures}
mkdir -p "$SHOTS"
export OCW_PROFILE=release OCW_FPS=0 OCW_AUDIO=off
# place: area start(x,z) orbit(yaw dist height) kit (jersey, second, helmet)
# [character options for the rest of the line, e.g. --age 40s --glasses 2]
PLACES=(
  "crossing-from-below liechtenstein -2412.3,2355.8 30 16 0.8 #00838F #FFEB3B #FAFAFA"
  "crossing-from-side liechtenstein -2412.3,2355.8 110 45 6 #00838F #FFEB3B #FAFAFA"
  "dual-carriageway-link liechtenstein -1996.5,-5371.3 160 6 9 #6D4C41 #A5D6A7 #263238"
  "bf-vertex-52644 bf-north-buehl 18485.1,-86436.2 160 6 9 #EF6C00 #1A237E #FFFFFF"
  "bf-vertex-52644-side bf-north-buehl 18485.1,-86436.2 90 40 4 #EF6C00 #1A237E #FFFFFF"
)
# OCW_W2B_PLACE_LIST: other places, one per line in the same form (Q8's
# underpasses: scripts/w2b-q8-places.txt).
if [ -n "${OCW_W2B_PLACE_LIST:-}" ]; then
  mapfile -t PLACES < <(grep -v '^\s*\(#\|$\)' "$OCW_W2B_PLACE_LIST")
fi
for p in "${PLACES[@]}"; do
  read -r name area start yaw dist h jersey second helmet character <<<"$p"
  look=()
  [ -z "${character:-}" ] || look=(--at "0.8=character $character")
  [[ $name =~ ${OCW_W2B_PLACES:-.} ]] || continue
  for when in before after; do
    if [ $when = before ]; then
      pkg=$BEFORE/$area-solve.ocwpkg
      app=${OCW_APP_BEFORE:-}
      [ -n "$app" ] || { echo "OCW_APP_BEFORE not set: $name before skipped"; continue; }
    else
      pkg=$AFTER/$area-solve.ocwpkg
      app=${OCW_APP_AFTER:-}
    fi
    [ -f "$pkg" ] || { echo "$pkg missing, skipped"; continue; }
    for ws in shot shot-wayland; do
      OCW_APP=$app .claude/skills/run-ocw/drive.sh "$ws" "$SHOTS/$name-$when-${ws#shot}.jpg" 10 -- \
        --world "$pkg" --no-neighbours --free-ride --start "$start" --bots 0 --power 0 --no-audio \
        --at "0.5=time pause" --at "0.5=time 2026-06-20 14:00" --at "0.5=hud off" --at "0.5=hud.profile off" \
        --at "0.8=kit.design --pattern plain --jersey $jersey --second $second --helmet $helmet" "${look[@]}" \
        --at "1=camera.orbit $yaw $dist $h" >/dev/null 2>&1 || echo "$name $when $ws: failed"
    done
  done
done
ls "$SHOTS"
