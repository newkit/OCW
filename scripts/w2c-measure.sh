#!/usr/bin/env bash
# Spec 4.8.10 W2c (0) "count first": the road rules' detectors (R1 – R10,
# I18 – I23, I14 across UTM-zone borders) on the test builds, on a build
# machine, into data/w2c-test/ – TEST BUILDS ONLY, never published, never
# copied to a kiosk or the deploy server (4.7.4 Q8):
#   li  Liechtenstein, built whole with the solve (W2b's test build,
#       OCW_W2C_LI, default data/w2b-test/liechtenstein-solve.ocwpkg);
#   ad  Andorra, W2b's plan on the published graph (OCW_W2C_AD, default
#       data/w2b-test/ad-after.ocwpkg; its DEM is not on marge);
#   bf  the Black Forest north cut with the solve (OCW_W2C_BF, default
#       data/w2b-b-test/bf-north-buehl-solve.ocwpkg);
#   tf  Tenerife (OCW_W2C_TF, default data/tenerife/tenerife.ocwpkg; read
#       only, for the golden place Punta de La Carretera);
#   grid the made-up grid test world across 6 E (scripts/grid-test-world.sh
#       madeup), west measured across east.
# Each: `world-builder road-rules` (counts, largest places, CSV) and
# `world-builder quality --golden worlds/golden.toml --invariants report`.
# Usage: scripts/w2c-measure.sh [li|ad|bf|tf|grid]...   (default: all)
# OCW_W2C_OUT: the output folder (W2c (2): data/w2c2-test/ with its test builds).
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${OCW_W2C_OUT:-$PWD/data/w2c-test}
mkdir -p "$OUT"
cargo build -q --release -p world-builder
WB=target/release/world-builder
quality() { # NAME PKG WORLD [ACROSS...]
  local name=$1 pkg=$2 world=$3; shift 3
  local across=()
  for a in "$@"; do across+=(--across "$a"); done
  [ -f "$pkg" ] || return 0
  "$WB" quality --world "$pkg" "${across[@]}" --out "$OUT/$name.quality" --name "$world" \
    --golden worlds/golden.toml --invariants report --no-holes >"$OUT/$name.quality.log" 2>&1 || true
  grep -E "golden|safety class pending" "$OUT/$name.quality.log" | grep -E "golden|W2c" || true
}
rules() { # NAME PKG [ACROSS...]
  local name=$1 pkg=$2; shift 2
  local across=()
  for a in "$@"; do across+=(--across "$a"); done
  if [ ! -f "$pkg" ]; then echo "== $name: $pkg missing" >&2; return 0; fi
  echo "== $name ($pkg)"
  "$WB" road-rules --world "$pkg" "${across[@]}" --csv "$OUT/$name-rules.csv" --top 5 >"$OUT/$name-rules.txt" 2>&1 || true
  head -n 16 "$OUT/$name-rules.txt"
}
for w in ${@:-li ad bf tf grid}; do
  case $w in
    li) p=${OCW_W2C_LI:-data/w2b-test/liechtenstein-solve.ocwpkg}
        rules li "$p"; quality li "$p" liechtenstein ;;
    ad) p=${OCW_W2C_AD:-data/w2b-test/ad-after.ocwpkg}
        rules ad "$p"; quality ad "$p" andorra ;;
    bf) p=${OCW_W2C_BF:-data/w2b-b-test/bf-north-buehl-solve.ocwpkg}
        rules bf "$p"; quality bf "$p" blackforest-north ;;
    tf) p=${OCW_W2C_TF:-data/tenerife/tenerife.ocwpkg}
        rules tf "$p"; quality tf "$p" tenerife ;;
    grid)
        [ -f data/grid-test/west.ocwpkg ] || scripts/grid-test-world.sh madeup >"$OUT/grid-build.log" 2>&1
        rules grid-west data/grid-test/west.ocwpkg data/grid-test/east.ocwpkg
        rules grid-east data/grid-test/east.ocwpkg data/grid-test/west.ocwpkg
        quality grid-west data/grid-test/west.ocwpkg grid-west data/grid-test/east.ocwpkg ;;
    *) echo "unknown $w" >&2; exit 2 ;;
  esac
done
