#!/usr/bin/env bash
# World -> Where to ride in the desktop app with a real mouse and keyboard
# (spec 3.2.1 *Start point on the globe*): the app on a virtual X server
# (Xvfb, lavapipe), xdotool presses, the public map server's list (read
# only), fresh config / data / cache dirs, a made-up rider, no sound.
#
#   scripts/where-to-ride-x11.sh APP OUT LABEL [CASE...]
#
# CASE is PLACE-INPUT (andorra | blackforest) - (mouse | keys): the globe is
# turned to the place (console), then
#   mouse  a click on the globe, a click on Ride from here, Enter
#   keys   Tab, Enter (pick), Tab, Enter, Enter
# Writes OUT/LABEL-CASE-{globe,pick,ask,after}.png (the virtual display,
# which shows nothing but the app) and .log; prints what the app opened.
set -euo pipefail
cd "$(dirname "$0")/.."
APP=${1:?usage: where-to-ride-x11.sh APP OUT LABEL [CASE...]}
OUT=${2:?out}
LABEL=${3:?label}
shift 3
[ $# -gt 0 ] || set -- andorra-mouse blackforest-mouse blackforest-keys
mkdir -p "$OUT"
S=${OCW_SCRATCH_DIR:-$HOME/.cache/ocw-scratch}
mkdir -p "$S"
T=$(mktemp -d "$S/wtr-x11.XXXXXX")
app_pid= x_pid=
cleanup() {
  [ -z "$app_pid" ] || kill "$app_pid" 2>/dev/null || true
  [ -z "$x_pid" ] || kill "$x_pid" 2>/dev/null || true
  rm -rf "$T"
}
trap cleanup EXIT
D=:$((200 + $$ % 700))
Xvfb "$D" -screen 0 1280x720x24 -nolisten tcp >"$T/xvfb.log" 2>&1 &
x_pid=$!
export DISPLAY=$D
# Waits (up to $1 s) for a line of the log that matches $2 after line $3.
wait_log() {
  for _ in $(seq $(($1 * 2))); do
    tail -n "+$(($3 + 1))" "$log" 2>/dev/null | grep -qE "$2" && return 0
    kill -0 "$app_pid" 2>/dev/null || return 1
    sleep 0.5
  done
  return 1
}
rc=0
for c in "$@"; do
  place=${c%-*} how=${c#*-}
  case $place in
    andorra) lat=42.5450 lon=1.5150 name="Ada Rider" jersey="#FFC107" ;;
    blackforest) lat=48.7606 lon=8.2398 name="Bea Climber" jersey="#43A047" ;;
    *) echo "unknown place $place" >&2; exit 2 ;;
  esac
  log=$OUT/$LABEL-$c.log
  mkdir -p "$T/$c"/{cfg,data,cache}
  printf 'active = "%s"\n\n[[rider]]\nname = "%s"\nweight_kg = 66.0\nheight_cm = 172.0\nbike = "road"\njersey_color = "%s"\n' \
    "$name" "$name" "$jersey" >"$T/$c/cfg/riders.toml"
  shot() { ffmpeg -nostdin -loglevel error -y -f x11grab -video_size 1280x720 -i "$D" -frames:v 1 "$OUT/$LABEL-$c-$1.png"; }
  OCW_CONFIG_DIR=$T/$c/cfg OCW_DATA_DIR=$T/$c/data OCW_WORLD_CACHE=$T/$c/cache OCW_AUDIO=off \
    PULSE_SERVER=unix:/nonexistent/ocw-no-audio WGPU_BACKEND=vulkan WGPU_ADAPTER_NAME=llvmpipe \
    WAYLAND_DISPLAY='' "$APP" --no-args-file --virtual --bots 0 --no-audio --route hills --record false \
    --window 1280x720 --cmd "set display.quality low" --at "6=menu worlds" \
    --at "22=globe goto $lat $lon 12" --at "38=world.list" >"$log" 2>&1 &
  app_pid=$!
  if ! wait_log 180 "http.*(root|manifest)\.json|did not answer|no worlds" 0; then
    echo "$c: no world list" >&2
    rc=1
  fi
  sleep 14
  # No window manager here: the app's window gets the keys only when told.
  w=$(xdotool search --onlyvisible --name '.*' | tail -1)
  xdotool windowfocus "$w"
  sleep 1
  shot globe
  n=$(wc -l <"$log")
  if [ "$how" = keys ]; then
    for k in Tab Return Tab; do xdotool key --delay 200 "$k"; sleep 2; done
  else
    xdotool mousemove 420 360; sleep 1.5
    xdotool mousedown 1; sleep 0.3; xdotool mouseup 1; sleep 3
  fi
  shot pick
  tail -n "+$((n + 1))" "$log" | sed 's/\x1b\[[0-9;]*m//g' | grep "start point picked" | tail -1 || true
  if [ "$how" = mouse ]; then
    xdotool mousemove 870 310; sleep 1
    xdotool mousedown 1; sleep 0.3; xdotool mouseup 1; sleep 3
  else
    xdotool key --delay 200 Return; sleep 3
  fi
  shot ask
  xdotool key --delay 200 Return; sleep 4
  shot after
  if wait_log 100 "ride switch: (loading|riding)" "$n"; then
    if wait_log 240 "ride switch: riding" "$n"; then
      sleep 8
      shot ride
      echo "PASS $LABEL $c: rides"
    else
      echo "FAIL $LABEL $c: loading, not riding"
      rc=1
    fi
  else
    echo "FAIL $LABEL $c: Enter, Enter after the pick started nothing"
    rc=1
  fi
  sed 's/\x1b\[[0-9;]*m//g' "$log" | tail -n "+$((n + 1))" |
    grep -E "world.open|ride switch|free ride from|lean ride from|not start|error" | head -8 || true
  kill "$app_pid" 2>/dev/null || true
  wait "$app_pid" 2>/dev/null || true
  app_pid=
done
exit $rc
