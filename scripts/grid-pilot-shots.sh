#!/usr/bin/env bash
# Proof of the streaming pilot (spec 4.7.4 *Streaming pilot*): headless runs
# of the installed pilot build on the machine that serves the pilot (marge),
# with fresh config, data and world-cache folders, the virtual trainer and a
# made-up rider:
#
#   1 package   the Liechtenstein package (/var/tmp/ocw), Vaduz - Malbun at 1.4 km (before)
#   2 cold      the pilot streamed from the empty cache, the same place (after)
#   3 ride      a ride from the start in real time on the stream from its own
#               empty cache, on Wayland with the GPU (the X11 runs render
#               in software, too slowly for a real-time ride), the streaming
#               status every 30 s (stalls: frames without the rider's tile)
#   4 video     a short video at 1.4 km (frame capture)
#   5 offline   the service stopped: the pilot opened again from the cache only
#
#   scripts/remote.sh marge run 'scripts/grid-pilot-shots.sh [all|ride]'
#
# Pictures, logs and summary.txt go to test-output/streaming-pilot/ with
# index.md (drive.sh's own archive is off: one copy). Environment as
# scripts/grid-pilot.sh (OCW_GRID_PILOT_SHARE, OCW_GRID_PILOT_PORT), OCW_APP
# (default: the pilot's app), OCW_PILOT_PACKAGE (the package to compare),
# OCW_PILOT_SHOT_S (seconds before a shot, default 50).
set -euo pipefail
cd "$(dirname "$0")/.."
P=${OCW_GRID_PILOT:-$HOME/ocw-grid-pilot}
SHARE=${OCW_GRID_PILOT_SHARE:-/var/tmp/ocw-grid-pilot}
PORT=${OCW_GRID_PILOT_PORT:-47890}
URL="http://127.0.0.1:$PORT/grid/latest"
export OCW_APP=${OCW_APP:-$SHARE/app/ocw-desktop}
PKG=${OCW_PILOT_PACKAGE:-/var/tmp/ocw/liechtenstein.ocwpkg}
WAIT=${OCW_PILOT_SHOT_S:-50}
UNIT=ocw-grid-pilot.service
O=$PWD/test-output/streaming-pilot
R=$P/run
steps=${1:-all}
drive=.claude/skills/run-ocw/drive.sh
export OCW_TEST_OUTPUT=off OCW_SIZE=${OCW_SIZE:-1920x1080} OCW_AUDIO=off
mkdir -p "$O"
[ "$steps" = all ] && rm -f "$O/summary.txt"
[ "$steps" = ride ] || rm -rf "$R"
rm -rf "$R/cache-ride"
mkdir -p "$R/cfg" "$R/data" "$R/cache" "$R/cache-ride"
# A made-up rider, the same in every run (before / after compare).
cat >"$R/cfg/riders.toml" <<'TOML'
active = "Mira Bergwind"

[[rider]]
name = "Mira Bergwind"
weight_kg = 61.0
ftp_w = 250
bike = "gravel"
frame_color = "#00838F"
jersey_color = "#F4511E"
helmet_color = "#FAFAFA"
kit = "band"
TOML
export OCW_CONFIG_DIR=$R/cfg XDG_DATA_HOME=$R/data
common=(--no-args-file --virtual --power 300 --bots 0 --route "Vaduz - Malbun"
  --trust-root "$SHARE/pilot-root.pub.json" --world-cache "$R/cache" --real-weather false
  --cmd "time 2026-09-20 11:00" --cmd "camera.mode chase"
  --cmd "character --body b --hair ponytail --hair-colour #4E342E --skin 4")
at14=(--cmd "teleport 1.4" --at "$((WAIT - 8))=world.stream")
row() { # FILE WHAT
  printf '| %s | %s | marge | %s |\n' "$(date '+%F %T')" "$(basename "$1")" "$2" >>"$O/index.md"
}
[ -f "$O/index.md" ] || printf '# Streaming pilot (spec 4.7.4)\n\n| Time | File | Machine | What it shows |\n|---|---|---|---|\n' >"$O/index.md"
stream_lines() { grep -hE 'world streaming:|world package|files site' "$1" | sed 's/\x1b\[[0-9;]*m//g' | tail -n "${2:-6}" || true; }
cache_mb() { du -sm "$R/cache" | cut -f1; }
{
  echo "streaming pilot proof, $(date '+%F %T'), app $("$OCW_APP" --version 2>/dev/null || echo ?)"
  echo "url $URL, latest $(curl -fsS "$URL" || echo '?')"
} >>"$O/summary.txt"
systemctl --user is-active --quiet "$UNIT" || { echo "$UNIT is not running" >&2; exit 1; }
trap 'systemctl --user start "$UNIT"' EXIT

if [ "$steps" = all ]; then
# 1 the package (before)
$drive shot "$O/li-package-1.4km.jpg" "$WAIT" -- "${common[@]}" --world "$PKG" "${at14[@]}"
row "$O/li-package-1.4km.jpg" "before: the Liechtenstein package, Vaduz - Malbun at 1.4 km, made-up rider Mira Bergwind (chase camera, X11)"

# 2 the pilot from the empty cache (after)
$drive shot "$O/li-stream-cold-1.4km.jpg" "$WAIT" -- "${common[@]}" --world "$URL" "${at14[@]}"
row "$O/li-stream-cold-1.4km.jpg" "after: the streaming pilot (Liechtenstein on the grid over HTTP) from an empty cache, same place, rider and camera"
{
  echo
  echo "== 2 cold start (empty cache): cache now $(cache_mb) MB"
  stream_lines "$O/li-stream-cold-1.4km.log" 8
} >>"$O/summary.txt"

fi

# 3 a ride from the start in real time, from its own empty cache
ride_s=${OCW_PILOT_RIDE_S:-180}
ride=("${common[@]}")
ride[${#ride[@]}]=--world-cache
ride[${#ride[@]}]=$R/cache-ride
OCW_SIZE=1280x720 $drive shot-wayland "$O/li-stream-ride.jpg" "$ride_s" -- "${ride[@]}" --world "$URL" --power 420 \
  --at "30=world.stream" --at "60=world.stream" --at "90=world.stream" --at "120=world.stream" \
  --at "$((ride_s - 5))=world.stream"
row "$O/li-stream-ride.jpg" "the streaming pilot after a ${ride_s} s ride from Vaduz at 420 W from an empty cache (Wayland, GPU; status lines in li-stream-ride.log)"
{
  echo
  echo "== 3 ride ${ride_s} s from the start, own empty cache: now $(du -sm "$R/cache-ride" | cut -f1) MB"
  stream_lines "$O/li-stream-ride.log" 12
  grep -h 'render rate' "$O/li-stream-ride.log" | sed 's/\x1b\[[0-9;]*m//g' | tail -2
} >>"$O/summary.txt"
[ "$steps" = ride ] && { cat "$O/summary.txt"; exit 0; }

# 4 a short video at 1.4 km
$drive video "$O/li-stream-1.4km.mp4" 8 -- "${common[@]}" --world "$URL" --cmd "teleport 1.4"
row "$O/li-stream-1.4km.mp4" "the streaming pilot ridden at 1.4 km, 8 s (frame capture, X11)"

# 5 offline: the service stopped, the same place from the cache
systemctl --user stop "$UNIT"
code=$(curl -s -o /dev/null -w '%{http_code}' "$URL" || true)
$drive shot "$O/li-stream-offline-1.4km.jpg" "$WAIT" -- "${common[@]}" --world "$URL" "${at14[@]}"
systemctl --user start "$UNIT"
row "$O/li-stream-offline-1.4km.jpg" "the streaming pilot opened again with the files site stopped (HTTP $code): from the cache only, same place"
{
  echo
  echo "== 5 offline (site answered '$code'): cache $(cache_mb) MB"
  stream_lines "$O/li-stream-offline-1.4km.log" 8
  grep -hiE 'error|refus|cannot' "$O/li-stream-offline-1.4km.log" | sed 's/\x1b\[[0-9;]*m//g' | head -5 || true
} >>"$O/summary.txt"
cat "$O/summary.txt"
ls -la "$O"
