#!/usr/bin/env bash
# Pictures of the workshop's screens (spec 14 Phase 4, 4T): the three lists,
# the rider's own page, the room, *Try on the bike*, a Bike page, Paint, Jersey, Glasses, Hair, the
# box with its button, Undo, a part of another bike, too few hearts, damaged
# parts, signed out; at 1280x720, on an upright phone (390x844) and, the main
# ones, on a phone on its side (844x390). On a Linux build machine with a
# graphics card, headless (parts cost hearts there: `--workshop-as wallet`),
# with fresh empty folders, made-up riders with looks and bikes of their own,
# the virtual trainer and no sound.
#   scripts/workshop-page-shots.sh [NAME...]     (default: all)
#
# Writes $OCW_SHOTS_OUT/NAME.jpg (default test-output/workshop-pages); with
# OCW_SHOTS_PERF=DIR (an absolute path) also each run's frame times and memory
# to DIR/NAME/perf.json.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${OCW_SHOTS_OUT:-test-output/workshop-pages}
mkdir -p "$OUT"
export OCW_AUDIO=off OCW_FPS=0

# The made-up riders ride from the start (a rider added in the app would only
# from the next one): NAME WEIGHT HEIGHT in each run's own ocw.toml.
CONFIG=$(mktemp -d "${TMPDIR:-$HOME/.cache}/ocw-page-shots.XXXXXX")
trap 'find "$CONFIG" -mindepth 1 -delete; rmdir "$CONFIG"' EXIT
rider_file() { # DIR NAME WEIGHT HEIGHT
  mkdir -p "$1"
  printf '[riders]\nactive = "%s"\n\n[[riders.rider]]\nname = "%s"\nweight_kg = %s\nheight_cm = %s\n' \
    "$2" "$2" "$3" "$4" >"$1/ocw.toml"
}
BEA=("Bea Climber" 61.0 170.0
  --cmd "character --body b --shape slim --skin 2 --hair ponytail --hair-colour #6b4426"
  --cmd "kit.design --pattern chevrons --jersey #1e88e5 --second #fdd835 --number 27"
  --cmd "bikes.select road-climbing --now" --cmd "workshop.paint #c62828 --bike road-climbing")
CARL=("Carl Flat" 84.0 186.0
  --cmd "character --body a --skin 6 --hair short-textured --hair-colour #15110f"
  --cmd "kit.design --pattern sash --jersey #43a047 --second #f2f2ee --number 4"
  --cmd "bikes.select road-aero --now" --cmd "workshop.paint #1e88e5 --bike road-aero")
DANA=("Dana Descender-Hill" 70.0 164.0
  --cmd "character --body b-curvy --skin 4 --hair long --hair-colour #b3482a"
  --cmd "kit.design --pattern stripes --jersey #f2f2ee --second #e53935 --number 118"
  --cmd "bikes.select gravel --now" --cmd "workshop.paint #43a047 --bike gravel")

WANT=" $* "
shot() { # NAME WxH RIDER... -- LINE...
  local name=$1 size=$2 rider=() lines=() as=wallet ; shift 2
  case $name in signed-out-*) as=signed-out ;; offline-*) as=offline ;; esac
  while [ "$1" != -- ]; do rider+=("$1"); shift; done; shift
  [ "$WANT" = "  " ] || [[ "$WANT" == *" $name "* ]] || return 0
  while [ $# -gt 0 ]; do lines+=(--cmd "$1"); shift; done
  rider_file "$CONFIG/$name" "${rider[@]:0:3}"
  OCW_CONFIG_DIR="$CONFIG/$name" OCW_DATA_DIR="$CONFIG/$name" \
    .claude/skills/run-ocw/drive.sh shot-wayland "$OUT/$name.jpg" "${OCW_SHOTS_DELAY:-55}" -- \
    --window "$size" --virtual --power 180 --workshop-as $as "${rider[@]:3}" "${lines[@]}" \
    ${OCW_SHOTS_PERF:+--perf-log "$OCW_SHOTS_PERF/$name"}
  grep -h "error:\|no page" "$OUT/$name.log" | sed "s/^/$name: /" || true
}
WIDE=1280x720 PHONE=390x844
RICH="hearts.grant 20000"
for s in wide phone; do
  [ $s = wide ] && size=$WIDE || size=$PHONE
  shot "list-bike-$s" $size "${BEA[@]}" -- "$RICH" "workshop.page bike"
  shot "list-clothes-$s" $size "${CARL[@]}" -- "$RICH" "workshop.page clothes"
  shot "wheels-$s" $size "${CARL[@]}" -- "$RICH" "workshop.page wheels"
  shot "gears-buy-$s" $size "${BEA[@]}" -- "$RICH" "workshop.page gears --choose groupset.road-electronic.top"
  shot "gears-undo-$s" $size "${BEA[@]}" -- "$RICH" "workshop.page gears --choose groupset.road-electronic.top --choose buy"
  shot "paint-$s" $size "${DANA[@]}" -- "$RICH" "workshop.page paint"
  shot "jersey-$s" $size "${BEA[@]}" -- "$RICH" "workshop.page jersey"
  shot "jersey-buy-$s" $size "${CARL[@]}" -- "$RICH" "workshop.page jersey --choose jersey.aero.upper"
  shot "glasses-$s" $size "${DANA[@]}" -- "$RICH" "workshop.page glasses --choose glasses.shield-full.top"
  shot "hair-$s" $size "${DANA[@]}" -- "workshop.page hair"
  shot "other-bike-$s" $size "${CARL[@]}" -- "$RICH" "workshop.buy tyres.road.performance --bike road" \
    "workshop.page tyres"
  shot "other-bike-pressed-$s" $size "${CARL[@]}" -- "$RICH" "workshop.buy tyres.road.performance --bike road" \
    "workshop.page tyres --choose tyres.road.performance"
  shot "short-$s" $size "${BEA[@]}" -- "workshop.page wheels --choose wheels.road-carbon.top"
  shot "signed-out-$s" $size "${DANA[@]}" -- "workshop.page helmet --choose helmet.light.top"
  shot "offline-$s" $size "${CARL[@]}" -- "workshop.page saddle --choose saddle.road.top"
  shot "sell-$s" $size "${CARL[@]}" -- "$RICH" "workshop.buy tyres.road.performance" \
    "workshop.page tyres --choose tyres.road.performance --choose sell"
  shot "number-$s" $size "${CARL[@]}" -- "workshop.page jersey --choose value"
  shot "repair-$s" $size "${CARL[@]}" -- "$RICH" "workshop.damage front_wheel 40" "workshop.damage rear_wheel 55" \
    "workshop.page wheels"
done
SIDE=844x390
for s in wide phone side; do
  case $s in wide) size=$WIDE ;; phone) size=$PHONE ;; side) size=$SIDE ;; esac
  shot "list-rider-$s" $size "${DANA[@]}" -- "$RICH" "workshop.page rider"
  shot "own-rider-$s" $size "${DANA[@]}" -- "$RICH" "workshop.page rider" "menu own-rider"
  shot "room-$s" $size "${CARL[@]}" -- "$RICH" "workshop open" "workshop room"
  shot "try-on-$s" $size "${BEA[@]}" -- "$RICH" "workshop.dress try-on"
  # My bikes: as it is, a new bike and its question, the question before a
  # sale (a bike with its parts; a ridden part), a spare frame, a part of
  # another bike, one that does not fit, broken parts.
  shot "my-bikes-$s" $size "${DANA[@]}" -- "$RICH" "workshop.buy tyres.road.performance --bike road" \
    "workshop.buy wheels.road-carbon.mid --bike road-aero" "workshop.page my-bikes"
  shot "buy-bike-$s" $size "${CARL[@]}" -- "$RICH" "workshop.page my-bikes --more --choose frame.road-climbing.top"
  shot "buy-bike-ask-$s" $size "${CARL[@]}" -- "$RICH" \
    "workshop.page my-bikes --more --choose frame.road-climbing.top --choose buy"
  shot "sell-bike-$s" $size "${BEA[@]}" -- "$RICH" \
    "bikes.buy frame.gravel.upper --with wheels.gravel.carbon" \
    "bikes.select gravel-2 --now" "workshop.page my-bikes --choose gravel-2 --choose sell"
  shot "sell-part-$s" $size "${BEA[@]}" -- "$RICH" "workshop.buy groupset.road-mech.mid --bike road-aero" \
    "workshop.page my-bikes --choose groupset.road-mech.mid --choose sell"
  shot "spare-frame-$s" $size "${DANA[@]}" -- "$RICH" "workshop.buy frame.road.upper --bike road" \
    "workshop.unequip frame --bike road" "workshop.page my-bikes --more --choose item:1"
  shot "move-part-$s" $size "${CARL[@]}" -- "$RICH" "workshop.buy wheels.road-carbon.mid --bike road" \
    "workshop.page my-bikes --choose wheels.road-carbon.mid"
  shot "no-fit-$s" $size "${DANA[@]}" -- "$RICH" "workshop.buy wheels.road-carbon.mid --bike road" \
    "workshop.page my-bikes --choose wheels.road-carbon.mid"
  shot "damaged-$s" $size "${BEA[@]}" -- "$RICH" "workshop.damage front_wheel 40" \
    "workshop.damage cockpit 55" "workshop.damage frame 70" "workshop.page my-bikes"
  # One broken part says which; a bought bike keeps its frame; a new bike's
  # numbers (full build).
  shot "damaged-one-$s" $size "${BEA[@]}" -- "$RICH" "workshop.damage rear_wheel 55" "workshop.page my-bikes"
  shot "frame-bought-$s" $size "${CARL[@]}" -- "$RICH" "bikes.buy frame.road.upper" "bikes.select road-2 --now" \
    "workshop.page frame"
  shot "folding-$s" $size "${BEA[@]}" -- "$RICH" "bikes.select folding --now" "workshop.page bike"
  shot "list-damaged-$s" $size "${BEA[@]}" -- "$RICH" "workshop.damage front_wheel 40" \
    "workshop.damage cockpit 55" "workshop.damage rider 45" "workshop.page bike"
done
for s in wide phone side; do
  case $s in wide) size=$WIDE ;; phone) size=$PHONE ;; side) size=$SIDE ;; esac
  shot "saddle-$s" $size "${BEA[@]}" -- "$RICH" "workshop.page saddle"
  shot "handlebar-$s" $size "${DANA[@]}" -- "$RICH" "workshop.page handlebar"
  shot "gears-$s" $size "${CARL[@]}" -- "$RICH" "workshop.page gears"
  shot "socks-$s" $size "${BEA[@]}" -- "$RICH" "workshop.page socks"
  shot "gloves-$s" $size "${CARL[@]}" -- "$RICH" "workshop.page gloves"
  shot "beard-$s" $size "${CARL[@]}" -- "workshop.page beard"
  shot "helmet-$s" $size "${DANA[@]}" -- "$RICH" "workshop.page helmet"
done
shot "glasses-side" $SIDE "${DANA[@]}" -- "$RICH" "workshop.page glasses"
shot "jersey-side" $SIDE "${BEA[@]}" -- "$RICH" "workshop.page jersey"
shot "wheels-side" $SIDE "${CARL[@]}" -- "$RICH" "workshop.page wheels --choose wheels.road-carbon.top"
shot "number-side" $SIDE "${CARL[@]}" -- "workshop.page jersey --choose value"
shot "hair-side" $SIDE "${DANA[@]}" -- "workshop.page hair"
shot "list-bike-side" $SIDE "${CARL[@]}" -- "$RICH" "workshop.page bike"
shot "list-clothes-side" $SIDE "${BEA[@]}" -- "$RICH" "workshop.page clothes"
