#!/usr/bin/env bash
# Test builds for spec 4.8.10 W3 (the joint height solve, B3): each area is
# built twice from the published package's sources – `--heights legacy`
# (the profile chain the solve replaced: before) and `--heights solve`
# (after) – into data/w3-test/ on a build machine, then linted and measured
# by `world-builder quality` (findings, quality level, golden set). These
# are TEST BUILDS: never published, never copied to a kiosk or the deploy
# server (4.8.10 Q1 (a): no published world is rebuilt).
#
#   scripts/w3-measure.sh [AREA...]   liechtenstein, andorra, bf-north-buehl
#                                     (default: liechtenstein, andorra)
#
# bf-north-buehl is a cut of Black Forest north (Bühl – Bühlerhöhe's
# hairpins and the golden vertex 52644 above Baden-Baden), with the
# published package's origin; its golden cases are Black Forest north's.
#
# DATA (default ~/src/OCW/data) holds the sources; OCW_W3_OUT the output
# folder; OCW_W3_MODES="solve" builds only the after. The summary (vertex
# mismatches, the floating road by band, the quality level, the solve's
# time) goes to OUT/summary.txt.
set -euo pipefail
cd "$(dirname "$0")/.."
DATA=${DATA:-$HOME/src/OCW/data}
OUT=${OCW_W3_OUT:-$DATA/w3-test}
WB=${OCW_WB:-target/release/world-builder}
[ -n "${WB_PREBUILT:-}" ] || cargo build -q --release -p world-builder
mkdir -p "$OUT"
declare -A GOLDEN=([bf-north-buehl]=blackforest-north)
areas=("$@")
[ ${#areas[@]} -gt 0 ] || areas=(liechtenstein andorra)
for area in "${areas[@]}"; do
  case $area in
    liechtenstein)
      D=$DATA/pilot
      SRC=(--pbf "$D/liechtenstein.osm.pbf" --poly "$D/liechtenstein.poly" --hgt "$D/N47E009.hgt" --dem "$D/swissalti3d")
      NAME=Liechtenstein ;;
    andorra)
      D=$DATA/andorra
      SRC=(--pbf "$D/andorra.osm.pbf" --poly "$D/andorra.poly" --hgt "$D/N42E001.hgt" --dem "$D/mdt05")
      NAME=Andorra ;;
    bf-north-buehl)
      D=$DATA/blackforest
      SRC=(--pbf "$D/freiburg-regbez.osm.pbf" --pbf "$D/karlsruhe-regbez.osm.pbf"
           --poly "$D/freiburg-regbez.poly" --poly "$D/karlsruhe-regbez.poly"
           --hgt "$D/N48E008.hgt" --dem "$D/dgm1" --bbox 48.65,8.13,48.72,8.24 --origin 47.92,7.96)
      NAME="Black Forest north, Bühl" ;;
    *) echo "unknown area $area" >&2; exit 2 ;;
  esac
  for mode in ${OCW_W3_MODES:-legacy solve}; do
    pkg=$OUT/$area-$mode.ocwpkg
    echo "== $area ($mode)"
    start=$(date +%s)
    "$WB" --invariants report --heights "$mode" package "${SRC[@]}" --name "$NAME (W3 test build, $mode)" \
      --out "$pkg" >"$OUT/$area-$mode.build.log" 2>&1 || echo "$area $mode: package exited $?"
    echo "build: $(( $(date +%s) - start )) s"
    grep -E "^surface solve|^  block|invariants after (surface|package|junction)|quality level" "$OUT/$area-$mode.build.log" | head -20 || true
    "$WB" lint --world "$pkg" >"$OUT/$area-$mode.lint.txt" 2>&1 || true
    mkdir -p "$OUT/$area-$mode.quality"
    "$WB" --invariants report quality --world "$pkg" --out "$OUT/$area-$mode.quality" \
      --golden worlds/golden.toml --name "${GOLDEN[$area]:-$area}" >"$OUT/$area-$mode.quality/log.txt" 2>&1 || true
  done
done
{
  for area in "${areas[@]}"; do
    for mode in ${OCW_W3_MODES:-legacy solve}; do
      echo "== $area $mode"
      grep -E "^surface solve" "$OUT/$area-$mode.build.log" || true
      grep -E "^ *(junction\.height_mismatch|road\.float\.untagged\.|junction\.seam|junction\.unsurfaced\.step|road\.vertical\.(step|kink\.(crease|junction|other)|grade_over_limit)|junction\.mouth\.above_main|road\.buried\.untagged|road\.length)" "$OUT/$area-$mode.lint.txt" || true
      grep -E "quality level|golden" "$OUT/$area-$mode.quality/log.txt" | head -30 || true
    done
  done
} >"$OUT/summary.txt"
cat "$OUT/summary.txt"
