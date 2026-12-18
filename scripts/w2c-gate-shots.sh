#!/bin/bash
# W2c (7) pictures (spec 4.8.10): the places of the road rules that are not
# 0 on the test builds of today's pipeline (scripts/w2c-measure-gates.sh),
# one picture each, as both apps draw them. Run on a build machine from a
# checkout:
#   bash scripts/w2c-gate-shots.sh OUTDIR APP SCENES
# SCENES: lines "name package x,z yaw pitch distance" (packages under
# ~/src/OCW/data/; the camera orbit round the rider), e.g.
# scripts/w2c-gate-scenes.txt. Headless Wayland (weston), only the app's
# window; no sound; fresh config and data dirs, the virtual trainer, a
# made-up rider with a different look per scene.
set -u
. "$(dirname "$0")/lib-scratch.sh"
O=${1:?outdir}
APP=${2:?ocw-desktop binary}
SCENES=${3:?scenes file}
mkdir -p "$O"
export OCW_AUDIO=off OCW_FPS=0 OCW_APP=$APP
DR=.claude/skills/run-ocw/drive.sh
LOOKS=(
    "--body b --hair long --hair-colour #3E2723 --skin 6|--pattern band --jersey #00897B --second #FFFFFF --shorts #263238 --socks #00897B --helmet #FFFFFF"
    "--body a --hair short --hair-colour #FFE082 --skin 2|--pattern plain --jersey #E53935 --second #212121 --shorts #212121 --helmet #E53935"
    "--body b --hair short --hair-colour #000000 --skin 9|--pattern gradient --jersey #3949AB --second #C5CAE9 --shorts #1A237E --helmet #3949AB"
    "--body a --hair long --hair-colour #A1887F --skin 4|--pattern band --jersey #F9A825 --second #3E2723 --shorts #3E2723 --helmet #F9A825"
    "--body b --hair long --hair-colour #D84315 --skin 3|--pattern plain --jersey #8E24AA --second #F3E5F5 --shorts #4A148C --helmet #FFFFFF"
    "--body a --hair short --hair-colour #616161 --skin 7|--pattern band --jersey #43A047 --second #FFFFFF --shorts #1B5E20 --helmet #43A047"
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
        $DR shot-wayland "$O/$name.jpg" 12 -- --world "$HOME/src/OCW/data/$pkg" --free-ride \
        --start "$start" --bots 0 --power 0 --window 1600x900 \
        --at "0.5=time pause" --at "0.5=time 2026-06-20 14:00" --at "0.5=hud off" \
        --at "0.5=hud.profile off" --at "0.6=character ${look%%|*}" --at "0.7=kit.design ${look#*|}" \
        --at "1=camera.orbit $yaw $pitch $dist" < /dev/null || echo "FAILED $name"
    rm -rf "$tmp"
done < "$SCENES"
ls -la "$O"
