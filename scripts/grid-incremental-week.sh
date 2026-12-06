#!/usr/bin/env bash
# The incremental world build measured on a week of daily OSM diffs of the
# Black Forest (spec 4.7.4 S-3d). Run on a build machine (marge):
#
#   scripts/remote.sh marge run scripts/grid-incremental-week.sh STEP
#
# STEP:
#   fetch          Geofabrik's daily diffs of the Regierungsbezirke Freiburg
#                  and Karlsruhe since the extracts of fetch-pilot.sh
#                  blackforest, and the day states d0 (the week's start) to
#                  d7 made from them (scripts/osm-apply-diffs.py, pyosmium in
#                  a venv of the data folder)
#   package N [OUT]  the Black Forest north in UTM 32N from day N's
#                  extracts (DGM1, forest, vegetation; no imagery
#                  calibration) into pkg/dN.ocwpkg (or pkg/OUT.ocwpkg)
#   base           day 0: package, grid version grid/d0 (all its files),
#                  pyramid, signed root
#   day N          day N's version grid/dN from grid/d(N-1): world-builder
#                  osm-changes (the day's diffs), the package, grid-update
#                  --verify (the dirty tiles cut, the rest kept, checked
#                  against a full cut), lod --update, grid-root, grid-compare;
#                  the numbers in report/dN*.json, the map report/dN.svg
#   packages       every day's package (and day 0's second build), two at a
#                  time (OCW_S3D_PARALLEL), each with its build time
#   week           the packages, base, the days 1 to DAYS, the table
#   determinism    day 0 built a second time (every tile, block and far-view
#                  tile byte for byte), and the last day's incremental
#                  version against a full one (grid and pyramid)
#   q11            the week cut again with the tiles' details only in the
#                  tile files (spec 4.7.4 Q11 (a)) into grid-q11/ and
#                  report-q11/ (the older cut stays in grid/), a first ride
#                  near a block corner of both, an older version updated
#   table          the week's numbers as a Markdown table (report/week.md)
#   shot N TILE    a desktop screenshot (drive.sh, X11) of a free ride on
#                  day N's signed version, started in the middle of TILE
#                  (e.g. 32N/442/5403, a tile the day rebuilt); archived in
#                  test-output/ like every drive.sh shot
#
# Data: $OCW_S3D_DATA (default ~/src/OCW/data/s3d; git-ignored, test builds
# only – never published, never copied to kiosks or the deploy server).
set -euo pipefail
cd "$(dirname "$0")/.."
D=${OCW_S3D_DATA:-$HOME/src/OCW/data/s3d}
BF=${OCW_BF_DATA:-$HOME/src/OCW/data/blackforest}
FAR=${OCW_FAR_DATA:-$HOME/src/OCW/data/far-sources}
GEOFABRIK=https://download.geofabrik.de/europe/germany/baden-wuerttemberg
# The week: the extracts of fetch-pilot.sh are at sequence 4956 (2026-11-12);
# d0 = 4972 (2026-11-28), d1 .. d7 = 4973 .. 4979 (2026-11-29 .. 12-05).
FIRST=${OCW_S3D_FIRST:-4957}
START=${OCW_S3D_START:-4972}
DAYS=${OCW_S3D_DAYS:-7}
# Part of the Black Forest north (Baden-Baden, Buehl, Buehlerhoehe, the
# B500 to Sand; about 17 x 18 km): a whole-north build takes 1.5 h since the
# junction and surface stages (4.8.10), too long for a week of builds.
BBOX=${OCW_S3D_BBOX:-48.64,8.10,48.80,8.33}
ORIGIN=47.92,7.96
mkdir -p "$D"
now() { echo "$EPOCHREALTIME"; }
since() { python3 -I -c "import sys; a, b = (float(x.replace(',', '.')) for x in sys.argv[1:3]); print(round(b - a, 2))" "$1" "$(now)"; }
build() {
  cargo build -q --release -p world-builder
  WB=$PWD/target/release/world-builder
}
seqpath() { printf '%03d/%03d/%03d' $(($1 / 1000000)) $(($1 / 1000 % 1000)) $(($1 % 1000)); }
fetch() {
  [ -x "$D/venv/bin/python" ] || { python3 -m venv "$D/venv" && "$D/venv/bin/pip" install -q osmium; }
  for r in freiburg karlsruhe; do
    mkdir -p "$D/diffs/$r"
    for s in $(seq "$FIRST" $((START + DAYS))); do
      for f in osc.gz state.txt; do
        [ -s "$D/diffs/$r/$s.$f" ] || curl -sfL -o "$D/diffs/$r/$s.$f" "$GEOFABRIK/$r-regbez/updates/$(seqpath "$s").$f"
      done
    done
    mkdir -p "$D/pbf"
    base=()
    for s in $(seq "$FIRST" "$START"); do base+=("$D/diffs/$r/$s.osc.gz"); done
    "$D/venv/bin/python" -I scripts/osm-apply-diffs.py "$BF/$r-regbez.osm.pbf" "$D/pbf/$r-d0.osm.pbf" "${base[@]}"
    for i in $(seq 1 "$DAYS"); do
      "$D/venv/bin/python" -I scripts/osm-apply-diffs.py "$D/pbf/$r-d$((i - 1)).osm.pbf" "$D/pbf/$r-d$i.osm.pbf" \
        "$D/diffs/$r/$((START + i)).osc.gz"
    done
  done
  ls -la "$D/pbf"
}
pbfs() { echo --pbf "$D/pbf/freiburg-d$1.osm.pbf" --pbf "$D/pbf/karlsruhe-d$1.osm.pbf"; }
package() { # N [OUT]
  local n=$1 out=$D/pkg/${2:-d$1}.ocwpkg t
  mkdir -p "$D/pkg"
  t=$(now)
  # shellcheck disable=SC2046
  $WB package $(pbfs "$n") --poly "$BF/freiburg-regbez.poly" --poly "$BF/karlsruhe-regbez.poly" \
    --hgt "$BF/N47E007.hgt" --hgt "$BF/N47E008.hgt" --hgt "$BF/N48E007.hgt" --hgt "$BF/N48E008.hgt" \
    --dem "$BF/dgm1" --dem-attribution lgl-dgm1 --dem-attribution srtm \
    --bbox "$BBOX" --origin "$ORIGIN" --projection utm:32N --invariants report \
    --name "Black Forest north UTM (S-3d test)" --out "$out" > "$out.log" 2>&1
  if [ -f "$BF/forest/index.json" ]; then $WB forest --world "$out" --forest "$BF/forest" >> "$out.log" 2>&1; fi
  local crops=()
  [ -f "$BF/crops/index.json" ] && crops=(--crops "$BF/crops")
  # shellcheck disable=SC2046
  $WB vegetation --world "$out" $(pbfs "$n") "${crops[@]}" >> "$out.log" 2>&1
  since "$t" > "$out.seconds"
  echo "$out: $(cat "$out.seconds") s"
}
# The day's package unless it is there already (`packages` builds them
# ahead, two at a time).
# The stage profiles' totals of a package's log (package, forest, vegetation).
log_seconds() { awk '/^total /{s+=$2; n++} END {if (n >= 3) print s}' "$D/pkg/$1.ocwpkg.log" 2>/dev/null; }
ensure() {
  local n=${1#d}
  [ -s "$D/pkg/$1.ocwpkg.seconds" ] || [ -n "$(log_seconds "$1")" ] || package "${n%b}" "$1"
}
seconds() { if [ -s "$D/pkg/$1.ocwpkg.seconds" ]; then cat "$D/pkg/$1.ocwpkg.seconds"; else log_seconds "$1"; fi; }
V=${OCW_S3D_GRID:-$D/grid}
R=${OCW_S3D_REPORT:-$D/report}
K=$D/keys
sign() { # DIR
  if [ ! -f "$K/test-grid.key" ]; then
    mkdir -p "$K"
    $WB keys init-root --name "OCW incremental test root (made up)" --dir "$K"
    $WB keys new-signing --name "incremental test builds" --root "$K/root.key" --out "$K/test-grid.key"
  fi
  $WB grid-root "$1" --key "$K/test-grid.key"
}
far() { # PKG OUT [--update PREV --dirty-from REPORT]
  local pkg=$1 out=$2
  shift 2
  $WB lod --world "$pkg" --dem "$FAR/srtm" --cover "$FAR/worldcover" --out "$out" \
    --version "$(basename "$out")" "$@" | tail -3
}
base() {
  mkdir -p "$V" "$R"
  ensure d0
  echo "{\"day\": 0, \"package_s\": $(seconds d0)}" > "$R/d0-times.json"
  rm -rf "$V/d0"
  $WB grid --world "$D/pkg/d0.ocwpkg" --out "$V/d0" --version d0 | tail -2
  far "$D/pkg/d0.ocwpkg" "$V/d0"
  sign "$V/d0"
}
day() { # N
  local n=$1 p=$(($1 - 1)) t ch pk up lo sg
  mkdir -p "$V" "$R" "$D/changes"
  t=$(now)
  # shellcheck disable=SC2046
  $WB osm-changes $(pbfs "$p" | sed 's/--pbf/--old/g') $(pbfs "$n" | sed 's/--pbf/--new/g') \
    --osc "$D/diffs/freiburg/$((START + n)).osc.gz" --osc "$D/diffs/karlsruhe/$((START + n)).osc.gz" \
    --out "$D/changes/d$n.json"
  ch=$(since "$t")
  ensure "d$n"
  pk=$(seconds "d$n")
  t=$(now)
  rm -rf "$V/d$n"
  $WB grid-update --prev "$V/d$p" --prev-world "$D/pkg/d$p.ocwpkg" --world "$D/pkg/d$n.ocwpkg" \
    --changes "$D/changes/d$n.json" --out "$V/d$n" --version "d$n" --verify \
    --report "$R/d$n.json" --svg "$R/d$n.svg"
  up=$(since "$t")
  t=$(now)
  far "$D/pkg/d$n.ocwpkg" "$V/d$n" --update "$V/d$p" --dirty-from "$R/d$n.json"
  lo=$(since "$t")
  t=$(now)
  sign "$V/d$n"
  sg=$(since "$t")
  $WB grid-compare "$V/d$p" "$V/d$n" --json "$R/d$n-compare.json"
  echo "{\"day\": $n, \"osm_changes_s\": $ch, \"package_s\": $pk, \"grid_update_s\": $up, \"lod_s\": $lo, \"root_s\": $sg}" > "$R/d$n-times.json"
}
determinism() {
  local last=$DAYS
  # Day 0 again: every file byte for byte.
  ensure d0b
  rm -rf "$V/d0b"
  $WB grid --world "$D/pkg/d0b.ocwpkg" --out "$V/d0b" --version d0 | tail -1
  far "$D/pkg/d0b.ocwpkg" "$V/d0b"
  $WB grid-compare "$V/d0" "$V/d0b" --json "$R/determinism-d0.json" --expect-same || true
  # The last day's incremental version against a full one.
  rm -rf "$V/full-d$last"
  $WB grid --world "$D/pkg/d$last.ocwpkg" --out "$V/full-d$last" --version "d$last" | tail -1
  far "$D/pkg/d$last.ocwpkg" "$V/full-d$last"
  $WB grid-compare "$V/d$last" "$V/full-d$last" --json "$R/determinism-d$last.json" --expect-same
}
shot() { # N TILE
  local n=$1 tile=$2 cfg="$D/shot-config"
  local e=${tile#*/}; e=${e%%/*}; local nn=${tile##*/}
  # The grid's local metres: x east of the zone frame's easting0, z south
  # of its northing0 (grid.json); the middle of the tile.
  local frame
  frame=$(python3 -I -c 'import json,sys; z=json.load(open(sys.argv[1]))["zones"][0]; print(int(z["easting0"]), int(z["northing0"]))' "$V/d$n/grid.json")
  local x=$((e * 1000 + 500 - ${frame% *})) z=$((${frame#* } - nn * 1000 - 500))
  mkdir -p "$cfg"
  # A made-up rider with a look of its own (spec: vary the riders).
  cat > "$cfg/riders.toml" <<'TOML'
active = "Lina Gravel"

[[rider]]
name = "Lina Gravel"
weight_kg = 61.0
ftp_w = 245
bike = "gravel"
frame_color = "#2E7D32"
jersey_color = "#FFB300"
helmet_color = "#ECEFF1"
kit = "band"
TOML
  OCW_CONFIG_DIR=$cfg OCW_PROFILE=release OCW_SIZE=1920x1080 \
    .claude/skills/run-ocw/drive.sh shot "$R/d$n-ride-$e-$nn.jpg" "${OCW_S3D_SHOT_S:-40}" -- \
    --world "$V/d$n/root.json" --trust-root "$K/root.pub.json" \
    --free-ride --start "$x,$z" --bots 0 --power 220 --cmd "time 2026-06-20 17:30" \
    --cmd "character --body b --hair ponytail --hair-colour #6D4C41 --skin 5"
}
q11() { # the week cut again with the tiles' details only in the tile files
  # (spec 4.7.4 Q11 (a)) into grid-q11/ and report-q11/, beside the
  # versions cut before (grid/, report/: blocks with the details); a first
  # ride at a block corner of both, and the update of an old version.
  local old=$D/grid
  export OCW_S3D_GRID=$D/grid-q11 OCW_S3D_REPORT=$D/report-q11
  V=$OCW_S3D_GRID R=$OCW_S3D_REPORT
  base
  for i in $(seq 1 "$DAYS"); do day "$i"; done
  for v in "$old" "$V"; do
    $WB grid-first-ride "$v/d0" --json "$R/first-ride-$(basename "$v").json"
  done
  # A version cut before Q11 updated by the new builder: every file cut again.
  rm -rf "$D/grid-q11-from-old"
  $WB grid-update --prev "$old/d0" --prev-world "$D/pkg/d0.ocwpkg" --world "$D/pkg/d1.ocwpkg" \
    --changes "$D/changes/d1.json" --out "$D/grid-q11-from-old" --version d1 --verify \
    --report "$R/from-old.json" | tail -3
  # (no pyramid in it: only its tiles and blocks must equal d1's)
  $WB grid-compare "$V/d1" "$D/grid-q11-from-old" --json "$R/from-old-compare.json" | grep -E "^  (tiles|blocks):" 
  $WB grid-compare "$old/d0" "$V/d0" --json "$R/old-to-new-compare.json" | grep -E "^  (tiles|blocks):" 
  for i in $(seq 1 "$DAYS"); do
    grep -h '"download_bytes"' "$R/d$i-compare.json" | sed "s/^/d$i /"
  done
}
table() {
  python3 -I scripts/grid-incremental-table.py "$R" "$DAYS" "$START" "$D/diffs/karlsruhe" | tee "$R/week.md"
}
step=${1:-}
case $step in
fetch) fetch ;;
package) build; package "${2:?usage: $0 package N [OUT]}" "${3:-}" ;;
base) build; base ;;
day) build; day "${2:?usage: $0 day N}" ;;
packages)
  build
  for i in 0 $(seq 1 "$DAYS") 0b; do echo "d$i"; done | xargs -P "${OCW_S3D_PARALLEL:-2}" -I{} "$0" ensure {}
  ;;
ensure) build; ensure "${2:?}" ;;
week)
  build
  "$0" packages
  base
  for i in $(seq 1 "$DAYS"); do day "$i"; done
  table
  ;;
determinism) build; determinism ;;
table) table ;;
q11) build; q11 ;;
shot) shot "${2:?usage: $0 shot N TILE}" "${3:?usage: $0 shot N TILE}" ;;
*)
  echo "usage: $0 fetch|package N [OUT]|packages|base|day N|week|determinism|table|shot N TILE" >&2
  exit 2
  ;;
esac
