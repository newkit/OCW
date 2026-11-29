#!/usr/bin/env bash
# The desktop app's "Reconnecting …" notice and its rejoin (spec 6.2
# *Rejoin*), on a headless weston (drive.sh shot-wayland):
#
#   scripts/test-rejoin-shot.sh [OUT_DIR]
#
# A local ocw-server (test route Loop, two bots, its certificate kept in a
# temporary --tls-dir) stops after 40 s; the app (joined with
# --server … --insecure-dev) rides on offline and is photographed during the
# reconnect (shot 1). A second run: the server stops after 30 s and comes
# back 4 s later; the app is photographed just after its rejoin (shot 2).
# The logs must show "Connection lost" (and "rejoined" for the second).
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:-test-output/rejoin}
mkdir -p "$out"
stamp=$(date +%Y%m%d-%H%M%S)
port=${OCW_REJOIN_PORT:-47931}
tls=$(mktemp -d)
trap 'rm -rf "$tls"; kill $(jobs -p) 2>/dev/null || true' EXIT
source ~/.cargo/env 2>/dev/null || true
cargo build -q -p ocw-server -p ocw-desktop
server() { target/debug/ocw-server --listen "127.0.0.1:$port" --test-route loop --bots 2 --tls-dir "$tls" "$@"; }
fail=0

# 1: the notice while the server is away.
server --seconds 40 > "$out/rejoin-$stamp-server1.log" 2>&1 &
sleep 1
.claude/skills/run-ocw/drive.sh shot-wayland "$out/rejoin-$stamp-reconnecting.jpg" 52 -- \
  --server "127.0.0.1:$port" --insecure-dev --route loop --name "Ada Rider" --bots 0 \
  > "$out/rejoin-$stamp-app1.log" 2>&1 || fail=1
grep -q "game server: connection lost" "$out/rejoin-$stamp-app1.log" /tmp/ocw.log 2>/dev/null || { echo "FAIL: no 'connection lost'"; fail=1; }
wait || true

# 2: the server comes back; the app rejoins by itself.
( server --seconds 30 > "$out/rejoin-$stamp-server2.log" 2>&1
  sleep 4
  server --seconds 60 > "$out/rejoin-$stamp-server3.log" 2>&1 ) &
sleep 1
.claude/skills/run-ocw/drive.sh shot-wayland "$out/rejoin-$stamp-rejoined.jpg" 39 -- \
  --server "127.0.0.1:$port" --insecure-dev --route loop --name "Ada Rider" --bots 0 \
  > "$out/rejoin-$stamp-app2.log" 2>&1 || fail=1
grep -q "rejoined" "$out/rejoin-$stamp-app2.log" /tmp/ocw.log 2>/dev/null || { echo "FAIL: no 'rejoined'"; fail=1; }
wait || true
ls -l "$out"/rejoin-"$stamp"*
exit $fail
