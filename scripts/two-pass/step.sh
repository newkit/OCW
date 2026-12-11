#!/usr/bin/env bash
# One step of a two-pass world build (spec 4.7.3 Q7 (C)) on a build
# machine, started by the driver on deb (scripts/two-pass-build.sh) through
# `scripts/remote.sh MACHINE run`:
#
#   scripts/two-pass/step.sh CONF roads          pass 1: the solved roads file
#   scripts/two-pass/step.sh CONF piece NAME     pass 2: one piece and its post steps
#   scripts/two-pass/step.sh CONF grid           pass 3: the grid of all pieces
#   scripts/two-pass/step.sh CONF seams          the seam tool along every border
#
# Outputs in OUT (default ~/ocw-two-pass/NAME): NAME.ocwroads, roads/,
# pieces/P.ocwpkg with pieces/P/ (one log per step, measure.log, state:
# "STEP EXIT" lines, done when all steps ran), grid/, grid.log, seams/.
# Resumable: a step whose state line says it ran is skipped (a failed
# package step is run again). Every builder step runs memory-capped
# (scripts/capped.sh) and measured (scripts/measure.py), after waiting for
# its cap's worth of free memory. A TEST BUILD: nothing is published,
# deployed or installed.
#
# Environment: OCW_TP_DATA  the sources' folder (default ~/DATA_REL of the config)
#              OCW_TP_OUT   the output folder (default ~/ocw-two-pass/NAME)
#              OCW_WAIT_S   give up waiting for memory after this long (default 3 h, exit 4)
set -euo pipefail
cd "$(dirname "$0")/../.."
CONF=${1:?usage: step.sh CONF roads|piece NAME|grid|seams}
ACTION=${2:?usage: step.sh CONF roads|piece NAME|grid|seams}
# shellcheck source=/dev/null
. "$CONF"
DATA=${OCW_TP_DATA:-$HOME/$DATA_REL}
OUT=${OCW_TP_OUT:-$HOME/ocw-two-pass/$NAME}
WAIT=${OCW_WAIT_S:-10800}
ROADS=$OUT/$NAME.ocwroads
sources
mkdir -p "$OUT"

cargo build -q --release -p world-builder --bin world-builder --example seam
T=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
WB=$T/release/world-builder

wait_mem() { # GB
  local start=$SECONDS avail
  while :; do
    avail=$(awk '/^MemAvailable/ {print int($2 / 1048576)}' /proc/meminfo)
    [ "$avail" -ge "$1" ] && break
    if [ $((SECONDS - start)) -ge "$WAIT" ]; then
      echo "gave up: $avail GB free after $WAIT s, need $1 GB" >&2
      exit 4
    fi
    sleep 60
  done
  echo "$(date +%T) $avail GB free (waited $((SECONDS - start)) s)"
}
# step DIR NAME CAP CMD... : skipped when DIR/state has NAME; else waits for
# memory, runs capped and measured, records "NAME EXIT" in DIR/state.
step() {
  local dir=$1 name=$2 cap=$3 rc=0; shift 3
  if grep -q "^$name " "$dir/state" 2>/dev/null; then
    echo "== $name: done before ($(grep "^$name " "$dir/state" | tail -1))"
    return "$(grep "^$name " "$dir/state" | tail -1 | cut -d' ' -f2)"
  fi
  wait_mem "$cap"
  echo "== $name (cap $cap GB)"
  nice -n 10 scripts/capped.sh --max "${cap}G" --name "tp-$NAME-$(basename "$dir")-$name" -- \
    scripts/measure.py --label "$name" --out "$dir/measure.log" -- "$@" >"$dir/$name.log" 2>&1 || rc=$?
  echo "$name $rc" >>"$dir/state"
  echo "$(date +%T) $name: exit $rc; $(grep "^measure: $name:" "$dir/$name.log" | tail -1)"
  [ $rc -eq 0 ] || tail -n 15 "$dir/$name.log"
  return $rc
}

pieces() { python3 scripts/two-pass/plan.py "$CONF" pieces; }

case $ACTION in
  roads)
    D=$OUT/roads; mkdir -p "$D"
    [ -s "$ROADS" ] || sed -i '/^roads /d' "$D/state" 2>/dev/null || true
    step "$D" roads "$CAP_ROADS" "$WB" roads "${SRC[@]}" --bbox "$BOX" --projection utm \
      --name "$TITLE" --profile "$D/roads.profile.json" --out "$ROADS"
    grep -h "solved roads of the region\|road edges\|graph " "$D/roads.log" | tail -5 || true
    sha256sum "$ROADS" | cut -d' ' -f1 >"$ROADS.sha256"
    echo done >"$D/done"
    ;;
  piece)
    P=${3:?piece name}
    B=$(pieces | awk -v p="$P" '$1 == p {print $2}')
    [ -n "$B" ] || { echo "no piece $P in $CONF" >&2; exit 2; }
    [ -s "$ROADS" ] || { echo "$ROADS missing (pass 1 first)" >&2; exit 2; }
    D=$OUT/pieces/$P; mkdir -p "$D"
    pkg=$OUT/pieces/$P.ocwpkg
    echo "piece $P box $B on $(hostname -s)" >"$D/box"
    # A package step that failed, or whose package is gone, runs again (and
    # so do the post steps on its new package).
    if ! grep -q '^package 0$' "$D/state" 2>/dev/null || [ ! -s "$pkg" ]; then rm -f "$D/state" "$D/done"; fi
    step "$D" package "$CAP_PIECE" "$WB" --invariants report package "${SRC[@]}" "${ATTR[@]}" \
      --roads "$ROADS" --bbox "$B" --name "$TITLE" --id "$ID" \
      --profile "$D/package.profile.json" --out "$pkg" || exit 1
    grep -h " tiles (\|^piece:\|solved roads:" "$D/package.log" || true
    forest=()
    [ -f "$FOREST/index.json" ] && forest=(--forest "$FOREST")
    for s in $POST_STEPS; do
      case $s in
        calibrate) step "$D" calibrate "$CAP_PIECE" "$WB" calibrate --world "$pkg" --imagery "$IMAGERY" \
          "${PBF[@]}" --season-cells 50 "${forest[@]}" || true ;;
        # Exit 2: a bored stretch still stands out of the terrain.
        tunnels) step "$D" tunnels "$CAP_PIECE" "$WB" tunnels --world "$pkg" --in-place "${PBF[@]}" || true ;;
        vegetation) step "$D" vegetation "$CAP_PIECE" "$WB" vegetation --world "$pkg" "${PBF[@]}" \
          --crops "$CROPS" || true ;;
        plants-check) step "$D" plants-check "$CAP_PIECE" "$WB" plants-check --world "$pkg" --list 10 || true ;;
        buildings-check) step "$D" buildings-check "$CAP_PIECE" "$WB" buildings-check --world "$pkg" || true ;;
        check) step "$D" check "$CAP_PIECE" "$WB" check --world "$pkg" || true ;;
        verify) step "$D" verify "$CAP_PIECE" "$WB" verify "$pkg" --allow-unsigned || true ;;
        *) echo "unknown post step $s" >&2; exit 2 ;;
      esac
    done
    sha256sum "$pkg" | cut -d' ' -f1 >"$pkg.sha256"
    hostname -s >"$D/done"
    cat "$D/state"
    ;;
  grid)
    args=()
    while read -r p b; do
      [ -s "$OUT/pieces/$p.ocwpkg" ] || { echo "piece $p missing in $OUT/pieces" >&2; exit 2; }
      args+=(--piece "$OUT/pieces/$p.ocwpkg=$b")
    done < <(pieces)
    D=$OUT/grid-run; mkdir -p "$D"
    # Cut again unless the grid of these very pieces was cut before.
    sums=$(cat "$ROADS.sha256" "$OUT"/pieces/*.ocwpkg.sha256 2>/dev/null | sha256sum | cut -d' ' -f1)
    if [ -f "$D/done" ] && [ "$(cat "$D/done")" = "$sums" ]; then
      echo "== grid: done before for these pieces"
    else
      rm -f "$D/state" "$D/done"
      rm -rf "$OUT/grid"
      step "$D" grid "$CAP_PIECE" "$WB" grid --roads "$ROADS" --name "$TITLE" "${args[@]}" \
        --out "$OUT/grid" --version "$NAME"
      find "$OUT/grid" -type f | wc -l >"$D/files"
      du -sh "$OUT/grid" | cut -f1 >"$D/size"
      echo "$sums" >"$D/done"
      # Seams measured on other pieces are stale.
      rm -rf "$OUT/seams"
    fi
    grep -h "^piece \|owned by no piece\|pieces: zone\|: zone " "$D/grid.log" || true
    echo "grid: $(cat "$D/files") files, $(cat "$D/size")"
    ;;
  seams)
    S=$OUT/seams; mkdir -p "$S"
    : >"$S/summary.txt"
    while read -r a b spec; do
      f=$S/$a-$b.txt
      if [ ! -s "$f" ]; then
        scripts/capped.sh --max "${CAP_PIECE}G" --name "tp-$NAME-seam" -- \
          "$T/release/examples/seam" "$OUT/pieces/$a.ocwpkg" "$OUT/pieces/$b.ocwpkg" "$spec" >"$f.tmp" 2>&1 \
          && mv "$f.tmp" "$f" || { echo "seam $a $b failed" >&2; tail -5 "$f.tmp"; }
      fi
      { echo "## $a | $b ($spec)"; cat "$f" 2>/dev/null; echo; } >>"$S/summary.txt"
    done < <(python3 scripts/two-pass/plan.py "$CONF" borders)
    cat "$S/summary.txt"
    ;;
  *) echo "unknown action $ACTION" >&2; exit 2 ;;
esac
