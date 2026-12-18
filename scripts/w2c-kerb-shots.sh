#!/bin/bash
# W2c (3) pictures (spec 4.8.10): kerbs, sidewalks and islands from the
# outline on a Liechtenstein test package with places – the Adlerkreisel
# (rider height and from above), the Landstrasse split in Balzers, a kerb
# that ended beside the road at a mouth in Schaan and an island that had
# no kerb in Triesen. Run on a build machine from a checkout, once with
# main's ocw-desktop and package (before) and once with this tree's (after):
#   bash scripts/w2c-kerb-shots.sh OUTDIR APP PACKAGE TAG
# Headless Wayland (weston), only the app's window; no sound; fresh config
# and data dirs, the virtual trainer, a made-up rider with a different look
# per scene (the same in both runs).
set -u
. "$(dirname "$0")/lib-scratch.sh"
O=${1:?outdir}
APP=${2:?ocw-desktop binary}
W=${3:?world package}
TAG=${4:?before or after}
mkdir -p "$O"
export OCW_AUDIO=off OCW_FPS=0 OCW_APP=$APP
DR=.claude/skills/run-ocw/drive.sh
shot() {
    local name=$1 start=$2 orbit=$3 look=$4 kit=$5
    local tmp
    tmp=$(ocw_scratch_dir shots) && ocw_scratch_cleanup "$tmp"
    mkdir -p "$tmp/config" "$tmp/data"
    OCW_CONFIG_DIR=$tmp/config OCW_DATA_DIR=$tmp/data \
        $DR shot-wayland "$O/$TAG-$name.jpg" 12 -- --world "$W" --no-neighbours --free-ride \
        --start "$start" --bots 0 --power 0 --window 1600x900 \
        --at "0.5=time pause" --at "0.5=time 2026-06-20 14:00" --at "0.5=hud off" \
        --at "0.5=hud.profile off" --at "0.6=character $look" --at "0.7=kit.design $kit" \
        --at "1=camera.orbit $orbit" || echo "FAILED $name"
    rm -rf "$tmp"
}
shot adlerkreisel-rider -2484.2,2061.0 "160 6 9" "--body a --hair short --hair-colour #5D4037 --skin 7" \
    "--pattern band --jersey #C62828 --second #FFFFFF --shorts #FFFFFF --socks #C62828 --helmet #C62828"
shot adlerkreisel-top -2484.2,2061.0 "200 70 50" "--body b --hair long --hair-colour #000000 --skin 8" \
    "--pattern plain --jersey #FDD835 --second #263238 --shorts #263238 --helmet #FDD835"
shot landstrasse-split-top -3348.6,9616.2 "200 60 40" "--body a --hair long --hair-colour #FFCC80 --skin 3" \
    "--pattern gradient --jersey #039BE5 --second #E1F5FE --shorts #1E1E22 --helmet #039BE5"
shot schaan-mouth -612.4,-6856.4 "140 5 12" "--body b --hair short --hair-colour #9E9E9E --skin 5" \
    "--pattern plain --jersey #2E7D32 --second #A5D6A7 --shorts #1B5E20 --helmet #FFFFFF"
shot triesen-island -2392.2,-5567.1 "200 30 25" "--body a --hair long --hair-colour #6D4C41 --skin 4" \
    "--pattern band --jersey #6A1B9A --second #F3E5F5 --shorts #212121 --helmet #6A1B9A"
ls -la "$O"
