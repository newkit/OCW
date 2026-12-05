#!/usr/bin/env bash
# The region picker's globe (spec 4.7.4 R-3) in the desktop app: screenshots
# of the whole Earth and of the Black Forest with a Landkreis picked and the
# cached states drawn (X11 and Wayland), a video of `globe tour` for the art
# project. Media go to test-output/ through drive.sh (with index.md rows).
#
#   scripts/test-globe.sh [shots|video|perf|all] (default all; on marge:
#   scripts/remote.sh marge run 'scripts/test-globe.sh')
#
# X11 needs a machine whose Xvfb can present (see the run-ocw skill's
# gotchas); OCW_GLOBE_X11=0 skips it.
set -euo pipefail
cd "$(dirname "$0")/.."
export OCW_AUDIO=off
drive=.claude/skills/run-ocw/drive.sh
what=${1:-all}
common=(--no-audio --window 1600x900 --cmd "globe show")
blackforest=(
  --cmd "globe goto 48.45 8.15 330"
  # A click on the globe over Rastatt: the Landkreis (the deepest area
  # shown at this zoom), its siblings and children outlined.
  --cmd "globe pick --at 48.85,8.25"
  --cmd "globe cached osm-r62768 downloaded"
  --cmd "globe cached osm-r62783 downloading:45"
  --cmd "globe cached osm-r62587 partly"
  --cmd "globe cached osm-r62340 update"
  --at "8=globe info"
)
whole=(--cmd "globe goto 35 5 16000" --at "8=globe info")
log() { grep -aE "console: (globe|picked)|globe: open|panicked|ERROR" "$1" | tail -8 || true; }

if [ "$what" = all ] || [ "$what" = shots ]; then
  modes=(shot-wayland)
  [ "${OCW_GLOBE_X11:-1}" = 1 ] && modes+=(shot)
  for mode in "${modes[@]}"; do
    "$drive" "$mode" /tmp/globe-whole.jpg 10 -- "${common[@]}" "${whole[@]}" >/tmp/globe-whole.out 2>&1 \
      || { echo "$mode whole failed"; tail -20 /tmp/globe-whole.out; }
    log /tmp/globe-whole.out
    "$drive" "$mode" /tmp/globe-blackforest.jpg 10 -- "${common[@]}" "${blackforest[@]}" >/tmp/globe-bf.out 2>&1 \
      || { echo "$mode blackforest failed"; tail -20 /tmp/globe-bf.out; }
    log /tmp/globe-bf.out
  done
fi
if [ "$what" = perf ]; then
  # The frame rate in the release build: the ride alone, then the ride
  # with the globe open and turning (`globe info` at 12 s: mean fps, p95
  # frame time and the globe's GPU memory, over the last 600 frames).
  export OCW_PROFILE=release
  "$drive" shot-wayland /tmp/globe-perf-ride.jpg 16 -- --no-audio --window 1600x900 >/tmp/globe-perf-ride.out 2>&1 || true
  grep -a "render rate" /tmp/globe-perf-ride.log | tail -2 || true
  "$drive" shot-wayland /tmp/globe-perf.jpg 16 -- "${common[@]}" --cmd "globe tour" --at "12=globe info" \
    >/tmp/globe-perf.out 2>&1 || true
  grep -a "render rate" /tmp/globe-perf.log | tail -2 || true
  log /tmp/globe-perf.log
fi
if [ "$what" = all ] || [ "$what" = video ]; then
  "$drive" video-wayland /tmp/globe-tour.mp4 "${OCW_GLOBE_TOUR_S:-22}" -- "${common[@]}" --cmd "globe tour" \
    >/tmp/globe-tour.out 2>&1 || { echo "video failed"; tail -20 /tmp/globe-tour.out; }
  log /tmp/globe-tour.out
fi
