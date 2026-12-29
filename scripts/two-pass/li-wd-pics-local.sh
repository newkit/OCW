#!/usr/bin/env bash
# the three maps side by side: VARIANTS="pub plain wd"
set -uo pipefail
P=$HOME/ocw-two-pass; S=$P/li-wdpics/site
mkdir -p "$S"
ln -sfn "$P/earth-regions-20261221/liechtenstein-nogl-20261220" "$S/pub"
for v in plain wd; do ln -sfn "$(readlink -f "$P/li-$v-20261229/grid")" "$S/$v"; done
export OCW_APP=$PWD/target/release/ocw-desktop OCW_FPS=0 OCW_WEATHER_OFFLINE=1
port=47931
for v in ${VARIANTS:-pub plain wd}; do
  port=$((port + 1))
  OCW_SHOTS_WORLD="$v/root.json#32N" OCW_SHOTS_OUT=$PWD/test-output/li-water/$v \
    scripts/grid-world-shots.sh ocw-two-pass/li-wdpics/site $port --list "${LIST:-scripts/two-pass/shots/li-wd-local.txt}" "$@"
done
