#!/usr/bin/env bash
# Test builds for spec 4.8.10 W2b (part A: larger clusters, narrow forks,
# quadratic surfaces) on a build machine, into data/w2b-test/ – TEST
# BUILDS, never published, never copied to a kiosk or the deploy server
# (4.7.4 Q8):
#   - Liechtenstein built whole with the solve (scripts/w3-measure.sh,
#     `--heights solve`): findings, quality level, golden set;
#   - Andorra (its DEM is not on marge): the plan on the published
#     package's graph (`world-builder junctions --plan-only`, BEFORE given
#     by OCW_W2B_AD, default data/w2b-test/ad-before.ocwpkg = W2's);
#   - both: the road holes (`road_holes`, every tile, folds named) and the
#     junction seams.
# Usage: scripts/w2b-measure.sh [li|ad]...   (default: both)
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=$PWD/data/w2b-test
mkdir -p "$OUT"
AD=$(realpath "${OCW_W2B_AD:-$OUT/ad-before.ocwpkg}")
cargo build -q --release -p world-builder
WB=target/release/world-builder
for what in "${@:-li ad}"; do
  for w in $what; do
    case $w in
      li)
        OCW_W3_MODES=solve OCW_W3_OUT=$OUT WB_PREBUILT=1 scripts/w3-measure.sh liechtenstein
        pkg=$OUT/liechtenstein-solve.ocwpkg ;;
      ad)
        pkg=$OUT/ad-after.ocwpkg
        "$WB" junctions --world "$AD" --plan-only --out "$pkg" >"$OUT/ad-after.plan.txt" 2>&1
        grep -E "^plan" "$OUT/ad-after.plan.txt" | grep -v "vertex" || true
        "$WB" lint --world "$pkg" >"$OUT/ad-after.lint.txt" 2>&1 || true ;;
      *) echo "unknown $w" >&2; exit 2 ;;
    esac
    echo "== $w holes"
    # (The test runs in crates/ocw-render: absolute paths.)
    OCW_HOLES_WORLD=$pkg OCW_HOLES_FULL=1 OCW_HOLES_REPORT=1 OCW_HOLES_CSV=$OUT/$w-holes.csv \
      cargo test -q --release -p ocw-render --test road_holes -- --nocapture \
      >"$OUT/$w-holes.txt" 2>&1 || true
    grep -E "km of drawn strips|samples, .* with no terrain" "$OUT/$w-holes.txt" || true
    grep -E "^  spot" "$OUT/$w-holes.txt" | head -8 || true
  done
done
