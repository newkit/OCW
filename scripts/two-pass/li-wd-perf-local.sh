#!/usr/bin/env bash
set -uo pipefail
P=$HOME/ocw-two-pass; O=$PWD/test-output/li-water/perf
export OCW_WEATHER_OFFLINE=1
for i in 1 2 3; do
  python3 scripts/test-perf.py --scenes scripts/two-pass/li-wd-perf-local.toml --runs 1 --seconds 60 --uncapped --size 1920x1080 \
    --beside-work --max-wait 60 --no-pictures --out "$O/n$i"
done
D=$P/li-wdpics/web; rm -rf "$D"; mkdir -p "$D"; cp -rl "$HOME/src/OCW-pr15-landing/target/web/." "$D/"
mkdir -p "$D/w"; for v in plain wd; do cp -rl "$(readlink -f "$P/li-$v-20261229/grid")" "$D/w/$v"; done
for i in 1 2; do for v in plain wd; do
  python3 scripts/test-web-perf.py --dir "$D" --builds webgl2,webgpu --runs 1 --seconds 45 --uncapped --max-wait 60 \
    --scene "li-$v" --query "world=/w/$v/root.json%2332N&at=47.25249,9.5486&free=1&bots=0" --out "$O/web$i"
done; done
