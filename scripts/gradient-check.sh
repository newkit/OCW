#!/usr/bin/env bash
# How far a region's built roads flatten the climbs of its elevation data
# (realism plan P11, spec 4.3 *Gradient fidelity*). Runs on the build
# machine that has the solved roads and the region's sources; measures only.
#
#   scripts/gradient-check.sh CONF ROADS.ocwroads OUT [CLIMBS.txt]
#
#   scripts/remote.sh ocw-ibg-build run 'scripts/gradient-check.sh \
#     scripts/two-pass/tenerife.conf ~/ocw-two-pass/RUN/RUN.ocwroads \
#     ~/ocw-two-pass/gradient-check/RUN apps/world-builder/climbs/tenerife.txt'
#
# CONF: the region's two-pass config (its sources). OUT gets climbs.json
# and ramps.tsv; `scripts/gradient_check_report.py OUT` prints the tables.
# OCW_TP_DATA: the sources' folder (default ~/ocw-two-pass/data/<name of
# DATA_REL>, then ~/DATA_REL). OCW_GC_CAPS=old for roads solved before the
# 30 % limit of 2026-12-20 18:36 (15 / 20 / 25 % by class).
set -euo pipefail
cd "$(dirname "$0")/.."
CONF=${1:?usage: gradient-check.sh CONF ROADS OUT [CLIMBS]}
ROADS=${2:?usage: gradient-check.sh CONF ROADS OUT [CLIMBS]}
OUT=${3:?usage: gradient-check.sh CONF ROADS OUT [CLIMBS]}
CLIMBS=${4:-}
# shellcheck source=/dev/null
. "$CONF"
DATA=${OCW_TP_DATA:-$HOME/ocw-two-pass/data/$(basename "$DATA_REL")}
[ -d "$DATA" ] || DATA=$HOME/$DATA_REL
ROADS_ARGS=() PIECE_ARGS=() COVER_ARGS=()
sources
# Of the build's sources only the elevation counts here.
DEM=() k=0
while [ $k -lt ${#SRC[@]} ]; do
  case ${SRC[$k]} in --dem | --hgt) DEM+=("${SRC[$k]}" "${SRC[$((k + 1))]}") ;; esac
  k=$((k + 2))
done
cargo build -q --release -p world-builder --bin world-builder
T=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
nice -n 10 "$T/release/world-builder" gradient-check --roads "$ROADS" "${DEM[@]}" \
  --caps "${OCW_GC_CAPS:-now}" ${CLIMBS:+--climbs "$CLIMBS"} --out "$OUT"
sha256sum "$ROADS" | cut -c1-16 >"$OUT/roads.sha256"
python3 scripts/gradient_check_report.py "$OUT"
