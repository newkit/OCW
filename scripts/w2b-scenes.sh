#!/usr/bin/env bash
# Before / after scenes of 4.8.10 W2b part A (larger clusters, narrow
# forks, quadratic surfaces) on a build machine, with this checkout's
# release build, on Wayland and X11, into
# test-output/junctions-w2b/{before,after}-{wayland,x11}/:
#   Liechtenstein: W2's solve build (before) and W2b's
#     (scripts/w2b-measure.sh li, after);
#   Andorra: W2's plan on the published package (before) and W2b's
#     (scripts/w2b-measure.sh ad, after).
# Usage: scripts/w2b-scenes.sh [SCENE,...]   (default: all W2b scenes, the
# Adlerkreisel's and the Landstrasse split's)
set -euo pipefail
T=data/w2b-test
LI_BEFORE=${OCW_W2B_LI_BEFORE:-$T/li-before.ocwpkg}
LI_AFTER=${OCW_W2B_LI_AFTER:-$T/liechtenstein-solve.ocwpkg}
AD_BEFORE=${OCW_W2B_AD_BEFORE:-$T/ad-before.ocwpkg}
AD_AFTER=${OCW_W2B_AD_AFTER:-$T/ad-after.ocwpkg}
OUT=${OCW_W2B_OUT:-test-output/junctions-w2b}
only=${1:-w2-adlerkreisel-*,w2-landstrasse-split-*,w2b-*}
cargo build --release -p ocw-desktop -p world-builder 2>&1 | grep -E "^(error|warning)" -A6 | head -20 || true
# Andorra's after package from W2's with this checkout's plan, if missing.
if [ ! -f "$AD_AFTER" ] && [ -f "$AD_BEFORE" ]; then
  target/release/world-builder junctions --world "$AD_BEFORE" --plan-only --out "$AD_AFTER" \
    | grep -E "^plan" | grep -v vertex || true
fi
for ws in wayland x11; do
  flag=""; [ "$ws" = x11 ] && flag=--x11
  OCW_PROFILE=release scripts/render-scenes.sh $flag --only "$only" \
    --world "liechtenstein=$LI_BEFORE" --world "andorra=$AD_BEFORE" --out "$OUT/before-$ws" || true
  OCW_PROFILE=release scripts/render-scenes.sh $flag --only "$only" \
    --world "liechtenstein=$LI_AFTER" --world "andorra=$AD_AFTER" --out "$OUT/after-$ws" || true
done
ls -R "$OUT" | head -80
