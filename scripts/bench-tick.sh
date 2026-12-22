#!/bin/sh
# The tick, broadcast and client-view benches (realism plan T4b): release
# runs of the three bench tests, their numbers into
# test-output/bench/DATE-TIME-LABEL/ (summary.md, summary.json, the logs).
# Run on a build machine: scripts/remote.sh MACHINE run 'make bench-tick'.
# BENCH_LABEL: the folder's and summary's label (default: the commit).
set -eu
cd "$(dirname "$0")/.."
label=${BENCH_LABEL:-$(git rev-parse --short HEAD 2>/dev/null || echo tree)}
out=test-output/bench/$(date +%Y-%m-%d-%H%M)-$label
mkdir -p "$out"
for t in ocw-server:tick_bench ocw-client:view_bench ocw-render:animate_bench; do
    crate=${t%:*}
    name=${t#*:}
    echo "== $crate $name"
    cargo test --release -p "$crate" --test "$name" -- --ignored --exact bench --nocapture \
        >"$out/$name.log" 2>&1 || {
        tail -n 40 "$out/$name.log" >&2
        exit 1
    }
done
python3 scripts/bench_summary.py collect "$out"/*.log --out "$out" --label "$label"
echo "summary: $out/summary.md"
