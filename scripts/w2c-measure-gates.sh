#!/usr/bin/env bash
# W2c (7) measurements (spec 4.8.10, the gates of I18 – I23): the test worlds
# built new with this tree's world builder (`package` with the height solve,
# places, kerbs, markings, the barrier cut and the zone seams of W2c (1) –
# (6)) by `scripts/w3-measure.sh` (solve mode only), then the road rules
# counted on the meshes both apps draw (`world-builder road-rules`, CSV and
# the largest places) and the whole quality report (`--invariants report`:
# measured, nothing fails). TEST BUILDS: never published.
#
#   bash scripts/w2c-measure-gates.sh OUTDIR AREA...
#     AREA: liechtenstein, andorra, bf-north-buehl (see w3-measure.sh)
#
# The packages go to DATA/w2c7-test/ (OCW_W3_OUT), the counts to OUTDIR.
set -u
cd "$(dirname "$0")/.."
O=${1:?outdir}
shift
mkdir -p "$O"
DATA=${DATA:-$HOME/src/OCW/data}
export OCW_W3_OUT=${OCW_W3_OUT:-$DATA/w2c7-test}
export OCW_W3_MODES=solve
cargo build -q --release -p world-builder
export WB_PREBUILT=1
WB=target/release/world-builder
for area in "$@"; do
  t0=$SECONDS
  bash scripts/w3-measure.sh "$area" > "$O/$area-build.txt" 2>&1 || echo "$area: w3-measure exited $?"
  pkg=$OCW_W3_OUT/$area-solve.ocwpkg
  cp "$OCW_W3_OUT/$area-solve.build.log" "$O/" 2>/dev/null || true
  cp "$OCW_W3_OUT/$area-solve.quality/log.txt" "$O/$area-quality.txt" 2>/dev/null || true
  "$WB" road-rules --world "$pkg" --csv "$O/$area-rules.csv" --top 12 > "$O/$area-rules.txt" 2>&1
  echo "=== $area ($((SECONDS - t0)) s)"
  grep -E "^  [a-z.]+: " "$O/$area-rules.txt" | head -30
done
