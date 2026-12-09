#!/bin/bash
# W2c (2b-3) measurements (spec 4.8.10): `world-builder road-places` with
# the solve and `--out` (places stored in JNCT layout 6) on the published
# Tenerife package and the W3 test builds of Liechtenstein and Andorra,
# plus the golden knot / split test. Run on marge from a checkout:
#   bash scripts/w2c-measure-places.sh OUTDIR
set -u
O=${1:?outdir}
mkdir -p "$O"
D=$HOME/src/OCW/data
cargo build --release -p world-builder 2>&1 | tail -2
WB=target/release/world-builder
run() { # name package at
    local n=$1 p=$2 at=$3
    echo "=== $n ($p)"
    local extra=()
    if [ -n "$at" ]; then extra=(--at="$at" --json "$O/$n-places.json"); fi
    local t0=$SECONDS
    "$WB" road-places --world "$p" --top 3 --max-minutes 60 "${extra[@]}" \
        --out "$O/$n-places.ocwpkg" > "$O/$n.txt" 2>&1
    echo "$n: $((SECONDS - t0)) s wall"
    grep -vE "^    " "$O/$n.txt" | head -40
}
run tenerife "$D/tenerife/tenerife.ocwpkg" -20262,24655
run liechtenstein "$D/w3-test/liechtenstein-solve.ocwpkg" ""
run andorra "$D/w3-test/andorra-solve.ocwpkg" -7573.8,4748.9
ls -la "$O"
[ -n "${GOLDEN:-}" ] && OCW_GOLDEN_TENERIFE="$D/tenerife/tenerife.ocwpkg" cargo test -p ocw-worldgen --release --lib golden_tenerife -- --ignored --nocapture 2>&1 |
    grep -E "knot|split|test result|panicked" | head -20
