#!/usr/bin/env bash
# The Black Forest north extended to Karlsruhe (spec 4.7.3, one grid build in
# UTM 32N, 4.7.4): box 48.45-49.30 N, 7.85-8.90 E, Baden-Württemberg only,
# from the data of `scripts/fetch-pilot.sh blackforest`. A TEST BUILD: never
# published or deployed by this script. Run on a build machine:
#
#   scripts/remote.sh marge run scripts/build-karlsruhe.sh forest|trial|full
#
# forest  one attempt to fetch the forest cells of the box into
#         OUT/forest (the data folder's own forest/ is only read);
# trial   `package` of the north half only, to measure time and peak memory
#         (OCW_TRIAL_BOX=S,W,N,E and OCW_TRIAL_NAME=NAME for a smaller piece);
# full    the whole box: package, the six routes of Q3, calibration with
#         forest, tunnels, vegetation, the checks and the grid files.
# pieces  the whole box 48.41-49.34 N, 7.81-8.94 E as a 3 x 3 grid of
#         separate packages, one after the other, each with the steps of
#         `full` but no routes or grid files (see pieces_grid; resumes).
#
# The package step of today's builder already writes the road condition, the
# height solve's junctions (W2b, W2c), the smoothed terrain and the street
# lamps, so of the J9 post steps (scripts/j9-build.sh) only `tunnels` and
# `vegetation` run here: `junctions --legacy` would overwrite the solve.
# The LGL LoD2 models in lod2/ are not imported.
#
# Environment: DATA   the sources (default ~/src/OCW/data/blackforest, read only)
#              OUT    the output folder (default DATA/karlsruhe-k1)
#              OCW_BOX=S,W,N,E  build only this part of the box with `full`
#              OCW_CAP_GB   memory cap of every builder step (default 16)
#              OCW_NEED_GB  free memory to wait for before a step (default the cap)
#              OCW_WAIT_S   give up waiting after this long (default 6 h, exit 4)
# Every builder step runs in its own memory-capped scope with a raised OOM
# score (scripts/capped.sh), so an overrun kills only this build. Times and
# peaks go to OUT/measure.log, one log per step to OUT/<step>.log.
set -euo pipefail
cd "$(dirname "$0")/.."
DATA=${DATA:-$HOME/src/OCW/data/blackforest}
OUT=${OUT:-$DATA/karlsruhe-k1}
CAP=${OCW_CAP_GB:-16}
NEED=${OCW_NEED_GB:-$CAP}
WAIT=${OCW_WAIT_S:-21600}
BOX=${OCW_BOX:-48.45,7.85,49.30,8.90}
NORTH_HALF=48.875,7.85,49.30,8.90
mkdir -p "$OUT"
cargo build -q --release -p world-builder
WB=$PWD/target/release/world-builder
PBF=()
for r in freiburg karlsruhe stuttgart; do PBF+=(--pbf "$DATA/$r-regbez.osm.pbf"); done
SRC=("${PBF[@]}")
for r in freiburg karlsruhe stuttgart; do SRC+=(--poly "$DATA/$r-regbez.poly"); done
for t in N47E007 N47E008 N48E007 N48E008 N49E007 N49E008; do SRC+=(--hgt "$DATA/$t.hgt"); done
SRC+=(--dem "$DATA/dgm1")

wait_mem() {
  local start=$SECONDS avail
  while :; do
    avail=$(awk '/^MemAvailable/ {print int($2 / 1048576)}' /proc/meminfo)
    [ "$avail" -ge "$NEED" ] && break
    if [ $((SECONDS - start)) -ge "$WAIT" ]; then
      echo "gave up: $avail GB free after $WAIT s, need $NEED GB" | tee -a "$OUT/steps.txt"
      exit 4
    fi
    sleep 60
  done
  echo "$(date +%T) $avail GB free (waited $((SECONDS - start)) s)"
}
# step NAME CMD... : waits for memory, runs capped and measured; returns the
# command's exit code.
step() {
  local name=$1 rc=0; shift
  wait_mem
  echo "== $name (cap $CAP GB)"
  nice -n 10 scripts/capped.sh --max "${CAP}G" --name "ka-$name" -- \
    scripts/measure.py --label "$name" --out "$OUT/measure.log" -- "$@" >"$OUT/$name.log" 2>&1 || rc=$?
  echo "$(date +%T) $name: exit $rc; $(grep "^measure: $name:" "$OUT/$name.log" | tail -1)" | tee -a "$OUT/steps.txt"
  [ $rc -eq 0 ] || tail -n 15 "$OUT/$name.log"
  return $rc
}
PKG_NAME="Black Forest (north, Karlsruhe)"
PKG_ID=europe/germany/black-forest-karlsruhe
package() { # NAME BBOX OUTFILE
  step "$1" "$WB" --invariants report package "${SRC[@]}" \
    --dem-attribution lgl-dgm1 --dem-attribution srtm --bbox "$2" --projection utm \
    --name "$PKG_NAME" --id "$PKG_ID" \
    --profile "$OUT/$1.profile.json" --out "$3"
}

# The 3 x 3 grid of the whole box 48.41-49.34 N, 7.81-8.94 E (rows a-c from
# the south, columns 1-3 from the west): 0.31 x 0.3767 deg, about 34.5 x
# 27.6 km (950 km2; sized from the measured peaks: 418 tiles 8.4 GB, 924
# tiles 12.2 GB, about 5.3 GB + 7.4 GB per 1,000 tiles). Borders are
# shared lines of latitude / longitude: in UTM they cross the 1 km tiles
# (grid convergence), so the tiles along a border are in both pieces.
pieces_grid() {
  local lats=(48.41 48.72 49.03 49.34) lons=(7.81 8.1867 8.5633 8.94) rows=(a b c) r c
  for r in 0 1 2; do
    for c in 0 1 2; do
      echo "${rows[$r]}$((c + 1)) ${lats[$r]},${lons[$c]},${lats[$((r + 1))]},${lons[$((c + 1))]}"
    done
  done
}

# full_build: BOX into OUT/PKG_FILE, then the post steps and the checks.
# ROUTES=0 leaves out the six Karlsruhe routes, GRID=0 the grid files.
full_build() {
  local pkg=$OUT/${PKG_FILE:-blackforest-karlsruhe.ocwpkg} forest
  package package "$BOX" "$pkg" || { [ -s "$pkg" ] || return 1; }
  grep -E " tiles \(|quality level|^surface solve" "$OUT/package.log" || true
  if [ "${ROUTES:-1}" = 1 ]; then
    # The six routes of spec 4.7.3 Q3 (a), as package routes.
    route() { # key name from to
      step "route-$1" "$WB" route --world "$pkg" --name "$2" --from "$3" --to "$4" || true
    }
    route 1 "Karlsruhe - Bad Herrenalb" 49.0128,8.4044 48.7975,8.4405
    route 2 "Bad Herrenalb - Dobel" 48.7975,8.4405 48.7925,8.4965
    route 3 "Durlach - Turmberg" 48.9995,8.4725 48.9985,8.4850
    route 4 "Rheinhafen - Leopoldshafen" 49.0120,8.3250 49.1060,8.3990
    route 5 "Untergrombach - Michaelsberg" 49.0865,8.5545 49.0920,8.5690
    route 6 "Bad Wildbad - Kaltenbronn" 48.7510,8.5505 48.7065,8.4355
  fi
  forest=$DATA/forest
  [ -f "$OUT/forest/index.json" ] && forest=$OUT/forest
  step calibrate "$WB" calibrate --world "$pkg" --imagery "$DATA/imagery" "${PBF[@]}" \
    --season-cells 50 --forest "$forest" || true
  # Exit 2: a bored stretch still stands out of the terrain.
  step tunnels "$WB" tunnels --world "$pkg" --in-place "${PBF[@]}" || true
  step vegetation "$WB" vegetation --world "$pkg" "${PBF[@]}" --crops "$DATA/crops" || true
  step routes "$WB" routes --world "$pkg" || true
  step plants-check "$WB" plants-check --world "$pkg" --list 10 || true
  step buildings-check "$WB" buildings-check --world "$pkg" || true
  step check "$WB" check --world "$pkg" || true
  step verify "$WB" verify "$pkg" --allow-unsigned || true
  if [ "${GRID:-1}" = 1 ]; then
    rm -rf "$OUT/grid"
    step grid "$WB" grid --world "$pkg" --out "$OUT/grid" --version karlsruhe-k1 || true
    du -sh "$OUT/grid" 2>/dev/null || true
  fi
  ls -l "$OUT"
  sha256sum "$pkg"
}

case ${1:?usage: build-karlsruhe.sh forest|trial|full|pieces} in
  forest)
    # fetch-forest.sh writes below data/blackforest of this checkout: give it
    # a folder of its own, with the packages linked (read only).
    mkdir -p data/blackforest
    for p in blackforest blackforest-middle blackforest-north; do
      ln -sf "$DATA/$p.ocwpkg" "data/blackforest/$p.ocwpkg"
    done
    cp "$DATA/SOURCES.md" data/blackforest/SOURCES.md
    rm -rf data/blackforest/forest
    cp -r "$DATA/forest" data/blackforest/forest
    rc=0
    timeout 1800 scripts/fetch-forest.sh blackforest --box 48.41,7.81,49.34,8.94 >"$OUT/forest-fetch.log" 2>&1 || rc=$?
    if [ $rc -eq 0 ]; then
      rm -rf "$OUT/forest"
      cp -r data/blackforest/forest "$OUT/forest"
      cp data/blackforest/SOURCES.md "$OUT/SOURCES.md"
      echo "forest: fetched for the whole box" | tee -a "$OUT/steps.txt"
    else
      echo "forest: fetch failed (exit $rc), the build uses the old cells only" | tee -a "$OUT/steps.txt"
      tail -n 6 "$OUT/forest-fetch.log"
    fi
    ;;
  trial)
    name=${OCW_TRIAL_NAME:-trial-north}
    package "$name" "${OCW_TRIAL_BOX:-$NORTH_HALF}" "$OUT/$name.ocwpkg"
    grep -E " tiles \(|quality level|^surface solve" "$OUT/$name.log" || true
    ls -l "$OUT/$name".ocwpkg*
    ;;
  full)
    full_build
    ;;
  pieces)
    # The box as a grid of separate packages ("pieces"), built one after the
    # other, each in PDIR/<piece>/ (OCW_PIECES_DIR, default DATA/pieces) as
    # <piece>.ocwpkg; a piece whose package and verify.log exist is skipped,
    # so a stopped run resumes. Pieces are "NAME S,W,N,E" lines of
    # OCW_PIECES_FILE (default: the 3 x 3 grid of pieces_grid); OCW_PIECES
    # ="a1 b2" builds only these. No routes and no grid files per piece.
    PDIR=${OCW_PIECES_DIR:-$DATA/pieces}
    mkdir -p "$PDIR"
    if [ -n "${OCW_PIECES_FILE:-}" ]; then list=$(cat "$OCW_PIECES_FILE"); else list=$(pieces_grid); fi
    echo "$list" >"$PDIR/pieces.txt"
    while read -r pname pbox; do
      [ -n "$pname" ] || continue
      case $pname in \#*) continue ;; esac
      if [ -n "${OCW_PIECES:-}" ] && [[ " $OCW_PIECES " != *" $pname "* ]]; then continue; fi
      if [ -s "$PDIR/$pname/$pname.ocwpkg" ] && [ -s "$PDIR/$pname/verify.log" ]; then
        echo "== piece $pname: built before, skipped" | tee -a "$PDIR/pieces.log"
        continue
      fi
      echo "== piece $pname $pbox: start $(date '+%F %T')" | tee -a "$PDIR/pieces.log"
      rc=0
      (
        OUT=$PDIR/$pname BOX=$pbox PKG_FILE=$pname.ocwpkg ROUTES=0 GRID=0
        PKG_NAME="Black Forest north, piece $pname"
        PKG_ID=europe/germany/black-forest-north-$pname
        mkdir -p "$OUT"
        rm -f "$OUT/steps.txt" "$OUT/measure.log"
        full_build
      ) || rc=$?
      echo "== piece $pname: exit $rc, end $(date '+%F %T')" | tee -a "$PDIR/pieces.log"
    done <<<"$list"
    exit 0
    ;;
  *) echo "unknown stage $1" >&2; exit 2 ;;
esac
cat "$OUT/steps.txt"
