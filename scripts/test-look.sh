#!/usr/bin/env bash
# The look-regression suite on two trees (spec 11.4 *Look suite*, realism
# plan T3): renders the fixed shot list (scripts/look-shots.toml) of BASE and
# of HEAD on one GPU build machine, compares them there
# (scripts/look_diff.py) and copies the result to deb's
# test-output/look/RUN/ (diff/SHOT/{base,head,heat,joined}.jpg and the
# SHOT.json, diff/summary.json, the two runs' logs, ride videos and their
# flash checks; the lossless PNGs stay on the machine) with a row in
# test-output/index.md. Run from deb (`make test-look BASE=REF HEAD=REF`).
#
#   scripts/test-look.sh [--base REF] [--head REF] [--machine M] [--only GLOB,...]
#                        [--x11] [--no-video] [--label TEXT] [--shots FILE]
#
# BASE defaults to main, HEAD to HEAD (this checkout's commit). Both trees
# are checked out as detached worktrees in $OCW_LOOK_TREES (default
# ~/tmp/look-trees/SHA12/OCW, with their LFS files) and rendered in the
# machine's checkout OCW-look-SHA12 (release build, so a tree rendered
# again starts warm); the suite's own scripts (look_suite.py, look_diff.py,
# look-shots.toml, render_scenes.py, render-scenes.sh, flash_detect.py,
# drive.sh)
# come from this checkout for both, so both sides render the same shots
# the same way. The machine is scripts/pick-machine.sh --long
# --no-slow-link (a GPU machine whose pictures can come back), both sides
# on the same one, one after the other in one remote run (one build slot:
# the BASE checkout is synced first, the HEAD run renders it, then its own
# tree, then compares). --x11 renders on lavapipe (X11)
# instead of the GPU (Wayland). BASE = HEAD renders the same tree twice:
# that is how the noise threshold of look-shots.toml is measured. --shots
# takes another shot list of the same format (scripts/bridge-shots.toml).
#
# Exit: 0 every shot under the noise threshold and no new flashes, 1 a
# change (see the summary), 2 an error.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
BASE=main HEADREF=HEAD MACHINE="" LABEL="" PASS=() SHOTS=scripts/look-shots.toml
while [ $# -gt 0 ]; do
  case $1 in
    --base) BASE=${2:?}; shift 2 ;;
    --head) HEADREF=${2:?}; shift 2 ;;
    --machine) MACHINE=${2:?}; shift 2 ;;
    --only) PASS+=(--only "${2:?}"); shift 2 ;;
    --x11) PASS+=(--x11); shift ;;
    --no-video) PASS+=(--no-video); shift ;;
    --shots) SHOTS=${2:?}; [ -f "$SHOTS" ] || { echo "test-look.sh: no $SHOTS" >&2; exit 2; }; shift 2 ;;
    --label) LABEL=${2:?}; shift 2 ;;
    -h|--help) sed -n '2,30p' "$0"; exit 0 ;;
    *) echo "test-look.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done
base_sha=$(git rev-parse --verify "$BASE^{commit}") || exit 2
head_sha=$(git rev-parse --verify "$HEADREF^{commit}") || exit 2
RUN=${OCW_LOOK_RUN:-$(date +%Y-%m-%d-%H%M%S)-${base_sha:0:7}-${head_sha:0:7}}
OUT=test-output/look/$RUN
LABEL=${LABEL:-look $BASE (${base_sha:0:9}) vs $HEADREF (${head_sha:0:9})}
MACHINE=${MACHINE:-$(scripts/pick-machine.sh --long --no-slow-link)}
TREES=${OCW_LOOK_TREES:-$HOME/tmp/look-trees}
SUITE=(scripts/look_suite.py scripts/look_diff.py "$SHOTS" scripts/render_scenes.py
       scripts/render-scenes.sh scripts/flash_detect.py .claude/skills/run-ocw/drive.sh)
echo "look suite: $LABEL on $MACHINE, run $RUN"

# A detached worktree of SHA with its LFS files and this checkout's suite.
tree() {
  local sha=$1 wt=$TREES/${1:0:12}/OCW
  if [ ! -d "$wt" ]; then
    mkdir -p "$(dirname "$wt")"
    git worktree add -q --detach "$wt" "$sha" >&2
  fi
  (cd "$wt" && git lfs pull >&2)
  [ "$(head -c 4 "$wt/artwork/3dmodels/riders/rider-body.glb" 2>/dev/null)" = glTF ] || {
    echo "test-look.sh: $wt has no LFS model files (git lfs pull failed)" >&2; exit 2; }
  for f in "${SUITE[@]}"; do cp "$ROOT/$f" "$wt/$f"; done
  echo "$wt"
}
# remote.sh for the tree of SHA (its checkout OCW-look-SHA12 on the machine).
rem() {
  local sha=$1; shift
  OCW_REMOTE_TREE=$TREES/${sha:0:12}/OCW OCW_REMOTE_CHECKOUT=look-${sha:0:12} "$ROOT/scripts/remote.sh" "$MACHINE" "$@"
}

tree "$base_sha" >/dev/null
tree "$head_sha" >/dev/null
base_co=$(rem "$base_sha" checkout)
head_co=$(rem "$head_sha" checkout)
echo "== base: $BASE (${base_sha:0:9}) in $base_co; head: $HEADREF (${head_sha:0:9}) in $head_co"
rem "$base_sha" sync
q() { printf '%q' "$1"; }
# The earth's version both trees ride (OCW_LOOK_EARTH; default: today's).
EARTH=${OCW_LOOK_EARTH:-$(curl -fsS --max-time 30 https://ocw-files.newk.it/worlds/earth/latest | tr -d '[:space:]')}
[[ $EARTH =~ ^[0-9.]+$ ]] || { echo "test-look.sh: no earth version ('$EARTH')" >&2; exit 2; }
echo "== the earth: version $EARTH"
render="OCW_LOOK_EARTH=$EARTH python3 scripts/look_suite.py --shots $SHOTS render ${PASS[*]}"
# One run, one slot: BASE in its checkout, HEAD in this one, the diff.
remote_cmd="(cd $base_co && OCW_BUILD_ID=$base_sha OCW_LOOK_REF=$(q "$BASE") OCW_LOOK_MACHINE=$MACHINE $render --out $OUT/base); b=\$?; \
OCW_LOOK_REF=$(q "$HEADREF") OCW_LOOK_MACHINE=$MACHINE $render --out $OUT/head; h=\$?; \
python3 scripts/look_diff.py compare $base_co/$OUT/base $OUT/head --out $OUT/diff --shots $SHOTS --label $(q "$LABEL"); d=\$?; \
echo \"look renders: base exit \$b, head exit \$h, diff exit \$d\"; [ \$b = 0 ] && [ \$h = 0 ] || exit 2; exit \$d"
rc=0
OCW_REMOTE_CLASS=long OCW_REMOTE_LABEL="look suite: $BASE vs $HEADREF" rem "$head_sha" run "$remote_cmd" || rc=$?
echo "== fetching into $OUT"
mkdir -p "$ROOT/$OUT"
rem "$base_sha" fetch "$OUT/base" "$ROOT/$OUT" --exclude '*.png' --exclude 'warm' || true
rem "$head_sha" fetch "$OUT/head" "$ROOT/$OUT" --exclude '*.png' --exclude 'warm' || true
rem "$head_sha" fetch "$OUT/diff" "$ROOT/$OUT" || true
if [ -f "$OUT/diff/summary.json" ]; then
  python3 scripts/look_diff.py index-line "$OUT/diff/summary.json" --index test-output/index.md
  echo "look suite: $OUT/diff/summary.json (exit $rc)"
else
  echo "test-look.sh: no summary came back (exit $rc)" >&2
  rc=2
fi
exit "$rc"
