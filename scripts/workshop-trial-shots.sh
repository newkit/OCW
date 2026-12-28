#!/usr/bin/env bash
# The trial pictures of the simple workshop (spec 14 Phase 4, 4T stage 1):
# the Jersey and the Hair page at 1280x720 and on an upright phone, from the
# developer command `workshop.trial`, on a Linux build machine with a
# graphics card, headless, with fresh empty folders, made-up riders, the
# virtual trainer and no sound.
#
#   scripts/workshop-trial-shots.sh [NAME...]     (default: all)
#
# Writes $OCW_SHOTS_OUT/NAME.jpg (default test-output/workshop-trial); each
# log says how much of the page is out of sight ("workshop trial: …").
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${OCW_SHOTS_OUT:-test-output/workshop-trial}
mkdir -p "$OUT"
export OCW_AUDIO=off OCW_FPS=0

# The made-up riders ride from the start (a rider added in the app would only
# from the next one): NAME WEIGHT HEIGHT in each run's own ocw.toml.
CONFIG=$(mktemp -d "${TMPDIR:-$HOME/.cache}/ocw-trial-shots.XXXXXX")
trap 'find "$CONFIG" -mindepth 1 -delete; rmdir "$CONFIG"' EXIT
rider_file() { # DIR NAME WEIGHT HEIGHT
  mkdir -p "$1"
  printf '[riders]\nactive = "%s"\n\n[[riders.rider]]\nname = "%s"\nweight_kg = %s\nheight_cm = %s\n' \
    "$2" "$2" "$3" "$4" >"$1/ocw.toml"
}
BEA=("Bea Climber" 61.0 170.0
  --cmd "character --body b --shape slim --skin 2 --hair ponytail --hair-colour #6b4426"
  --cmd "kit.design --pattern chevrons --jersey #1e88e5 --second #fdd835 --number 27")
CARL=("Carl Flat" 84.0 186.0
  --cmd "character --body a --skin 6 --hair short-textured --hair-colour #15110f"
  --cmd "kit.design --pattern sash --jersey #43a047 --second #f2f2ee --number 4")
DANA=("Dana Descender-Hill" 70.0 164.0
  --cmd "character --body b-curvy --skin 4 --hair long --hair-colour #b3482a"
  --cmd "kit.design --pattern stripes --jersey #f2f2ee --second #e53935 --number 118")

WANT=" $* "
shot() { # NAME WxH RIDER... -- TRIAL
  local name=$1 size=$2 rider=() ; shift 2
  while [ "$1" != -- ]; do rider+=("$1"); shift; done; shift
  [ "$WANT" = "  " ] || [[ "$WANT" == *" $name "* ]] || return 0
  rider_file "$CONFIG/$name" "${rider[@]:0:3}"
  OCW_CONFIG_DIR="$CONFIG/$name" .claude/skills/run-ocw/drive.sh shot-wayland "$OUT/$name.jpg" "${OCW_SHOTS_DELAY:-32}" -- \
    --window "$size" --virtual --power 180 "${rider[@]:3}" --cmd "workshop.trial $* --after 15"
  grep -h "trial: the\|error:" "$OUT/$name.log" | sed "s/^/$name: /" || true
}
WIDE=1280x720 PHONE=390x844 BROWSER=390x664
shot jersey-wide $WIDE "${BEA[@]}" -- jersey
shot jersey-wide-try $WIDE "${CARL[@]}" -- jersey --try jersey.aero.upper
shot jersey-wide-try-scrolled $WIDE "${CARL[@]}" -- jersey --try jersey.aero.upper --scroll 400
shot jersey-wide-more $WIDE "${BEA[@]}" -- jersey --more --scroll 400
shot jersey-phone $PHONE "${BEA[@]}" -- jersey
shot jersey-phone-scrolled $PHONE "${BEA[@]}" -- jersey --scroll 400
shot jersey-phone-try $PHONE "${CARL[@]}" -- jersey --try jersey.skinsuit.top
shot jersey-phone-browser $BROWSER "${DANA[@]}" -- jersey
shot jersey-phone-browser-end $BROWSER "${DANA[@]}" -- jersey --scroll 400
shot hair-wide $WIDE "${DANA[@]}" -- hair
shot hair-wide-more $WIDE "${CARL[@]}" -- hair --more --scroll 400
shot hair-phone $PHONE "${DANA[@]}" -- hair
shot hair-phone-more $PHONE "${BEA[@]}" -- hair --more --scroll 400
shot hair-phone-sheet $PHONE "${CARL[@]}" -- hair --sheet 3
shot hair-phone-browser $BROWSER "${BEA[@]}" -- hair
