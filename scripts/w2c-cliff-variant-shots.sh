#!/bin/bash
# W2c cliff fix, rule variants: the same camera once per variant's package
# (strict / cap05 / cap10, built by w2c-cliff-variants.sh).
# Run on a build machine from a checkout:
#   bash scripts/w2c-cliff-variant-shots.sh OUTDIR APP WORLD CAMERAS
# WORLD: tenerife or liechtenstein (the package
# ~/src/OCW/data/w2c-cliff-variants/<variant>/<WORLD>-places.ocwpkg).
# CAMERAS: lines "place view x y z yaw pitch start_x start_z rider" (yaw 0
# looks north, 90 east; the free ride starts at start_x,start_z so the
# place's tiles are loaded; rider 0 – 5 picks a made-up look, kept for all
# variants of one camera). Pictures: OUTDIR/<place>-<view>-<variant>.jpg.
# Headless Wayland (weston), only the app's window; no sound; each shot
# runs with fresh config / data / home folders (never the build account's).
set -u
O=${1:?outdir}
APP=${2:?ocw-desktop binary}
WORLD=${3:?tenerife or liechtenstein}
CAMS=${4:?camera list}
V=$HOME/src/OCW/data/w2c-cliff-variants
mkdir -p "$O"
export OCW_AUDIO=off OCW_FPS=0 OCW_APP=$APP
DR=.claude/skills/run-ocw/drive.sh
riders() { # n
    case $1 in
    0) printf 'name = "Bea Climber"\nweight_kg = 63.0\nftp_w = 230\nbike = "road"\nframe_color = "#00897B"\njersey_color = "#FDD835"\nhelmet_color = "#212121"\nkit = "sash"\n' ;;
    1) printf 'name = "Cleo Sprint"\nweight_kg = 71.0\nftp_w = 260\nbike = "road"\nframe_color = "#C62828"\njersey_color = "#1E88E5"\nhelmet_color = "#FAFAFA"\nkit = "stripes"\n' ;;
    2) printf 'name = "Dora Descent"\nweight_kg = 58.0\nftp_w = 205\nbike = "road"\nframe_color = "#5E35B1"\njersey_color = "#43A047"\nhelmet_color = "#FB8C00"\nkit = "plain"\n' ;;
    3) printf 'name = "Ada Rider"\nweight_kg = 82.0\nftp_w = 280\nbike = "road"\nframe_color = "#F4511E"\njersey_color = "#263238"\nhelmet_color = "#E53935"\nkit = "stripes"\n' ;;
    4) printf 'name = "Finn Tempo"\nweight_kg = 76.0\nftp_w = 250\nbike = "road"\nframe_color = "#FFFFFF"\njersey_color = "#8E24AA"\nhelmet_color = "#FFEB3B"\nkit = "sash"\n' ;;
    *) printf 'name = "Gus Gravel"\nweight_kg = 88.0\nftp_w = 240\nbike = "road"\nframe_color = "#6D4C41"\njersey_color = "#FF7043"\nhelmet_color = "#1565C0"\nkit = "plain"\n' ;;
    esac
}
SCRATCH=$(mktemp -d)
trap 'rm -rf "$SCRATCH"' EXIT
while read -r place view x y z yaw pitch sx sz rider; do
    [ -z "$place" ] || [ "${place:0:1}" = "#" ] && continue
    for v in strict cap05 cap10; do
        W=$V/$v/$WORLD-places.ocwpkg
        H=$SCRATCH/$place-$view-$v
        mkdir -p "$H/config/ocw" "$H/data" "$H/home"
        export XDG_CONFIG_HOME=$H/config XDG_DATA_HOME=$H/data OCW_HOME=$H/home OCW_CONFIG_DIR=$H/config/ocw
        {
            echo "active = \"$(riders "$rider" | sed -n 's/^name = "\(.*\)"/\1/p')\""
            echo
            echo "[[rider]]"
            riders "$rider"
        } >"$OCW_CONFIG_DIR/riders.toml"
        $DR shot-wayland "$O/$place-$view-$v.jpg" 18 -- --world "$W" --free-ride --bots 0 --window 1600x900 \
            --start "$sx,$sz" --power 0 --at "0.5=time pause" --at "0.5=time 2026-11-13 12:00" \
            --at "0.6=weather clear" --at "0.8=hud off" \
            --at "2=camera.path key $x $y $z $yaw $pitch" --at "2.5=camera.path play --seconds 600" \
            </dev/null || echo "FAILED $place-$view-$v"
        rm -rf "$H"
    done
done <"$CAMS"
ls -la "$O"
