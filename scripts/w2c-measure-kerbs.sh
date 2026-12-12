#!/bin/bash
# W2c (3) measurements (spec 4.8.10, kerbs, sidewalks and islands from the
# outline): the places of the W3 test builds of Liechtenstein and Andorra
# built with this tree's world builder (`road-places --out`: grouping,
# outline – cleaned before meshing since W2c (3) –, solve, JNCT layout 6)
# and the road rules measured on them as both apps draw them (`road-rules`,
# with `kerb.end` and the places' rings since W2c (3)). Run on a build
# machine from a checkout, once with the tree before the change (TAG
# before) and once after:
#   bash scripts/w2c-measure-kerbs.sh OUTDIR TAG
# Test builds only, never published.
set -u
O=${1:?outdir}
TAG=${2:?before or after}
mkdir -p "$O"
D=$HOME/src/OCW/data
cargo build --release -p world-builder 2>&1 | tail -2
WB=target/release/world-builder
for n in liechtenstein andorra; do
    t0=$SECONDS
    "$WB" road-places --world "$D/w3-test/$n-solve.ocwpkg" --top 3 --max-minutes 60 \
        --out "$O/$n-$TAG.ocwpkg" > "$O/$n-$TAG-places.txt" 2>&1
    "$WB" road-rules --world "$O/$n-$TAG.ocwpkg" --csv "$O/$n-$TAG-rules.csv" --top 8 \
        > "$O/$n-$TAG-rules.txt" 2>&1
    echo "=== $n $TAG ($((SECONDS - t0)) s)"
    grep -E "checks:|^  [a-z.]+: " "$O/$n-$TAG-places.txt" "$O/$n-$TAG-rules.txt" | head -40
done
