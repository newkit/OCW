#!/usr/bin/env bash
# Stream on join, before / after (spec 4.7.4 Q4 (a), 4.7.1 W1), on a build
# machine with the preview-signed worlds (marge):
#
#   1. a local files site (`world-builder serve`) with a published world;
#   2. a local game server riding that world, its join info naming the
#      site's manifest (`ocw-server --join-http … --world-manifest-url`);
#   3. "before": a desktop with an empty world cache and
#      `worlds.streaming = "off"` joins it (`--join public`, the join info
#      URL in `net.public_server`): the whole package is downloaded first;
#   4. "after": the same with streaming on (the default): the world streams
#      into the cache and the ride starts after its first 5 km.
#
# Screenshots of the app window (drive.sh), the app logs and the files
# site's byte counts go to test-output/DAY/stream-join/. Fresh config and
# cache folders, the virtual trainer, no sound. Never touches a deploy
# server.
#
#   scripts/test-stream-join.sh
#   OCW_STREAM_WORLD=europe/andorra/27 scripts/test-stream-join.sh
#   OCW_STREAM_JOIN_INFO=https://HOST:PORT/join.json scripts/test-stream-join.sh
#     (a real server instead of 1. and 2.: only the streaming run, its
#     files site added to worlds.extra_hosts; only read from it)
set -euo pipefail
cd "$(dirname "$0")/.."
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
export OCW_AUDIO=off

SRC=${OCW_STREAM_SRC:-$HOME/src/OCW/target/web-preview-worlds/worlds}
WORLD=${OCW_STREAM_WORLD:-liechtenstein/14}
PORT=${OCW_STREAM_PORT:-47960}
day=$(date +%Y-%m-%d)
OUT=${OCW_STREAM_OUT:-test-output/$day/stream-join}
mkdir -p "$OUT" target
work=$(mktemp -d "$PWD/target/stream-join.XXXXXX")
pids=()
cleanup() {
  for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done
  rm -rf "$work"
}
trap cleanup EXIT
REAL=${OCW_STREAM_JOIN_INFO:-}
extra=none
echo "== build"
cargo build -q -p world-builder -p ocw-desktop -p ocw-server
if [ -z "$REAL" ]; then
[ -d "$SRC/$WORLD" ] || { echo "no published world $SRC/$WORLD" >&2; exit 2; }
wb=target/debug/world-builder
srv=target/debug/ocw-server

echo "== 1. the files site"
site=$work/site
mkdir -p "$site/pkg/$(dirname "$WORLD")"
cp -al "$SRC/$WORLD" "$site/pkg/$WORLD" 2>/dev/null \
  || { rm -rf "$site/pkg/$WORLD"; cp -r "$SRC/$WORLD" "$site/pkg/$WORLD"; }
$wb serve "$site" --bind "127.0.0.1:$PORT" >"$OUT/serve.log" 2>&1 &
pids+=($!)
manifest=http://127.0.0.1:$PORT/pkg/$WORLD/manifest.json
for _ in $(seq 50); do curl -fsS -o /dev/null "$manifest" 2>/dev/null && break; sleep 0.1; done
kill -0 "${pids[-1]}" 2>/dev/null || { echo "FAIL: the files site did not start (port $PORT taken?)" >&2; cat "$OUT/serve.log" >&2; exit 1; }
pkg=$(ls "$site/pkg/$WORLD"/*.ocwpkg)
pkg_bytes=$(stat -c %s "$pkg")
echo "package: $pkg_bytes bytes; manifest $manifest" | tee "$OUT/site.txt"

echo "== 2. the game server"
game=$((PORT + 1)); web=$((PORT + 2)); http=$((PORT + 3))
$srv --listen "127.0.0.1:$game" --webtransport "127.0.0.1:$web" --join-http "127.0.0.1:$http" \
  --join-upstream none --voice-public-host 127.0.0.1 --tls-dir "$work/tls" --bots 2 \
  --world "$pkg" --world-manifest-url "$manifest" >"$OUT/server.log" 2>&1 &
pids+=($!)
join=http://127.0.0.1:$http/join.json
for _ in $(seq 300); do curl -fsS -o /dev/null "$join" 2>/dev/null && break; sleep 0.2; done
curl -fsS "$join" | tee "$OUT/join.json"
echo
grep -q '"world_manifest"' "$OUT/join.json" || { echo "FAIL: no world_manifest in the join info" >&2; exit 1; }
else
  join=$REAL
  curl -fsS "$join" | python3 -I -c 'import json,sys
j=json.load(sys.stdin)
print(json.dumps({k: j.get(k) for k in ("world","world_version","world_sha256","world_manifest","route")}, indent=1))
print("rooms:", [(r.get("id"), r.get("world_manifest")) for r in j.get("rooms", [])])' | tee "$OUT/real-join.txt"
  m=$(curl -fsS "$join" | python3 -I -c 'import json,sys; print(json.load(sys.stdin).get("world_manifest",""))')
  [ -n "$m" ] || { echo "FAIL: no world_manifest in $join" >&2; exit 1; }
  extra=$(python3 -I -c 'import sys,urllib.parse as u; p=u.urlsplit(sys.argv[1]); print(p.netloc)' "$m")
fi

# A run: fresh config (with the settings) and an empty world cache.
ride() { # NAME STREAMING SECONDS
  local cfg=$work/cfg-$1 cache=$work/cache-$1
  mkdir -p "$cfg"
  python3 -c 'import importlib.util,sys
s=importlib.util.spec_from_file_location("tp","scripts/test-perf.py");m=importlib.util.module_from_spec(s);s.loader.exec_module(m)
print(m.scene_riders("stream-join-"+sys.argv[1]))' "$1" >"$cfg/riders.toml" 2>/dev/null || rm -f "$cfg/riders.toml"
  cat >"$cfg/ocw.toml" <<EOF
[settings.net]
public_server = "$join"

[settings.worlds]
streaming = "$2"
extra_hosts = "$extra"
EOF
  OCW_CONFIG_DIR=$cfg OCW_HOME=$work/home-$1 .claude/skills/run-ocw/drive.sh shot "$OUT/$1.jpg" "$3" -- \
    --virtual --no-audio --world-cache "$cache" --join public \
    --cmd "time 2026-06-20 11:00" --cmd "world.stream" >"$OUT/$1-drive.log" 2>&1 || true
  cp "$OUT/$1.log" "$OUT/$1-app.log" 2>/dev/null || true
  {
    echo "run $1 (worlds.streaming = $2)"
    du -sb "$cache" 2>/dev/null | awk '{print "world cache on disk: " $1 " bytes"}'
    find "$cache" -name '*.ocwpkg' -printf 'installed package: %p %s bytes\n' 2>/dev/null
    grep -hE "downloaded .* for the join|streams on join|streaming the server|world streaming: started|files site:|game server: joined|not joined|world package " \
      "$OUT/$1.log" "$OUT/$1-drive.log" 2>/dev/null | sed 's/\x1b\[[0-9;]*m//g' | cut -c1-600 | head -n 20
  } | tee "$OUT/$1-summary.txt"
}

if [ -n "$REAL" ]; then
  echo "== a real join, streaming on"
  ride real-after on "${OCW_STREAM_SECONDS:-90}"
else
  echo "== 3. before: streaming off (download on join)"
  ride before off 90
  echo "== 4. after: streaming on (stream on join)"
  ride after on 45
fi
echo "done: $OUT"
