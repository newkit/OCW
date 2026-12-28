#!/usr/bin/env bash
# The colour grade, fitted again from start to end (spec 11.4.5 *Fitting the
# grade*, realism plan C2a): captures the reference shots with and without
# the ground and wall textures and the check scenes on a GPU build machine,
# fits every tonemapper, key and carrier (scripts/colour_fit.py), refits the
# best ones (one exposure for all scenes, each shot left out, without road
# and ground, with the textures' road and ground), scores the full pictures
# and draws the previews. Run it after a change of the colours in the world
# (textures, light, exposure); it changes nothing in the game.
#
#   scripts/fit-colour.sh [--machine M] [--reuse RUN] [--originals DIR] [--jobs N] [--names NAME,...]
#
# The result comes back to test-output/colour-fit/RUN/fit-TIME/ (summary.txt first);
# the captures stay on the machine. --reuse RUN fits an earlier run's
# captures again (on the machine that has them). --originals: the folder of
# the pictures the user graded (`original` in the scene file), by default
# the art project's archive; without them the fit has only today's renders.
# --names: only these combinations (tony-key0-table is the game's).
#
# The look goes into the game with
#   scripts/colour_fit.py vivid FIT/one/tony-key0-table-one.json --source RUN
set -euo pipefail
cd "$(dirname "$0")/.."

inside() { # RUN_DIR FRESH JOBS FIT [NAMES]: on the build machine
  local r=$1 fresh=$2 jobs=$3 o=$1/$4 shots="snow-*,green-hills,snowfall,dry-summit,village-low-sun" grade="python3 scripts/colour_grade.py"
  local only=${5:-} fit="python3 scripts/colour_fit.py" best names one all data=(--flat "$1/flat" "$1/textured=0.5")
  if [ "$fresh" = 1 ]; then
    $grade render --hdr --materials --only "$shots" --out "$r/textured"
    $grade render --hdr --only "$shots" --out "$r/flat"
    $grade render --hdr --materials --only "forest-road,town-noon,coast,teide,rain,golden-hour,night" --out "$r/more"
    $grade --scenes scripts/colour-fit-scenes.toml render --hdr --materials --out "$r/dark"
  fi
  mkdir -p "$o"
  if [ -d "$r/originals" ]; then
    data=(--originals "$r/originals=1" "${data[@]}")
    $fit prepare --out "$o/samples-textured-ground.npz" --originals "$r/originals=0.0001" "$r/textured=1"
  else
    echo "note: without the graded pictures themselves"
    $fit prepare --out "$o/samples-textured-ground.npz" "$r/textured=1"
  fi
  $fit prepare --out "$o/samples.npz" "${data[@]}"
  {
    echo "== all combinations: score on the samples, exposure per scene"
    $fit fit "$o/samples.npz" --out "$o/fits" --jobs "$jobs" ${only:+--names "$only"} | grep -v ' step '
    names=$($fit finalists "$o/fits" | paste -sd,)
    echo; echo "== the finalists with one exposure for all scenes"
    $fit fit "$o/samples.npz" --names "$names" --exposure one --start "$o/fits" --out "$o/one" --jobs "$jobs" | grep -v ' step '
    echo; echo "== each shot left out in turn (with it > without it)"
    $fit fit "$o/samples.npz" --names "$names" --loo --start "$o/fits" --out "$o/left-out" --jobs "$jobs" | grep -v ' step '
    # From scratch: started from the full fit they would stay next to it.
    echo; echo "== fitted without road and ground, and with today's textured road and ground alone: how far the look moves"
    $fit fit "$o/samples.npz" --names "$names" --without road,ground --out "$o/no-ground" --jobs "$jobs" >/dev/null
    $fit fit "$o/samples-textured-ground.npz" --names "$names" --out "$o/textured-ground" --jobs "$jobs" >/dev/null
    for n in ${names//,/ }; do
      $fit distance "$o/samples.npz" "$o/fits/$n.json" "$o/no-ground/$n.json" "$o/textured-ground/$n.json"
    done
    all=(); for n in ${names//,/ }; do all+=("$o/fits/$n.json" "$o/one/$n-one.json"); done
    echo; echo "== full pictures, as the app draws them (with textures)"
    $fit evaluate "${all[@]}" --run "$r/textured" --out "$o/preview" --pictures
    echo; echo "== the same without ground and wall textures"
    $fit evaluate "${all[@]}" --run "$r/flat" --out "$o/preview-flat"
    if [ -d "$r/originals" ]; then
      echo; echo "== the graded pictures themselves"
      $fit evaluate "${all[@]}" --run "$r/originals" --out "$o/preview-originals" --pictures
    fi
    echo; echo "== ramps"
    $fit check "${all[@]}"
    best=${names%%,*}
    echo; echo "== other scenes at 50 and 100 %, and as at night, $best with one exposure"
    $fit apply "$o/one/$best-one.json" "$r"/more/hdr/*.ocwhdr "$r"/dark/hdr/*.ocwhdr --strength 0.5,1 --night 0.5 --out "$o/checks"
    for n in ${names//,/ }; do
      case $n in *-table) $fit bake "$o/one/$n-one.json" "$o/one/$n-one.ktx2" ;; esac
    done
  } | tee "$o/summary.txt"
}

if [ "${1:-}" = --inside ]; then
  shift; inside "$@"; exit
fi
MACHINE="" REUSE="" ORIGINALS="" JOBS=8 NAMES=""
while [ $# -gt 0 ]; do
  case $1 in
    --machine) MACHINE=${2:?}; shift 2 ;;
    --reuse) REUSE=${2:?}; shift 2 ;;
    --originals) ORIGINALS=${2:?}; shift 2 ;;
    --names) NAMES=${2:?}; shift 2 ;;
    --jobs) JOBS=${2:?}; shift 2 ;;
    -h|--help) sed -n '2,24p' "$0"; exit 0 ;;
    *) echo "fit-colour.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done
MACHINE=${MACHINE:-$(scripts/pick-machine.sh --long --no-slow-link)}
RUN=${REUSE:-$(date +%Y-%m-%d-%H%M%S)-$(git rev-parse --short=7 HEAD)}
OUT=test-output/colour-fit/$RUN FIT=fit-$(date +%Y-%m-%d-%H%M%S)
ORIGINALS=${ORIGINALS:-$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")/../OCW-ART/build-history/2026-12-21}
pics=()
while read -r f; do
  [ -f "$ORIGINALS/$f" ] && pics+=("$ORIGINALS/$f")
done < <(sed -n 's/^original = "\(.*\)"$/\1/p' scripts/colour-reference-scenes.toml)
if [ ${#pics[@]} -gt 0 ]; then
  scripts/remote.sh "$MACHINE" sync
  scripts/remote.sh "$MACHINE" put "${pics[@]}" "$OUT/originals"
else
  echo "fit-colour.sh: none of the graded pictures in $ORIGINALS" >&2
fi
echo "colour fit on $MACHINE, run $RUN"
rc=0
OCW_REMOTE_CLASS=long OCW_REMOTE_LABEL="colour fit $RUN" scripts/remote.sh "$MACHINE" run \
  "scripts/fit-colour.sh --inside $OUT $([ -n "$REUSE" ] && echo 0 || echo 1) $JOBS $FIT $NAMES" || rc=$?
mkdir -p test-output/colour-fit
scripts/remote.sh "$MACHINE" fetch "$OUT" test-output/colour-fit --exclude '*.ocwhdr' --exclude '*.png' --exclude '*.mp4' --exclude originals || rc=2
echo "colour fit: $OUT/$FIT/summary.txt (exit $rc)"
exit "$rc"
