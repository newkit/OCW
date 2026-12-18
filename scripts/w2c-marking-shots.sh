#!/bin/bash
# W2c (4) pictures (spec 4.8.10): markings and crossings on the merged
# surface – twin zebras painted as one, zebras whole on a place instead of
# cut at its mouth row, lines ending where they meet another lane. Run on
# a build machine from a checkout with an ocw-desktop before W2c (4) (TAG
# before; the first pictures were made with a temporary switch that drew
# the old way, since removed) and one with it (TAG after):
#   bash scripts/w2c-marking-shots.sh OUTDIR APP SCENES TAG
# SCENES: lines "name package x,z yaw pitch distance" (the package under
# ~/src/OCW/data/; the camera orbit round the rider), e.g.
# scripts/w2c-marking-scenes.txt.
# Headless Wayland (weston), only the app's window; no sound; fresh config
# and data dirs, the virtual trainer, a made-up rider with a different look
# per scene (the same in both runs).
set -u
. "$(dirname "$0")/lib-scratch.sh"
O=${1:?outdir}
APP=${2:?ocw-desktop binary}
SCENES=${3:?scenes file}
TAG=${4:?before or after}
mkdir -p "$O"
export OCW_AUDIO=off OCW_FPS=0 OCW_APP=$APP
DR=.claude/skills/run-ocw/drive.sh
LOOKS=(
    "--body a --hair short --hair-colour #5D4037 --skin 7|--pattern band --jersey #C62828 --second #FFFFFF --shorts #FFFFFF --socks #C62828 --helmet #C62828"
    "--body b --hair long --hair-colour #000000 --skin 8|--pattern plain --jersey #FDD835 --second #263238 --shorts #263238 --helmet #FDD835"
    "--body a --hair long --hair-colour #FFCC80 --skin 3|--pattern gradient --jersey #039BE5 --second #E1F5FE --shorts #1E1E22 --helmet #039BE5"
    "--body b --hair short --hair-colour #9E9E9E --skin 5|--pattern plain --jersey #2E7D32 --second #A5D6A7 --shorts #1B5E20 --helmet #FFFFFF"
    "--body a --hair long --hair-colour #6D4C41 --skin 4|--pattern band --jersey #6A1B9A --second #F3E5F5 --shorts #212121 --helmet #6A1B9A"
    "--body b --hair long --hair-colour #B71C1C --skin 2|--pattern band --jersey #FF7043 --second #263238 --shorts #263238 --helmet #FF7043"
)
i=0
while read -r name pkg start yaw pitch dist; do
    [ -z "${name:-}" ] && continue
    case $name in \#*) continue ;; esac
    look=${LOOKS[$((i % ${#LOOKS[@]}))]}
    i=$((i + 1))
    tmp=$(ocw_scratch_dir shots) && ocw_scratch_cleanup "$tmp"
    mkdir -p "$tmp/config" "$tmp/data"
    OCW_CONFIG_DIR=$tmp/config OCW_DATA_DIR=$tmp/data \
        $DR shot-wayland "$O/$TAG-$name.jpg" 12 -- --world "$HOME/src/OCW/data/$pkg" --no-neighbours --free-ride \
        --start "$start" --bots 0 --power 0 --window 1600x900 \
        --at "0.5=time pause" --at "0.5=time 2026-06-20 14:00" --at "0.5=hud off" \
        --at "0.5=hud.profile off" --at "0.6=character ${look%%|*}" --at "0.7=kit.design ${look#*|}" \
        --at "1=camera.orbit $yaw $pitch $dist" < /dev/null || echo "FAILED $name"
    rm -rf "$tmp"
done < "$SCENES"
ls -la "$O"
