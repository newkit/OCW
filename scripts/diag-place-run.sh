#!/bin/bash
# W2c place diagnosis (place 2528, the cliff fix): dumps of one place as
# drawn and the defect counts of whole packages, before and after. Run on
# a build machine from a checkout (remote.sh run 'bash scripts/diag-place-run.sh');
# `scripts/diag-place-plot.py` draws the dumps.
#   AT=x,z R=30 NAME=l2528 PKGS="after=path before=path" COUNT=1
set -u
D=$HOME/src/OCW/data
O=test-output/w2c-places/diag-2528
mkdir -p $O
export OCW_AUDIO=off
AT=${AT:--1047.2,3375.9}
R=${R:-30}
NAME=${NAME:-l2528}
PKGS=${PKGS:-"after=$D/w2c-cliff-fix/liechtenstein-places.ocwpkg before=$D/w2c-2b4-test/liechtenstein-places.ocwpkg"}
T="cargo test -p ocw-render --release --lib"
$T place_diag_dump --no-run 2>&1 | grep -E "^(error|warning)" -A8 | head -60
for kv in $PKGS; do
    tag=${kv%%=*}
    P=${kv#*=}
    OCW_PLACES_PKG=$P OCW_DIAG_AT=$AT OCW_DIAG_R=$R OCW_DIAG_OUT=$PWD/$O/$NAME-$tag.json \
        $T place_diag_dump -- --ignored --nocapture 2>&1 | grep -E "^dump|panicked|error"
done
[ "${COUNT:-1}" = 1 ] || exit 0
for kv in $PKGS; do
    tag=${kv%%=*}
    P=${kv#*=}
    w=$(basename "$P" .ocwpkg)
    echo "=== $w $tag"
    OCW_PLACES_PKG=$P OCW_DIAG_LIST=${LIST:-12} $T place_diag_count -- --ignored --nocapture 2>&1 |
        grep -E "^(count|holes|terrain|gore|lamps|  )|panicked" | tee $O/count-$w-$tag.txt
done
