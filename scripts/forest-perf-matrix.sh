#!/usr/bin/env bash
# The forest test's matrix (spec 11.4.2 *Render counters*): the render
# budget of a dense forest on a real GPU. Runs scripts/test-perf.py on this
# machine (a build machine with a GPU and the Black Forest north grid; from
# deb: scripts/remote.sh MACHINE run 'scripts/forest-perf-matrix.sh'):
#
#   - forest-dense and forest-winter at 1280x720 and 1920x1080, capped at
#     60 fps and uncapped (no vsync, weston's repaint at 1000 Hz);
#   - the hills and town scenes uncapped for reference;
#   - the stress step: forest-dense uncapped with the trees x2 … x20;
#   - the draw call stress: the same trees in 4, 16 and 64 times the meshes;
#   - the close plant level (spec 4.6.1 T2): forest-dense and forest-winter
#     uncapped with it forced off and on (results NAME-close-off / -on).
#
# Writes test-output/perf/forest-DATE-MACHINE/{SIZE}-{capped,uncapped}/ (the
# runs, SCENE.txt with the counters' medians, index.md); never baselines.
#
#   scripts/forest-perf-matrix.sh [--runs 2] [--seconds 80] [--sizes "1280x720 1920x1080"]
#                                 [--densities "2 4 8 12 16 20"] [--splits "2 4 8"]
#                                 [--only-step capped|uncapped|density|split|close] [--machine NAME] [--allow-kiosk] [--out DIR]
set -euo pipefail
cd "$(dirname "$0")/.."
# Test runs stay silent (spec 11.4): the app runs started from here get no sound.
export OCW_AUDIO=off
RUNS=2
SECONDS_RUN=80
SIZES="1280x720 1920x1080"
DENSITIES="2 4 8 12 16 20"
SPLITS="2 4 8"
ONLY=""
EXTRA=()
OUT=""
MACHINE=${OCW_MACHINE:-$(hostname -s)}
while [ $# -gt 0 ]; do
  case $1 in
    --runs) RUNS=$2; shift 2 ;;
    --seconds) SECONDS_RUN=$2; shift 2 ;;
    --sizes) SIZES=$2; shift 2 ;;
    --densities) DENSITIES=$2; shift 2 ;;
    --splits) SPLITS=$2; shift 2 ;;
    --only-step) ONLY=$2; shift 2 ;;
    --allow-kiosk) EXTRA+=(--allow-kiosk --busy-max 3); shift ;;
    --out) OUT=$2; shift 2 ;;
    --machine) MACHINE=$2; shift 2 ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
done
OUT=${OUT:-test-output/perf/forest-$(date +%F)-$MACHINE}
mkdir -p "$OUT"
[ -x target/release/ocw-desktop ] || cargo build --release -p ocw-desktop
tp() { python3 scripts/test-perf.py --machine "$MACHINE" --runs "$RUNS" --seconds "$SECONDS_RUN" --max-wait 3600 "${EXTRA[@]}" "$@"; }
step() { [ -z "$ONLY" ] || [ "$ONLY" = "$1" ]; }
for size in $SIZES; do
  if step capped; then
    tp --size "$size" --only forest-dense,forest-winter --out "$OUT/$size-capped"
  fi
  if step uncapped; then
    tp --size "$size" --uncapped --refresh-mhz 1000000 --only forest-dense,forest-winter,hills,town \
      --no-pictures --out "$OUT/$size-uncapped"
  fi
  if step density; then
    for d in $DENSITIES; do
      tp --size "$size" --uncapped --refresh-mhz 1000000 --only forest-dense --tree-density "$d" \
        --out "$OUT/$size-uncapped"
    done
  fi
  if step split; then
    for n in $SPLITS; do
      tp --size "$size" --uncapped --refresh-mhz 1000000 --only forest-dense --plant-split "$n" \
        --no-pictures --out "$OUT/$size-uncapped"
    done
  fi
  if step close; then
    for c in off on; do
      tp --size "$size" --uncapped --refresh-mhz 1000000 --only forest-dense,forest-winter --close "$c" \
        --no-pictures --out "$OUT/$size-uncapped"
    done
  fi
done
echo "forest matrix done: $OUT"
