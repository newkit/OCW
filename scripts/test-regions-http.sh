#!/usr/bin/env bash
# World → Download worlds end to end over HTTP (spec 4.7.4 R-2 on S-2's
# files site), on a build machine (marge: the preview-signed worlds and the
# preview key are there; the key never leaves it):
#
#   1. a local files site: a published world (hard links of
#      target/web-preview-worlds/worlds/WORLD) and its signed catalogue,
#      served by `world-builder serve`;
#   2. the desktop on a built-in test route with a fresh world cache and
#      no package of the world on this computer: the Regions page selects
#      the ready-made region and downloads it (`region download`, the
#      page's Download row) from the files site – the manifest verified by
#      the trust store, every chunk by its SHA-256 – and shows it kept
#      (Wayland screenshot; the download's page on X11);
#   3. the kept region on disk: the record says done, every chunk file's
#      name is its SHA-256;
#   4. the world ridden from the site with that cache: its tiles come from
#      the kept region, not the network (`world.stream`'s "regions … MB").
#
# Pictures and logs go to test-output/ (drive.sh archives them with
# index.md rows). Never touches the deploy server; builds no world.
#
#   scripts/test-regions-http.sh            (on the build machine)
#   OCW_REGIONS_WORLD=europe/andorra/27 OCW_REGIONS_REGION=ready:andorra scripts/test-regions-http.sh
set -euo pipefail
cd "$(dirname "$0")/.."
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"

SRC=${OCW_STREAM_SRC:-$HOME/src/OCW/target/web-preview-worlds/worlds}
WORLD=${OCW_REGIONS_WORLD:-liechtenstein/14}
REGION=${OCW_REGIONS_REGION:-ready:liechtenstein}
KEYS=${OCW_PREVIEW_KEYS:-$HOME/.config/ocw/preview-keys}
PORT=${OCW_REGIONS_PORT:-47881}
day=$(date +%Y-%m-%d)
OUT=${OCW_REGIONS_OUT:-test-output/$day/regions-http}
mkdir -p "$OUT"
mkdir -p target
work=$(mktemp -d "$PWD/target/regions-http.XXXXXX")
serve_pid=
cleanup() {
  [ -n "$serve_pid" ] && kill "$serve_pid" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

[ -d "$SRC/$WORLD" ] || { echo "no published world $SRC/$WORLD" >&2; exit 2; }
key=${OCW_PREVIEW_SIGNING_KEY:-$KEYS/web-preview-2026.key}
[ -f "$key" ] || { echo "no signing key in $KEYS" >&2; exit 2; }

echo "== build"
cargo build -q -p world-builder -p ocw-desktop
wb=target/debug/world-builder

echo "== 1. the files site"
site=$work/site
mkdir -p "$site/pkg/$(dirname "$WORLD")"
cp -al "$SRC/$WORLD" "$site/pkg/$WORLD" 2>/dev/null \
  || { rm -rf "$site/pkg/$WORLD"; cp -r "$SRC/$WORLD" "$site/pkg/$WORLD"; }
cp "$SRC/$(dirname "$WORLD")/latest" "$site/pkg/$(dirname "$WORLD")/latest"
$wb catalogue "$site" --key "$key" --root preview | tee "$OUT/catalogue.log"
$wb serve "$site" --bind "127.0.0.1:$PORT" >"$OUT/serve.log" 2>&1 &
serve_pid=$!
for _ in $(seq 50); do
  curl -fsS -o /dev/null "http://127.0.0.1:$PORT/catalogue.json" 2>/dev/null && break
  sleep 0.1
done
export OCW_WORLD_CATALOGUE=http://127.0.0.1:$PORT/catalogue.json
url=http://127.0.0.1:$PORT/pkg/$WORLD/manifest.json

# Another seeded rider look per scene (body, kit, bike; made-up name).
look() {
  local dir=$work/cfg-$1
  mkdir -p "$dir"
  python3 -c 'import importlib.util,sys
s=importlib.util.spec_from_file_location("tp","scripts/test-perf.py");m=importlib.util.module_from_spec(s);s.loader.exec_module(m)
print(m.scene_riders("regions-http-"+sys.argv[1]))' "$1" >"$dir/riders.toml"
  echo "$dir"
}
drive=.claude/skills/run-ocw/drive.sh
cache=$work/cache

echo "== 2. World → Download worlds: $REGION from the files site"
OCW_CONFIG_DIR=$(look page) $drive shot-wayland "$OUT/regions-page-wayland.jpg" 20 -- \
  --no-audio --route hills --world-cache "$cache" --cmd "time 2026-06-20 11:00" \
  --at "2=region select $REGION" --at "3=region download" \
  --at "4=menu regions" --at "4.5=menu down" --at "5=menu down" --at "12=region show"
grep -E "region|Download|kept|downloading" "$OUT/regions-page-wayland.log" \
  | sed 's/\x1b\[[0-9;]*m//g' | cut -c1-300 | tail -n 12 || true
# (X11 on a loaded machine draws its first frames slowly: a later shot.)
OCW_CONFIG_DIR=$(look list) $drive shot "$OUT/regions-download-page-x11.jpg" 35 -- \
  --no-audio --route hills --world-cache "$cache" --cmd "time 2026-09-02 17:30" \
  --at "2=menu region-downloads" --at "3=menu select"

echo "== 3. the kept region on disk"
python3 - "$cache/regions" "$REGION" <<'EOF' | tee "$OUT/kept.txt"
import hashlib, json, os, sys
root, region = sys.argv[1], sys.argv[2]
rec = json.load(open(os.path.join(root, "regions.json")))
r = next(r for r in rec["regions"] if r["request"]["id"] == region)
state = r["state"]
files = []
for d, _, names in os.walk(os.path.join(root, "chunks")):
    files += [os.path.join(d, n) for n in names if not n.endswith(".part")]
bad = [f for f in files if hashlib.sha256(open(f, "rb").read()).hexdigest() != os.path.basename(f)]
size = sum(os.path.getsize(f) for f in files)
print(f"{region}: state {state}, {len(files)} chunks, {size / 1e6:.1f} MB, {len(bad)} not matching their SHA-256")
ok = state == "Done" and files and not bad
print("KEPT_OK" if ok else "KEPT_FAILED")
sys.exit(0 if ok else 1)
EOF

echo "== 4. the world from the site, its tiles from the kept region"
OCW_CONFIG_DIR=$(look ride) $drive shot "$OUT/ride-from-region-x11.jpg" 25 -- \
  --no-audio --world "$url" --world-cache "$cache" --power 300 \
  --cmd "time 2026-06-20 11:00" --cmd "world.stream"
line=$(grep -E "files site: .*regions" "$OUT/ride-from-region-x11.log" | sed 's/\x1b\[[0-9;]*m//g' | tail -n 1 || true)
echo "${line:0:600}"
regions_mb=$(grep -oE "regions [0-9.]+ MB" <<<"$line" | grep -oE "[0-9.]+" || echo 0)
python3 -c "import sys; sys.exit(0 if float('$regions_mb') > 0 else 1)" \
  && echo "RIDE_OK: $regions_mb MB of the ride from the kept region" \
  || { echo "RIDE_FAILED: no tile from the kept region"; exit 1; }
echo "done: $OUT"
