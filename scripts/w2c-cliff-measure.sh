set -u
O=$HOME/src/OCW/data/w2c-cliff-fix; D=$HOME/src/OCW/data
cargo fmt --all
cargo clippy -p ocw-worldgen --all-targets -- -D warnings 2>&1 | grep -E "^(warning|error)" -A8 | head -40
cargo test --release -p ocw-worldgen --lib road_places 2>&1 | grep -E "test result|FAILED|panicked" | head
OCW_GOLDEN_TENERIFE=$D/tenerife/tenerife.ocwpkg cargo test -p ocw-worldgen --release --lib golden_tenerife -- --ignored --nocapture 2>&1 | grep -E "^knot:|^split 14490:|test result|panicked" | head
cargo build --release -p world-builder 2>&1 | tail -1
WB=target/release/world-builder
$WB road-places --world $D/tenerife/tenerife.ocwpkg --top 3 --max-minutes 60 --out $O/tenerife-places.ocwpkg > $O/tenerife.txt 2>&1
$WB road-places --world $D/w3-test/liechtenstein-solve.ocwpkg --top 3 --max-minutes 60 --out $O/liechtenstein-places.ocwpkg > $O/liechtenstein.txt 2>&1
grep -E "^places|cliffs|kept apart:|^read back" $O/tenerife.txt $O/liechtenstein.txt
for w in tenerife liechtenstein; do
  echo "=== $w after"
  OCW_PLACES_PKG=$O/$w-places.ocwpkg OCW_PLACES_NEAR="${NEAR:-26079.0,-18926.0}" cargo test -p ocw-worldgen --release --lib cliffs_of_a_package -- --ignored --nocapture 2>&1 | grep -vE "^ +(Compiling|Running)" > $O/$w-cliffs.txt
  grep -E "^cliffs|^place" $O/$w-cliffs.txt | head -14
  OCW_PLACES_PKG=$O/$w-places.ocwpkg cargo test -p ocw-render --release --lib places_of_a_package -- --ignored --nocapture 2>&1 | grep -E "^places|^hand-over|^knot|^split"
done
if [ -n "${BEFORE:-}" ]; then
  for w in tenerife liechtenstein; do
    echo "=== $w before"
    OCW_PLACES_PKG=$D/w2c-2b4-test/$w-places.ocwpkg cargo test -p ocw-render --release --lib places_of_a_package -- --ignored --nocapture 2>&1 | grep -E "^hand-over samples"
  done
fi
