#!/usr/bin/env bash
# The colour looks of scripts/colour-looks/ side by side in the game (spec
# 11.4.5 *Looks in the app*, realism plan C2b): bakes their tables, renders
# the graded shots and eight more places in every look on a GPU build
# machine, compares them there with the user's edits and with the emulator
# (scripts/compare_looks.py) and copies the pictures and the report to
# test-output/looks/RUN/. The captures (30 MB each) stay on the machine.
#
#   scripts/compare-looks.sh [--machine M] [--run NAME] [--looks today,tony,agx@50]
#                            [--sets more,dark,edits,edits-textured] [--only GLOB,...]
#
# --run NAME of an earlier run on the same machine adds to it.
set -euo pipefail
cd "$(dirname "$0")/.."
MACHINE="" RUN="" ARGS=()
while [ $# -gt 0 ]; do
  case $1 in
    --machine) MACHINE=${2:?}; shift 2 ;;
    --run) RUN=${2:?}; shift 2 ;;
    --looks|--sets|--only) ARGS+=("$1" "${2:?}"); shift 2 ;;
    -h|--help) sed -n '2,14p' "$0"; exit 0 ;;
    *) echo "compare-looks.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done
MACHINE=${MACHINE:-$(scripts/pick-machine.sh --long --no-slow-link)}
RUN=${RUN:-$(date +%Y-%m-%d-%H%M%S)-$(git rev-parse --short=7 HEAD)}
OUT=test-output/looks/$RUN
q() { [ $# -eq 0 ] || printf '%q ' "$@"; }
echo "colour looks on $MACHINE, run $RUN"
rc=0
OCW_REMOTE_CLASS=long OCW_REMOTE_LABEL="colour looks $RUN" scripts/remote.sh "$MACHINE" run \
  "OCW_COLOUR_MACHINE=$MACHINE python3 scripts/compare_looks.py render --out $OUT $(q "${ARGS[@]}"); r=\$?; \
python3 scripts/compare_looks.py report $OUT && exit \$r" || rc=$?
mkdir -p test-output/looks
scripts/remote.sh "$MACHINE" fetch "$OUT" test-output/looks --exclude '*.ocwhdr' --exclude '*.png' --exclude '*.mp4' || rc=2
echo "colour looks: $OUT/report.txt (exit $rc)"
exit "$rc"
