#!/usr/bin/env bash
# One step of a two-pass world build (spec 4.7.3 Q7 (C)) on a build
# machine, started by the driver on deb (scripts/two-pass-build.sh) through
# `scripts/remote.sh MACHINE run`:
#
#   scripts/two-pass/step.sh CONF roads          pass 1: the solved roads file
#   scripts/two-pass/step.sh CONF piece NAME     pass 2: one piece and its post steps
#   scripts/two-pass/step.sh CONF grid           pass 3: the grid of all pieces
#   scripts/two-pass/step.sh CONF seams          the seam tool along every border
#   scripts/two-pass/step.sh CONF lod            the far view into the grid's version (LOD=1)
#   scripts/two-pass/step.sh CONF sign           the signed root, grid/latest (SIGN_KEY)
#   scripts/two-pass/step.sh CONF far            the far view alone, before the pieces
#                                                (publish-each mode): OUT/far, and the
#                                                version OCW_TP_VERSION made of it only
#
# Publish-each mode (the driver's PUBLISH_EACH=1, spec 4.7 *One build
# driver*): OCW_TP_PIECES="r0c0 r1c0 …" limits grid and seams to the pieces
# done so far (the seams to the borders with both sides done); such a
# partial version (also OCW_TP_PARTIAL=1: the far view's sign step) keeps its state in OUT/grid-runs/VERSION (the full one in
# OUT/grid-run) and gets the far view of OUT/far (hard links) instead of
# its own lod step.
#
# Outputs in OUT (default ~/ocw-two-pass/NAME): NAME.ocwroads, roads/,
# pieces/P.ocwpkg with pieces/P/ (one log per step, measure.log, state:
# "STEP EXIT" lines, done when all steps ran), site/grid/VERSION (grid/
# links to it; lod and sign write there too), grid-run/, seams/.
#
# What a config may set beyond the box, sources and caps (all optional):
#   CAP_PACKAGE / CAP_TUNNELS memory caps (GB) of the package step and of the
#                             tunnels step, default CAP_PIECE; the other
#                             steps (grid, checks, far view) keep CAP_PIECE,
#                             so a grid step never waits for a package's
#                             memory on a small machine (Black Forest north
#                             with the solved roads: package 27 - 28.5 GB,
#                             tunnels 19.8 GB)
#   ROADS_ARGS / PIECE_ARGS   arrays (set in sources()): more arguments of
#                             `roads` (e.g. --origin) and of every piece's
#                             `package` (e.g. --id); COVER_ARGS: of both
#                             (the tile cover must match: --land-tiles)
#   ROUTES=STEM               the GPX routes of routes/STEM/ onto every
#                             piece (`gpx-routes`, strict; ROUTES_FALLBACK=1
#                             adds a route that does not match by its ends;
#                             the route tools do not read the roads file)
#   routes_hook                a shell function run on every piece after the
#                             routes, the piece's package as $1, $WB set
#                             (more routes on the region's graph)
#   PATCHES="REGION STEM"     the world patches of scripts/world-patches.sh:
#                             the two-pass builder cannot apply patches yet
#                             (`package --roads` refuses --patch), so a
#                             region with patches stops here instead of
#                             building without them
#   PEAK=LAT,LON,M            `check --peak` on the piece holding it
#   LOD=1, FAR_DATA           the far view (default ~/src/OCW/data/far-sources)
#   SIGN_KEY                  the signing key of the root (path on the grid machine)
#   SAMPLES=N                 terrain samples per tile side of the roads pass
#                             and every piece (default: the builder's, 201 =
#                             the 5 m grid of spec 4.3; 101 = the former 10 m)
#   WATER_DETAIL=1            detailed beds and surfaces of small ponds and
#                             streams on every piece (`package
#                             --water-detail`, docs/testing/water-detail.md;
#                             needs the 5 m grid of the UTM worlds)
# Resumable: a step whose state line says it ran is skipped (a failed
# package step is run again). Every builder step runs memory-capped
# (scripts/capped.sh) and measured (scripts/measure.py), after waiting for
# its cap's worth of free memory. A TEST BUILD: nothing is published,
# deployed or installed.
#
# Environment: OCW_TP_DATA  the sources' folder (default ~/DATA_REL of the config)
#              OCW_TP_OUT   the output folder (default ~/ocw-two-pass/NAME)
#              OCW_TP_NAME  the run's name instead of the config's NAME
#              OCW_TP_SAMPLES  SAMPLES instead of the config's (a comparison build)
#              OCW_TP_WATER_DETAIL  1 or 0 instead of the config's WATER_DETAIL
#              OCW_ROAD_CLEARANCE_M  the terrain's depth under the roads (m, a
#                          trial; read by `world-builder package`)
#              OCW_WAIT_S   give up waiting for memory after this long (default 3 h, exit 4)
set -euo pipefail
cd "$(dirname "$0")/../.."
CONF=${1:?usage: step.sh CONF roads|piece NAME|grid|seams|lod|sign|far}
ACTION=${2:?usage: step.sh CONF roads|piece NAME|grid|seams|lod|sign|far}
# shellcheck source=/dev/null
. "$CONF"
NAME=${OCW_TP_NAME:-$NAME}
DATA=${OCW_TP_DATA:-$HOME/$DATA_REL}
OUT=${OCW_TP_OUT:-$HOME/ocw-two-pass/$NAME}
WAIT=${OCW_WAIT_S:-10800}
ROADS=$OUT/$NAME.ocwroads
ROADS_ARGS=() PIECE_ARGS=() COVER_ARGS=()
sources
SAMPLES=${OCW_TP_SAMPLES:-${SAMPLES:-}}
if [ -n "$SAMPLES" ]; then COVER_ARGS+=(--samples "$SAMPLES"); fi
# Detailed water of every piece (docs/testing/water-detail.md).
if [ "${OCW_TP_WATER_DETAIL:-${WATER_DETAIL:-0}}" = 1 ]; then PIECE_ARGS+=(--water-detail); fi
mkdir -p "$OUT"
# The grid's version: OCW_TP_VERSION, else the one of the first grid stage.
if [ -n "${OCW_TP_VERSION:-}" ]; then V=$OCW_TP_VERSION
elif [ -f "$OUT/version.txt" ]; then V=$(cat "$OUT/version.txt")
else V=$NAME-$(date +%Y%m%d)
fi
VD=$OUT/site/grid/$V
# The grid steps' state: the full version's in grid-run, a partial
# version's (OCW_TP_PIECES, or the far view alone) in grid-runs/VERSION.
PARTIAL=${OCW_TP_PARTIAL:-${OCW_TP_PIECES:+1}}
[ "$ACTION" = far ] && PARTIAL=1
if [ -n "$PARTIAL" ]; then GD=$OUT/grid-runs/$V; else GD=$OUT/grid-run; fi
# The pieces of this grid: all, or those of OCW_TP_PIECES.
grid_pieces() {
  if [ -n "${OCW_TP_PIECES:-}" ]; then
    pieces | awk -v want=" ${OCW_TP_PIECES} " 'index(want, " " $1 " ")'
  else
    pieces
  fi
}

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
# in_box "S,W,N,E" "LAT,LON[,…]": is the point inside the box?
in_box() {
  python3 -c 'import sys; s,w,n,e=map(float,sys.argv[1].split(",")); la,lo=map(float,sys.argv[2].split(",")[:2]); sys.exit(0 if s<=la<n and w<=lo<e else 1)' "$1" "$2"
}

case $ACTION in
  roads)
    D=$OUT/roads; mkdir -p "$D"
    if [ -n "${PATCHES:-}" ]; then
      . scripts/world-patches.sh
      # shellcheck disable=SC2086
      world_patches ${PATCHES% *} "$DATA" ${PATCHES#* }
      if [ ${#PATCH_ARGS[@]} -gt 0 ]; then
        echo "world patches for $PATCHES: ${PATCH_ARGS[*]} – the two-pass build cannot apply them yet (package --roads refuses --patch); stopped" >&2
        exit 2
      fi
    fi
    [ -s "$ROADS" ] || sed -i '/^roads /d' "$D/state" 2>/dev/null || true
    step "$D" roads "$CAP_ROADS" "$WB" roads "${SRC[@]}" --bbox "$BOX" --projection utm \
      "${COVER_ARGS[@]}" "${ROADS_ARGS[@]}" \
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
    step "$D" package "${CAP_PACKAGE:-$CAP_PIECE}" "$WB" --invariants report package "${SRC[@]}" "${ATTR[@]}" \
      --roads "$ROADS" --bbox "$B" --name "$TITLE" ${ID:+--id "$ID"} "${COVER_ARGS[@]}" "${PIECE_ARGS[@]}" \
      --profile "$D/package.profile.json" --out "$pkg" || exit 1
    grep -h " tiles (\|^piece:\|solved roads:" "$D/package.log" || true
    # The region's routes (spec 2.7: GPX files in the repository) and the
    # config's routes_hook, on the piece: the route tools read packages, not
    # the roads file, and every piece carries the region's whole graph, so
    # each piece gets every route (the grid takes them from its first piece).
    if [ -n "${ROUTES:-}" ] && ! grep -q '^routes 0$' "$D/state" 2>/dev/null; then
      sed -i '/^routes /d' "$D/state"
      rc=0
      "$WB" gpx-routes --world "$pkg" --dir "routes/$ROUTES" >"$D/routes.log" 2>&1 || rc=$?
      if [ $rc -ne 0 ] && [ "${ROUTES_FALLBACK:-0}" = 1 ]; then
        echo "warning: ROUTES_FALLBACK: the strict match failed; the routes one by one" | tee -a "$D/routes.log" >&2
        rc=0
        for g in "routes/$ROUTES"/*.gpx; do
          if ! "$WB" gpx --world "$pkg" --gpx "$g" >>"$D/routes.log" 2>&1; then
            echo "warning: ROUTES_FALLBACK: $g does not match the roads; added by its start, end and name only" | tee -a "$D/routes.log" >&2
            "$WB" route --world "$pkg" --gpx "$g" >>"$D/routes.log" 2>&1 || rc=$?
          fi
        done
      fi
      echo "routes $rc" >>"$D/state"
      echo "$(date +%T) routes of routes/$ROUTES: exit $rc"
      [ $rc -eq 0 ] || { tail -n 15 "$D/routes.log"; exit 1; }
    fi
    if declare -F routes_hook >/dev/null && ! grep -q '^hook 0$' "$D/state" 2>/dev/null; then
      sed -i '/^hook /d' "$D/state"
      rc=0
      routes_hook "$pkg" >"$D/hook.log" 2>&1 || rc=$?
      echo "hook $rc" >>"$D/state"
      echo "$(date +%T) routes_hook: exit $rc"
      [ $rc -eq 0 ] || { tail -n 15 "$D/hook.log"; exit 1; }
    fi
    if [ -n "${ROUTES:-}" ] || declare -F routes_hook >/dev/null; then
      "$WB" routes --world "$pkg" >"$D/routes.txt" 2>&1 || true
      tail -8 "$D/routes.txt"
    fi
    forest=() crops=() peak=()
    [ -f "${FOREST:-}/index.json" ] && forest=(--forest "$FOREST")
    [ -f "${CROPS:-}/index.json" ] && crops=(--crops "$CROPS")
    [ -n "${PEAK:-}" ] && in_box "$B" "$PEAK" && peak=(--peak "$PEAK")
    for s in $POST_STEPS; do
      case $s in
        # The region's calibration where there is imagery, else the forest
        # alone (as the package build scripts do).
        calibrate)
          if [ -d "${IMAGERY:-}" ]; then
            step "$D" calibrate "$CAP_PIECE" "$WB" calibrate --world "$pkg" --imagery "$IMAGERY" \
              "${PBF[@]}" --season-cells 50 "${forest[@]}" || true
          elif [ ${#forest[@]} -gt 0 ]; then
            step "$D" forest "$CAP_PIECE" "$WB" forest --world "$pkg" "${forest[@]}" || true
          fi ;;
        # Exit 2: a bored stretch still stands out of the terrain.
        tunnels) step "$D" tunnels "${CAP_TUNNELS:-$CAP_PIECE}" "$WB" tunnels --world "$pkg" --in-place "${PBF[@]}" || true ;;
        vegetation) step "$D" vegetation "$CAP_PIECE" "$WB" vegetation --world "$pkg" "${PBF[@]}" \
          "${crops[@]}" || true ;;
        plants-check) step "$D" plants-check "$CAP_PIECE" "$WB" plants-check --world "$pkg" --list 10 || true ;;
        # No wall, railing or pillar on a road (decision 2026-12-20).
        walls-check) step "$D" walls-check "$CAP_PIECE" "$WB" walls-check --world "$pkg" --list 10 || true ;;
        buildings-check) step "$D" buildings-check "$CAP_PIECE" "$WB" buildings-check --world "$pkg" || true ;;
        check) step "$D" check "$CAP_PIECE" "$WB" check --world "$pkg" "${peak[@]}" || true ;;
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
    done < <(grid_pieces)
    [ ${#args[@]} -gt 0 ] || { echo "no pieces for the grid (OCW_TP_PIECES='${OCW_TP_PIECES:-}')" >&2; exit 2; }
    D=$GD; mkdir -p "$D"
    # Cut again unless the grid of these very pieces was cut before.
    sums=$( (cat "$ROADS.sha256"; for p in $(grid_pieces | cut -d' ' -f1); do cat "$OUT/pieces/$p.ocwpkg.sha256"; done) 2>/dev/null | sha256sum | cut -d' ' -f1)
    if [ -f "$D/done" ] && [ "$(cat "$D/done")" = "$sums" ]; then
      echo "== grid: done before for these pieces"
    else
      [ ! -e "$VD/root.json" ] || { echo "$VD is signed already: a new grid needs a new version (OCW_TP_VERSION)" >&2; exit 2; }
      rm -f "$D/state" "$D/done"
      rm -rf "$OUT/grid" "$VD"
      [ -n "$PARTIAL" ] || echo "$V" >"$OUT/version.txt"
      mkdir -p "$(dirname "$VD")"
      step "$D" grid "$CAP_PIECE" "$WB" grid --roads "$ROADS" --name "$TITLE" "${args[@]}" \
        --out "$VD" --version "$V"
      ln -sfn "site/grid/$V" "$OUT/grid"
      # No road on another road in what is streamed (spec 4.8.10 R3): the
      # cut grid joined as the apps join it, not only its pieces.
      for z in $(python3 -c 'import json,sys; print(*[z["zone"] for z in json.load(open(sys.argv[1]))["zones"]])' "$VD/grid.json"); do
        step "$D" "road-rules-$z" "$CAP_PIECE" "$WB" road-rules --world "$VD/grid.json#$z" --gate road.overlap --top 10
        # And no road gone where the smaller of two ways was cut back.
        step "$D" "holes-$z" "$CAP_PIECE" "$WB" holes --world "$VD/grid.json#$z" --opened --top 10
      done
      # A partial version shows the far view built before the pieces.
      if [ -n "$PARTIAL" ] && [ -f "$OUT/far/lod.json" ]; then
        cp -al "$OUT/far/lod" "$OUT/far/lod.json" "$VD/"
        echo "grid: the far view of $OUT/far linked in"
      fi
      find "$VD" -type f | wc -l >"$D/files"
      du -sh "$VD" | cut -f1 >"$D/size"
      echo "$sums" >"$D/done"
      # (Seams are kept per border with their pieces' checksums: see seams.)
    fi
    grep -h "^piece \|owned by no piece\|pieces: zone\|: zone " "$D/grid.log" || true
    echo "grid: version $V, $((${#args[@]} / 2)) piece(s), $(cat "$D/files") files, $(cat "$D/size")"
    # The largest graph block against the client's MAX_BLOCK_BYTES (64 MiB).
    find -L "$OUT/grid/blocks" -type f -printf '%s %p\n' 2>/dev/null | sort -n | tail -1 \
      | awk '{printf "grid: largest block %.2f MB of 67.11 MB (MAX_BLOCK_BYTES): %s\n", $1 / 1e6, ($1 <= 67108864 ? "ok" : "TOO LARGE")}'
    ;;
  lod)
    D=$GD
    [ -f "$D/done" ] && [ -f "$VD/grid.json" ] || { echo "no grid of version $V (stage grid first)" >&2; exit 2; }
    FAR=${FAR_DATA:-$HOME/src/OCW/data/far-sources}
    [ -d "$FAR/srtm" ] && [ -d "$FAR/worldcover" ] || { echo "$FAR/srtm and $FAR/worldcover needed" >&2; exit 2; }
    step "$D" lod "$CAP_PIECE" "$WB" --invariants report lod --world "$VD" --dem "$FAR/srtm" \
      --cover "$FAR/worldcover" --out "$VD" --version "$V" --threads 6
    echo "lod: $(find "$VD/lod" -type f 2>/dev/null | wc -l) far-view tiles in $VD"
    ;;
  sign)
    D=$GD; mkdir -p "$D"
    # A grid, or the far view alone (the first version of publish-each).
    [ -f "$VD/grid.json" ] || [ -f "$VD/lod.json" ] || { echo "no grid of version $V (stage grid first)" >&2; exit 2; }
    KEY=${SIGN_KEY/#\~/$HOME}
    [ -f "$KEY" ] || { echo "the signing key is not on this machine" >&2; exit 2; }
    if grep -q '^sign 0$' "$D/state" 2>/dev/null && [ -e "$VD/root.json" ]; then
      echo "== sign: done before"
    else
      sed -i '/^sign /d' "$D/state" 2>/dev/null || true
      step "$D" sign 4 "$WB" grid-root "$VD" --key "$KEY" --version "$V" --latest
    fi
    echo "sign: $VD, latest = $(cat "$OUT/site/grid/latest" 2>/dev/null || echo none)"
    if [ -f "$VD/grid.json" ]; then "$WB" grid-first-ride "$VD" 2>&1 | tail -5 || true; fi
    ;;
  far)
    # The far view of the whole region before any piece is built: SRTM +
    # WorldCover around a lattice over the pieces' area (plan.py around),
    # in OUT/far; then the version V made of it alone (hard links).
    FAR=${FAR_DATA:-$HOME/src/OCW/data/far-sources}
    [ -d "$FAR/srtm" ] && [ -d "$FAR/worldcover" ] || { echo "$FAR/srtm and $FAR/worldcover needed" >&2; exit 2; }
    F=$OUT/far; mkdir -p "$F"
    [ -f "$F/lod.json" ] || sed -i '/^far /d' "$F/state" 2>/dev/null || true
    around=()
    while read -r c; do around+=(--around "$c"); done < <(python3 scripts/two-pass/plan.py "$CONF" around)
    step "$F" far "$CAP_PIECE" "$WB" --invariants report lod --dem "$FAR/srtm" --cover "$FAR/worldcover" \
      ${UTM_ZONE:+--zone "${UTM_ZONE}N"} "${around[@]}" --out "$F" --version "$NAME-far" --threads 6
    echo "far: $(find "$F/lod" -type f 2>/dev/null | wc -l) far-view tiles from $((${#around[@]} / 2)) centres in $F"
    if [ ! -e "$VD/root.json" ]; then
      rm -rf "$VD"; mkdir -p "$VD"
      cp -al "$F/lod" "$F/lod.json" "$VD/"
      echo "far: version $V = the far view alone ($VD)"
    fi
    ;;
  seams)
    S=$OUT/seams; mkdir -p "$S"
    : >"$S/summary.txt"
    have=" $(grid_pieces | cut -d' ' -f1 | tr '\n' ' ') "
    while read -r a b spec; do
      # Only borders with both sides in this grid (publish-each: done).
      case $have in *" $a "*) ;; *) continue ;; esac
      case $have in *" $b "*) ;; *) continue ;; esac
      f=$S/$a-$b.txt
      # Measured before on the same two pieces: kept.
      sums="$(cat "$OUT/pieces/$a.ocwpkg.sha256" "$OUT/pieces/$b.ocwpkg.sha256" 2>/dev/null | tr '\n' ' ')"
      [ -s "$f" ] && [ "$(cat "$f.sums" 2>/dev/null)" = "$sums" ] || rm -f "$f"
      if [ ! -s "$f" ]; then
        scripts/capped.sh --max "${CAP_PIECE}G" --name "tp-$NAME-seam" -- \
          "$T/release/examples/seam" "$OUT/pieces/$a.ocwpkg" "$OUT/pieces/$b.ocwpkg" "$spec" >"$f.tmp" 2>&1 \
          && mv "$f.tmp" "$f" && echo "$sums" >"$f.sums" || { echo "seam $a $b failed" >&2; tail -5 "$f.tmp"; }
      fi
      { echo "## $a | $b ($spec)"; cat "$f" 2>/dev/null; echo; } >>"$S/summary.txt"
    done < <(python3 scripts/two-pass/plan.py "$CONF" borders)
    cat "$S/summary.txt"
    ;;
  *) echo "unknown action $ACTION" >&2; exit 2 ;;
esac
