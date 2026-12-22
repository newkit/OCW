#!/usr/bin/env bash
# The game server on the earth root, for real (spec 4.7.5 *E4d – built*),
# on a Linux build machine with an earth folder (e.g. the E4c scratch
# earth of Liechtenstein and Andorra on leela):
#
#   1. a local files site (`world-builder serve`) serving the earth folder;
#   2. `ocw-server` on the earth's `latest` with a room at a place of each
#      region of the one earth (Bad Herrenalb, Vaduz, Andorra la Vella, El
#      Portillo; spec 4.7.5 *E4e – built*), its join info naming the earth
#      version, its root's SHA-256, `earth_root` and each room's start;
#   3. the desktop joins each room by its join info (`--join public`, the
#      room's join info URL in `net.public_server`) with fresh config,
#      cache and data folders, a varied rider, the virtual trainer and no
#      sound, on Wayland (headless weston): a picture of each ride.
#
# The join infos, the server's log and the app logs and pictures go to
# test-output/DAY/earth-server/. Never touches a deploy server.
#
#   scripts/test-earth-server.sh EARTH_DIR [PORT]
#   e.g. scripts/remote.sh leela run 'scripts/test-earth-server.sh ~/e4c-check/run-20261221-113244/site/earth'
#
# OCW_EARTH_ROOMS overrides the rooms: "ID=LAT,LON[=NAME] …" (e.g. for an
# earth of two regions "vaduz=47.1410,9.5209 andorra=42.5078,1.5218");
# OCW_EARTH_NO_RIDE=1 leaves out step 3 (the server and its rooms only).
set -euo pipefail
cd "$(dirname "$0")/.."
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
export OCW_AUDIO=off
EARTH=${1:?usage: test-earth-server.sh EARTH_DIR [PORT]}
case $EARTH in /*) ;; *) EARTH=$PWD/$EARTH ;; esac
EARTH=${EARTH%/}
[ -f "$EARTH/root.json" ] && [ -f "$EARTH/latest" ] && [ -d "$EARTH/versions" ] \
  || { echo "$EARTH: no earth folder (root.json, latest, versions/)" >&2; exit 2; }
PORT=${2:-47970}
ROOMS=${OCW_EARTH_ROOMS:-"herrenalb=48.7985,8.4360=Bad+Herrenalb vaduz=47.1410,9.5209=Vaduz andorra=42.5078,1.5218=Andorra+la+Vella teide=28.3045,-16.5665=El+Portillo"}
day=$(date +%Y-%m-%d)
OUT=${OCW_EARTH_OUT:-test-output/$day/earth-server}
mkdir -p "$OUT" target
work=$(mktemp -d "$PWD/target/earth-server.XXXXXX")
pids=()
cleanup() {
  for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done
  rm -rf "$work"
}
trap cleanup EXIT
echo "== build"
cargo build -q --release -p world-builder -p ocw-desktop -p ocw-server
tdir=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
wb=$tdir/release/world-builder
srv=$tdir/release/ocw-server
export OCW_APP=$tdir/release/ocw-desktop

echo "== 1. the files site"
site=$(dirname "$EARTH")
$wb serve "$site" --bind "127.0.0.1:$PORT" >"$OUT/serve.log" 2>&1 &
pids+=($!)
root=http://127.0.0.1:$PORT/$(basename "$EARTH")/root.json
for _ in $(seq 50); do curl -fsS -o /dev/null "$root" 2>/dev/null && break; sleep 0.1; done
kill -0 "${pids[-1]}" 2>/dev/null || { echo "FAIL: the files site did not start" >&2; cat "$OUT/serve.log" >&2; exit 1; }
echo "earth root $root, latest $(curl -fsS "http://127.0.0.1:$PORT/$(basename "$EARTH")/latest")" | tee "$OUT/site.txt"

echo "== 2. the game server on the earth, with rooms"
game=$((PORT + 1)); web=$((PORT + 2)); http=$((PORT + 3))
first=${ROOMS%% *}; at=$(echo "$first" | cut -d= -f2)
args=()
for r in $ROOMS; do
  id=${r%%=*}; ll=$(echo "$r" | cut -d= -f2)
  name=$(echo "$r" | cut -s -d= -f3)
  args+=(--room "$id=#$ll${name:+,${name//+/ }}")
done
$srv --listen "127.0.0.1:$game" --webtransport "127.0.0.1:$web" --join-http "127.0.0.1:$http" \
  --join-upstream none --voice-public-host 127.0.0.1 --tls-dir "$work/tls" --bots 2 \
  --world "$EARTH/latest#$at" --earth-root-url "$root" "${args[@]}" >"$OUT/server.log" 2>&1 &
pids+=($!)
join=http://127.0.0.1:$http/join.json
ok=0
for _ in $(seq 600); do
  if curl -fsS "$join" 2>/dev/null | python3 -I -c 'import json,sys
j=json.load(sys.stdin); rs=j.get("rooms",[])
sys.exit(0 if j.get("earth_version") and rs and all(r.get("state")=="open" for r in rs) else 1)' 2>/dev/null; then ok=1; break; fi
  kill -0 "${pids[-1]}" 2>/dev/null || break
  sleep 0.5
done
curl -fsS "$join" >"$OUT/join-main.json" || true
[ $ok = 1 ] || { echo "FAIL: the server's rooms did not open" >&2; tail -30 "$OUT/server.log" >&2; exit 1; }
python3 -I -c 'import json,sys
j=json.load(open(sys.argv[1]))
print("main: earth", j["earth_version"], j["earth_root_sha256"][:12], "root", j.get("earth_root"), "start", j.get("start"))
for r in j["rooms"]:
    print("room", r["id"], r["state"], "earth", r.get("earth_version"), (r.get("earth_root_sha256") or "")[:12], "start", r.get("start"))' "$OUT/join-main.json" | tee "$OUT/rooms.txt"
for r in $ROOMS; do
  id=${r%%=*}
  curl -fsS "$join?room=$id" >"$OUT/join-$id.json"
done

[ -z "${OCW_EARTH_NO_RIDE:-}" ] || { echo "done (rooms only): $OUT"; exit 0; }
echo "== 3. the desktop joins each room by its join info"
rc=0
for r in $ROOMS; do
  id=${r%%=*}
  cfg=$work/cfg-$id
  mkdir -p "$cfg"
  python3 -c 'import importlib.util,sys
s=importlib.util.spec_from_file_location("tp","scripts/test-perf.py");m=importlib.util.module_from_spec(s);s.loader.exec_module(m)
print(m.scene_riders("earth-server-"+sys.argv[1]))' "$id" >"$cfg/riders.toml" 2>/dev/null || rm -f "$cfg/riders.toml"
  cat >"$cfg/ocw.toml" <<EOF
[settings.net]
public_server = "$join?room=$id"

[settings.worlds]
extra_hosts = "127.0.0.1:$PORT"
EOF
  echo "-- room $id"
  if OCW_CONFIG_DIR=$cfg OCW_DATA_DIR=$work/data-$id OCW_WORLD_CACHE=$work/cache-$id OCW_HOME=$work/home-$id \
    OCW_TEST_OUTPUT=off .claude/skills/run-ocw/drive.sh shot-wayland "$OUT/join-$id.jpg" 75 -- \
    --virtual --no-audio --bots 0 --join public >"$OUT/join-$id-drive.log" 2>&1; then
    ls -l "$OUT/join-$id.jpg"
  else
    echo "FAILED: join $id" >&2; rc=1
  fi
  grep -hE "earth|joined|not joined|Welcome|version|refus" "$OUT/join-$id.log" "$OUT/join-$id-drive.log" 2>/dev/null \
    | sed 's/\x1b\[[0-9;]*m//g' | cut -c1-400 | head -n 20 | tee "$OUT/join-$id-summary.txt"
done
grep -E "earth|room|loading|opened|version" "$OUT/server.log" | sed 's/\x1b\[[0-9;]*m//g' | cut -c1-300 | head -40 > "$OUT/server-summary.txt" || true
echo "done: $OUT"
exit $rc
