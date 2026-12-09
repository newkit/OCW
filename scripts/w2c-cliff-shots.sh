#!/bin/bash
# W2c cliff fix (spec 4.8.10 W2c (2b), Q1 (b)): pictures of places whose
# solved surface had a cliff, from the cameras of a list, once with main's
# ocw-desktop and package (before) and once with the fixed ones (after).
# Run on a build machine from a checkout:
#   bash scripts/w2c-cliff-shots.sh OUTDIR APP PACKAGE TAG CAMERAS
# CAMERAS: lines "name x y z yaw pitch start_x start_z rider" (yaw 0 looks
# north, 90 east; the free ride starts at start_x,start_z so the place's
# tiles are loaded; rider 0 – 2 picks a made-up look). Headless Wayland
# (weston), only the app's window; no sound. Each camera keeps its rider
# in both runs.
set -u
O=${1:?outdir}
APP=${2:?ocw-desktop binary}
W=${3:?world package}
TAG=${4:?before or after}
CAMS=${5:?camera list}
mkdir -p "$O"
export OCW_AUDIO=off OCW_FPS=0 OCW_APP=$APP
DR=.claude/skills/run-ocw/drive.sh
riders() { # n
    case $1 in
    0) printf 'name = "Bea Climber"\nweight_kg = 63.0\nftp_w = 230\nbike = "road"\nframe_color = "#00897B"\njersey_color = "#FDD835"\nhelmet_color = "#212121"\nkit = "sash"\n' ;;
    1) printf 'name = "Cleo Sprint"\nweight_kg = 71.0\nftp_w = 260\nbike = "road"\nframe_color = "#C62828"\njersey_color = "#1E88E5"\nhelmet_color = "#FAFAFA"\nkit = "stripes"\n' ;;
    *) printf 'name = "Dora Descent"\nweight_kg = 58.0\nftp_w = 205\nbike = "road"\nframe_color = "#5E35B1"\njersey_color = "#43A047"\nhelmet_color = "#FB8C00"\nkit = "plain"\n' ;;
    esac
}
while read -r name x y z yaw pitch sx sz rider; do
    [ -z "$name" ] || [ "${name:0:1}" = "#" ] && continue
    CFG=$(mktemp -d)
    export OCW_CONFIG_DIR=$CFG
    {
        echo "active = \"$(riders "$rider" | sed -n 's/^name = "\(.*\)"/\1/p')\""
        echo
        echo "[[rider]]"
        riders "$rider"
    } > "$CFG/riders.toml"
    $DR shot-wayland "$O/$TAG-$name.jpg" 18 -- --world "$W" --free-ride --bots 0 --window 1600x900 \
        --start "$sx,$sz" --power 0 --at "0.5=time pause" --at "0.5=time 2026-11-13 12:00" \
        --at "0.6=weather clear" --at "0.8=hud off" \
        --at "2=camera.path key $x $y $z $yaw $pitch" --at "2.5=camera.path play --seconds 600" \
        < /dev/null || echo "FAILED $name"
    rm -rf "$CFG"
done < "$CAMS"
ls -la "$O"
