#!/usr/bin/env bash
# The desktop's resident memory with a world package decoded whole and
# streamed from its file (spec 4.7.4 S-1): runs the release build headless
# (drive.sh shot, Xvfb, software Vulkan) for SECONDS of a free ride and
# polls the process's VmRSS / VmHWM every second. Never plays sound (--no-audio).
#
#   scripts/stream-memory.sh SECONDS PACKAGE [MODE…] [-- APP ARGS]
#
# MODE: whole (--whole-world) and/or streamed (the default); both when
# none is given. Prints one line per run: package, mode, peak and last
# resident memory (MB), and the app's last "world streaming" line.
set -euo pipefail
cd "$(dirname "$0")/.."
secs=${1:?seconds}
pkg=${2:?package}
shift 2
modes=()
while [[ $# -gt 0 && $1 != -- ]]; do
    modes+=("$1")
    shift
done
[[ ${1:-} == -- ]] && shift
[[ ${#modes[@]} -eq 0 ]] && modes=(whole streamed)
source ~/.cargo/env 2>/dev/null || true
cargo build -q --release -p ocw-desktop
out=${OCW_MEM_OUT:-${TMPDIR:-/tmp}/ocw-stream-memory}
app=$PWD/target/release/ocw-desktop
mkdir -p "$out"
for mode in "${modes[@]}"; do
    extra=()
    [[ $mode == whole ]] && extra=(--whole-world)
    name=$(basename "$pkg" .ocwpkg)-$mode
    log="$out/$name.mem"
    : >"$log"
    (
        # Poll the app's memory while it runs.
        for _ in $(seq 1 $((secs + 240))); do
            # This checkout's binary only (a kiosk may run another one).
            pid=$(pgrep -n -f "^$app( |$)" || true)
            if [[ -n $pid ]]; then
                awk '/VmRSS|VmHWM/ {printf "%s %s ", $1, $2} END {print ""}' \
                    "/proc/$pid/status" >>"$log" 2>/dev/null || true
            fi
            sleep 1
        done
    ) &
    poller=$!
    OCW_APP=$app OCW_TEST_OUTPUT=off \
        .claude/skills/run-ocw/drive.sh shot "$out/$name.jpg" "$secs" -- \
        --world "$pkg" --free-ride --no-audio "${extra[@]}" "$@" >"$out/$name.drive" 2>&1 || true
    kill "$poller" 2>/dev/null || true
    wait "$poller" 2>/dev/null || true
    peak=$(awk '{for (i=1;i<=NF;i++) if ($i=="VmHWM:") v=$(i+1)} END {printf "%.0f", v/1024}' "$log")
    last=$(awk '{for (i=1;i<=NF;i++) if ($i=="VmRSS:") v=$(i+1)} END {printf "%.0f", v/1024}' "$log")
    stream=$(grep -ao "world streaming: .*" "$out/$name.log" 2>/dev/null | tail -1 || true)
    echo "$name: peak ${peak} MB, last ${last} MB; ${stream}"
done
