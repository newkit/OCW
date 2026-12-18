#!/usr/bin/env bash
# Downloads the source data of a world region (spec §4.1, §4.3) into data/
# (git-ignored), the best open data there is (spec Phase 8 Q9). Run on the
# build machine:
#
#   scripts/fetch-pilot.sh [REGION]
#
# Regions:
#   liechtenstein (default)  the Phase 3 pilot, into data/pilot/
#     - OpenStreetMap extract of Liechtenstein from Geofabrik.
#     - swissALTI3D 2 m (swisstopo, GeoTIFF, 1 km tiles; Switzerland and
#       Liechtenstein, bare earth) around the country: swissalti3d/.
#     - SRTM tile N47E009 (the Austrian side, fallback).
#   blackforest              the Black Forest (Schwarzwald), into data/blackforest/
#     - OpenStreetMap extracts of the Regierungsbezirke Freiburg, Karlsruhe
#       and Stuttgart (Baden-Württemberg; Stuttgart only for the sliver of
#       Böblingen / Heilbronn inside the Karlsruhe box) from Geofabrik, same
#       day (Q6 (b) of spec 4.7.3: renew the whole set with OCW_FETCH_FRESH=1;
#       the script warns when the dated file names differ): the Black Forest
#       packages (spec §4.7) and the Karlsruhe grid (4.7.3, 4.7.4) are cut
#       out of them.
#     - LGL DGM1 (1 m digital terrain model of Baden-Württemberg, XYZ in
#       2 km zips) for the three package boxes and the Karlsruhe box
#       (BF_BOXES; tiles already imported are kept), imported to 2 m
#       GeoTIFFs (dgm1/) with `world-builder dem-import`; the zips are
#       deleted after the import unless OCW_KEEP_RAW=1.
#     - LGL LoD2 3D building models (CityGML, 2 km zips, Datenlizenz
#       Deutschland) for the Karlsruhe box, kept as downloaded in lod2/
#       (listed in lod2/files.txt): fetched only; their import into the
#       builder is stage K4b of spec 4.7.3.
#     - SRTM tiles N47E007, N47E008, N48E007, N48E008, N49E007, N49E008
#       (fallback: France, Switzerland, gaps).
#   tenerife                 Tenerife (Canary Islands, Spain), into data/tenerife/
#     - OpenStreetMap extract of the Canary Islands from Geofabrik
#       (africa/canary-islands: Geofabrik files the islands under Africa).
#     - IGN MDT05 (5 m digital terrain model from the first PNOA LiDAR
#       coverage, REGCAN95 / UTM 28N) in 2 km cloud-optimised GeoTIFFs from
#       the IGN's OGC API Coverages (api-coverages.idee.es), moved onto the
#       5 m lattice with `world-builder dem-import` (mdt05/); tiles without
#       any data (open sea) are dropped. The 2 m MDT02 of the second
#       coverage exists too, but only from the CNIG download centre, which
#       refuses automated downloads: see SOURCES.md.
#     - SRTM tiles N28W017, N27W017 (fallback: the sea beyond the DTM).
#   andorra                  Andorra (the Pyrenees), into data/andorra/
#     - OpenStreetMap extract of Andorra from Geofabrik (europe/andorra).
#     - IGN MDT05 (5 m digital terrain model of Spain, ETRS89 / UTM 30N; it
#       covers Andorra and the Spanish side) in 2 km cloud-optimised
#       GeoTIFFs from the IGN's OGC API Coverages, moved onto the 5 m
#       lattice with `world-builder dem-import` (mdt05/); tiles without any
#       data (the French side) are dropped. Andorra's own terrain model and
#       orthophotos (Govern d'Andorra, Àrea de Cartografia) have no open
#       licence that we found: see SOURCES.md.
#     - SRTM tile N42E001 (fallback: France beyond the DTM).
#
# Environment: OCW_FETCH_FRESH=1 downloads the OSM extracts again (the
# freshest Geofabrik extract, daily); elevation tiles are kept.
#
# Licences (spec §14 Phase 8A, decided Q1): OSM ODbL 1.0 "© OpenStreetMap
# contributors"; LGL DGM1 Datenlizenz Deutschland – Namensnennung 2.0
# ("Datenquelle: LGL, www.lgl-bw.de, dl-de/by-2-0"); swissALTI3D swisstopo
# OGD (free use incl. commercial, source "© swisstopo"); IGN MDT05 CC BY 4.0
# ("MDT05-cob1 2008-2015 CC-BY 4.0 scne.es"); SRTM public domain
# (AWS terrain tiles, skadi layout). Each region folder gets a SOURCES.md
# licence table. Never public OSM tile servers (CLAUDE.md, spec §4.2).
set -euo pipefail
cd "$(dirname "$0")/.."
region=${1:-liechtenstein}
geofabrik=https://download.geofabrik.de
skadi=https://s3.amazonaws.com/elevation-tiles-prod/skadi
lgl=https://opengeodata.lgl-bw.de/data/dgm
lgl_lod2=https://opengeodata.lgl-bw.de/data/lod2
stac=https://data.geo.admin.ch/api/stac/v0.9/collections/ch.swisstopo.swissalti3d/items
ign=https://api-coverages.idee.es/collections/EL.ElevationGridCoverage_4083_5_C/coverage
ign_pb=https://api-coverages.idee.es/collections/EL.ElevationGridCoverage_25830_5_PB/coverage
# Package boxes of the Black Forest (S,W,N,E; the same as in
# scripts/build-blackforest.sh), each with a 0.04° margin for the context
# roads, the margin tiles and the feathering into SRTM.
BF_BOXES=(47.68,7.58,48.16,8.34 48.08,7.66,48.49,8.44 48.41,7.81,48.84,8.49)
# The Black Forest north -> Karlsruhe box (spec 4.7.3, decided 2026-12-05:
# 48.45-49.30 N, 7.85-8.90 E, Baden-Wuerttemberg only) with the same margin;
# also the box of the LoD2 download.
KA_BOX=48.41,7.81,49.34,8.94
BF_BOXES+=("$KA_BOX")
# Liechtenstein's .poly box with the same margin.
LI_BOX=47.00,9.42,47.31,9.69
# Tenerife's package box (scripts/build-tenerife.sh) with the same margin.
TF_BOX=27.94,-16.98,28.65,-16.06
# Andorra's package box (scripts/build-andorra.sh: the .poly's box) with the
# same margin.
AD_BOX=42.38,1.36,42.70,1.83
case "$region" in
  liechtenstein)
    out=data/pilot
    osm=("europe/liechtenstein:liechtenstein")
    hgt=(N47E009)
    title="Pilot region (Liechtenstein)"
    ;;
  blackforest)
    out=data/blackforest
    osm=("europe/germany/baden-wuerttemberg/freiburg-regbez:freiburg-regbez"
         "europe/germany/baden-wuerttemberg/karlsruhe-regbez:karlsruhe-regbez"
         "europe/germany/baden-wuerttemberg/stuttgart-regbez:stuttgart-regbez")
    hgt=(N47E007 N47E008 N48E007 N48E008 N49E007 N49E008)
    title="Black Forest"
    ;;
  tenerife)
    out=data/tenerife
    osm=("africa/canary-islands:canary-islands")
    hgt=(N28W017 N27W017)
    title="Tenerife"
    ;;
  andorra)
    out=data/andorra
    osm=("europe/andorra:andorra")
    hgt=(N42E001)
    title="Andorra"
    ;;
  *) echo "unknown region '$region' (liechtenstein, blackforest, tenerife, andorra)" >&2; exit 1 ;;
esac
mkdir -p "$out"
fetch() { # url file [force]
  if [ -s "$out/$2" ] && [ -z "${3:-}" ]; then echo "have $2"; return; fi
  echo "fetching $2"
  curl -fsSL --retry 3 -o "$out/$2.part" "$1"
  mv "$out/$2.part" "$out/$2"
}
rows=""
dates=""
for o in "${osm[@]}"; do
  path=${o%%:*}; file=${o##*:}
  fetch "$geofabrik/$path-latest.osm.pbf" "$file.osm.pbf" "${OCW_FETCH_FRESH:-}"
  fetch "$geofabrik/$path.poly" "$file.poly"
  # Geofabrik's dated file name behind -latest (the OSM data's day).
  dated=$(curl -fsSIL "$geofabrik/$path-latest.osm.pbf" | tr -d '\r' |
          awk 'tolower($1)=="location:"{print $2}' | tail -1)
  dates+="$(sed -E 's/.*-([0-9]{6})\.osm\.pbf$/\1/' <<<"${dated##*/}") "
  rows+="| $file.osm.pbf | $geofabrik/$path-latest.osm.pbf (${dated##*/}, downloaded $(date -u -r "$out/$file.osm.pbf" +%F)) | ODbL 1.0, © OpenStreetMap contributors |"$'\n'
  rows+="| $file.poly | $geofabrik/$path.poly (extract boundary) | ODbL 1.0, © OpenStreetMap contributors |"$'\n'
done
if [ "$(printf '%s\n' $dates | sort -u | wc -l)" -gt 1 ]; then
  echo "WARNING: the OSM extracts are from different days ($dates): renew all with OCW_FETCH_FRESH=1 (spec 4.7.3 Q6)" >&2
fi
for t in "${hgt[@]}"; do
  fetch "$skadi/${t:0:3}/$t.hgt.gz" "$t.hgt.gz"
  [ -s "$out/$t.hgt" ] || gunzip -k "$out/$t.hgt.gz"
  rows+="| $t.hgt | $skadi/${t:0:3}/$t.hgt.gz (SRTM 1″ via AWS Terrain Tiles; fallback outside the DTM) | SRTM: public domain (NASA/USGS) |"$'\n'
done

WB=target/release/world-builder
build_wb() { cargo build -q --release -p world-builder; }

case "$region" in
  liechtenstein)
    # swissALTI3D 2 m GeoTIFFs: the newest year of every 1 km tile in the
    # box (STAC API of data.geo.admin.ch).
    mkdir -p "$out/swissalti3d"
    # STAC wants west,south,east,north.
    IFS=, read -r S W N E <<<"$LI_BOX"
    python3 -I - "$stac?bbox=$W,$S,$E,$N&limit=100" > "$out/swissalti3d-urls.txt" <<'PY'
import json, sys, urllib.request
url, best = sys.argv[1], {}
while url:
    d = json.load(urllib.request.urlopen(url))
    for f in d["features"]:
        _, year, tile = f["id"].split("_")
        for a in f["assets"].values():
            if a["href"].endswith("_2_2056_5728.tif") and best.get(tile, ("", ""))[0] < year:
                best[tile] = (year, a["href"])
    url = next((l["href"] for l in d["links"] if l["rel"] == "next"), None)
for t in sorted(best):
    print(best[t][1])
PY
    n=0
    while read -r u; do
      f=$out/swissalti3d/$(basename "$u")
      [ -s "$f" ] || curl -fsSL --retry 3 -o "$f" "$u"
      n=$((n + 1))
    done < "$out/swissalti3d-urls.txt"
    years=$(sed -E 's/.*swissalti3d_([0-9]{4})_.*/\1/' "$out/swissalti3d-urls.txt" | sort -u | tr '\n' ' ')
    rows+="| swissalti3d/ ($n GeoTIFFs, 1 km, 2 m, years $years) | swissALTI3D, $stac (bbox $LI_BOX) | swisstopo OGD: free use incl. commercial, source \"© swisstopo\" (in Liechtenstein the Amt für Tiefbau und Geoinformation holds the distribution rights for its customers) |"$'\n'
    ;;
  blackforest)
    build_wb
    mkdir -p "$out/dgm1-zip" "$out/dgm1"
    for b in "${BF_BOXES[@]}"; do
      $WB dem-tiles --crs utm32 --bbox "$b" --size 2000 --phase 1000,0
    done | sort -u > "$out/dgm1-tiles.txt"
    echo "DGM1: $(wc -l < "$out/dgm1-tiles.txt") tiles of 2 km"
    # 4 downloads at a time; 404 = outside Baden-Württemberg (marker file).
    sed 's/.*/dgm1_32_&_2_bw.zip/' "$out/dgm1-tiles.txt" |
      xargs -P 4 -I{} sh -c 'f="$1/{}"; [ -s "$f" ] || [ -e "$f.404" ] || [ -e "$1/../dgm1/.{}.done" ] || {
        code=$(curl -s --retry 3 -o "$f.part" -w "%{http_code}" "$2/{}")
        if [ "$code" = 200 ]; then mv "$f.part" "$f"; else rm -f "$f.part"; touch "$f.404"; fi; }' _ "$out/dgm1-zip" "$lgl"
    # Import: 1 m XYZ → 2 m GeoTIFF per km (block means), 4 zips at a time,
    # then drop the zip; the LGL metadata (capture date per km) is kept.
    mkdir -p "$out/dgm1/meta"
    import_zip() { # zip
      local name tmp
      name=$(basename "$1")
      tmp=$(mktemp -d)
      trap 'rm -rf "$tmp"' RETURN
      unzip -q -o "$1" '*.xyz' '*.csv' -d "$tmp" || true
      if ! ls "$tmp"/*/*.xyz > /dev/null 2>&1; then
        # A 2 km zip with metadata only (no points: the Rhine's border
        # strip, e.g. 447_5432): nothing to import, a void the SRTM fills.
        echo "no points in $1 (void, SRTM fills)" >&2
        touch "$out/dgm1/.$name.done"
        [ -n "${OCW_KEEP_RAW:-}" ] || rm -f "$1"
        rm -rf "$tmp"
        return
      fi
      if "$WB" dem-import --crs utm32 --cell 2 --out "$out/dgm1" "$tmp"/*/*.xyz > /dev/null; then
        cat "$tmp"/*/*.csv | grep -v '^Kachelname' > "$out/dgm1/meta/$name.csv" || true
        touch "$out/dgm1/.$name.done"
        [ -n "${OCW_KEEP_RAW:-}" ] || rm -f "$1"
      else
        echo "import failed: $1 (kept)" >&2
      fi
      rm -rf "$tmp"
    }
    export -f import_zip
    export WB out
    find "$out/dgm1-zip" -name '*.zip' | sort | xargs -r -P 4 -I{} bash -c 'import_zip "$1"' _ {}
    cat "$out"/dgm1/meta/*.csv 2>/dev/null | sort -u > "$out/dgm1/metadata.csv" || true
    tifs=$(find "$out/dgm1" -name '*.tif' | wc -l)
    missing=$(find "$out/dgm1-zip" -name '*.404' | wc -l)
    years=$(cut -d';' -f2 "$out/dgm1/metadata.csv" | cut -c1-4 | sort | uniq -c | awk '{printf "%s: %s, ", $2, $1}')
    rows+="| dgm1/ ($tifs GeoTIFFs, 1 km, 2 m from 1 m; $missing of $(wc -l < "$out/dgm1-tiles.txt") 2 km tiles outside Baden-Württemberg) | LGL DGM1 (Digitales Geländemodell 1 m, airborne laser scanning), $lgl/dgm1_32_E_N_2_bw.zip; capture years ${years%, } (dgm1/metadata.csv) | Datenlizenz Deutschland – Namensnennung – Version 2.0 (www.govdata.de/dl-de/by-2-0): \"Datenquelle: LGL, www.lgl-bw.de, dl-de/by-2-0\"; averaged to 2 m and adapted to the roads (modified) |"$'\n'
    # LGL LoD2 3D building models (CityGML 1.0, 1 km .gml files in 2 km zips
    # on the DGM1 lattice) over the Karlsruhe box: fetched and kept as
    # downloaded, listed with their sizes; not imported yet (K4b).
    mkdir -p "$out/lod2"
    $WB dem-tiles --crs utm32 --bbox "$KA_BOX" --size 2000 --phase 1000,0 > "$out/lod2-tiles.txt"
    echo "LoD2: $(wc -l < "$out/lod2-tiles.txt") tiles of 2 km"
    sed 's/.*/LoD2_32_&_2_bw.zip/' "$out/lod2-tiles.txt" |
      xargs -P 4 -I{} sh -c 'f="$1/{}"; [ -s "$f" ] || [ -e "$f.404" ] || {
        code=$(curl -s --retry 3 -o "$f.part" -w "%{http_code}" "$2/{}")
        if [ "$code" = 200 ]; then mv "$f.part" "$f"; else rm -f "$f.part"; touch "$f.404"; fi; }' _ "$out/lod2" "$lgl_lod2"
    (cd "$out/lod2" && find . -name '*.zip' -printf '%f %s\n' | sort) > "$out/lod2/files.txt"
    lod2_n=$(wc -l < "$out/lod2/files.txt")
    lod2_mb=$(awk '{s+=$2} END {printf "%d", s/1e6}' "$out/lod2/files.txt")
    lod2_404=$(find "$out/lod2" -name '*.404' | wc -l)
    rows+="| lod2/ ($lod2_n zips of 2 km, $lod2_mb MB; $lod2_404 of $(wc -l < "$out/lod2-tiles.txt") 2 km tiles outside Baden-Württemberg; kept as downloaded, not imported yet) | LGL 3D-Gebäudemodelle LoD2 (CityGML 1.0, ALKIS footprints with laser-scan heights, standardised roof shapes), $lgl_lod2/LoD2_32_E_N_2_bw.zip (box $KA_BOX; data status in each zip's INFO_OpenData_LoD2_*.txt) | Datenlizenz Deutschland – Namensnennung – Version 2.0 (www.govdata.de/dl-de/by-2-0; every zip carries GOVDATA-Datenlizenz_Deutschland.pdf): \"Datenquelle: LGL, www.lgl-bw.de, dl-de/by-2-0\" |"$'\n'
    ;;
  tenerife)
    build_wb
    mkdir -p "$out/mdt05-cog" "$out/mdt05"
    # 2 km tiles on the 2 km lattice of UTM 28N (E_N in km).
    $WB dem-tiles --crs utm28 --bbox "$TF_BOX" --size 2000 > "$out/mdt05-tiles.txt"
    echo "MDT05: $(wc -l < "$out/mdt05-tiles.txt") tiles of 2 km"
    # 4 downloads at a time. The API returns the cells centred on whole
    # multiples of 5 m from the first to the last edge (401 × 401).
    xargs -P 4 -I{} sh -c 'e=${1%_*}; n=${1#*_}; f="$2/mdt05_$1.tif"
      [ -s "$f" ] || [ -e "$3/.mdt05_$1.done" ] || {
        code=$(curl -s --retry 3 -o "$f.part" -w "%{http_code}" \
          "$4?subset=x(${e}000:$((e + 2))000),y(${n}000:$((n + 2))000)&f=COG")
        if [ "$code" = 200 ]; then mv "$f.part" "$f"; else rm -f "$f.part"; echo "MDT05 $1: HTTP $code" >&2; fi; }' \
      _ {} "$out/mdt05-cog" "$out/mdt05" "$ign" < "$out/mdt05-tiles.txt"
    # Import onto the 5 m lattice (2 km GeoTIFFs, Deflate); tiles of open
    # sea (no data at all) are dropped, the downloads deleted unless
    # OCW_KEEP_RAW=1.
    for f in "$out"/mdt05-cog/*.tif; do
      [ -e "$f" ] || continue
      name=$(basename "$f" .tif)
      line=$($WB dem-import --crs utm28 --cell 5 --tile 2000 --out "$out/mdt05" "$f" | head -1) || {
        echo "import failed: $f (kept)" >&2; continue; }
      case "$line" in *" 0.0 % data"*) rm -f "$out/mdt05/$name.tif" ;; esac
      touch "$out/mdt05/.$name.done"
      [ -n "${OCW_KEEP_RAW:-}" ] || rm -f "$f"
    done
    tifs=$(find "$out/mdt05" -name '*.tif' | wc -l)
    rows+="| mdt05/ ($tifs GeoTIFFs, 2 km, 5 m; $(wc -l < "$out/mdt05-tiles.txt") tiles requested, open sea dropped) | IGN MDT05, first PNOA LiDAR coverage (Canary Islands flown 2009–2011, product dates 2008–2015), REGCAN95 / UTM 28N, orthometric heights: OGC API Coverages $ign?subset=x(E:E+2000),y(N:N+2000)&f=COG (bbox $TF_BOX) | CC BY 4.0 (IGN licence, Orden FOM/2807/2015): \"MDT05-cob1 2008-2015 CC-BY 4.0 scne.es\"; derived work: moved onto the 5 m lattice (bilinear, half a cell) and adapted to the roads |"$'\n'
    rows+="| (not used) | IGN MDT02, second PNOA LiDAR coverage (2 m, Canary Islands 2015–2016, sheets MDT02-REGCAN95-HU28-*-COB2.TIF), CC BY 4.0 \"MDT02-cob2 2015-2021 CC-BY 4.0 scne.es\": only from the CNIG download centre (centrodedescargas.cnig.es), which refuses automated downloads; the package's 10 m grid gains little from 2 m over 5 m | – |"$'\n'
    ;;
  andorra)
    build_wb
    mkdir -p "$out/mdt05-cog" "$out/mdt05"
    # 2 km tiles on the 2 km lattice of UTM 30N: the IGN serves the whole
    # peninsula in zone 30 (Andorra lies 4.5° east of its meridian, scale
    # 1.0017; the projection is exact there, only the grid is not
    # north-up, which the bilinear sampling of the layers absorbs).
    $WB dem-tiles --crs utm30 --bbox "$AD_BOX" --size 2000 > "$out/mdt05-tiles.txt"
    echo "MDT05: $(wc -l < "$out/mdt05-tiles.txt") tiles of 2 km"
    xargs -P 4 -I{} sh -c 'e=${1%_*}; n=${1#*_}; f="$2/mdt05_$1.tif"
      [ -s "$f" ] || [ -e "$3/.mdt05_$1.done" ] || {
        code=$(curl -s --retry 3 -o "$f.part" -w "%{http_code}" \
          "$4?subset=x(${e}000:$((e + 2))000),y(${n}000:$((n + 2))000)&f=COG")
        if [ "$code" = 200 ]; then mv "$f.part" "$f"; else rm -f "$f.part"; echo "MDT05 $1: HTTP $code" >&2; fi; }' \
      _ {} "$out/mdt05-cog" "$out/mdt05" "$ign_pb" < "$out/mdt05-tiles.txt"
    # Onto the 5 m lattice; tiles without any data (France) are dropped.
    for f in "$out"/mdt05-cog/*.tif; do
      [ -e "$f" ] || continue
      name=$(basename "$f" .tif)
      line=$($WB dem-import --crs utm30 --cell 5 --tile 2000 --out "$out/mdt05" "$f" | head -1) || {
        echo "import failed: $f (kept)" >&2; continue; }
      case "$line" in *" 0.0 % data"*) rm -f "$out/mdt05/$name.tif" ;; esac
      touch "$out/mdt05/.$name.done"
      [ -n "${OCW_KEEP_RAW:-}" ] || rm -f "$f"
    done
    tifs=$(find "$out/mdt05" -name '*.tif' | wc -l)
    rows+="| mdt05/ ($tifs GeoTIFFs, 2 km, 5 m; $(wc -l < "$out/mdt05-tiles.txt") tiles requested, those without data – France – dropped) | IGN MDT05, first coverage (the Pyrenees sheets; for the Andorra sheets the IGN's metadata names an exception to the PNOA LiDAR flights), ETRS89 / UTM 30N, orthometric heights: OGC API Coverages $ign_pb?subset=x(E:E+2000),y(N:N+2000)&f=COG (bbox $AD_BOX) | CC BY 4.0 (IGN licence, Orden FOM/2807/2015): \"MDT05 2008-2015 CC-BY 4.0 scne.es\"; derived work: moved onto the 5 m lattice and adapted to the roads |"$'\n'
    rows+="| (not used) | Govern d'Andorra, Àrea de Cartografia: Andorra's own terrain model and orthophotos (the 2012 flight at 22.5 cm and later ones): no open licence or open download found (2026-11-26) | – |"$'\n'
    ;;
esac

# The sections the imagery, forest and crop scripts appended stay.
old_sections=""
[ -f "$out/SOURCES.md" ] && old_sections=$(awk '/^## /{p=1} p' "$out/SOURCES.md")
cat > "$out/SOURCES.md" <<TXT
# $title sources

Downloaded by scripts/fetch-pilot.sh $region; this table written on $(date -u +%F).

| File | Source | Licence |
|---|---|---|
${rows}
TXT
[ -z "$old_sections" ] || printf '\n%s\n' "$old_sections" >> "$out/SOURCES.md"
ls -la "$out"
