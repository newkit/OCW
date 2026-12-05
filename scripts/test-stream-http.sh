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
#   3. a copy of that cache rides online from the site and the network is
#      cut mid-ride (the server killed): it rides on in what is cached, the
#      HUD says how far (X11 screenshot);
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
TELEPORT_KM=${OCW_EDGE_TELEPORT_KM:-1.2}
day=$(date +%Y-%m-%d)
OUT=${OCW_STREAM_OUT:-test-output/$day/stream-http}
mkdir -p "$OUT"
work=$(mktemp -d "${TMPDIR:-/tmp}/ocw-stream-http.XXXXXX")
serve_pid=
cleanup() {
  [ -n "$serve_pid" ] && kill "$serve_pid" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

[ -d "$SRC/$WORLD" ] || { echo "no published world $SRC/$WORLD" >&2; exit 2; }
key=$(ls "$KEYS"/signing*.key 2>/dev/null | head -n 1 || true)
[ -n "$key" ] || { echo "no signing key in $KEYS" >&2; exit 2; }

echo "== build"
cargo build -q -p world-builder -p ocw-desktop
wb=target/debug/world-builder
app=target/debug/ocw-desktop

echo "== 1. the files site"
site=$work/site
mkdir -p "$site/pkg/$(dirname "$WORLD")"
cp -al "$SRC/$WORLD" "$site/pkg/$WORLD" 2>/dev/null || cp -r "$SRC/$WORLD" "$site/pkg/$WORLD"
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
online=$work/cache-online
cp -a "$region" "$online"

common=(--no-audio --power 450 --cmd "world.stream")
echo "== 3. online from the site, the network cut after ${CUT_AFTER_S} s"
( sleep "$CUT_AFTER_S"; kill "$serve_pid" 2>/dev/null; echo "network cut" ) &
cutter=$!
.claude/skills/run-ocw/drive.sh shot "$OUT/online-then-cut.jpg" $((CUT_AFTER_S + 20)) -- \
  --world "$url" --world-cache "$online" "${common[@]}" --cmd "camera.mode chase"
wait "$cutter" || true
serve_pid=
grep -E "world streaming|files site|Offline|world package" "$OUT/online-then-cut.log" | tail -n 12 || true

echo "== 4. the region alone, offline from the start, to its edge"
.claude/skills/run-ocw/drive.sh shot "$OUT/offline-region-x11.jpg" 40 -- \
  --world "$url" --world-cache "$region" "${common[@]}" --cmd "teleport $TELEPORT_KM"
.claude/skills/run-ocw/drive.sh shot-wayland "$OUT/offline-region-wayland.jpg" 40 -- \
  --world "$url" --world-cache "$region" "${common[@]}" --cmd "teleport $TELEPORT_KM" \
  --cmd "camera.mode side"
.claude/skills/run-ocw/drive.sh video "$OUT/offline-region.mp4" 8 -- \
  --world "$url" --world-cache "$region" "${common[@]}" --cmd "teleport $TELEPORT_KM"
grep -E "world streaming|Offline|cached|U-turn" "$OUT/offline-region-x11.log" | tail -n 12 || true
echo "done: $OUT"
