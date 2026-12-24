#!/usr/bin/env bash
# The desktop app stays in the foreground across its restarts (spec 3.2
# *Launch and restart*): builds ocw-desktop and runs scripts/test-relaunch.py
# on a virtual X11 display (Xvfb, Mesa's lavapipe) – the graphics adapter
# retry and the R restart keep the original process in the terminal's
# foreground, the exit code and Ctrl+C come through, nothing is left over.
#
#   scripts/test-relaunch.sh [OUT_DIR]   (default: test-output/DATE/relaunch)
#
# `make test-relaunch`, part of `make test-smoke`. OCW_APP=PATH tests that
# binary (nothing is built). Windows: scripts/test-relaunch.ps1.
set -euo pipefail
cd "$(dirname "$0")/.."
# A test run: no sound on a real speaker, no real microphone (spec 11.4).
[ "${OCW_AUDIO:-}" = on ] || export OCW_AUDIO=off
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
out=${1:-test-output/$(date +%F)/relaunch}
mkdir -p "$out"
app=${OCW_APP:-}
if [ -z "$app" ]; then
  cargo build -q -p ocw-desktop
  app=target/debug/ocw-desktop
fi
status=0
# The app's own empty config, data and activities (spec 11.4).
folders=$(mktemp -d)
trap 'rm -rf "$folders"' EXIT
. scripts/lib-test-folders.sh
own_test_folders "$folders"
timeout "${OCW_RELAUNCH_TIMEOUT:-1500}" xvfb-run -a -s "-screen 0 1280x720x24" \
  env -u WAYLAND_DISPLAY WGPU_BACKEND=vulkan "WGPU_ADAPTER_NAME=${WGPU_ADAPTER_NAME:-llvmpipe}" \
  "RUST_LOG=${RUST_LOG:-info,wgpu=warn,naga=warn}" \
  python3 scripts/test-relaunch.py "$app" "$out" -- --window 1280x720 || status=$?
# An index row for the screenshot (the smoke run after the adapter retry
# and R) and the logs, as drive.sh writes them.
shot=$out/relaunch-after-adapter-and-reset.jpg
if [ -f "$shot" ] && [ -f test-output/index.md ]; then
  sha=${OCW_BUILD_ID:-$(scripts/build-id.sh 2>/dev/null || echo nogit)}
  rel=${out#test-output/}
  printf '| %s | %s | %s | relaunch | x11 | `--relaunch-test adapter,reset` | [shot](%s) [logs](%s/) (status %s)|\n' \
    "$(date +%F)" "$(date +%T)" "${sha// /-}" "$rel/$(basename "$shot")" "$rel" "$status" >>test-output/index.md
fi
exit "$status"
