#!/usr/bin/env bash
# Two riders in their own cycling glasses (spec 14 Phase 4, 4C *Cycling
# glasses*): ocw-server on this machine and two apps joined over QUIC, so
# the second rider's pair, lens and frame colour come through the server.
# A picture from the front and a short video; made-up riders. On marge or
# leela (GPU), Wayland. Output: DIR (default test-output/glasses-two).
set -u
cd "$(dirname "$0")/.."
export OCW_AUDIO=off
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
out=${1:-test-output/glasses-two}
mkdir -p "$out"
work=$(mktemp -d)
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null; done; sleep 0.5
            for p in "${pids[@]}"; do kill -9 "$p" 2>/dev/null; done; rm -rf "$work"; }
trap cleanup EXIT
cargo build -q -p ocw-server -p ocw-desktop || exit 1
port=$(python3 -I -c 'import socket
s=socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
target/debug/ocw-server --listen "127.0.0.1:$port" --bots 0 --test-route hills >"$out/server.log" 2>&1 &
gs=$!; pids+=("$gs")
for _ in $(seq 1 600); do grep -q "Clients connect with" "$out/server.log" && break; kill -0 "$gs" 2>/dev/null || break; sleep 0.1; done
fp=$(sed -n 's/.*--server-cert \([0-9a-fA-F:]*\).*/\1/p' "$out/server.log" | head -n 1)
rider() { # FILE NAME KG CM BIKE
  printf 'active = "%s"\n[[rider]]\nname = "%s"\nweight_kg = %s.0\nheight_cm = %s.0\nbike = "%s"\n' "$2" "$2" "$3" "$4" "$5" >"$1"
}
mkdir -p "$work/a" "$work/b"
rider "$work/a/riders.toml" "Ada Rider" 58 168 road
rider "$work/b/riders.toml" "Finn Gravel" 72 180 road-aero
join=(--virtual --server "127.0.0.1:$port" --server-cert "$fp" --route hills)
drive() { OCW_TEST_OUTPUT=off OCW_APP=target/debug/ocw-desktop .claude/skills/run-ocw/drive.sh "$@"; }
b=(--power 160 --at "1=character --body a --shape slim --face long --hair short-textured --hair-colour blond --skin 3 --beard stubble"
   --at "1.2=kit.design --pattern chevrons --jersey #3949AB --second #F2F2EE --helmet #E53935"
   --at "1.4=workshop.buy glasses.shield-half.upper")
a=(--power 160 --at "1=character --body b --face oval --face-slider 1 --hair ponytail --hair-colour auburn --skin 2 --lips rose --glasses-frame #E53935"
   --at "1.2=kit.design --pattern band --jersey #1E88E5 --second #F2F2EE --helmet #F2F2EE"
   --at "1.4=workshop.buy glasses.shield-full.top"
   --at "0.5=hud off" --at "0.5=hud.profile off" --at "6=camera.orbit 168 5 3.2")
OCW_CONFIG_DIR=$work/b OCW_DATA_DIR=$work/b/data drive shot-wayland "$out/other.jpg" 90 -- "${join[@]}" "${b[@]}" &
pids+=("$!")
sleep 4
OCW_CONFIG_DIR=$work/a OCW_DATA_DIR=$work/a/data drive shot-wayland "$out/two-riders.jpg" 25 -- "${join[@]}" "${a[@]}"
grep -hE "console:|refus" "$out/two-riders.log" "$out/other.log" 2>/dev/null | sed 's/\x1b\[[0-9;]*m//g' | tail -20
