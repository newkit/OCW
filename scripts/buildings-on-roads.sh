#!/bin/bash
# Buildings on the drawn road surfaces (a measure, report only): runs
# `world-builder buildings-on-roads` on the published packages and the W2c
# test packages with places, each with the OSM extract it was built from.
# Run on marge from a checkout:
#   scripts/remote.sh marge run 'bash scripts/buildings-on-roads.sh'
# Writes data/buildings-on-roads/NAME.txt and NAME.jsonl (one line per
# building found). ONLY=name limits it to one package.
set -u
D=$HOME/src/OCW/data
O=${OUT:-$D/buildings-1m}
mkdir -p "$O"
cargo build -q --release -p world-builder || exit 1
WB=target/release/world-builder
BF="--pbf $D/blackforest/karlsruhe-regbez.osm.pbf --pbf $D/blackforest/freiburg-regbez.osm.pbf"
TF="--pbf $D/tenerife/canary-islands.osm.pbf"
LI="--pbf $D/pilot/liechtenstein.osm.pbf"
AD="--pbf $D/andorra/andorra.osm.pbf"
run() { # name package pbf-args [extra]
    local name=$1 pkg=$2 pbf=$3
    shift 3
    [ -n "${ONLY:-}" ] && [ "$ONLY" != "$name" ] && return
    [ -f "$pkg" ] || { echo "$name: $pkg missing"; return; }
    echo "=== $name ($pkg)"
    # shellcheck disable=SC2086
    $WB buildings-on-roads --world "$pkg" $pbf --json "$O/$name.jsonl" --list 5 --ids 1446359575,1446359576 --sketches "$O/sketch-$name" "$@" > "$O/$name.txt" 2>&1
    grep -vE '^    \[' "$O/$name.txt" | head -60
}
run tenerife "$D/tenerife/tenerife.ocwpkg" "$TF"
run liechtenstein "$D/pilot/liechtenstein.ocwpkg" "$LI"
run andorra "$D/andorra/andorra.ocwpkg" "$AD"
run bf-north "$D/blackforest/blackforest-north.ocwpkg" "$BF"
run bf-middle "$D/blackforest/blackforest-middle.ocwpkg" "$BF"
run bf-south "$D/blackforest/blackforest.ocwpkg" "$BF"
run 2b4-tenerife "$D/w2c-2b4-test/tenerife-places.ocwpkg" "$TF" --near 25755,-18860,60
run 2b4-liechtenstein "$D/w2c-2b4-test/liechtenstein-places.ocwpkg" "$LI"
run 2b4-andorra "$D/w2c-2b4-test/andorra-places.ocwpkg" "$AD"
run cliff-tenerife "$D/w2c-cliff-fix/tenerife-places.ocwpkg" "$TF" --near 25755,-18860,60
run cliff-liechtenstein "$D/w2c-cliff-fix/liechtenstein-places.ocwpkg" "$LI"
ls -la "$O"
