# Measurement only (spec 4.8.10 W2c): how many of the cliff places have an
# OSM wall / embankment / kerb / cliff line or a width tag between their
# roads. Run on marge: scripts/remote.sh marge run 'sh scripts/w2c-cliff-osm-count.sh'
set -u
O=$HOME/src/OCW/data/w2c-cliff-fix; D=$HOME/src/OCW/data
cargo fmt --all -- --check >/dev/null || echo "fmt differs"
cargo clippy -p ocw-worldgen --all-targets -- -D warnings 2>&1 | grep -E "^(warning|error)" -A8 | head -40
for w in tenerife:$D/tenerife/canary-islands.osm.pbf liechtenstein:$D/pilot/liechtenstein.osm.pbf; do
  n=${w%%:*}; p=${w#*:}
  echo "=== $n"
  OCW_PLACES_PKG=$O/$n-places.ocwpkg OCW_CLIFF_PBF=$p cargo test -p ocw-worldgen --release --lib cliff_lines_of_a_package -- --ignored --nocapture > $O/$n-cliff-osm.txt 2>&1
  grep -E "^(osm|==|   |  place|remain|error|thread|test result)" $O/$n-cliff-osm.txt | head -50
done
