#!/usr/bin/env bash
# Rebuilds the live world packages into data/j9-build/ (spec 4.8.8 Rule: the
# sides of a road are as smooth as the road, J9) on a build machine with the
# steps of scripts/j8-build.sh: the road condition from OSM (`world-builder
# condition`), the junctions (`world-builder junctions`: J8's, with the
# clusters that no star-shaped outline holds drawn as one simple polygon),
# the light terrain smoothing (`world-builder smooth-terrain`), the
# tunnels shaped into the terrain and checked (`world-builder tunnels`), the
# plants placed anew off the tunnels' open stretches (`world-builder
# vegetation`) and the
# street lamps mapped in OSM (`world-builder street-lamps`). The manifests
# and the route files beside them; the lint of the new package next to the
# J8 one's (data/j8-build, its lint as J8's build wrote it). The live
# packages are only read.
# Usage: scripts/j9-build.sh [PKG...]  (default: all five)
#   OCW_J9_OUT=DIR  another output folder, LINT=0 no lint
set -euo pipefail
export LC_ALL=C
D=${OCW_DATA:-$HOME/src/OCW/data}
OUT=${OCW_J9_OUT:-$D/j9-build}
J8=${OCW_J8_OUT:-$D/j8-build}
WB=${WB:-target/release/world-builder}
[ -n "${WB_PREBUILT:-}" ] || cargo build --release -p world-builder
pkgs=("$@")
[ ${#pkgs[@]} -gt 0 ] || pkgs=(pilot/liechtenstein tenerife/tenerife blackforest/blackforest-north blackforest/blackforest-middle blackforest/blackforest)
keys='^(tunnel\.|road\.vertical\.(kink|step|grade_over_limit)|junction\.(seam|measured|overlap|mouth|no_surface)|side\.|lamp\.(foot|osm\.placed|placed))'
for p in "${pkgs[@]}"; do
  dir=${p%/*}
  mkdir -p "$OUT/$dir"
  cp -p "$D/$dir"/*.route "$OUT/$dir/" 2>/dev/null || true
  echo "== $p"
  start=$(date +%s.%N)
  pbf=()
  for f in "$D/$dir"/*.osm.pbf; do [ -e "$f" ] && pbf+=(--pbf "$f"); done
  "$WB" condition --world "$D/$p.ocwpkg" --out "$OUT/$p.ocwpkg" "${pbf[@]}" > "$OUT/$p.condition.log" 2>&1
  grep -E "^road condition" "$OUT/$p.condition.log" || tail -3 "$OUT/$p.condition.log"
  "$WB" junctions --legacy --world "$OUT/$p.ocwpkg" --out "$OUT/$p.ocwpkg" "${pbf[@]}" > "$OUT/$p.junctions.log" 2>&1
  grep -E "^junctions" "$OUT/$p.junctions.log" || true
  "$WB" smooth-terrain --world "$OUT/$p.ocwpkg" --out "$OUT/$p.ocwpkg" > "$OUT/$p.smooth.log" 2>&1
  grep -E "^clean: terrain smoothed" "$OUT/$p.smooth.log" || tail -3 "$OUT/$p.smooth.log"
  # Tunnels in the terrain (spec 4.3, the tunnel check): mounds over
  # shallow tunnels, the road laid in the open and under galleries; fails
  # when a tube still stands out of the terrain.
  if ! "$WB" tunnels --world "$OUT/$p.ocwpkg" --out "$OUT/$p.ocwpkg" "${pbf[@]}" > "$OUT/$p.tunnels.log" 2>&1; then
    grep -E "^tunnel(s shaped|\.exposed| check)" "$OUT/$p.tunnels.log" | head -20 >&2
    echo "$p: the tunnel check failed (see $OUT/$p.tunnels.log)" >&2
    exit 1
  fi
  grep -E "^(tunnels shaped|tunnel check)" "$OUT/$p.tunnels.log" || true
  # The plants again after the shaping: the tunnels' open and gallery
  # stretches are road surface (spec 4.6.1 *Rule: no plant on a road*), so
  # VEGE and OBST are placed anew off them.
  veg=("${pbf[@]}")
  [ -f "$D/$dir/crops/index.json" ] && veg+=(--crops "$D/$dir/crops")
  "$WB" vegetation --world "$OUT/$p.ocwpkg" "${veg[@]}" > "$OUT/$p.vegetation.log" 2>&1
  grep -E "mapped trees|obstacles" "$OUT/$p.vegetation.log" | tail -2 || true
  "$WB" street-lamps --world "$OUT/$p.ocwpkg" --out "$OUT/$p.ocwpkg" "${pbf[@]}" > "$OUT/$p.lamps.log" 2>&1
  grep -E "street lamps|mapped street lamps" "$OUT/$p.lamps.log" || tail -3 "$OUT/$p.lamps.log"
  # No plant on a road (the world-building rule of 2026-11-28): fails the
  # build with the first cases.
  "$WB" plants-check --world "$OUT/$p.ocwpkg" --list 10
  "$WB" walls-check --world "$OUT/$p.ocwpkg" --list 10
  end=$(date +%s.%N)
  echo "build $(echo "$end - $start" | bc) s"
  ls -l "$D/$p.ocwpkg" "$OUT/$p.ocwpkg" | awk '{print $5, $9}'
  sha256sum "$OUT/$p.ocwpkg"
  if [ "${LINT:-1}" = 1 ]; then
    "$WB" lint --world "$OUT/$p.ocwpkg" > "$OUT/$p.lint-j9.txt" 2>&1
    # The J8 package's lint as J8's build wrote it (this lint reads its
    # junction section, layout 4, as outdated and would compute J9's).
    cp "$J8/$p.lint-j8.txt" "$OUT/$p.lint-j8.txt" 2>/dev/null || true
    for f in j8 j9; do
      echo "-- lint $f"
      grep -E "$keys" "$OUT/$p.lint-$f.txt" | sed 's/, [0-9]* m$//' || true
    done
  fi
done
