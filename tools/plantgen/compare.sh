#!/usr/bin/env bash
# Pictures of the close plant models next to the basic models they stand in
# for (spec 4.6.1, T1): OCW Studio's Models workspace on a headless Wayland
# (weston), the same camera and daylight for both, a fresh config, no sound.
# Runs on a Linux build machine from the checkout's root:
#
#   tools/plantgen/compare.sh OUT_DIR [RECIPE_GLOB]   (default: every recipe)
#
# Writes OUT_DIR/<species>-<v>-basic.jpg, -close.jpg, the pair side by side
# (-pair.jpg), the close model in its seasonal scene (-autumn.jpg for the
# broadleaf trees, -winter.jpg for the conifers: they keep their needles) and a stats table (stats.md) with triangles, vertices
# and file size of both.
set -euo pipefail
out=${1:?usage: compare.sh OUT_DIR}
mkdir -p "$out"
out=$(cd "$out" && pwd)
root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"
export OCW_AUDIO=off OCW_PACKAGE=ocw-studio OCW_FPS=0
fresh=$(mktemp -d "${TMPDIR:-/tmp}/ocw-plantgen-cfg.XXXXXX")
trap 'rm -rf "$fresh"' EXIT
export XDG_CONFIG_HOME=$fresh/config XDG_DATA_HOME=$fresh/data XDG_CACHE_HOME=$fresh/cache
mkdir -p "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME"

shot() { # OUT ID HEIGHT [extra commands…]
  local file=$1 id=$2 h=$3
  shift 3
  local d
  d=$(python3 -c "print(round($h * 1.75, 1))")
  local t
  t=$(python3 -c "print(round($h * 0.5, 1))")
  local cmds=(--cmd "model try off" --cmd "model show labels off" --cmd "model show gizmos off"
    --cmd "model light day" --cmd "model target 0 $t 0" --cmd "model orbit 35 6 $d")
  for c in "$@"; do cmds+=(--cmd "$c"); done
  .claude/skills/run-ocw/drive.sh shot-wayland "$file" 14 -- --models artwork/3dmodels \
    --model "$id" --window 1800x1000 "${cmds[@]}" >"$file.log" 2>&1 || {
    tail -20 "$file.log" >&2
    return 1
  }
  # The 3D view only (the right 1000 px: the panels on the left left out).
  ffmpeg -loglevel error -y -i "$file" -vf crop=1000:960:800:22 -q:v 3 "$file.crop.jpg"
  mv "$file.crop.jpg" "$file"
}

# The table: triangles, vertices, bytes of a model file.
stats() {
  python3 - "$1" <<'EOF'
import json, struct, sys
b = open(sys.argv[1], 'rb').read()
n = struct.unpack('<I', b[12:16])[0]
j = json.loads(b[20:20 + n])
plant = next(i for i, x in enumerate(j['nodes']) if x['name'] == 'plant')
mesh = j['meshes'][j['nodes'][plant]['mesh']]
tris = sum(j['accessors'][p['indices']]['count'] // 3 for p in mesh['primitives'])
verts = sum(j['accessors'][p['attributes']['POSITION']]['count'] for p in mesh['primitives'])
top = max(j['accessors'][p['attributes']['POSITION']]['max'][1] for p in mesh['primitives'])
print(tris, verts, len(b), round(top, 2))
EOF
}

echo "| close model | basic model (near) | triangles basic → close | vertices basic → close | file size basic → close | height basic / close (m) |" >"$out/stats.md"
echo "|---|---|---|---|---|---|" >>"$out/stats.md"
for recipe in tools/plantgen/recipes/${2:-*}.json; do
  id=$(python3 -c "import json,sys; print(json.load(open(sys.argv[1]))['id'])" "$recipe")
  basic=$(python3 -c "import json,sys; print(json.load(open(sys.argv[1]))['matches'])" "$recipe")
  name=$(basename "$id")
  read -r ct cv cb ch < <(stats "artwork/3dmodels/$id.glb")
  read -r bt bv bb bh < <(stats "artwork/3dmodels/$basic.glb")
  echo "| \`$id\` | \`$basic\` | $bt → $ct | $bv → $cv | $((bb / 1024)) KiB → $((cb / 1024)) KiB | $bh / $ch |" >>"$out/stats.md"
  shot "$out/$name-basic.jpg" "$basic" "$bh"
  shot "$out/$name-close.jpg" "$id" "$bh"
  ffmpeg -loglevel error -y -i "$out/$name-basic.jpg" -i "$out/$name-close.jpg" \
    -filter_complex hstack=inputs=2 -q:v 3 "$out/$name-pair.jpg"
  case "$name" in
    tree-beech-*-a) shot "$out/$name-autumn.jpg" "$id" "$bh" "model try scene autumn" "model orbit 35 10 $(python3 -c "print(round($bh * 3.2, 1))")" ;;
    # Conifers keep their needles: the winter scene checks the season tint.
    tree-spruce-*-a | tree-pine-*-a) shot "$out/$name-winter.jpg" "$id" "$bh" "model try scene winter" "model orbit 35 10 $(python3 -c "print(round($bh * 2.4, 1))")" ;;
  esac
done
cat "$out/stats.md"
