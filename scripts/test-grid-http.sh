#!/usr/bin/env bash
# The global grid hosted on a files site, end to end (spec 4.7.4 S-3e), on a
# build machine (marge). Never touches the deploy server: the publish runs
# against a local folder standing in for it (scripts/deploy-server.sh with a
# made-up machine entry and the deploy tests' fake ssh / rsync).
#
#   1. a signed Liechtenstein test grid (scripts/grid-test-world.sh
#      liechtenstein: UTM build, cut into tiles and graph blocks, signed with
#      the made-up test root in data/grid-test/keys/) and a second version
#      of it (the same files, signed again as another version);
#   2. publish-grid --dry-run (nothing changes there), publish-grid (every
#      file by its SHA-256 into grid/objects/, the version as hard links,
#      latest moved last), the second version (only its root is new: nothing
#      else is sent), rollback-grid and forth again;
#   3. the published folder served like the files site: by Caddy with the
#      deploy kit's own grid rules when caddy is there (OCW_CADDY=PATH, or on
#      PATH), else by `world-builder serve`; the headers checked with curl
#      (immutable tiles, revalidated latest and roots, CORS / CORP, ranges,
#      compressed JSON, hidden bookkeeping);
#   4. the desktop streams `…/worlds/grid/latest` (X11 and Wayland
#      screenshots, a short video), a second start from the cache;
#   5. the browser app (target/web, `make web`) streams the same grid
#      (scripts/test-web.py --world …/grid/latest), unless OCW_GRID_WEB=0
#      (OCW_GRID_DESKTOP=0 skips 4 and 4b).
#
# Pictures, the logs and the header check go to test-output/DAY/grid-http/
# (drive.sh and test-web.py archive them with index.md rows). Test builds
# only: nothing is published, nothing leaves the machine.
#
#   scripts/remote.sh marge run scripts/test-grid-http.sh
set -euo pipefail
cd "$(dirname "$0")/.."
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
export OCW_AUDIO=off

PORT=${OCW_GRID_PORT:-47890}
day=$(date +%Y-%m-%d)
OUT=${OCW_GRID_OUT:-test-output/$day/grid-http}
mkdir -p "$OUT" target
work=$(mktemp -d "$PWD/target/grid-http.XXXXXX")
serve_pid=
cleanup() {
  [ -n "$serve_pid" ] && kill "$serve_pid" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

G=data/grid-test
echo "== 1. the signed test grid"
if [ "${OCW_GRID_REBUILD:-0}" = 1 ] || [ ! -f "$G/li/grid/test-li/root.json" ]; then
  scripts/grid-test-world.sh liechtenstein >"$OUT/grid-build.log" 2>&1 || { tail -30 "$OUT/grid-build.log"; exit 1; }
fi
cargo build -q --release -p world-builder
wb=target/release/world-builder
src=$work/grid
mkdir -p "$src"
cp -al "$G/li/grid/test-li" "$src/test-li"
# The second version: the same files, signed again under another name.
cp -al "$G/li/grid/test-li" "$src/test-li-2"
# grid-root writes the manifests and the root: own copies, never the links.
rm -r "$src/test-li-2/root.json" "$src/test-li-2/manifests"
cp -r "$G/li/grid/test-li/manifests" "$src/test-li-2/manifests"
$wb grid-root "$src/test-li-2" --key "$G/keys/test-grid.key" --version test-li-2 >/dev/null
echo test-li >"$src/latest"

echo "== 2. publish-grid against a local stand-in of the deploy server"
srv=$work/srv
cfg=$work/config
fake=$work/bin
mkdir -p "$srv/www/files/worlds" "$cfg/ssh" "$fake"
cat >"$cfg/machines.toml" <<EOF
[defaults]
port = 22
[[machine]]
name = "local-files"
os = "linux"
roles = ["deploy"]
host = "files.test"
port = 2222
user = "ocwdeploy"
identity_file = "deploy_key"
bootstrap_user = "root"
data_root = "$srv"
service_user = "ocwsrv"
game_domain = "play.example.test"
files_domain = "files.example.test"
acme_email = "admin@example.test"
EOF
python3 - "$fake" <<'EOF'
import os, sys
sys.path.insert(0, "deploy/server")
import test_deploy_server as t
for name, text in (("ssh", t.FAKE_SSH), ("rsync", t.FAKE_RSYNC)):
    p = os.path.join(sys.argv[1], name)
    open(p, "w").write(text)
    os.chmod(p, 0o755)
EOF
export OCW_DEPLOY_CONFIG=$cfg OCW_DEPLOY_SSH=$fake/ssh OCW_DEPLOY_RSYNC=$fake/rsync FAKE_LOG=$work/fake.log
export XDG_CACHE_HOME=$work/cache OCW_SITE_SYSTEMCTL=true OCW_SITE_JOIN_URL=skip OCW_SITE_WAIT_S=0
ds=scripts/deploy-server.sh
log=$OUT/publish.log
{
  echo "\$ deploy-server.sh publish-grid local-files GRID/test-li --dry-run"
  $ds publish-grid local-files "$src/test-li" --dry-run
  test ! -e "$srv/www/files/worlds/grid" && echo "(the dry run changed nothing there)"
  echo "\$ deploy-server.sh publish-grid local-files GRID/test-li"
  t0=$(date +%s.%N); $ds publish-grid local-files "$src/test-li"; echo "($(echo "$(date +%s.%N) - $t0" | bc) s)"
  echo "\$ deploy-server.sh publish-grid local-files GRID/test-li-2 --dry-run"
  $ds publish-grid local-files "$src/test-li-2" --dry-run
  echo "\$ deploy-server.sh publish-grid local-files GRID/test-li-2"
  t0=$(date +%s.%N); $ds publish-grid local-files "$src/test-li-2"; echo "($(echo "$(date +%s.%N) - $t0" | bc) s)"
  echo "\$ deploy-server.sh rollback-grid local-files"
  $ds rollback-grid local-files
  echo "\$ deploy-server.sh rollback-grid local-files --to test-li-2"
  $ds rollback-grid local-files --to test-li-2
} 2>&1 | sed "s#$work#WORK#g" | tee "$log"
grid=$srv/www/files/worlds/grid
[ "$(cat "$grid/latest")" = test-li-2 ] || { echo "latest is not test-li-2" >&2; exit 1; }
objects=$(find "$grid/objects" -type f ! -name '.*' | wc -l)
links=$(find "$grid/test-li" "$grid/test-li-2" -type f -links +1 | wc -l)
echo "objects: $objects, version files that are links: $links, served: $(du -sh "$grid" | cut -f1)" | tee -a "$log"

echo "== 3. the files site (port $PORT)"
caddy=${OCW_CADDY:-$(command -v caddy || true)}
site=$srv/www/files
if [ -n "$caddy" ] && [ -x "$caddy" ]; then
  python3 - "$site" "$PORT" >"$work/Caddyfile" <<'EOF'
import sys
sys.path.insert(0, "deploy/server")
import deploy_server as ds
root, port = sys.argv[1], sys.argv[2]
print("{\n\tadmin off\n\tauto_https off\n}\nhttp://127.0.0.1:%s {\n\tencode zstd gzip\n\troot * %s" % (port, root))
print("\n".join(ds.grid_files_route()))
print("\tfile_server browse\n}")
EOF
  "$caddy" run --adapter caddyfile --config "$work/Caddyfile" >"$OUT/caddy.log" 2>&1 &
  serve_pid=$!
  served_by="Caddy ($("$caddy" version | cut -d' ' -f1)) with the deploy kit's grid rules"
else
  $wb serve "$site" --bind "127.0.0.1:$PORT" >"$OUT/serve.log" 2>&1 &
  serve_pid=$!
  served_by="world-builder serve (no caddy here: the headers are the test server's)"
fi
base=http://127.0.0.1:$PORT/worlds/grid
for _ in $(seq 100); do curl -fsS -o /dev/null "$base/latest" 2>/dev/null && break; sleep 0.1; done
echo "served by $served_by" | tee "$OUT/headers.txt"
tile=$(cd "$grid/test-li-2" && find tiles -name '*.ocwtile' | sort | sed -n 1p)
man=$(cd "$grid/test-li-2" && ls manifests | sed -n 1p)
check() { # NAME CURL-ARGS... : the response's status and headers
  echo "--- $1"
  shift
  curl -sS -o /dev/null -D - "$@" | tr -d '\r' | grep -iE '^(HTTP|cache-control|access-control|cross-origin|content-(range|encoding|type|length)|accept-ranges)' || true
}
{
  check "latest" "$base/latest"
  check "a version's root" "$base/test-li-2/root.json"
  check "a tile, a range of it" -H "Range: bytes=0-99" "$base/test-li-2/$tile"
  check "a block manifest, compressed" -H "Accept-Encoding: gzip" "$base/test-li-2/manifests/$man"
  check "a CORS preflight from the browser app" -X OPTIONS -H "Origin: https://play.example.test" \
    -H "Access-Control-Request-Method: GET" -H "Access-Control-Request-Headers: range" "$base/test-li-2/$tile"
  check "an object by hash (not served)" "$base/objects/"
  check "the publish bookkeeping (not served)" "$base/.latest-history"
} | tee -a "$OUT/headers.txt"
python3 - "$OUT/headers.txt" "$served_by" <<'EOF'
import sys
text = open(sys.argv[1]).read().lower()
if not sys.argv[2].startswith("Caddy"):
    sys.exit(0)
blocks = {b.split("\n", 1)[0].strip(): b for b in text.split("--- ")[1:]}
need = {
    "latest": ["cache-control: no-cache", "access-control-allow-origin: *", "cross-origin-resource-policy: cross-origin"],
    "a version's root": ["cache-control: no-cache"],
    "a tile, a range of it": ["http/1.1 206", "public, max-age=31536000, immutable", "content-range: bytes 0-99/"],
    "a block manifest, compressed": ["content-encoding: gzip", "immutable"],
    "a cors preflight from the browser app": ["204", "access-control-allow-headers: range"],
    "an object by hash (not served)": ["404"],
    "the publish bookkeeping (not served)": ["404"],
}
bad = [(k, w) for k, ws in need.items() for w in ws if w not in blocks.get(k, "")]
for k, w in bad:
    print("MISSING in %s: %s" % (k, w))
sys.exit(1 if bad else 0)
EOF
echo "headers: ok"

if [ "${OCW_GRID_DESKTOP:-1}" = 1 ]; then  # OCW_GRID_DESKTOP=0: the browser only
echo "== 4. the desktop streams $base/latest"
cargo build -q -p ocw-desktop
look() {
  local dir=$work/cfg-$1
  mkdir -p "$dir"
  python3 -c 'import importlib.util,sys
s=importlib.util.spec_from_file_location("tp","scripts/test-perf.py");m=importlib.util.module_from_spec(s);s.loader.exec_module(m)
print(m.scene_riders("grid-http-"+sys.argv[1]))' "$1" >"$dir/riders.toml"
  echo "$dir"
}
trust=(--trust-root "$G/keys/root.pub.json")
common=(--world "$base/latest" "${trust[@]}" --route "Vaduz - Malbun" --power 420 --bots 1
  --cmd "time 2026-09-20 11:00" --cmd "world.stream")
drive=.claude/skills/run-ocw/drive.sh
cache=$work/cache-desktop
OCW_CONFIG_DIR=$(look x11) $drive shot "$OUT/desktop-x11.jpg" 40 -- \
  "${common[@]}" --world-cache "$cache" --cmd "camera.mode chase"
grep -E "grid|world package|world streaming: started|streamed from" "$OUT/desktop-x11.log" \
  | sed 's/\x1b\[[0-9;]*m//g' | cut -c1-400 | head -n 12 || true
# Again from the cache (the site's latest unchanged: nothing but latest and the root revalidated).
OCW_CONFIG_DIR=$(look wayland) $drive shot-wayland "$OUT/desktop-wayland.jpg" 40 -- \
  "${common[@]}" --world-cache "$cache" --cmd "teleport 6.5" --cmd "camera.mode side"
OCW_CONFIG_DIR=$(look video) $drive video "$OUT/desktop-ride.mp4" 8 -- \
  "${common[@]}" --world-cache "$cache" --cmd "teleport 3.2"

echo "== 4b. a session on the older version: the desktop rides the session's version"
# The game server rides test-li from the site's own folder; the desktop
# opens latest (test-li-2), is told it joined another version, loads the
# session's version by its root's hash from the same site and joins again.
cargo build -q -p ocw-server
sport=$((PORT + 1))
target/debug/ocw-server --listen "127.0.0.1:$sport" --world "$grid/test-li/root.json" "${trust[@]}" \
  --route "Vaduz - Malbun" --bots 1 --seconds 400 --tls-dir "$work/tls" >"$OUT/session-server.log" 2>&1 &
server_pid=$!
fp=
for _ in $(seq 600); do
  fp=$(grep -m1 -oE -- '--server-cert [0-9a-f]{64}' "$OUT/session-server.log" 2>/dev/null | awk '{print $2}' || true)
  [ -n "$fp" ] && break
  sleep 0.5
done
[ -n "$fp" ] || { tail -20 "$OUT/session-server.log"; kill "$server_pid"; exit 1; }
OCW_CONFIG_DIR=$(look session) $drive shot "$OUT/desktop-session-version.jpg" 60 -- \
  --world "$base/latest" "${trust[@]}" --route "Vaduz - Malbun" --power 400 \
  --server "127.0.0.1:$sport" --server-cert "$fp" --world-cache "$cache" \
  --cmd "time 2026-09-20 15:30" --cmd "camera.mode chase"
kill "$server_pid" 2>/dev/null || true
grep -E "world version|riding|joined session|refused" "$OUT/desktop-session-version.log" \
  | sed 's/\x1b\[[0-9;]*m//g' | cut -c1-300 | head -n 12 | tee "$OUT/session-version.txt" || true
grep -q "riding the session's version test-li" "$OUT/desktop-session-version.log" \
  || { echo "the desktop did not follow the session's version" >&2; exit 1; }
# … and joined the session again on it (a new connection: the first run
# of this test stayed at "Connecting..." after the switch).
sed -n '/ride switch: riding/,$p' "$OUT/desktop-session-version.log" | grep -q "joined session" \
  || { echo "the desktop did not join the session again after loading its version" >&2; exit 1; }
fi

if [ "${OCW_GRID_WEB:-1}" = 1 ]; then
  echo "== 5. the browser app streams the same grid"
  if [ ! -f target/web/ocw_web_bg.wasm ]; then
    make web >"$OUT/make-web.log" 2>&1 || { tail -20 "$OUT/make-web.log"; exit 1; }
  fi
  mkdir -p target/web/worlds
  hex=$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d.get("public_key") or d.get("key") or d.get("public"))' "$G/keys/root.pub.json")
  python3 scripts/test-web.py --out "$OUT" --world "$base/latest" --route vaduz-malbun \
    --trust-root "$hex" --teleport 4 --seconds 15 >"$OUT/web.txt" 2>&1 || web_rc=$?
  tail -n 25 "$OUT/web.txt"
  [ "${web_rc:-0}" = 0 ] || { echo "the browser run failed" >&2; exit 1; }
fi
echo "done: $OUT"
