#!/usr/bin/env bash
# Navi -> Routes without and with the route library (spec 2.7 *The route
# library*): pictures of the desktop app's route list on a package, with a
# fresh config and data folder, the virtual trainer, no sound and no
# network (OCW_ROUTE_LIBRARY=off: nothing is fetched).
#
#   scripts/test-route-library.sh PACKAGE OUT_DIR
#
# before.jpg: the list without a route library (the package's routes);
# after.jpg: with a local test library in the world cache – the package's
# routes of routes/<package stem>/*.gpx (a twin of a package route: shown
# once) and two more routes made on the package's roads (Schaan - Planken,
# Balzers - Triesen; Liechtenstein's coordinates), as routes.json signed by
# a test key whose root the run trusts (--trust-root); one route kept in
# the cache ("library"), one not ("download").
set -euo pipefail
cd "$(dirname "$0")/.."
export OCW_AUDIO=off OCW_ROUTE_LIBRARY=off
pkg=$(realpath "$1")
out=$2
mkdir -p "$out"
stem=$(basename "$pkg" .ocwpkg)
cargo build -q --release -p world-builder
WB=$PWD/target/release/world-builder
work=$(mktemp -d "${TMPDIR:-/tmp}/ocw-routelib.XXXXXX")
trap 'rm -rf "$work"' EXIT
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
echo "package $pkg, id $id"
# The library's GPX files: the repository's and two more on the package's roads.
lib=$work/lib
mkdir -p "$lib"
cp routes/"$stem"/*.gpx "$lib/"
cp "$pkg" "$work/extra.ocwpkg"
cp "$pkg.manifest.json" "$work/extra.ocwpkg.manifest.json"
$WB route --world "$work/extra.ocwpkg" --name "Schaan - Planken" --from 47.1650,9.5095 --to 47.1855,9.5440
$WB route --world "$work/extra.ocwpkg" --name "Balzers - Triesen" --from 47.0665,9.5025 --to 47.1060,9.5280
$WB routes --world "$work/extra.ocwpkg" --export-dir "$work/extra"
cp "$work/extra/Schaan_-_Planken.gpx" "$lib/schaan-planken.gpx"
cp "$work/extra/Balzers_-_Triesen.gpx" "$lib/balzers-triesen.gpx"
# A test key: its root is trusted by the "after" run only.
$WB keys init-root --name "Route library test root" --dir "$work/keys"
$WB keys new-signing --name routes-test --root "$work/keys/root.key" --days 2 --out "$work/keys/routes.key"
# A fictional rider, the same in both pictures.
rider='active = "Ada Rider"
[[rider]]
name = "Ada Rider"
weight_kg = 64.0
height_cm = 171.0
bike = "road"
frame_color = "#1565C0"
jersey_color = "#F4511E"
kit = "chevrons"
kit_second = "#212121"
helmet_color = "#FAFAFA"
body_build = "average"
skin = 1
hair = 2
hair_color = "#3E2723"
glasses = 1
'
shot() { # NAME CACHE [APP ARGS...]
  local name=$1 cache=$2
  shift 2
  mkdir -p "$work/$name/config" "$work/$name/data"
  printf '%s' "$rider" >"$work/$name/config/riders.toml"
  # Resume, Ride, World, Workshop, Navi, Settings: Navi -> Routes (all at
  # one game time: the open menu holds the ride's clock).
  OCW_CONFIG_DIR="$work/$name/config" OCW_DATA_DIR="$work/$name/data" \
    OCW_PROFILE=release OCW_SIZE=1920x1080 \
    .claude/skills/run-ocw/drive.sh shot "$out/$name.jpg" 16 -- \
    --virtual --bots 0 --world "$pkg" --allow-unsigned --world-cache "$cache" \
    --at "2.5=menu open" --at "2.5=menu down" --at "2.5=menu down" \
    --at "2.5=menu down" --at "2.5=menu down" --at "2.5=menu select" \
    --at "2.5=menu select" "$@" >"$work/$name.txt" 2>&1 || {
    tail -40 "$work/$name.txt"
    return 1
  }
  grep -E "route library|library route|window system" "$work/$name.txt" | tail -5 || true
}
shot before "$work/cache-before"
$WB route-index --world "$id" --gpx-dir "$lib" --out "$work/cache-after/routes" --key "$work/keys/routes.key"
# One route not kept yet: listed with "download".
rm -f "$work/cache-after/routes/$stem/balzers-triesen/1/route.gpx"
shot after "$work/cache-after" --trust-root "$work/keys/root.pub.json"
cp "$work/cache-after/routes/routes.json" "$out/routes.json"
ls -la "$out"
