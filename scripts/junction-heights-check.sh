#!/bin/bash
# The standing before / after check for junction work (spec 4.8.10 W2c,
# junction heights): Tenerife and Liechtenstein built twice from their
# sources with this checkout's world-builder – "main" without the levelling
# of touching roads (OCW_JUNCTION_HEIGHTS=off, the builder as on main) and
# "jh" with it – each with its places (road-places --out), then the counts
# and the same camera set on both. SCRATCH BUILDS: never published, never
# copied to a kiosk, the deploy server or marge's data/<region>/ packages.
#
# Run on marge (the sources and the DEMs are there) from a checkout:
#   scripts/remote.sh marge run 'bash scripts/junction-heights-check.sh [STAGE...]'
# STAGE: build (the four packages and their places), measure (the counts),
# shots (pictures and side-by-sides), all (default: build measure shots).
# WORLDS="liechtenstein" / VARIANTS="jh" pick a subset (a variant other than
# main builds with the levelling: VARIANTS="jh2" JH=jh2 builds a second
# version beside jh; PICS sets the pictures' folder, ONLY="tD tF" the
# camera places shot); REUSE=1 keeps a
# finished package (its build log complete) and redoes only its places; OUT (default
# ~/src/OCW/data/junction-heights) holds the packages and the reports;
# pictures go to test-output/junction-heights/<place>-<view>-<variant>.jpg
# with test-output/junction-heights/index.md (fetch them back to deb).
#
# Measures (OUT/report-<world>.txt):
#   world-builder junction-steps: the steps between touching roads (> 0.3 m),
#     fixed / excluded as real (by tag) / left, the ramps' length and added
#     grade;
#   cliffs_of_a_package: places with cliff mesh edges (the cliff count);
#   place_diag_count: holes at mouth rows, carriageways overlapping at
#     other heights out of a place (the vertical skirt sheets), lamps whose
#     foot stands on a drawn road or place surface – in total and per spot
#     (OCW_DIAG_SPOTS: the camera set's places).
set -u
D=$HOME/src/OCW/data
O=${OUT:-$D/junction-heights}
P=${PICS:-test-output/junction-heights}
# The variant the measure compares with main (jh, or jh2 for a second
# version of the work built beside the first).
JH=${JH:-jh}
WORLDS=${WORLDS:-tenerife liechtenstein}
VARIANTS=${VARIANTS:-main jh}
STAGES=${*:-build measure shots}
export OCW_AUDIO=off
WB=$PWD/target/release/world-builder
mkdir -p "$O" "$P"

src() { # world -> package args
    case $1 in
    tenerife)
        local t=$D/tenerife
        echo --pbf "$t/canary-islands.osm.pbf" --poly "$t/canary-islands.poly" \
            --hgt "$t/N28W017.hgt" --hgt "$t/N27W017.hgt" --dem "$t/mdt05" \
            --bbox 27.98,-16.94,28.61,-16.10 --origin 28.29,-16.52 --land-tiles \
            --dem-attribution ign-mdt05 --dem-attribution srtm
        ;;
    liechtenstein)
        local l=$D/pilot
        echo --pbf "$l/liechtenstein.osm.pbf" --poly "$l/liechtenstein.poly" \
            --hgt "$l/N47E009.hgt" --dem "$l/swissalti3d"
        ;;
    esac
}
pbf() {
    case $1 in
    tenerife) echo "$D/tenerife/canary-islands.osm.pbf" ;;
    liechtenstein) echo "$D/pilot/liechtenstein.osm.pbf" ;;
    esac
}
flag() { [ "$1" = main ] && echo off || echo on; }
# The camera set's spots (x,z of the top views) for the per-spot counts.
spots() {
    awk '$2 == "top" { printf "%s%s=%s,%s", (n++ ? ";" : ""), $1, $3, $5 }' \
        "scripts/junction-heights-cameras-$1.txt"
}

build() {
    cargo build --release -p world-builder 2>&1 | tail -1
    for w in $WORLDS; do
        for v in $VARIANTS; do
            mkdir -p "$O/$v"
            echo "=== build $w $v"
            local t0=$SECONDS
            if [ -n "${REUSE:-}" ] && [ -f "$O/$v/$w.ocwpkg" ] && grep -q "^total" "$O/$v/$w.build.log" 2>/dev/null; then
                echo "$w $v: package kept (REUSE)"
            else
            # shellcheck disable=SC2046
            OCW_JUNCTION_HEIGHTS=$(flag "$v") "$WB" --invariants report package $(src "$w") \
                --name "$w (junction heights check, $v)" --out "$O/$v/$w.ocwpkg" \
                >"$O/$v/$w.build.log" 2>&1 || echo "FAILED package $w $v"
            echo "$w $v: package $((SECONDS - t0)) s"
            fi
            grep -E "^junction heights|^surface solve|relaxed" "$O/$v/$w.build.log" | head -6
            t0=$SECONDS
            "$WB" road-places --world "$O/$v/$w.ocwpkg" --top 3 --max-minutes 60 \
                --out "$O/$v/$w-places.ocwpkg" >"$O/$v/$w-places.txt" 2>&1 ||
                echo "FAILED road-places $w $v"
            echo "$w $v: places $((SECONDS - t0)) s"
            grep -E "^kept apart|^places" "$O/$v/$w-places.txt"
        done
    done
}

measure() {
    cargo build --release -p world-builder 2>&1 | tail -1
    for w in $WORLDS; do
        local r=$O/report-$w.txt
        {
            echo "=== $w: junction-steps ($JH against main)"
            "$WB" junction-steps --world "$O/$JH/$w.ocwpkg" --before "$O/main/$w.ocwpkg" \
                --pbf "$(pbf "$w")" --list 12
            for v in $VARIANTS; do
                echo "=== $w $v: kept apart in the grouping"
                grep -E "^kept apart" "$O/$v/$w-places.txt"
                echo "=== $w $v: cliffs"
                OCW_PLACES_PKG=$O/$v/$w-places.ocwpkg \
                    OCW_PLACES_NEAR="$(spots "$w" | sed 's/[a-zA-Z0-9]*=//g')" \
                    cargo test -p ocw-worldgen --release --lib cliffs_of_a_package -- --ignored --nocapture 2>&1 |
                    grep -E "^cliffs|panicked"
                echo "=== $w $v: holes, overlaps (skirt sheets), lamps"
                OCW_PLACES_PKG=$O/$v/$w-places.ocwpkg OCW_DIAG_LIST=5 OCW_DIAG_SPOTS="$(spots "$w")" \
                    cargo test -p ocw-render --release --lib place_diag_count -- --ignored --nocapture 2>&1 |
                    grep -E "^(count|\(1\)|\(2\)|\(3\)|spot|  lamp)|panicked"
            done
        } >"$r" 2>&1
        cat "$r"
    done
}

riders() { # n: a made-up look per camera, the same for both variants
    case $1 in
    0) printf 'name = "Bea Climber"\nweight_kg = 63.0\nftp_w = 230\nbike = "road"\nframe_color = "#00897B"\njersey_color = "#FDD835"\nhelmet_color = "#212121"\nkit = "sash"\n' ;;
    1) printf 'name = "Cleo Sprint"\nweight_kg = 71.0\nftp_w = 260\nbike = "road"\nframe_color = "#C62828"\njersey_color = "#1E88E5"\nhelmet_color = "#FAFAFA"\nkit = "stripes"\n' ;;
    2) printf 'name = "Dora Descent"\nweight_kg = 58.0\nftp_w = 205\nbike = "road"\nframe_color = "#5E35B1"\njersey_color = "#43A047"\nhelmet_color = "#FB8C00"\nkit = "plain"\n' ;;
    3) printf 'name = "Ada Rider"\nweight_kg = 82.0\nftp_w = 280\nbike = "road"\nframe_color = "#F4511E"\njersey_color = "#263238"\nhelmet_color = "#E53935"\nkit = "stripes"\n' ;;
    4) printf 'name = "Finn Tempo"\nweight_kg = 76.0\nftp_w = 250\nbike = "road"\nframe_color = "#FFFFFF"\njersey_color = "#8E24AA"\nhelmet_color = "#FFEB3B"\nkit = "sash"\n' ;;
    *) printf 'name = "Gus Gravel"\nweight_kg = 88.0\nftp_w = 240\nbike = "road"\nframe_color = "#6D4C41"\njersey_color = "#FF7043"\nhelmet_color = "#1565C0"\nkit = "plain"\n' ;;
    esac
}

label() {
    case $1 in
    main) echo "main (before)" ;;
    jh) echo "junction-heights" ;;
    jh2) echo "junction-heights v2 (bounded)" ;;
    *) echo "junction-heights $1" ;;
    esac
}

shots() {
    cargo build --release -p ocw-desktop 2>&1 | tail -1
    local app=$PWD/target/release/ocw-desktop
    local commit
    commit=$(git rev-parse --short HEAD 2>/dev/null || echo junction-heights)
    export OCW_FPS=0 OCW_APP=$app
    local s
    s=$(mktemp -d)
    trap 'rm -rf "$s"' RETURN
    for w in $WORLDS; do
        while read -r place view x y z yaw pitch sx sz rider; do
            [ -z "$place" ] || [ "${place:0:1}" = "#" ] && continue
            [ -n "${ONLY:-}" ] && [[ " $ONLY " != *" $place "* ]] && continue
            for v in $VARIANTS; do
                # A fresh, empty config / data / home per shot (never the
                # build account's: no real trainer, no microphone); the
                # virtual trainer, no sound, the app's window only.
                local h=$s/$place-$view-$v
                mkdir -p "$h/config/ocw" "$h/data" "$h/home"
                export XDG_CONFIG_HOME=$h/config XDG_DATA_HOME=$h/data OCW_HOME=$h/home OCW_CONFIG_DIR=$h/config/ocw
                {
                    echo "active = \"$(riders "$rider" | sed -n 's/^name = "\(.*\)"/\1/p')\""
                    echo
                    echo "[[rider]]"
                    riders "$rider"
                } >"$OCW_CONFIG_DIR/riders.toml"
                local f=$P/$place-$view-$v.jpg
                .claude/skills/run-ocw/drive.sh shot-wayland "$f" 18 -- --world "$O/$v/$w-places.ocwpkg" \
                    --free-ride --bots 0 --virtual --window 1600x900 \
                    --start "$sx,$sz" --power 0 --at "0.5=time pause" --at "0.5=time 2026-11-13 12:00" \
                    --at "0.6=weather clear" --at "0.8=hud off" \
                    --at "2=camera.path key $x $y $z $yaw $pitch" --at "2.5=camera.path play --seconds 600" \
                    </dev/null >"$h.log" 2>&1 || echo "FAILED $place-$view-$v"
                [ -f "$f" ] && echo "| $(date +%F) | $(date +%T) | $commit | marge, ocw-desktop (Wayland shot, app window) | - | junction heights: $w $place, $view view, $(label "$v") | [$(basename "$f")]($(basename "$f")) |" >>"$P/index.md"
                rm -rf "$h"
            done
        done <"scripts/junction-heights-cameras-$w.txt"
    done
    # One labelled side-by-side per place and view.
    local font
    font=$(fc-match -f '%{file}' "DejaVu Sans:bold" 2>/dev/null)
    for a in "$P"/*-main.jpg; do
        local b=${a%-main.jpg} n
        n=$(basename "$b")
        [ -f "$b-$JH.jpg" ] || continue
        [ -n "${ONLY:-}" ] && [[ " $ONLY " != *" ${n%%-*} "* ]] && continue
        local lb
        lb=$(label "$JH")
        ffmpeg -loglevel error -y -i "$a" -i "$b-$JH.jpg" -filter_complex \
            "[0:v]scale=960:-2,drawtext=fontfile=$font:text='$n  main (before)':x=16:y=16:fontsize=26:fontcolor=white:box=1:boxcolor=black@0.6:boxborderw=8[v0];[1:v]scale=960:-2,drawtext=fontfile=$font:text='$n  $lb':x=16:y=16:fontsize=26:fontcolor=white:box=1:boxcolor=black@0.6:boxborderw=8[v1];[v0][v1]hstack=inputs=2" \
            -q:v 3 "$b-compare.jpg" &&
            echo "| $(date +%F) | $(date +%T) | $commit | marge, ocw-desktop (Wayland shot, app window) + ffmpeg | - | junction heights: $n, side by side main / $lb | [$n-compare.jpg]($n-compare.jpg) |" >>"$P/index.md"
    done
    ls "$P"
}

for st in $STAGES; do
    case $st in
    build) build ;;
    measure) measure ;;
    shots) shots ;;
    all) build && measure && shots ;;
    *) echo "unknown stage $st" >&2 ;;
    esac
done
