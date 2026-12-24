#!/usr/bin/env bash
# The streamed world over HTTP end to end (spec 4.7.4 S-2, 4.7.1 W1), on a
# build machine (marge: the preview-signed worlds and the preview key are
# there; the key never leaves it):
#
#   1. a local files site: a published world (hard links of
#      target/web-preview-worlds/worlds/WORLD) and its signed catalogue
#      (`world-builder catalogue --key`), served by `world-builder serve`;
#   2. a fresh cache: *Keep for offline* of the region around the first
#      route's start (`ocw-desktop --keep-region URL --keep-radius-km R`);
#   3. an empty cache rides online from the site (time to start, what is
#      prefetched) and the network is cut mid-ride (the server killed): it
#      rides on in what is cached, the HUD says how far (X11 screenshot);
#   4. the region alone, offline from the start: ridden to the edge of the
#      cached area, where the route turns (X11 and Wayland screenshots, a
#      short video).
#
# Pictures and logs go to test-output/ (drive.sh archives them with
# index.md rows). Never touches the deploy server; builds no world.
#
#   scripts/test-stream-http.sh            (on the build machine)
#   OCW_STREAM_WORLD=europe/andorra/27 scripts/test-stream-http.sh
set -euo pipefail
cd "$(dirname "$0")/.."
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"

SRC=${OCW_STREAM_SRC:-$HOME/src/OCW/target/web-preview-worlds/worlds}
WORLD=${OCW_STREAM_WORLD:-liechtenstein/14}
KEYS=${OCW_PREVIEW_KEYS:-$HOME/.config/ocw/preview-keys}
PORT=${OCW_STREAM_PORT:-47880}
RADIUS_KM=${OCW_KEEP_RADIUS_KM:-2}
CUT_AFTER_S=${OCW_CUT_AFTER_S:-25}
TELEPORT_KM=${OCW_EDGE_TELEPORT_KM:-1.2}   # unless the probe finds the edge
day=$(date +%Y-%m-%d)
OUT=${OCW_STREAM_OUT:-test-output/$day/stream-http}
mkdir -p "$OUT"
# Under target/ (the same disk as the worlds, so hard links work).
mkdir -p target
work=$(mktemp -d "$PWD/target/stream-http.XXXXXX")
serve_pid=
cleanup() {
  [ -n "$serve_pid" ] && kill "$serve_pid" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT
# The app's own empty config, data and activities (spec 11.4; the drive.sh
# runs below name a config of their own each).
. scripts/lib-test-folders.sh
own_test_folders "$work/folders"

[ -d "$SRC/$WORLD" ] || { echo "no published world $SRC/$WORLD" >&2; exit 2; }
key=${OCW_PREVIEW_SIGNING_KEY:-$KEYS/web-preview-2026.key}
[ -f "$key" ] || key=
[ -n "$key" ] || { echo "no signing key in $KEYS" >&2; exit 2; }

echo "== build"
cargo build -q -p world-builder -p ocw-desktop
wb=target/debug/world-builder
app=target/debug/ocw-desktop

echo "== 1. the files site"
site=$work/site
mkdir -p "$site/pkg/$(dirname "$WORLD")"
cp -al "$SRC/$WORLD" "$site/pkg/$WORLD" 2>/dev/null \
  || { rm -rf "$site/pkg/$WORLD"; cp -r "$SRC/$WORLD" "$site/pkg/$WORLD"; }
cp "$SRC/$(dirname "$WORLD")/latest" "$site/pkg/$(dirname "$WORLD")/latest"
$wb catalogue "$site" --key "$key" --root preview | tee "$OUT/catalogue.log"
serve() {
  $wb serve "$site" --bind "127.0.0.1:$PORT" >"$OUT/serve.log" 2>&1 &
  serve_pid=$!
  for _ in $(seq 50); do
    curl -fsS -o /dev/null "http://127.0.0.1:$PORT/catalogue.json" 2>/dev/null && return 0
    sleep 0.1
  done
  echo "the files site did not start" >&2
  exit 1
}
serve
url=http://127.0.0.1:$PORT/pkg/$WORLD/manifest.json
pkg_bytes=$(stat -c %s "$site/pkg/$WORLD"/*.ocwpkg)
echo "package: $((pkg_bytes / 1000000)) MB at $url"

echo "== 2. keep the region for offline (fresh cache)"
region=$work/cache-region
$app --no-audio --world-cache "$region" --keep-region "$url" --keep-radius-km "$RADIUS_KM" \
  | tee "$OUT/keep.log"

# Another seeded rider look per scene (body, kit, bike; made-up name).
look() {
  local dir=$work/cfg-$1
  mkdir -p "$dir"
  python3 -c 'import importlib.util,sys
s=importlib.util.spec_from_file_location("tp","scripts/test-perf.py");m=importlib.util.module_from_spec(s);s.loader.exec_module(m)
print(m.scene_riders("stream-http-"+sys.argv[1]))' "$1" >"$dir/riders.toml"
  echo "$dir"
}

common=(--no-audio --power 450 --cmd "time 2026-06-20 11:00" --cmd "world.stream")
drive=.claude/skills/run-ocw/drive.sh

echo "== 3. online from the site (an empty cache), the network cut ${CUT_AFTER_S} s into the ride"
online=$work/cache-online
log3=$OUT/online-then-cut.log
rm -f "$log3"
(
  # The cut comes after the ride started (drive.sh may build first).
  for _ in $(seq 1200); do
    grep -q "world streaming: started" "$log3" 2>/dev/null && break
    sleep 0.5
  done
  sleep "$CUT_AFTER_S"
  kill "$serve_pid" 2>/dev/null
  echo "network cut"
) &
cutter=$!
OCW_CONFIG_DIR=$(look online) $drive shot "$OUT/online-then-cut.jpg" $((CUT_AFTER_S + 30)) -- \
  --world "$url" --world-cache "$online" "${common[@]}" --cmd "camera.mode chase"
wait "$cutter" || true
serve_pid=
grep -E "streamed from|world streaming: started|cannot be reached|files site:" "$log3" \
  | sed 's/\x1b\[[0-9;]*m//g' | cut -c1-700 | tail -n 8 || true

echo "== 4. the region alone, offline from the start, to its edge"
# A probe: how far the cache reaches from the route's 1.2 km.
probe=$work/probe.jpg
OCW_TEST_OUTPUT=$work/probe-out OCW_CONFIG_DIR=$(look probe) $drive shot "$probe" 25 -- \
  --world "$url" --world-cache "$region" "${common[@]}" --cmd "teleport 1.2" >/dev/null 2>&1 || true
ahead_km=$(grep -oE "cached for [0-9.]+ km ahead" "$work/probe.log" | tail -n 1 | grep -oE "[0-9.]+" || true)
if [ -n "$ahead_km" ]; then
  TELEPORT_KM=$(python3 -c "print(round(max(0.0, 1.2 + $ahead_km - 0.25), 2))")
fi
echo "cached ahead of 1.2 km: ${ahead_km:-?} km; the offline ride starts at $TELEPORT_KM km"
OCW_CONFIG_DIR=$(look x11) $drive shot "$OUT/offline-region-x11.jpg" 45 -- \
  --world "$url" --world-cache "$region" "${common[@]}" --cmd "teleport $TELEPORT_KM"
OCW_CONFIG_DIR=$(look wayland) $drive shot-wayland "$OUT/offline-region-wayland.jpg" 45 -- \
  --world "$url" --world-cache "$region" "${common[@]}" --cmd "teleport $TELEPORT_KM" \
  --cmd "camera.mode side"
OCW_CONFIG_DIR=$(look video) $drive video "$OUT/offline-region.mp4" 10 -- \
  --world "$url" --world-cache "$region" "${common[@]}" --cmd "teleport $TELEPORT_KM"
grep -E "cannot be reached|Offline|End of the cached|U-turn|turn" "$OUT/offline-region-x11.log" \
  | sed 's/\x1b\[[0-9;]*m//g' | cut -c1-500 | tail -n 12 || true
echo "done: $OUT"
