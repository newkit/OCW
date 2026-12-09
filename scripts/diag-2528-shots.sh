#!/bin/bash
# Close-ups of the three defects at Liechtenstein place 2528 (W2c diagnosis):
# scripts/w2c-cliff-shots.sh with the cameras of scripts/diag-2528-cameras.txt,
# after (the cliff fix's package) and before (the 2b-4 test package), both
# with this checkout's ocw-desktop; a fresh scratch config/data/home, the
# virtual trainer, the app's window only, no sound. Run on marge:
#   scripts/remote.sh marge run 'bash scripts/diag-2528-shots.sh'
set -u
D=$HOME/src/OCW/data
O=test-output/w2c-places/diag-2528/renders
APP=$PWD/target/release/ocw-desktop
S=$(mktemp -d)
trap 'rm -rf "$S"' EXIT
mkdir -p "$S/config" "$S/data" "$S/home"
export XDG_CONFIG_HOME=$S/config XDG_DATA_HOME=$S/data OCW_HOME=$S/home OCW_AUDIO=off
cargo build --release -p ocw-desktop 2>&1 | tail -1
for kv in "after=$D/w2c-cliff-fix/liechtenstein-places.ocwpkg" "before=$D/w2c-2b4-test/liechtenstein-places.ocwpkg"; do
    bash scripts/w2c-cliff-shots.sh "$O" "$APP" "${kv#*=}" "${kv%%=*}" scripts/diag-2528-cameras.txt 2>&1 | grep -E "FAILED|\.jpg"
done
