#!/usr/bin/env bash
# Before-pictures of 4.8.10 W2c (the road rules R1 – R10): the four places
# of the pictures of 2026-12-07 on a build machine, with this checkout's
# release build, on Wayland and X11, into test-output/road-rules-w2c/
# {before,after}-{wayland,x11}/ (STAGE=before by default):
#   Punta de La Carretera (Tenerife), Ada-Landstrasse at 6.00 E (the grid
#   test world's west package), the Landstrasse split and the Adlerkreisel
#   (Liechtenstein: W2b's test build). Test builds only, never published.
# Usage: STAGE=before|after scripts/w2c-scenes.sh [SCENE,...]
set -euo pipefail
LI=${OCW_W2C_LI:-data/w2b-test/liechtenstein-solve.ocwpkg}
TF=${OCW_W2C_TF:-data/tenerife/tenerife.ocwpkg}
GW=${OCW_W2C_GRID:-data/grid-test/west.ocwpkg}
STAGE=${STAGE:-before}
OUT=${OCW_W2C_OUT:-test-output/road-rules-w2c}
only=${1:-w2c-*}
cargo build --release -p ocw-desktop 2>&1 | grep -E "^(error|warning)" -A6 | head -20 || true
for ws in wayland x11; do
  flag=""; [ "$ws" = x11 ] && flag=--x11
  OCW_PROFILE=release scripts/render-scenes.sh $flag --only "$only" \
    --world "liechtenstein=$LI" --world "tenerife=$TF" --world "grid-west=$GW" \
    --out "$OUT/$STAGE-$ws" || true
done
ls -R "$OUT" | head -60
