#!/usr/bin/env bash
# The echo test page's *Test via server* against a real Echo bot (spec
# 7.1.14; `make test-echo-server`, on marge with livekit-server in
# ~/.local/bin – a local server, never the public one):
#
#   scripts/test-echo-server.sh [LIVEKIT_SERVER]
#
# 1. `ocw-server --listen 127.0.0.1:PORT` (Echo riders allowed by default)
#    with its bundled livekit-server (fresh keys of this start).
# 2. The desktop app (voice build, headless via drive.sh, alone on the
#    server – the page joins the call by itself) opens the echo test page
#    with the made-up microphone (`voice.echo-test-fake speech`, sent into
#    the call: a build machine has no microphone), turns My voice on and
#    starts *Test via server*, which asks for its own Echo rider (spec 7
#    *Echo bot*: one per rider, beside it; the server logs its identity).
# 3. The echo participant (crates/ocw-voice/examples/echo_participant.rs)
#    joins the room as that Echo rider, hears its owner only and sends it
#    back after 300 ms (shorter than the 2 s default, for a quick test):
#    Opus, the SFU, Opus again, the tap of the Echo bot's voice.
# 4. The page measures the returned level and the round trip
#    (`voice.echo-test state` in the app's log) and is screenshot.
# Skipped (exit 0) without a livekit-server binary. Needs clang >= 21 on
# Linux for the voice build. Results: test-output/echo-server/.
set -u
cd "$(dirname "$0")/.."
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
lks=${1:-livekit-server}
case "$lks" in
  */*) ;;
  *) lks=$(command -v "$lks" || echo "$HOME/.local/bin/$lks") ;;
esac
if [ ! -x "$lks" ]; then
  echo "skipped: no livekit-server (scripts/fetch-livekit-server.sh)"
  exit 0
fi
if command -v clang++-21 >/dev/null 2>&1; then export CC=clang-21 CXX=clang++-21; fi
out=test-output/echo-server
mkdir -p "$out"
work=$(mktemp -d)
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null; done; sleep 0.5
            for p in "${pids[@]}"; do kill -9 "$p" 2>/dev/null; done; rm -rf "$work"; }
trap cleanup EXIT
fails=0
summary=$out/summary.txt
: >"$summary"
check() { # NAME OK(0/1) [DETAIL]
  if [ "$2" = 0 ]; then echo "PASS $1" | tee -a "$summary"
  else echo "FAIL $1 ${3:-}" | tee -a "$summary"; fails=$((fails + 1)); fi
}
plain() { sed 's/\x1b\[[0-9;]*m//g' "$@"; }

echo "building ocw-server, the echo participant and ocw-desktop (voice)"
cargo build -q -p ocw-server || exit 1
cargo build -q -p ocw-voice --features livekit --example echo_participant || exit 1
cargo build -q -p ocw-desktop --features voice || exit 1

free_ports() { python3 -I -c '
import socket
s=[socket.socket(socket.AF_INET, t) for t in (socket.SOCK_DGRAM, socket.SOCK_STREAM, socket.SOCK_STREAM, socket.SOCK_DGRAM)]
for x in s: x.bind(("0.0.0.0", 0))
print(" ".join(str(x.getsockname()[1]) for x in s))'; }
read -r game sig tcp udp < <(free_ports)
export XDG_DATA_HOME=$work/data
unset OCW_LIVEKIT_URL OCW_LIVEKIT_API_KEY OCW_LIVEKIT_API_SECRET

# 1. The game server with its own voice server.
target/debug/ocw-server --listen "127.0.0.1:$game" --bots 0 --test-route hills \
  --voice-server "$lks" --voice-ports "$sig,$tcp,$udp" >"$work/server" 2>&1 &
gs=$!; pids+=("$gs")
for _ in $(seq 1 600); do grep -q "Clients connect with" "$work/server" && break; kill -0 "$gs" 2>/dev/null || break; sleep 0.1; done
fp=$(sed -n 's/.*--server-cert \([0-9a-fA-F:]*\).*/\1/p' "$work/server" | head -n 1)
lk=$(pgrep -P "$gs" | head -n 1)
# This start's own keys (a throwaway local voice server; never printed).
key=$(tr '\0' '\n' <"/proc/$lk/environ" 2>/dev/null | sed -n 's/^LIVEKIT_KEYS=\([^:]*\): .*/\1/p')
secret=$(tr '\0' '\n' <"/proc/$lk/environ" 2>/dev/null | sed -n 's/^LIVEKIT_KEYS=[^:]*: //p')
[ -n "$fp" ] && [ -n "$key" ]; check "the server with its voice server" $?

# 2. The app, alone on the server: the echo test page's server test (its
# log is appended to by drive.sh: start it fresh, or an older run's room
# is read below).
rm -f "$out/echo-server.log" "$out/echo.log"
(OCW_APP=target/debug/ocw-desktop OCW_TEST_OUTPUT=off .claude/skills/run-ocw/drive.sh shot "$out/echo-server.jpg" 55 -- \
   --server "127.0.0.1:$game" --server-cert "$fp" --route hills --name "Ines Rouleur" \
   --settings-file "$work/settings.toml" --cmd "set voice.my_voice everybody" --cmd "voice.mute-mic off" --cmd "voice.status" --at "15=voice.status" \
   --cmd "character --body b --hair bun --hair-colour #5D4037 --skin 5" \
   --at "3=voice.echo-test-fake speech" --at "3.5=menu echo-test" --at "5=voice.echo-test server" \
   --at "20=voice.echo-test state" --at "30=voice.echo-test state" --at "40=voice.echo-test state" \
   --at "48=voice.echo-test state" >"$work/drive" 2>&1) &
dr=$!; pids+=("$dr")
connected=1
for _ in $(seq 1 1200); do
  plain "$out/echo-server.log" 2>/dev/null | grep -q "voice: connected to" && { connected=0; break; }
  kill -0 "$dr" 2>/dev/null || break; sleep 0.1
done
check "alone on the server, the page joins the voice call" $connected "$(plain "$out/echo-server.log" 2>/dev/null | grep -i voice | tail -3)"
room=$(plain "$out/echo-server.log" 2>/dev/null | sed -n 's/.*voice: connected to \([^ ]*\).*/\1/p' | head -n 1)

# 3. The Echo bot: the page's server test asked for the own Echo rider.
echo_line=
for _ in $(seq 1 300); do
  echo_line=$(plain "$work/server" | grep 'echo rider placed beside its owner' | head -n 1)
  [ -n "$echo_line" ] && break; kill -0 "$dr" 2>/dev/null || break; sleep 0.1
done
# The latest one after a moment (the page keeps its Echo rider; should it
# ever be replaced, the echo participant joins as the new one).
sleep 2
echo_line=$(plain "$work/server" | grep 'echo rider placed beside its owner' | tail -n 1)
echo_id=$(printf '%s' "$echo_line" | sed -n 's/.*identity=rider-\([0-9]*\).*/\1/p')
owner=$(printf '%s' "$echo_line" | sed -n 's/.*rider=#\([0-9]*\).*/\1/p')
[ -n "$echo_id" ] && [ -n "$owner" ]; check "the page's server test puts the own Echo rider on the road" $? "$echo_line"
if [ -n "$room" ] && [ -n "$echo_id" ]; then
  OCW_LIVEKIT_URL="ws://127.0.0.1:$sig" OCW_LIVEKIT_API_KEY="$key" OCW_LIVEKIT_API_SECRET="$secret" \
    target/debug/examples/echo_participant "$room" "$echo_id" 300 "$owner" >"$work/echo" 2>&1 &
  pids+=("$!")
fi
wait "$dr" 2>/dev/null

# 4. What the page measured.
plain "$out/echo-server.log" | grep -o '{.*"round_trip_ms".*}' | tail -n 1 >"$work/state"
cat "$work/state" | tee -a "$summary"
OCW_S="$(cat "$work/state")" python3 -I -c '
import json, os, sys
s = json.loads(os.environ["OCW_S"] or "{}")
print("mode", s.get("mode"), "server", s.get("server"), "out_hold_db", s.get("out_hold_db"),
      "round_trip_ms", s.get("round_trip_ms"))
ok = s.get("mode") == "Server" and s.get("server") == "speak" and s.get("out_hold_db", -100) > -50 \
     and s.get("round_trip_ms") is not None and 250 <= s["round_trip_ms"] <= 1500
sys.exit(0 if ok else 1)' >"$work/verdict" 2>&1
check "the Echo bot's voice comes back, its level and the round trip measured" $? "$(cat "$work/verdict")"
cat "$work/verdict" | tee -a "$summary"
cp "$work/server" "$out/ocw-server.log"; cp "$work/echo" "$out/echo.log" 2>/dev/null
! grep -qF "$secret" "$out"/*.log; check "the secret is in no log" $?
echo "failures: $fails" | tee -a "$summary"
[ "$fails" = 0 ]
