#!/bin/bash
# Buildings on roads (measure of 2026-12-09): pictures of buildings that
# `world-builder buildings-on-roads` found on a road surface, one camera
# each. Run on a build machine from a checkout:
#   bash scripts/buildings-on-roads-shots.sh OUTDIR PACKAGE JSONL ID...
# ID: "x,z,rider" of a building in JSONL (its `at`, rounded to 0.1 m); the
# camera stands 30 m south of it, 24 m above its foot, looking north.
# Headless Wayland (weston), only the app's window, no sound; every shot
# runs with a fresh config, data and OCW home in a scratch folder and the
# virtual trainer; riders are made-up names with varied looks.
set -u
O=${1:?outdir}
W=${2:?world package}
J=${3:?jsonl of buildings-on-roads}
shift 3
mkdir -p "$O"
export OCW_AUDIO=off OCW_FPS=0 OCW_PROFILE=release
DR=.claude/skills/run-ocw/drive.sh
riders() { # n
    case $1 in
    0) printf 'name = "Ada Rider"\nweight_kg = 66.0\nftp_w = 240\nbike = "road"\nframe_color = "#F4511E"\njersey_color = "#3949AB"\nhelmet_color = "#FAFAFA"\nkit = "stripes"\n' ;;
    1) printf 'name = "Bea Climber"\nweight_kg = 58.0\nftp_w = 215\nbike = "road"\nframe_color = "#00897B"\njersey_color = "#FDD835"\nhelmet_color = "#212121"\nkit = "sash"\n' ;;
    *) printf 'name = "Cleo Sprint"\nweight_kg = 74.0\nftp_w = 270\nbike = "road"\nframe_color = "#5E35B1"\njersey_color = "#E53935"\nhelmet_color = "#43A047"\nkit = "plain"\n' ;;
    esac
}
for id in "$@"; do
    IFS=, read -r bx bz rider <<<"$id"
    read -r x z y < <(python3 -I - "$J" "$bx" "$bz" <<'EOF'
import json, sys
j, bx, bz = sys.argv[1], float(sys.argv[2]), float(sys.argv[3])
for l in open(j):
    f = json.loads(l)
    if abs(f['at'][0] - bx) < 0.2 and abs(f['at'][1] - bz) < 0.2:
        print(f"{f['at'][0]:.1f} {f['at'][1]:.1f} {f['base_y']:.1f}")
        break
EOF
)
    [ -z "${x:-}" ] && { echo "not found: $id"; continue; }
    S=$(mktemp -d)
    mkdir -p "$S/config" "$S/data" "$S/home"
    export XDG_CONFIG_HOME=$S/config XDG_DATA_HOME=$S/data OCW_HOME=$S/home OCW_CONFIG_DIR=$S/config/ocw
    mkdir -p "$OCW_CONFIG_DIR"
    {
        echo "active = \"$(riders "$rider" | sed -n 's/^name = "\(.*\)"/\1/p')\""
        echo
        echo "[[rider]]"
        riders "$rider"
    } > "$OCW_CONFIG_DIR/riders.toml"
    cz=$(python3 -c "print($z + 30)")
    cy=$(python3 -c "print($y + 24)")
    name="b${bx%.*}_${bz%.*}"
    $DR shot-wayland "$O/$name.jpg" 18 -- --world "$W" --free-ride --bots 0 --window 1600x900 \
        --start "$x,$z" --power 0 --at "0.5=time pause" --at "0.5=time 2026-11-13 12:00" \
        --at "0.6=weather clear" --at "0.8=hud off" \
        --at "2=camera.path key $x $cy $cz 0 -38" --at "2.5=camera.path play --seconds 600" \
        < /dev/null || echo "FAILED $name"
    rm -rf "$S"
done
ls -la "$O"
