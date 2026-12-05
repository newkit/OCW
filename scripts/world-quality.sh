#!/usr/bin/env bash
# Measures the findings and the quality level of world packages (spec
# 4.8.10 W1, Q4 (a)), read-only: `world-builder quality` per package into
# test-output/world-quality/<world>/ (findings.jsonl, quality.json, log.txt),
# the golden set of worlds/golden.toml, the plants on roads (I1) and the
# object-section estimate of Q6. The build dashboard shows the results
# (World quality panel); copy the folder back to the coordinator's main
# checkout when measured on a build machine.
#
#   scripts/world-quality.sh [PKG...]   default: the six published packages
#                                       under DATA (~/src/OCW/data)
#
# OCW_WB: the world-builder binary (default target/release/world-builder,
# built when missing). The safety classes are reported, never failing here
# (`--invariants report`).
set -euo pipefail
cd "$(dirname "$0")/.."
DATA=${DATA:-$HOME/src/OCW/data}
WB=${OCW_WB:-target/release/world-builder}
if [ ! -x "$WB" ]; then
    cargo build --release -p world-builder
fi
if [ $# -eq 0 ]; then
    set -- "$DATA/pilot/liechtenstein.ocwpkg" "$DATA/andorra/andorra.ocwpkg" \
        "$DATA/tenerife/tenerife.ocwpkg" "$DATA/blackforest/blackforest.ocwpkg" \
        "$DATA/blackforest/blackforest-middle.ocwpkg" "$DATA/blackforest/blackforest-north.ocwpkg"
fi
for pkg in "$@"; do
    name=$(basename "$pkg" .ocwpkg)
    out=test-output/world-quality/$name
    mkdir -p "$out"
    echo "== $name"
    start=$(date +%s)
    "$WB" --invariants report quality --world "$pkg" --out "$out" \
        --golden worlds/golden.toml --plants --objects >"$out/log.txt" 2>&1 \
        || echo "$name: world-builder quality exited $?"
    echo "$name: $(( $(date +%s) - start )) s"
    grep -E 'quality level|safety class|objects placed|  (Forest|Farmland|Town|Other):|^findings' "$out/log.txt" || true
done
