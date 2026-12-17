#!/usr/bin/env bash
# Builds the Liechtenstein pilot package (spec §4.7) from the data of
# `scripts/fetch-pilot.sh` (liechtenstein). Run on a build machine:
#
#   scripts/remote.sh marge run scripts/build-liechtenstein.sh
#
# (The single package, kept while packages are supported. The streamed grid
# world of the region is built by the region driver: scripts/two-pass-build.sh
# scripts/two-pass/liechtenstein.conf, spec 4.7 *One build driver*.)
#
# Writes into data/pilot/ (git-ignored): liechtenstein.ocwpkg (+ manifest)
# with the routes of routes/liechtenstein/*.gpx (spec 2.7: "Vaduz - Malbun"),
# and vaduz-malbun.route (the same route as an ocw-route file). Terrain: swissALTI3D 2 m (data/pilot/
# swissalti3d; Liechtenstein and Switzerland), SRTM on the Austrian side
# (feathered into it, spec §4.3).
#
# With the package goes its build recipe, liechtenstein.recipe.toml (the steps
# below and their sources, recorded in the manifest; spec 16H Q17), which OCW
# Studio's Build package runs (scripts/world-recipe.sh).
#
# Environment: OCW_SIGN_KEY  signing key for the manifest (default: unsigned).
#              OCW_NO_PATCHES=1  build without the world patches of
#                         worlds/<region>/patches/ (spec 16H Q10; the patches
#                         used go next to the package, 16H Q9).
#              OCW_SRTM_ONLY=1  build without swissALTI3D into data/pilot/srtm/
#                         (no routes), to compare with the SRTM terrain.
#
# Region calibration (spec §14 Phase 8 T3): when data/pilot/imagery holds the
# imagery of `scripts/fetch-imagery.sh liechtenstein` for this package, the package is
# calibrated after its routes (palette, roof colours, seasonal tints and the
# orthophoto corridor ORTC, spec §14 Phase 8 T7; with data/<region>/forest of
# `scripts/fetch-forest.sh` also the forest type and density FRST, T3;
# OCW_NO_CALIBRATE=1 skips it, OCW_SEASON_CELLS sets the tint cells per tile).
set -euo pipefail
cd "$(dirname "$0")/.."
D=data/pilot
for f in liechtenstein.osm.pbf liechtenstein.poly N47E009.hgt; do
  [ -f "$D/$f" ] || { echo "$D/$f missing: run scripts/fetch-pilot.sh" >&2; exit 1; }
done
SRC=(--pbf "$D/liechtenstein.osm.pbf" --poly "$D/liechtenstein.poly" --hgt "$D/N47E009.hgt")
ATTR=()
OUT=$D
if [ -n "${OCW_SRTM_ONLY:-}" ]; then
  OUT=$D/srtm
  mkdir -p "$OUT"
elif compgen -G "$D/swissalti3d/*.tif" > /dev/null; then
  SRC+=(--dem "$D/swissalti3d")
  ATTR=(--dem-attribution swissalti3d --dem-attribution srtm)
else
  echo "warning: no swissALTI3D in $D/swissalti3d (fetch-pilot.sh): SRTM only" >&2
fi
cargo build -q --release -p world-builder
WB=target/release/world-builder
# The project's own world patches (spec 16H Q10): worlds/<region>/patches/.
. scripts/world-patches.sh
# The build recipe shipped next to the package (spec 16H Q17).
. scripts/world-recipe.sh
# The routes from routes/<world>/*.gpx (spec 2.7).
. scripts/world-routes.sh
recipe_start "$OUT"
# Region calibration (spec §14 Phase 8 T3) if the imagery covers the package.
# The forest type and density (section FRST, spec §14 Phase 8 T3) of
# `scripts/fetch-forest.sh` go in with the calibration, or alone without it
# (OCW_NO_FOREST=1 leaves them out).
calibrate() { # package pbf...
  local pkg=$1; shift
  local forest=()
  if [ -z "${OCW_NO_FOREST:-}" ] && [ -f "$D/forest/index.json" ]; then
    forest=(--forest "$D/forest")
  fi
  if [ -z "${OCW_NO_CALIBRATE:-}" ] && grep -qx "$(basename "$pkg")" "$D/imagery/packages.txt" 2>/dev/null; then
    local pbf=()
    for p in "$@"; do pbf+=(--pbf "$p"); done
    $WB calibrate --world "$pkg" --imagery "$D/imagery" "${pbf[@]}" --season-cells "${OCW_SEASON_CELLS:-50}" "${forest[@]}"
  elif [ ${#forest[@]} -gt 0 ]; then
    $WB forest --world "$pkg" "${forest[@]}"
  fi
  # The fields, plantations and mapped trees (section VEGE, spec §14 Phase 8
  # T8; OCW_NO_VEGETATION=1 leaves them out); renews the trees of OBST.
  if [ -z "${OCW_NO_VEGETATION:-}" ]; then
    local vp=()
    for p in "$@"; do vp+=(--pbf "$p"); done
    # With the measured crop map of scripts/fetch-crops.sh where there is one.
    [ -f "$D/crops/index.json" ] && vp+=(--crops "$D/crops")
    $WB vegetation --world "$pkg" "${vp[@]}"
  fi
}
out=$OUT/liechtenstein.ocwpkg
world_patches liechtenstein "$D" liechtenstein
# Build time and builder peak memory go to $OUT/measure.log.
scripts/measure.py --label "package liechtenstein" --out "$OUT/measure.log" -- \
  $WB package "${SRC[@]}" --name Liechtenstein "${ATTR[@]}" \
  ${OCW_SIGN_KEY:+--sign-key "$OCW_SIGN_KEY"} "${PATCH_ARGS[@]}" --out "$out"
if [ -z "${OCW_SRTM_ONLY:-}" ]; then
  # The routes of routes/liechtenstein/ (spec 2.7), matched strictly: Vaduz
  # (455 m) - Triesenberg - Steg tunnel - Malbun (1,600 m).
  world_routes liechtenstein "$out" "$D" "${SRC[@]}"
  calibrate "$out" "$D/liechtenstein.osm.pbf"
  recipe_write "$out" pilot liechtenstein scripts/build-liechtenstein.sh
  if [ -n "${OCW_SIGN_KEY:-}" ]; then
    $WB sign --key "$OCW_SIGN_KEY" "$out"
  fi
  $WB routes --world "$out"
fi
$WB check --world "$out" | grep -E "terrain above|land use|buildings"
ls -la "$out"*
