#!/usr/bin/env bash
# Test builds for the global grid (spec 4.7.4 S-3a). Run on a build machine:
#
#   scripts/remote.sh marge run scripts/grid-test-world.sh [madeup|liechtenstein|measure]
#
# madeup:        the made-up world across the UTM zone border at 6 E
#                (scripts/grid-test-world.py): a package per zone (31N west,
#                32N east, split at the meridian), the roads across the
#                border laid on one seam (zone-seams), routes across the
#                border, then both cut into grid files in data/grid-test/grid/.
# liechtenstein: a UTM build of the Liechtenstein pilot data (data/pilot,
#                SRTM only) into data/grid-test/li/, cut into grid files in
#                data/grid-test/li/grid/.
# measure:       the graph blocks of the existing packages (Black Forest
#                north, Liechtenstein; local rule, graph reprojected).
# sign DIR:      the signed root and block manifests of the grid version in
#                DIR (spec 4.7.4 S-3c) with the test key in
#                data/grid-test/keys/ (made on first use: a made-up test root,
#                trusted with --trust-root data/grid-test/keys/root.pub.json
#                on the desktop, ?trust-root=HEX in the browser); `latest`
#                beside DIR names it.
#
# The madeup and liechtenstein builds are signed so (S-3c).
#
# Everything goes to data/grid-test/ (git-ignored): test builds only, never
# published, never copied to kiosks or the deploy server.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build -q --release -p world-builder
WB=target/release/world-builder
G=data/grid-test
mkdir -p "$G"
what=${1:-madeup}
# The test signing key (made-up names; never a release key).
K=$G/keys
sign() {
  if [ ! -f "$K/test-grid.key" ]; then
    mkdir -p "$K"
    $WB keys init-root --name "OCW grid test root (made up)" --dir "$K"
    $WB keys new-signing --name "grid test builds" --root "$K/root.key" --out "$K/test-grid.key"
  fi
  $WB grid-root "$1" --key "$K/test-grid.key" --latest
}
case $what in
madeup)
  python3 scripts/grid-test-world.py "$G"
  SRC=(--pbf "$G/made-up.osm.pbf" --hgt "$G/N47E005.hgt" --hgt "$G/N47E006.hgt")
  $WB package "${SRC[@]}" --poly "$G/whole.poly" --bbox 47.44,5.88,47.56,6.0 --name "Made-up West (test)" \
    --projection utm:31N --origin 47.5,5.94 --samples 51 --margin-tiles 1 \
    --out "$G/west.ocwpkg"
  $WB package "${SRC[@]}" --poly "$G/whole.poly" --bbox 47.44,6.0,47.56,6.12 --name "Made-up East (test)" \
    --projection utm:32N --origin 47.5,6.06 --samples 51 --margin-tiles 1 \
    --out "$G/east.ocwpkg"
  # The roads across the border on one shared seam line (spec 4.8.10 W2c
  # (6), R4), before the routes and the grid cut; OCW_ZONE_SEAMS=off keeps
  # the packages as built (before / after pictures).
  if [ "${OCW_ZONE_SEAMS:-on}" != off ]; then
    $WB zone-seams --world "$G/west.ocwpkg" --across "$G/east.ocwpkg"
  fi
  # A route in the west package up to the border (the ride crosses on).
  $WB route --world "$G/west.ocwpkg" --name "Adaville - border" \
    --from 47.5004,5.905 --to 47.5025,5.999
  $WB route --world "$G/east.ocwpkg" --name "Border - east" \
    --from 47.5025,6.001 --to 47.5029,6.095
  $WB lint --world "$G/west.ocwpkg" --set "$G/east.ocwpkg" | tail -3 || true
  rm -rf "$G/grid"
  $WB grid --world "$G/west.ocwpkg" --world "$G/east.ocwpkg" --out "$G/grid/test-madeup" --version test-madeup
  sign "$G/grid/test-madeup"
  ;;
liechtenstein)
  D=${OCW_GRID_DATA:-$HOME/src/OCW/data}/pilot
  mkdir -p "$G/li"
  $WB package --pbf "$D/liechtenstein.osm.pbf" --poly "$D/liechtenstein.poly" \
    --hgt "$D/N47E009.hgt" --name "Liechtenstein UTM (test)" \
    --projection utm --invariants report --out "$G/li/liechtenstein-utm.ocwpkg"
  $WB route --world "$G/li/liechtenstein-utm.ocwpkg" --name "Vaduz - Malbun" \
    --from 47.1395,9.5220 --to 47.1013,9.6094
  rm -rf "$G/li/grid"
  $WB grid --world "$G/li/liechtenstein-utm.ocwpkg" --out "$G/li/grid/test-li" --version test-li
  sign "$G/li/grid/test-li"
  $WB grid --measure --world "$G/li/liechtenstein-utm.ocwpkg"
  ;;
sign)
  sign "${2:?usage: $0 sign DIR}"
  ;;
measure)
  # The packages of the main checkout (read only).
  M=${OCW_GRID_DATA:-$HOME/src/OCW/data}
  for w in "$M/blackforest/blackforest-north.ocwpkg" "$M/pilot/liechtenstein.ocwpkg"; do
    if [ -f "$w" ]; then $WB grid --measure --world "$w"; else echo "$w: not here"; fi
  done
  ;;
*)
  echo "usage: $0 [madeup|liechtenstein|measure|sign DIR]" >&2
  exit 2
  ;;
esac
du -sh "$G"/* 2>/dev/null | head -20
