#!/usr/bin/env bash
# Pictures of spec 4.7.4 Q11 (a): Liechtenstein's UTM test grid ridden from
# a version whose graph blocks carry the tiles' details (before, OCWBLK01)
# and from the same package cut so that only the tile files carry them
# (after, OCWBLK02) – the same place, the same rider, looking the same.
# Run on marge after the versions exist (test builds, never published):
#
#   scripts/remote.sh marge run scripts/grid-q11-shots.sh [desktop|x11|web|all]
#
# DATA (default data/grid-test/li-q11): before/ and after/ (signed with
# keys/test-grid.key, trusted with keys/root.pub.json). Pictures go to
# test-output/DAY-q11-tile-details/ with index.md rows (drive.sh,
# test-web.py).
set -euo pipefail
cd "$(dirname "$0")/.."
T=${OCW_Q11_DATA:-data/grid-test/li-q11}
OUT=test-output/$(date +%F)-q11-tile-details
what=${1:-all}
mkdir -p "$OUT"
drive=.claude/skills/run-ocw/drive.sh
# A made-up rider per window system; the same one before and after.
rider() { # DIR NAME BIKE FRAME JERSEY HELMET KIT
  mkdir -p "$1"
  cat >"$1/riders.toml" <<TOML
active = "$2"

[[rider]]
name = "$2"
weight_kg = 66.0
ftp_w = 240
bike = "$3"
frame_color = "$4"
jersey_color = "$5"
helmet_color = "$6"
kit = "$7"
TOML
  echo "$1"
}
x11=$(rider "$T/cfg-x11" "Lina Gravel" gravel "#2E7D32" "#FFB300" "#ECEFF1" band)
way=$(rider "$T/cfg-wayland" "Tomas Kettenblatt" road "#B71C1C" "#1565C0" "#212121" stripes)
common=(--route "Vaduz - Malbun" --power 0 --bots 0 --trust-root "$T/keys/root.pub.json"
  --cmd "time 2026-09-20 11:00" --cmd "teleport 1.4")
# OCW_Q11_SHOT_S: seconds before each shot (the software renderer of the
# X11 run needs longer on a loaded machine).
wait_s=${OCW_Q11_SHOT_S:-45}
if [ "$what" = desktop ] || [ "$what" = x11 ] || [ "$what" = all ]; then
  cargo build -q -p ocw-desktop
  for v in before after; do
    OCW_CONFIG_DIR=$x11 OCW_SIZE=1920x1080 $drive shot "$OUT/li-$v-x11.jpg" "$wait_s" -- \
      --world "$T/$v/root.json" "${common[@]}" --cmd "camera.mode side" \
      --cmd "character --body a --hair short --skin 3"
    [ "$what" = x11 ] && continue
    OCW_CONFIG_DIR=$way OCW_SIZE=1920x1080 $drive shot-wayland "$OUT/li-$v-wayland.jpg" "$wait_s" -- \
      --world "$T/$v/root.json" "${common[@]}" --cmd "camera.mode chase" \
      --cmd "character --body b --hair ponytail --hair-colour #6D4C41 --skin 5"
  done
fi
if [ "$what" = web ] || [ "$what" = all ]; then
  [ -f target/web/ocw_web_bg.wasm ] || make web >"$OUT/make-web.log" 2>&1
  mkdir -p target/web/worlds
  hex=$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d.get("public_key") or d.get("key") or d.get("public"))' "$T/keys/root.pub.json")
  for v in before after; do
    rm -rf "target/web/worlds/q11-$v"
    cp -al "$T/$v" "target/web/worlds/q11-$v" 2>/dev/null || cp -a "$T/$v" "target/web/worlds/q11-$v"
    python3 scripts/test-web.py --out "$OUT/web-$v" --world "worlds/q11-$v/root.json" \
      --route vaduz-malbun --trust-root "$hex" --teleport 1.4 --seconds 20 --no-reload \
      >"$OUT/web-$v.txt" 2>&1 || { tail -25 "$OUT/web-$v.txt"; exit 1; }
    tail -n 6 "$OUT/web-$v.txt"
  done
fi
ls -la "$OUT"
