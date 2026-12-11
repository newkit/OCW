#!/usr/bin/env bash
# The grid of a region built in pieces (spec 4.7.3 Q7 (C), pass 3): the
# outputs of scripts/test-two-pass.sh (the whole package, the roads file
# and the two pieces) cut into the grid twice – the whole package with
# `world-builder grid --world`, and the roads file with its pieces with
# `world-builder grid --roads FILE --piece …`, one piece in memory at a
# time – and compared file for file by the example `grid_diff`. Run on
# the build machine that ran test-two-pass.sh:
#
#   scripts/remote.sh leela run scripts/test-two-pass-grid.sh
#
# Environment: OCW_TWO_PASS_OUT (the folder of test-two-pass.sh, default
# ~/ocw-two-pass/liechtenstein), OCW_TWO_PASS_CUT (the cut's latitude,
# default 47.16), OCW_TWO_PASS_NAME (the whole package's name, default
# "Liechtenstein whole": the pieces' zone takes it, so the files compare).
# Writes grid-whole/, grid-pieces/, their logs with time and peak memory
# and grid-compare.txt there; exit 1 if any file differs.
set -euo pipefail
cd "$(dirname "$0")/.."
O=${OCW_TWO_PASS_OUT:-$HOME/ocw-two-pass/liechtenstein}
CUT=${OCW_TWO_PASS_CUT:-47.16}
NAME=${OCW_TWO_PASS_NAME:-Liechtenstein whole}
for f in whole.ocwpkg liechtenstein.ocwroads south.ocwpkg north.ocwpkg; do
  [ -f "$O/$f" ] || { echo "$O/$f missing (run scripts/test-two-pass.sh first)" >&2; exit 1; }
done
cargo build -q --release -p world-builder --bin world-builder --example grid_diff
T=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
WB="$T/release/world-builder"
rm -rf "$O/grid-whole" "$O/grid-pieces"
/usr/bin/time -f "grid of the whole package: %e s wall, %M kB peak" -o "$O/grid-whole.time" \
  "$WB" grid --world "$O/whole.ocwpkg" --out "$O/grid-whole" --version two-pass > "$O/grid-whole.log" 2>&1
/usr/bin/time -f "grid of the roads file and its pieces: %e s wall, %M kB peak" -o "$O/grid-pieces.time" \
  "$WB" grid --roads "$O/liechtenstein.ocwroads" --name "$NAME" \
  --piece "$O/south.ocwpkg=46.9,9.3,$CUT,9.8" --piece "$O/north.ocwpkg=$CUT,9.3,47.4,9.8" \
  --out "$O/grid-pieces" --version two-pass > "$O/grid-pieces.log" 2>&1
cat "$O/grid-whole.time" "$O/grid-pieces.time"
grep -h "^piece \|owned by no piece\|pieces: zone\|: zone " "$O/grid-whole.log" "$O/grid-pieces.log" || true
set +e
"$T/release/examples/grid_diff" "$O/grid-whole" "$O/grid-pieces" | tee "$O/grid-compare.txt"
status=${PIPESTATUS[0]}
echo "grid compare exit $status"
exit "$status"
