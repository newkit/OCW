#!/bin/bash
# Before / after pictures of the lamp check's levels (spec 4.6 *Street
# lamps*, v9.09): the same cameras with main's app on the W2c test package
# ("before") and this checkout's app on the same package with its roads'
# OSM layers added (`world-builder road-layers`, "after"). SCRATCH
# PACKAGES: never published, never copied to a kiosk, the deploy server or
# marge's data/<region>/ packages.
#
# Run on marge from a checkout (the packages are there):
#   BEFORE_APP=~/src/OCW-lamp-levels-before/target/release/ocw-desktop \
#     scripts/remote.sh marge run 'bash scripts/lamp-levels-shots.sh'
# WORLDS="liechtenstein tenerife"; cameras in
# scripts/lamp-levels-cameras-<world>.txt; pictures go to
# test-output/lamp-levels/<place>-<view>-<before|after>.jpg with a
# side-by-side <place>-<view>-compare.jpg and index.md lines.
set -u
D=$HOME/src/OCW/data
O=${OUT:-$D/lamp-levels}
P=test-output/lamp-levels
WORLDS=${WORLDS:-liechtenstein tenerife}
BEFORE_APP=${BEFORE_APP:?the app built from main}
export OCW_AUDIO=off OCW_FPS=0
mkdir -p "$P"

package() { # world variant
    case $2 in
    before) echo "$D/junction-heights/main/$1-places.ocwpkg" ;;
    after) echo "$O/$1.ocwpkg" ;;
    esac
}

riders() { # n: a made-up look per camera, the same for both variants
    case $1 in
    0) printf 'name = "Bea Climber"\nweight_kg = 63.0\nftp_w = 230\nbike = "road"\nframe_color = "#00897B"\njersey_color = "#FDD835"\nhelmet_color = "#212121"\nkit = "sash"\n' ;;
    1) printf 'name = "Cleo Sprint"\nweight_kg = 71.0\nftp_w = 260\nbike = "road"\nframe_color = "#C62828"\njersey_color = "#1E88E5"\nhelmet_color = "#FAFAFA"\nkit = "stripes"\n' ;;
    2) printf 'name = "Dora Descent"\nweight_kg = 58.0\nftp_w = 205\nbike = "road"\nframe_color = "#5E35B1"\njersey_color = "#43A047"\nhelmet_color = "#FB8C00"\nkit = "plain"\n' ;;
    3) printf 'name = "Ada Rider"\nweight_kg = 82.0\nftp_w = 280\nbike = "road"\nframe_color = "#F4511E"\njersey_color = "#263238"\nhelmet_color = "#E53935"\nkit = "stripes"\n' ;;
    *) printf 'name = "Finn Tempo"\nweight_kg = 76.0\nftp_w = 250\nbike = "road"\nframe_color = "#FFFFFF"\njersey_color = "#8E24AA"\nhelmet_color = "#FFEB3B"\nkit = "sash"\n' ;;
    esac
}

cargo build --release -p ocw-desktop 2>&1 | tail -1
after_app=$PWD/target/release/ocw-desktop
commit=$(git rev-parse --short HEAD 2>/dev/null || echo lamp-levels)
s=$(mktemp -d)
trap 'rm -rf "$s"' EXIT
for w in $WORLDS; do
    while read -r place view x y z yaw pitch sx sz rider; do
        [ -z "$place" ] || [ "${place:0:1}" = "#" ] && continue
        for v in before after; do
            # A fresh, empty config / data / home per shot (never the build
            # account's: no real trainer, no microphone); the virtual
            # trainer, no sound, the app's window only.
            h=$s/$place-$view-$v
            mkdir -p "$h/config/ocw" "$h/data" "$h/home"
            export XDG_CONFIG_HOME=$h/config XDG_DATA_HOME=$h/data OCW_HOME=$h/home OCW_CONFIG_DIR=$h/config/ocw
            {
                echo "active = \"$(riders "$rider" | sed -n 's/^name = "\(.*\)"/\1/p')\""
                echo
                echo "[[rider]]"
                riders "$rider"
            } >"$OCW_CONFIG_DIR/riders.toml"
            if [ "$v" = before ]; then export OCW_APP=$BEFORE_APP; else export OCW_APP=$after_app; fi
            f=$P/$place-$view-$v.jpg
            .claude/skills/run-ocw/drive.sh shot-wayland "$f" 18 -- --world "$(package "$w" "$v")" \
                --free-ride --bots 0 --virtual --window 1600x900 \
                --start "$sx,$sz" --power 0 --at "0.5=time pause" --at "0.5=time 2026-11-13 12:00" \
                --at "0.6=weather clear" --at "0.8=hud off" \
                --at "2=camera.path key $x $y $z $yaw $pitch" --at "2.5=camera.path play --seconds 600" \
                </dev/null >"$h.log" 2>&1 || echo "FAILED $place-$view-$v"
            label=$([ "$v" = before ] && echo "main (before)" || echo "lamp-levels (after)")
            [ -f "$f" ] && echo "| $(date +%F) | $(date +%T) | $commit | marge, ocw-desktop (Wayland shot, app window) | - | lamp levels: $w $place, $view view, $label | [$(basename "$f")]($(basename "$f")) |" >>"$P/index.md"
            rm -rf "$h"
        done
    done <"scripts/lamp-levels-cameras-$w.txt"
done
font=$(fc-match -f '%{file}' "DejaVu Sans:bold" 2>/dev/null)
for a in "$P"/*-before.jpg; do
    b=${a%-before.jpg}
    n=$(basename "$b")
    [ -f "$b-after.jpg" ] || continue
    ffmpeg -loglevel error -y -i "$a" -i "$b-after.jpg" -filter_complex \
        "[0:v]scale=960:-2,drawtext=fontfile=$font:text='$n  main (before)':x=16:y=16:fontsize=26:fontcolor=white:box=1:boxcolor=black@0.6:boxborderw=8[v0];[1:v]scale=960:-2,drawtext=fontfile=$font:text='$n  lamp-levels (after)':x=16:y=16:fontsize=26:fontcolor=white:box=1:boxcolor=black@0.6:boxborderw=8[v1];[v0][v1]hstack=inputs=2" \
        -q:v 3 "$b-compare.jpg" &&
        echo "| $(date +%F) | $(date +%T) | $commit | marge, ocw-desktop (Wayland shot, app window) + ffmpeg | - | lamp levels: $n, side by side main / lamp-levels | [$n-compare.jpg]($n-compare.jpg) |" >>"$P/index.md"
done
ls "$P"
