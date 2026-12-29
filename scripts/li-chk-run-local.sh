#!/usr/bin/env bash
set -uo pipefail
P=$HOME/ocw-two-pass; S=$P/li-wdchk/site; mkdir -p "$S" $P/li-wdchk/apps/0.2.17 $P/li-wdchk/apps/0.2.16
for v in plain wd; do ln -sfn "$(readlink -f "$P/li-$v-20261229/grid")" "$S/$v"; done
export OCW_MATERIALS=$HOME/src/OCW-water-detail-builds/assets/materials OCW_FPS=0 OCW_WEATHER_OFFLINE=1
B=$HOME/src/OCW-water-detail-builds/target/release/ocw-desktop
O=$PWD/test-output/li-check
go() { # APP VARIANT LIST PORT OUT
  OCW_APP=$1 OCW_SHOTS_WORLD="$2/root.json#32N" OCW_SHOTS_OUT=$O/$5 bash scripts/li-chk-shots-local.sh ocw-two-pass/li-wdchk/site $4 --list scripts/two-pass/shots/li-chk-$3-local.txt
}
case $1 in
 wd) go $B wd wd 47951 wd ;;
 plain) go $B plain plain 47952 plain ;;
 new) go $P/li-wdchk/apps/main1320 wd new 47956 new ;;
 vid) go $B wd vid 47953 vid ;;
 rel)
  cp -n /var/tmp/ocw/ocw-desktop $P/li-wdchk/apps/0.2.17/; cd $P/li-wdchk/apps/0.2.16
  [ -f app.tar.xz ] || curl -sfL -o app.tar.xz https://github.com/newkit/OCW/releases/download/v0.2.16/OpenCyclingWorld-0.2.16-e365d6b1-linux-x86_64.tar.xz
  sha256sum app.tar.xz; curl -sfL https://github.com/newkit/OCW/releases/download/v0.2.16/SHA256SUMS | grep linux-x86_64.tar.xz
  tar xf app.tar.xz; A=$(find $PWD -name ocw-desktop -type f | head -1); cd - >/dev/null
  echo "0.2.16 at $A"; $A --version; $P/li-wdchk/apps/0.2.17/ocw-desktop --version
  go $P/li-wdchk/apps/0.2.17/ocw-desktop wd rel 47954 rel17; go $A wd rel 47955 rel16 ;;
esac
