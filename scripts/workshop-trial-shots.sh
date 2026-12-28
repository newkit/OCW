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

BEA=(--cmd "riders.add \"Bea Climber\" --height 170 --weight 61"
  --cmd "character --body b --shape slim --skin 2 --hair ponytail --hair-colour #6b4426"
  --cmd "kit.design --pattern chevrons --jersey #1e88e5 --second #fdd835 --number 27")
CARL=(--cmd "riders.add \"Carl Flat\" --height 186 --weight 84"
  --cmd "character --body a --skin 6 --hair short-textured --hair-colour #15110f"
  --cmd "kit.design --pattern sash --jersey #43a047 --second #f2f2ee --number 4")
DANA=(--cmd "riders.add \"Dana Descender\" --height 164 --weight 70"
  --cmd "character --body b-curvy --skin 4 --hair long --hair-colour #b3482a"
  --cmd "kit.design --pattern stripes --jersey #f2f2ee --second #e53935 --number 118")

WANT=" $* "
shot() { # NAME WxH RIDER... -- TRIAL
  local name=$1 size=$2 rider=() ; shift 2
  while [ "$1" != -- ]; do rider+=("$1"); shift; done; shift
  [ "$WANT" = "  " ] || [[ "$WANT" == *" $name "* ]] || return 0
  .claude/skills/run-ocw/drive.sh shot-wayland "$OUT/$name.jpg" "${OCW_SHOTS_DELAY:-32}" -- \
    --window "$size" --virtual --power 180 "${rider[@]}" --cmd "workshop.trial $* --after 15"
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
shot hair-wide $WIDE "${DANA[@]}" -- hair
shot hair-wide-more $WIDE "${CARL[@]}" -- hair --more --scroll 400
shot hair-phone $PHONE "${DANA[@]}" -- hair
shot hair-phone-more $PHONE "${BEA[@]}" -- hair --more --scroll 400
shot hair-phone-sheet $PHONE "${CARL[@]}" -- hair --sheet 3
shot hair-phone-browser $BROWSER "${BEA[@]}" -- hair
