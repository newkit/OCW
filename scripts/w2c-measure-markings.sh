#!/bin/bash
# W2c (4) measurements (spec 4.8.10, markings and crossings on the merged
# surface): the road rules – `marking.on_foreign_road`, `crossing.cut` and
# `crossing.twin`, with the places' lines and zebras since W2c (4) – on the
# test packages with places (Liechtenstein and Andorra of W2c (3),
# Tenerife of W2c (2b-4)), measured as both apps draw them. W2c (4)
# changes only the drawing, not the packages, so the same packages are
# measured with a renderer before W2c (4) (TAG before; first measured with
# a temporary switch that drew the old way, since removed) and this tree's
# (TAG after). Run on marge from a checkout:
#   bash scripts/w2c-measure-markings.sh OUTDIR TAG
# Test builds only, never published.
set -u
O=${1:?outdir}
TAG=${2:?before or after}
mkdir -p "$O"
D=$HOME/src/OCW/data
cargo build --release -p world-builder 2>&1 | tail -2
WB=target/release/world-builder
for p in liechtenstein:w2c3-test/liechtenstein-after andorra:w2c3-test/andorra-after \
    tenerife:w2c-2b4-test/tenerife-places; do
    n=${p%%:*}
    f=$D/${p#*:}.ocwpkg
    t0=$SECONDS
    "$WB" road-rules --world "$f" --csv "$O/$n-$TAG-rules.csv" --top 8 \
        > "$O/$n-$TAG-rules.txt" 2>&1
    echo "=== $n $TAG ($((SECONDS - t0)) s)"
    grep -E "^  [a-z._]+: " "$O/$n-$TAG-rules.txt" | head -20
    grep -E "marking.on_foreign_road|crossing\." "$O/$n-$TAG-rules.csv" | cut -d, -f1 | sort | uniq -c
done
# The golden twin zebras beside the knot (Tenerife edges 44664 / 51655).
grep -E "crossing\.(twin|cut)" "$O/tenerife-$TAG-rules.csv" | grep -E "44664|51655" || echo "golden twin: no finding"
