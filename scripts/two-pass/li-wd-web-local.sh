#!/usr/bin/env bash
set -uo pipefail
P=$HOME/ocw-two-pass; O=$PWD/test-output/li-water/perf; D=$P/li-wdpics/web2
ls $D/w
for i in 1 2; do for v in plain wd; do
  python3 scripts/test-web-perf.py --dir "$D" --builds webgl2,webgpu --runs 1 --seconds 45 --uncapped --max-wait 60 \
    --scene "li-$v" --query "world=/w/$v/root.json%2332N&trust-root=cfb2280d4190fd7a95a5a126870a44c524d69fa28d827a09ded755d00f0a6add&at=47.25249,9.5486&free=1&bots=0" --out "$O/webt$i"
done; done
