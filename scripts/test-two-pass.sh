#!/usr/bin/env bash
# The proof test of building a region in pieces on one solved road graph
# (spec 4.7.3 Q7 (C)): a small region built whole and in two pieces with
# the two-pass path (`world-builder roads`, then `package --roads FILE
# --bbox PIECE` per piece), compared tile for tile by the example
# `pieces` – every own tile of a piece must be the whole package's, byte
# for byte. Run on a build machine:
#
#   scripts/remote.sh leela run scripts/test-two-pass.sh
#
# Environment: OCW_TWO_PASS_OUT (output folder, default
# ~/ocw-two-pass/liechtenstein), OCW_TWO_PASS_DATA (folder with
# liechtenstein.osm.pbf, .poly and N47E009.hgt, default
# ~/src/OCW/data/pilot, read only), OCW_TWO_PASS_CUT (the latitude of the
# cut, default 47.16: north of Vaduz, across the Rhine and its bridges).
# Writes the three packages, the roads file, every log with time and peak
# memory (GNU time) and compare.txt into the output folder; exit 1 if the
# pieces are not seamless.
set -euo pipefail
cd "$(dirname "$0")/.."
D=${OCW_TWO_PASS_DATA:-$HOME/src/OCW/data/pilot}
O=${OCW_TWO_PASS_OUT:-$HOME/ocw-two-pass/liechtenstein}
CUT=${OCW_TWO_PASS_CUT:-47.16}
mkdir -p "$O"
for f in liechtenstein.osm.pbf liechtenstein.poly N47E009.hgt; do
  [ -f "$D/$f" ] || { echo "$D/$f missing" >&2; exit 1; }
done
cargo build -q --release -p world-builder --bin world-builder --example pieces
T=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
# The invariants are measured, not enforced: the test compares the
# whole build with the pieces, whatever the region's findings are.
WB=("$T/release/world-builder" --invariants report)
SRC=(--pbf "$D/liechtenstein.osm.pbf" --poly "$D/liechtenstein.poly" --hgt "$D/N47E009.hgt")
SOUTH="46.9,9.3,$CUT,9.8"
NORTH="$CUT,9.3,47.4,9.8"
timed() { # label log cmd...
  local label=$1 log=$2; shift 2
  echo "== $label"
  /usr/bin/time -f "$label: %e s wall, %M kB peak" -o "$O/$log.time" "$@" > "$O/$log.log" 2>&1 \
    || { echo "$label failed (exit $?), see $O/$log.log" >&2; tail -20 "$O/$log.log" >&2; exit 1; }
  cat "$O/$log.time"
}
# OCW_TWO_PASS_KEEP_WHOLE=1 keeps a whole package built before (same code).
if [ -n "${OCW_TWO_PASS_KEEP_WHOLE:-}" ] && [ -f "$O/whole.ocwpkg" ]; then
  echo "== whole package kept from before"
else
timed "whole package" whole "${WB[@]}" package "${SRC[@]}" --name "Liechtenstein whole" \
  --projection utm --out "$O/whole.ocwpkg"
fi
timed "roads pass" roads "${WB[@]}" roads "${SRC[@]}" --name Liechtenstein --projection utm \
  --out "$O/liechtenstein.ocwroads"
timed "piece south" south "${WB[@]}" package "${SRC[@]}" --name "Liechtenstein south" \
  --roads "$O/liechtenstein.ocwroads" --bbox "$SOUTH" --out "$O/south.ocwpkg"
timed "piece north" north "${WB[@]}" package "${SRC[@]}" --name "Liechtenstein north" \
  --roads "$O/liechtenstein.ocwroads" --bbox "$NORTH" --out "$O/north.ocwpkg"
grep -h "solved roads of the region\|^piece:\|solved roads:" "$O"/roads.log "$O"/south.log "$O"/north.log || true
set +e
"$T/release/examples/pieces" "$O/whole.ocwpkg" "$O/south.ocwpkg=$SOUTH" "$O/north.ocwpkg=$NORTH" \
  --join "$O/joined.ocwpkg" \
  | tee "$O/compare.txt"
status=${PIPESTATUS[0]}
echo "pieces compare exit $status"
# The border between the two pieces as a rider meets it (the seam tool).
cargo build -q --release -p world-builder --example seam
"$T/release/examples/seam" "$O/south.ocwpkg" "$O/north.ocwpkg" "lat=$CUT:9.47:9.64" | tee "$O/seam.txt"
exit "$status"
