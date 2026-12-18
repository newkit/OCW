#!/usr/bin/env bash
# The one-road rebuild of a block-local roads pass (spec 4.7.5 E1), measured
# on a build machine after the driver's roads stage (a TEST: nothing is
# published):
#
#   scripts/two-pass/road-rebuild-test.sh CONF RUN_NAME [WAY]
#
# In ~/ocw-two-pass/RUN_NAME-rebuild (the first build's roads file and its
# roads/blocks folder from ~/ocw-two-pass/RUN_NAME, copied there first):
#   1. the whole-region reference (`roads` without --block-km) and
#      `roads-compare` of the first build against it;
#   2. a rebuild with one road changed (`--test-road-change WAY`, 0: the
#      longest road wholly inside one block) against a copy of the first
#      build's contracts and block states: its dirty blocks, the files it
#      changed, `roads-compare` of the rebuild against the first build;
#   3. the block-by-block solve (`--block-mode local`, a fresh contracts
#      folder) with its stage profile (each block's time and peak memory)
#      and `roads-compare` against the reference (4.7.5 E1 Q3 (b)).
# The compares write the heights near the place where the first build
# differs most from the reference as CSV (profile-*.csv; PROFILE_AT=E,N
# picks the place) for a profile plot.
# Every builder step runs memory-capped and measured (wall time, peak RSS).
# Environment: OCW_TP_DATA as step.sh; MARGIN the block margin (m).
set -euo pipefail
cd "$(dirname "$0")/../.."
CONF=${1:?usage: road-rebuild-test.sh CONF RUN_NAME [WAY]}
RUN=${2:?run name}
WAY=${3:-0}
# shellcheck source=/dev/null
. "$CONF"
DATA=${OCW_TP_DATA:-$HOME/$DATA_REL}
FIRST=$HOME/ocw-two-pass/$RUN
OUT=$HOME/ocw-two-pass/$RUN-rebuild
ROADS_ARGS=() COVER_ARGS=()
sources
[ -s "$FIRST/$RUN.ocwroads" ] && [ -d "$FIRST/roads/blocks" ] || { echo "$FIRST: no first build" >&2; exit 2; }
mkdir -p "$OUT"
cargo build -q --release -p world-builder --bin world-builder
T=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
WB=$T/release/world-builder
run() { # NAME CMD...
  local name=$1; shift
  echo "== $name"
  nice -n 10 scripts/capped.sh --max "${CAP_ROADS}G" --name "rebuild-$RUN-$name" -- \
    scripts/measure.py --label "$name" --out "$OUT/measure.log" -- "$@" >"$OUT/$name.log" 2>&1
  grep "^measure: $name:" "$OUT/$name.log" | tail -1 || true
}
cp "$FIRST/$RUN.ocwroads" "$OUT/first.ocwroads"
rm -rf "$OUT/blocks"
cp -r "$FIRST/roads/blocks" "$OUT/blocks"
(cd "$OUT/blocks" && find . -type f | sort | xargs sha256sum) >"$OUT/blocks-before.sha256"
# 1. The whole-region reference and the first build against it.
[ -s "$OUT/reference.ocwroads" ] || run reference "$WB" roads "${SRC[@]}" --bbox "$BOX" --projection utm \
  "${COVER_ARGS[@]}" --name "$TITLE" --out "$OUT/reference.ocwroads"
AT=()
[ -n "${PROFILE_AT:-}" ] && AT=(--profile-at "$PROFILE_AT")
run compare-first "$WB" roads-compare --reference "$OUT/reference.ocwroads" --local "$OUT/first.ocwroads" \
  --json "$OUT/compare-first.json" --profile-csv "$OUT/profile-first.csv" "${AT[@]}"
if [ ${#AT[@]} -eq 0 ]; then
  AT=(--profile-at "$(python3 -c 'import json,sys; print(",".join(str(x) for x in json.load(open(sys.argv[1]))["worst_at_utm"]))' "$OUT/compare-first.json")")
fi
tail -n 12 "$OUT/compare-first.log"
# 2. The rebuild with one road changed.
run rebuild "$WB" roads "${SRC[@]}" --bbox "$BOX" --projection utm "${COVER_ARGS[@]}" \
  --block-km 8 --contracts "$OUT/blocks" --block-report "$OUT/rebuild.json" --test-road-change "$WAY" \
  --name "$TITLE" --out "$OUT/rebuilt.ocwroads"
grep -E "test hook|block-local|dirty:|contracts:|REBUILD" "$OUT/rebuild.log" || true
(cd "$OUT/blocks" && find . -type f | sort | xargs sha256sum) >"$OUT/blocks-after.sha256"
echo "== block files changed by the rebuild"
diff "$OUT/blocks-before.sha256" "$OUT/blocks-after.sha256" | grep '^[<>]' | awk '{print $1, $3}' || echo "(none)"
run compare-rebuild "$WB" roads-compare --reference "$OUT/first.ocwroads" --local "$OUT/rebuilt.ocwroads" \
  --json "$OUT/compare-rebuild.json"
tail -n 12 "$OUT/compare-rebuild.log"
# 3. Block by block, from nothing (a fresh contracts folder).
rm -rf "$OUT/local-blocks"
run local "$WB" roads "${SRC[@]}" --bbox "$BOX" --projection utm "${COVER_ARGS[@]}" \
  --block-km 8 --contracts "$OUT/local-blocks" --block-mode local ${MARGIN:+--block-margin "$MARGIN"} \
  --block-report "$OUT/local.json" --profile "$OUT/local.profile.json" \
  --name "$TITLE" --out "$OUT/local.ocwroads"
grep -E "block-local|REBUILD" "$OUT/local.log" || true
grep -E "surface solve block" "$OUT/local.log" | head -40 || true
run compare-local "$WB" roads-compare --reference "$OUT/reference.ocwroads" --local "$OUT/local.ocwroads" \
  --json "$OUT/compare-local.json" --profile-csv "$OUT/profile-local.csv" "${AT[@]}"
tail -n 12 "$OUT/compare-local.log"
sha256sum "$OUT/first.ocwroads" "$OUT/rebuilt.ocwroads" "$OUT/reference.ocwroads" "$OUT/local.ocwroads"
