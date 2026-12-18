#!/bin/bash
# W2c (2b-4) golden pictures (spec 4.8.10): the Tenerife knot 2359 and the
# split at vertex 14490 on a test package with places, from the cameras of
# W2c (2b-2)'s before shots (top-down knot and split, oblique knot) plus a
# rider riding through the knot. Run on a build machine from a checkout,
# once with main's ocw-desktop (before) and once with this tree's (after):
#   bash scripts/w2c-place-shots.sh OUTDIR APP PACKAGE TAG
# Headless Wayland (weston), only the app's window; no sound. The rider is
# a made-up one with the same look in both runs.
set -u
. "$(dirname "$0")/lib-scratch.sh"
O=${1:?outdir}
APP=${2:?ocw-desktop binary}
W=${3:?world package}
TAG=${4:?before or after}
mkdir -p "$O"
export OCW_AUDIO=off OCW_FPS=0 OCW_APP=$APP
CFG=$(ocw_scratch_dir cfg) && ocw_scratch_cleanup "$CFG"
export OCW_CONFIG_DIR=$CFG
cat > "$CFG/riders.toml" <<'R'
active = "Bea Climber"

[[rider]]
name = "Bea Climber"
weight_kg = 63.0
ftp_w = 230
bike = "road"
frame_color = "#00897B"
jersey_color = "#FDD835"
helmet_color = "#212121"
kit = "sash"
R
DR=.claude/skills/run-ocw/drive.sh
COMMON=(--world "$W" --free-ride --bots 0 --window 1600x900 --start -20262,24655)
SETUP=(--at "0.5=time pause" --at "0.5=time 2026-11-13 12:00" --at "0.6=weather clear" --at "0.8=hud off")
shot() {
    local name=$1
    shift
    $DR shot-wayland "$O/$TAG-$name.jpg" 18 -- "${COMMON[@]}" --power 0 "${SETUP[@]}" \
        --at "2=camera.path key $*" --at "2.5=camera.path play --seconds 600" || echo "FAILED $name"
}
shot knot-top -20250.1 223.0 24661.5 0 -89
shot split-top -20242.6 93.0 24617.6 0 -89
shot knot-oblique -20250.1 150.0 24790.0 0 -42
# Riding through the knot (rider height, the chase camera).
$DR shot-wayland "$O/$TAG-knot-ride.jpg" 12 -- "${COMMON[@]}" --power 160 "${SETUP[@]}" ||
    echo "FAILED knot-ride"
rm -rf "$CFG"
ls -la "$O"
