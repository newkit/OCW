#!/usr/bin/env bash
# The pictures and the video of *Reset camera view after* (spec 3.2.6):
# the Settings -> Camera page, an orbited chase view and the same view after
# the automatic reset (setting 2s), and a short video of the orbit and the
# reset. Desktop app on headless weston (Wayland), fresh config and data
# folders, the virtual trainer, no sound, a made-up rider.
#
#   scripts/camera-reset-shots.sh before|after
#
# `before` takes only the Camera page (the old "Return" row). Output:
# test-output/DATE/camera-reset-after/ with an index.md line per file.
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/lib-scratch.sh
homes=$(ocw_scratch_dir homes)  # the fresh homes of the scenes, removed on exit
ocw_scratch_cleanup "$homes"
mode=${1:?before|after}
export OCW_AUDIO=off OCW_TEST_OUTPUT=off
unset OCW_HOME OCW_CONFIG_DIR OCW_DATA_DIR OCW_ACTIVITIES_DIR
drive=.claude/skills/run-ocw/drive.sh
day=$(date +%F)
out=$PWD/test-output/$day/camera-reset-after
mkdir -p "$out"
commit=${OCW_BUILD_ID:-$(git rev-parse --short HEAD 2>/dev/null || echo unknown)}
[ -f "$out/index.md" ] || printf '| date | commit | machine | run | file | what it shows |\n|---|---|---|---|---|---|\n' >"$out/index.md"
row() { echo "| $day | $commit | $(hostname -s) | $mode | [$1]($1) | $2 |" >>"$out/index.md"; }

cargo build -p ocw-desktop

# A fresh home per run, with a made-up rider (a different look each scene).
fresh() {
  local home
  home=$(mktemp -d "$homes/home.XXXXXX")
  mkdir -p "$home/config" "$home/data"
  cat >"$home/config/riders.toml" <<EOF
active = "$1"

[[rider]]
name = "$1"
weight_kg = $2
ftp_w = 240
bike = "$3"
frame_color = "$4"
jersey_color = "$5"
helmet_color = "$6"
kit = "$7"
EOF
  echo "$home"
}

run() { # HOME_DIR drive-args...
  local home=$1
  shift
  HOME=$home XDG_CONFIG_HOME=$home/.config XDG_DATA_HOME=$home/.local/share \
    OCW_CONFIG_DIR=$home/config OCW_DATA_DIR=$home/data OCW_WORLD_CACHE=$home/worlds \
    "$drive" "$@"
}

# 1. Settings -> Camera.
home=$(fresh "Ada Rider" 61.0 road "#00897B" "#FDD835" "#212121" band)
run "$home" shot-wayland "$out/$mode-camera-page.jpg" 5 -- --virtual --bots 2 --route hills \
  --at "0.5=time pause" --at "0.5=time 2026-06-12 12:00" --at "2=menu open" --at "2.5=menu camera"
row "$mode-camera-page.jpg" "Settings -> Camera page ($mode)"
[ "$mode" = before ] && exit 0

# 2. Orbited with the stick (0.8 s), zoomed in (LB + stick, 0.5 s), then
#    the reset after 2 s without camera input.
home=$(fresh "Bea Climber" 74.0 gravel "#E53935" "#1E88E5" "#F2F2EE" stripes)
run "$home" shot-wayland "$out/after-reset-2s.jpg" 9 -- --virtual --bots 2 --route hills \
  --power 220 --cmd "set controls.camera_reset_after 2s" \
  --at "0.5=time pause" --at "0.5=time 2026-06-12 16:00" \
  --at "3=camera.stick 1 0.4 0.8" --at "3.9=camera.stick 0 1 0.5 --zoom" \
  --at "5=screenshot $out/orbited.jpg"
row "orbited.jpg" "chase camera orbited with the right stick (camera.stick), 0.8 s after the stick let go"
row "after-reset-2s.jpg" "the same ride after the automatic reset (controls.camera_reset_after 2s): direction and zoom back behind the rider"

# 3. The video: orbit, wait 2 s, the eased reset (game time 3 s ... 11 s).
home=$(fresh "Cleo Sprint" 58.0 road "#FB8C00" "#8E24AA" "#FFFFFF" plain)
run "$home" video-wayland "$out/orbit-and-reset.mp4" 8 -- --virtual --bots 2 --route hills \
  --power 220 --cmd "set controls.camera_reset_after 2s" \
  --at "0.5=time pause" --at "0.5=time 2026-06-12 10:30" \
  --at "4=camera.stick 1 0.4 0.8" --at "4.9=camera.stick 0 1 0.5 --zoom"
row "orbit-and-reset.mp4" "video: the stick orbits the camera, 2 s later it eases back (direction and zoom)"
