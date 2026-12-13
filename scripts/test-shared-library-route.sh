#!/usr/bin/env bash
# A shared ride on a route of the route library (spec 2.7 Q2 (a)): the host's
# app matches the chosen library route onto its package and sends the server
# the edge list; the server checks it against its own package and switches;
# every rider rides it. Pictures of the host's desktop app on the library
# route with the server's bot beside it (two varied riders), with a fresh
# config and data folder, the virtual trainer, no sound and no network
# (OCW_ROUTE_LIBRARY=off: the library comes from a local test tree in the
# world cache, signed by a test key whose root the run trusts).
#
#   scripts/test-shared-library-route.sh PACKAGE OUT_DIR
#
# OUT_DIR/shared-library-route.jpg (the host's view after the switch); the
# switch and join lines of the logs are printed (the logs stay out of OUT_DIR).
set -euo pipefail
cd "$(dirname "$0")/.."
export OCW_AUDIO=off OCW_ROUTE_LIBRARY=off
pkg=$(realpath "$1")
out=$2
mkdir -p "$out"
stem=$(basename "$pkg" .ocwpkg)
cargo build -q --release -p world-builder -p ocw-server -p ocw-desktop
WB=$PWD/target/release/world-builder
work=$(mktemp -d "${TMPDIR:-/tmp}/ocw-sharedlib.XXXXXX")
server_pid=
cleanup() {
  [ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT
id=$(python3 -I -c '
import json, sys
def find(v):
    if isinstance(v, dict):
        if "id" in v and "files" in v:
            return v["id"]
        for x in v.values():
            r = find(x)
            if r:
                return r
    return None
print(find(json.load(open(sys.argv[1]))) or "")
' "$pkg.manifest.json")
[ -n "$id" ] || { echo "no package id in $pkg.manifest.json" >&2; exit 1; }
short=${id##*/}
echo "package $pkg, id $id"
# The library: a route on the package's roads that is not a package route.
lib=$work/lib
mkdir -p "$lib"
cp "$pkg" "$work/extra.ocwpkg"
cp "$pkg.manifest.json" "$work/extra.ocwpkg.manifest.json"
$WB route --world "$work/extra.ocwpkg" --name "Schaan - Planken" --from 47.1650,9.5095 --to 47.1855,9.5440
$WB routes --world "$work/extra.ocwpkg" --export-dir "$work/extra"
cp "$work/extra/Schaan_-_Planken.gpx" "$lib/schaan-planken.gpx"
$WB keys init-root --name "Route library test root" --dir "$work/keys"
$WB keys new-signing --name routes-test --root "$work/keys/root.key" --days 2 --out "$work/keys/routes.key"
$WB route-index --world "$id" --gpx-dir "$lib" --out "$work/cache/routes" --key "$work/keys/routes.key"
route_id="$short/schaan-planken"
# The server: a free ride on the package with one bot (its own varied look).
port=$((47900 + RANDOM % 80))
target/release/ocw-server --listen "127.0.0.1:$port" --tls-dir "$work/tls" --bots 1 \
  --world "$pkg" --allow-unsigned --seconds 150 >"$work/server.log" 2>&1 &
server_pid=$!
fp=
for _ in $(seq 1 120); do
  fp=$(grep -oE -- '--server-cert [0-9a-f]{64}' "$work/server.log" | head -n 1 | awk '{print $2}') || true
  [ -n "$fp" ] && break
  sleep 0.5
done
[ -n "$fp" ] || { tail -30 "$work/server.log"; echo "the server did not start" >&2; exit 1; }
# The host: a fictional rider of its own look.
mkdir -p "$work/host/config" "$work/host/data"
cat >"$work/host/config/riders.toml" <<'EOF'
active = "Ada Rider"
[[rider]]
name = "Ada Rider"
weight_kg = 61.0
height_cm = 168.0
bike = "road"
frame_color = "#00897B"
jersey_color = "#FDD835"
kit = "sash"
kit_second = "#3949AB"
helmet_color = "#212121"
body_build = "slim"
skin = 3
hair = 4
hair_color = "#B71C1C"
glasses = 2
EOF
# Choose the library route at 6 s (the host asks the server; everyone joins
# again on it), the picture at 55 s from the chase camera.
OCW_CONFIG_DIR="$work/host/config" OCW_DATA_DIR="$work/host/data" \
  OCW_PROFILE=release OCW_SIZE=1920x1080 \
  .claude/skills/run-ocw/drive.sh shot "$out/shared-library-route.jpg" 55 -- \
  --virtual --power 220 --server "127.0.0.1:$port" --server-cert "$fp" \
  --world "$pkg" --allow-unsigned --world-cache "$work/cache" \
  --trust-root "$work/keys/root.pub.json" \
  --at "6=ride.library-route $route_id" >"$work/desktop.log" 2>&1 || {
  tail -40 "$work/desktop.log"
  exit 1
}
grep -E "library route|route the host|world switch|world switched|asked the server|joined|edges" \
  "$work/server.log" "$work/desktop.log" | tail -20 || true
grep -q "world switched" "$work/server.log" || { echo "the server did not switch" >&2; exit 1; }
ls -la "$out"
