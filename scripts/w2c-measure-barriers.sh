#!/bin/bash
# W2c (5) measurements (spec 4.8.10, barriers outside the kerb, R10): the
# road rules' I23 counts (`occupancy.barrier_on_road`, `.barrier_on_sidewalk`)
# on the test packages with places (Liechtenstein and Andorra of W2c (3),
# Tenerife of W2c (2b-4)) before the cut (the packages as built) and after
# `world-builder barriers` (the same packages with their OBST lines cut at
# the kerb line; written next to them as *-barriers.ocwpkg). Run on marge
# from a checkout:
#   bash scripts/w2c-measure-barriers.sh OUTDIR
# Test builds only, never published.
set -u
O=${1:?outdir}
mkdir -p "$O"
D=$HOME/src/OCW/data
cargo build --release -p world-builder 2>&1 | tail -2
WB=target/release/world-builder
for p in liechtenstein:w2c3-test/liechtenstein-after andorra:w2c3-test/andorra-after \
    tenerife:w2c-2b4-test/tenerife-places; do
    n=${p%%:*}
    f=$D/${p#*:}.ocwpkg
    cut=$D/${p#*:}-barriers.ocwpkg
    t0=$SECONDS
    "$WB" road-rules --world "$f" --csv "$O/$n-before-rules.csv" --top 8 \
        > "$O/$n-before-rules.txt" 2>&1
    "$WB" barriers --world "$f" --out "$cut" > "$O/$n-cut.txt" 2>&1
    "$WB" road-rules --world "$cut" --csv "$O/$n-after-rules.csv" --top 8 \
        > "$O/$n-after-rules.txt" 2>&1
    echo "=== $n ($((SECONDS - t0)) s)"
    grep -E "barriers cut" "$O/$n-cut.txt"
    for tag in before after; do
        echo "--- $tag"
        grep -E "occupancy\.barrier" "$O/$n-$tag-rules.txt" | head -4
    done
done
