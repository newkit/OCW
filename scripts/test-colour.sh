#!/usr/bin/env bash
# The colour reference test (spec 11.4.5, realism plan C1a):
# renders the scenes of scripts/colour-reference-scenes.toml from this tree
# on a GPU build machine, measures them there against the user's graded
# pictures (scripts/colour_grade.py) and copies the run to
# test-output/colour/RUN/: the stills and logs, grade/colour.json,
# grade/NAME-{before,after,target}.jpg and grade/NAME-triptych.jpg (before |
# after | target; NAME-pair.jpg without a before), with a row in
# test-output/index.md. The lossless PNGs stay on the machine.
#
#   scripts/test-colour.sh [--machine M] [--before DIR] [--only GLOB,...]
#                          [--label TEXT] [--x11] [--materials] [--vivid S]
#
# --materials: with the ground and wall textures (the material library) also
# in the shots whose graded picture was drawn without them.
# --vivid: "Vivid color mode" at S % (default: the game's, 100).
# --before is an earlier run's folder here (test-output/colour/RUN), or any
# folder with NAME.jpg / NAME.png full frames. The machine is
# scripts/pick-machine.sh --long --no-slow-link. Exit 1: a scene did not
# render or does not line up with its edit.
set -euo pipefail
cd "$(dirname "$0")/.."
MACHINE="" BEFORE="" LABEL="" ONLY=() X11=() MATERIALS=() VIVID=()
while [ $# -gt 0 ]; do
  case $1 in
    --machine) MACHINE=${2:?}; shift 2 ;;
    --before) BEFORE=${2:?}; shift 2 ;;
    --only) ONLY+=(--only "${2:?}"); shift 2 ;;
    --label) LABEL=${2:?}; shift 2 ;;
    --vivid) VIVID=(--cmd "look.vivid ${2:?}"); shift 2 ;;
    --x11) X11=(--x11); shift ;;
    --materials) MATERIALS=(--materials); shift ;;
    -h|--help) sed -n '2,21p' "$0"; exit 0 ;;
    *) echo "test-colour.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done
for f in tests/colour-reference/*.jpg; do
  ! head -c 7 "$f" | grep -aq version || { echo "test-colour.sh: $f is an LFS pointer (git lfs pull)" >&2; exit 2; }
done
MACHINE=${MACHINE:-$(scripts/pick-machine.sh --long --no-slow-link)}
RUN=${OCW_COLOUR_RUN:-$(date +%Y-%m-%d-%H%M%S)-$(git rev-parse --short=7 HEAD)}
OUT=test-output/colour/$RUN
LABEL=${LABEL:-$(git rev-parse --abbrev-ref HEAD) $(git rev-parse --short=9 HEAD)}
# Quoted for the remote shell; nothing for no words.
q() { [ $# -eq 0 ] || printf '%q ' "$@"; }
before=()
if [ -n "$BEFORE" ]; then
  scripts/remote.sh "$MACHINE" sync
  pics=()
  while read -r n _; do
    for e in png jpg; do
      [ -f "$BEFORE/$n.$e" ] && { pics+=("$BEFORE/$n.$e"); break; }
    done
  done < <(python3 scripts/colour_grade.py list "${ONLY[@]}")
  [ ${#pics[@]} -gt 0 ] || { echo "test-colour.sh: no pictures of these scenes in $BEFORE" >&2; exit 2; }
  scripts/remote.sh "$MACHINE" put "${pics[@]}" "$OUT/before"
  before=(--before "$OUT/before")
fi
echo "colour reference: $LABEL on $MACHINE, run $RUN"
rc=0
OCW_REMOTE_CLASS=long OCW_REMOTE_LABEL="colour reference: $LABEL" scripts/remote.sh "$MACHINE" run \
  "OCW_COLOUR_MACHINE=$MACHINE python3 scripts/colour_grade.py render --out $OUT $(q "${ONLY[@]}" "${X11[@]}" "${MATERIALS[@]}" "${VIVID[@]}"); r=\$?; \
python3 scripts/colour_grade.py grade $OUT --label $(q "$LABEL" "${ONLY[@]}" "${before[@]}"); g=\$?; [ \$r = 0 ] && exit \$g; exit 1" || rc=$?
mkdir -p test-output/colour
scripts/remote.sh "$MACHINE" fetch "$OUT" test-output/colour --exclude '*.png' --exclude '/*/before' || rc=2
if [ -f "$OUT/grade/colour.json" ]; then
  python3 scripts/colour_grade.py index-line "$OUT" --index test-output/index.md
  echo "colour reference: $OUT/grade/colour.json (exit $rc)"
else
  echo "test-colour.sh: no report came back" >&2
  rc=2
fi
exit "$rc"
