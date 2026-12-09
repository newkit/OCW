#!/bin/bash
# W2c cliff fix, rule variants (spec 4.8.10 W2c (2b) Q1 (b)): build the
# Tenerife and Liechtenstein test packages (the inputs of
# w2c-cliff-measure.sh) with three shared-vertex allowances and measure
# each:
#   strict  0.3 m flat (grade 0, cap 0.3 m) – the spec's text
#   cap05   0.3 m + 4 cm per metre beyond the disc, at most 0.5 m
#   cap10   0.3 m + 4 cm per metre, at most 1.0 m (the branch's default)
# Run on marge from a checkout: bash scripts/w2c-cliff-variants.sh
# (VARIANTS="strict cap05" / WORLDS="liechtenstein" pick a subset).
# Output: ~/src/OCW/data/w2c-cliff-variants/<variant>/<world>-places.ocwpkg,
# <world>-places.jsonl (one line per place, for w2c-cliff-variants.py),
# <world>.txt (the road-places report), <world>-measures.txt.
set -u
D=$HOME/src/OCW/data
V=$D/w2c-cliff-variants
cargo fmt --all --check >/dev/null || echo "WARNING: cargo fmt would change files"
cargo clippy -p ocw-worldgen -p world-builder --all-targets -- -D warnings 2>&1 | grep -E "^(warning|error)" -A8 | head -40
cargo build --release -p world-builder 2>&1 | tail -1
WB=target/release/world-builder
input() {
    case $1 in
    tenerife) echo "$D/tenerife/tenerife.ocwpkg" ;;
    liechtenstein) echo "$D/w3-test/liechtenstein-solve.ocwpkg" ;;
    esac
}
allowance() {
    case $1 in
    strict) echo "0 0.3" ;;
    cap05) echo "0.04 0.5" ;;
    cap10) echo "0.04 1.0" ;;
    esac
}
for v in ${VARIANTS:-strict cap05 cap10}; do
    read -r grade max <<<"$(allowance "$v")"
    mkdir -p "$V/$v"
    for w in ${WORLDS:-tenerife liechtenstein}; do
        echo "=== $v $w (grade $grade, cap $max m)"
        OCW_W2C_SHARED_GRADE=$grade OCW_W2C_SHARED_MAX_M=$max $WB road-places \
            --world "$(input "$w")" --top 3 --max-minutes 60 \
            --out "$V/$v/$w-places.ocwpkg" --places-jsonl "$V/$v/$w-places.jsonl" \
            >"$V/$v/$w.txt" 2>&1 || echo "FAILED road-places $v $w"
        grep -E "^places|cliffs|held by|^read back|^drawn against" "$V/$v/$w.txt"
        {
            OCW_PLACES_PKG=$V/$v/$w-places.ocwpkg cargo test -p ocw-worldgen --release --lib cliffs_of_a_package -- --ignored --nocapture 2>&1 | grep -E "^cliffs"
            OCW_PLACES_PKG=$V/$v/$w-places.ocwpkg cargo test -p ocw-render --release --lib places_of_a_package -- --ignored --nocapture 2>&1 | grep -E "^places|^hand-over"
        } >"$V/$v/$w-measures.txt"
        cat "$V/$v/$w-measures.txt"
    done
done
for w in tenerife liechtenstein; do
    a=$V/cap10/$w-places.ocwpkg b=$D/w2c-cliff-fix/$w-places.ocwpkg
    [ -f "$a" ] && [ -f "$b" ] && if cmp -s "$a" "$b"; then echo "$w: cap10 identical to w2c-cliff-fix"; else echo "$w: cap10 differs from w2c-cliff-fix"; fi
done
ls -la "$V"/*/
