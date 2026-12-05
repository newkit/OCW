#!/usr/bin/env bash
# Before / after scenes of 4.8.10 W2 (the road surface plan) on a build
# machine: the w2-* scenes on the published Liechtenstein package (before:
# its stored junction surfaces) and on the plan's test build (after,
# `world-builder junctions --plan-only`, default data/w2-test/), both with
# this checkout's release build, on Wayland and X11, into
# test-output/junctions-w2/{before,after}-{wayland,x11}/.
# Usage: scripts/w2-scenes.sh [SCENE,...]   (default: all w2-* scenes)
set -euo pipefail
D=${OCW_DATA:-$HOME/src/OCW/data}
AFTER=${OCW_W2_AFTER:-data/w2-test/liechtenstein.ocwpkg}
OUT=test-output/junctions-w2
only=${1:-w2-adlerkreisel-rider,w2-adlerkreisel-top,w2-landstrasse-split-rider,w2-landstrasse-split-top}
cargo build --release -p ocw-desktop 2>&1 | grep -E "^(error|warning)" -A6 | head -20 || true
for ws in wayland x11; do
  flag=""; [ "$ws" = x11 ] && flag=--x11
  OCW_PROFILE=release scripts/render-scenes.sh $flag --only "$only" \
    --world "liechtenstein=$D/pilot/liechtenstein.ocwpkg" --out "$OUT/before-$ws" || true
  OCW_PROFILE=release scripts/render-scenes.sh $flag --only "$only" \
    --world "liechtenstein=$AFTER" --out "$OUT/after-$ws" || true
done
ls -R "$OUT" | head -60
