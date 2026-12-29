#!/usr/bin/env bash
set -uo pipefail
scripts/fetch-materials.sh 2>&1 | tail -3
export OCW_MATERIALS=$PWD/assets/materials
ls "$OCW_MATERIALS" | wc -l
rm -rf test-output/li-water
bash scripts/two-pass/li-wd-pics-local.sh
bash scripts/two-pass/li-wd-perf-local.sh
