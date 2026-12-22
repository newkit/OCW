#!/usr/bin/env bash
# Frame-rate runs of several variants in turn (spec 11.4.2 *Upload pacing*):
# one run of each, then again, so a build beside them loads every variant
# alike. A variant is NAME[:VAR=VALUE[,VAR=VALUE]] (environment switches of
# the app; APP=PATH takes another build of it). Runs on a machine with a GPU, in a checkout with a release build:
#
#   scripts/perf-ab.sh OUT SCENE RUNS SECONDS "TEST-PERF ARGS" VARIANT...
#   scripts/perf-ab.sh test-output/perf/slabs town 3 60 "--uncapped" bevy:OCW_MESH_SLABS=bevy new
#
# Waits for a quiet machine at most QUIET_S (600) seconds before the first
# run and 20 s before the others; a run that finds it busy is marked "(busy)".
set -u
out=$1 scene=$2 runs=$3 secs=$4 extra=$5
shift 5
here=$(cd "$(dirname "$0")" && pwd)
wait_s=${QUIET_S:-600}
for r in $(seq 1 "$runs"); do
  for v in "$@"; do
    name=${v%%:*} vars=()
    [ "$name" != "$v" ] && IFS=, read -r -a vars <<<"${v#*:}"
    app=()
    for x in ${vars[@]+"${vars[@]}"}; do
      [ "${x%%=*}" = APP ] && app=(--app "${x#APP=}")
    done
    # shellcheck disable=SC2086 # the extra arguments are words
    env ${vars[@]+"${vars[@]}"} timeout $((secs + 900)) "$here/test-perf.py" --only "$scene" --runs 1 \
      --seconds "$secs" --max-wait "$wait_s" --no-pictures --at "$((secs - 4))=perf memory" \
      --out "$out/$name/r$r" ${app[@]+"${app[@]}"} $extra 2>&1 | grep -E ' run 1:|not measured|no perf|Error|missing' | sed "s/^/$name r$r: /"
    wait_s=20
  done
done
