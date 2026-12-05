#!/usr/bin/env bash
# The area index of today's worlds (spec 4.7.4, milestone R-1): the
# countries, states and districts the built worlds hold, with their
# outlines, tiles, built shares and sizes, and the ready-made regions.
#
# Usage (on marge, where the worlds and their OSM extracts are):
#   scripts/build-area-index.sh [OUT_DIR]       (default test-output/areas/DATE)
#
# Environment:
#   OCW_DATA      the data folder with the worlds (default: ~/src/OCW/data,
#                 else ./data)
#   OCW_SIGN_KEY  signing key for areas.json (default: unsigned)
#   WB            the world-builder binary (default: built here, release)
#
# The extracts hold the districts whole, but not the larger boundaries
# that run beyond them (Germany, Baden-Württemberg, Spain): those
# relations are fetched whole once from the OSM API
# (api.openstreetmap.org/api/0.6/relation/ID/full, a few MB each) into
# $OCW_DATA/areas/relation-ID.osm and reused (delete one to refresh it).
# No world package is built or changed (decision 4.7.4 Q8).
set -euo pipefail
cd "$(dirname "$0")/.."

DATA=${OCW_DATA:-}
if [ -z "$DATA" ]; then
  if [ -d "$HOME/src/OCW/data/blackforest" ]; then DATA=$HOME/src/OCW/data; else DATA=data; fi
fi
OUT=${1:-test-output/areas/$(date +%F)}
BOUNDS=$DATA/areas
mkdir -p "$BOUNDS" "$OUT"

if [ -z "${WB:-}" ]; then
  cargo build --release -p world-builder >&2
  WB=target/release/world-builder
fi

worlds=()
for p in pilot/liechtenstein andorra/andorra tenerife/tenerife \
         blackforest/blackforest blackforest/blackforest-middle blackforest/blackforest-north; do
  [ -f "$DATA/$p.ocwpkg" ] || { echo "missing world $DATA/$p.ocwpkg" >&2; exit 1; }
  worlds+=(--world "$DATA/$p.ocwpkg")
done
osm=()
for f in pilot/liechtenstein.osm.pbf andorra/andorra.osm.pbf tenerife/canary-islands.osm.pbf \
         blackforest/freiburg-regbez.osm.pbf blackforest/karlsruhe-regbez.osm.pbf; do
  [ -f "$DATA/$f" ] || { echo "missing extract $DATA/$f" >&2; exit 1; }
  osm+=(--osm "$DATA/$f")
done

with_fetched() {
  local args=("${osm[@]}")
  for f in "$BOUNDS"/relation-*.osm; do
    [ -s "$f" ] && args+=(--osm "$f")
  done
  printf '%s\n' "${args[@]}"
}

# Fetch the relations the extracts cut (twice: a fetched country may
# reveal no more, but a second pass costs only the reading).
for pass in 1 2; do
  mapfile -t args < <(with_fetched)
  ids=$("$WB" areas-index "${worlds[@]}" "${args[@]}" --list-incomplete --out "$OUT")
  [ -z "$ids" ] && break
  for id in $ids; do
    f=$BOUNDS/relation-$id.osm
    [ -s "$f" ] && continue
    echo "fetching relation $id whole from the OSM API" >&2
    curl -fsS --retry 3 -A "ocw-world-builder (area index)" \
      -o "$f.part" "https://api.openstreetmap.org/api/0.6/relation/$id/full"
    mv "$f.part" "$f"
    echo "| areas/relation-$id.osm | https://api.openstreetmap.org/api/0.6/relation/$id/full ($(date +%F)) | ODbL 1.0, © OpenStreetMap contributors |" \
      >> "$BOUNDS/SOURCES.md"
    sleep 2
  done
done

mapfile -t args < <(with_fetched)
sign=()
[ -n "${OCW_SIGN_KEY:-}" ] && sign=(--key "$OCW_SIGN_KEY")
"$WB" areas-index "${worlds[@]}" "${args[@]}" "${sign[@]}" --out "$OUT"
echo "area index: $OUT/areas.json(.deflate), $OUT/areas-summary.txt" >&2
