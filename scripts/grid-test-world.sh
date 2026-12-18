#!/usr/bin/env bash
# Test builds for the global grid (spec 4.7.4 S-3a). Run on a build machine:
#
#   scripts/remote.sh marge run scripts/grid-test-world.sh [madeup|madeup12|liechtenstein|measure]
#
# madeup:        the made-up world across the UTM zone border at 6 E
#                (scripts/grid-test-world.py): a package per zone (31N west,
#                32N east, split at the meridian), the roads across the
#                border laid on one seam (zone-seams), routes across the
#                border, then both cut into grid files in data/grid-test/grid/.
# madeup12:      the same made-up world across 12 E (32N west, 33N east;
#                spec 4.7.5 E3, the zone seam where the ride frame rebases)
#                into data/grid-test/seam12/, its grid in
#                data/grid-test/seam12/grid/ (ride it with
#                --world data/grid-test/seam12/grid#32N).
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
madeup | madeup12)
  # The seam, the zones and where the files go (6 E: 31N / 32N, as
  # before; 12 E: 32N / 33N).
  if [ "$what" = madeup12 ]; then
    SEAM=12 WZ=32N EZ=33N D=$G/seam12 V=test-seam12
  else
    SEAM=6 WZ=31N EZ=32N D=$G V=test-madeup
  fi
  mkdir -p "$D"
  python3 scripts/grid-test-world.py "$D" --seam "$SEAM"
  W0=$(python3 -c "print(f'{$SEAM - 1:03d}')")
  E0=$(python3 -c "print(f'{$SEAM:03d}')")
  lon() { python3 -c "print(round($SEAM + ($1), 4))"; }
  SRC=(--pbf "$D/made-up.osm.pbf" --hgt "$D/N47E$W0.hgt" --hgt "$D/N47E$E0.hgt")
  $WB package "${SRC[@]}" --poly "$D/whole.poly" --bbox "47.44,$(lon -0.12),47.56,$SEAM" --name "Made-up West (test)" \
    --projection "utm:$WZ" --origin "47.5,$(lon -0.06)" --samples 51 --margin-tiles 1 \
    --out "$D/west.ocwpkg"
  $WB package "${SRC[@]}" --poly "$D/whole.poly" --bbox "47.44,$SEAM,47.56,$(lon 0.12)" --name "Made-up East (test)" \
    --projection "utm:$EZ" --origin "47.5,$(lon 0.06)" --samples 51 --margin-tiles 1 \
    --out "$D/east.ocwpkg"
  # The roads across the border on one shared seam line (spec 4.8.10 W2c
  # (6), R4), before the routes and the grid cut; OCW_ZONE_SEAMS=off keeps
  # the packages as built (before / after pictures).
  if [ "${OCW_ZONE_SEAMS:-on}" != off ]; then
    $WB zone-seams --world "$D/west.ocwpkg" --across "$D/east.ocwpkg"
  fi
  # A route in the west package up to the border (the ride crosses on).
  $WB route --world "$D/west.ocwpkg" --name "Adaville - border" \
    --from "47.5004,$(lon -0.095)" --to "47.5025,$(lon -0.001)"
  $WB route --world "$D/east.ocwpkg" --name "Border - east" \
    --from "47.5025,$(lon 0.001)" --to "47.5029,$(lon 0.095)"
  $WB lint --world "$D/west.ocwpkg" --set "$D/east.ocwpkg" | tail -3 || true
  rm -rf "$D/grid"
  $WB grid --world "$D/west.ocwpkg" --world "$D/east.ocwpkg" --out "$D/grid/$V" --version "$V"
  sign "$D/grid/$V"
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
  echo "usage: $0 [madeup|madeup12|liechtenstein|measure|sign DIR]" >&2
  exit 2
  ;;
esac
du -sh "$G"/* 2>/dev/null | head -20
