#!/bin/bash
# Touching roads: connected in OSM or only touching? (spec 4.8.10 W2c, a
# measurement for the junction-heights rule; nothing is built or changed.)
# Runs `world-builder touch-pairs` on the junction-heights check's scratch
# packages of Tenerife and Liechtenstein (scripts/junction-heights-check.sh:
# OUT/main = built without the junction heights, OUT/jh = with them) and
# takes a top and an eye-height view of three examples per class from the
# jh package, plus a plan sketch of each. SCRATCH: never published.
#
# Run on marge (the packages and the extracts are there) from a checkout:
#   scripts/remote.sh marge run 'bash scripts/touch-vs-junction.sh [STAGE...]'
# STAGE: measure (reports, CSVs, sketches, cameras), shots (pictures), all
# (default). Output: test-output/touch-vs-junction/ (report-<world>.txt,
# <id>-{top,eye}.jpg, <id>-sketch.{svg,png}, index.md); fetch it to deb.
set -u
D=$HOME/src/OCW/data
O=${OUT:-$D/junction-heights}
P=test-output/touch-vs-junction
STAGES=${*:-measure shots}
export OCW_AUDIO=off
WB=$PWD/target/release/world-builder
mkdir -p "$P"
commit=$(git rev-parse --short HEAD 2>/dev/null || echo touch-vs-junction)

pbf() {
    case $1 in
    tenerife) echo "$D/tenerife/canary-islands.osm.pbf" ;;
    liechtenstein) echo "$D/pilot/liechtenstein.osm.pbf" ;;
    esac
}
short() { [ "$1" = tenerife ] && echo t || echo l; }
row() { # what, file
    echo "| $(date +%F) | $(date +%T) | $commit | marge, $1 | - | touch vs junction: $2 | [$3]($3) |" >>"$P/index.md"
}

measure() {
    cargo build --release -p world-builder 2>&1 | tail -1
    for w in tenerife liechtenstein; do
        "$WB" touch-pairs --world "$O/jh/$w.ocwpkg" --before "$O/main/$w.ocwpkg" \
            --pbf "$(pbf "$w")" --name "$(short "$w")" --examples 3 \
            --out-dir "$P/data" >"$P/report-$w.txt" 2>&1 || echo "FAILED touch-pairs $w"
        cat "$P/report-$w.txt"
    done
}

# Three examples per class, Tenerife and Liechtenstein mixed.
chosen() {
    local c
    for c in A B C D; do
        # The examples' sub-kinds come round robin (touch_pairs_cmd's
        # `pick`): A shared vertex, surface, snapped end; B / C with a mapped
        # separator, without; D wall, over 2 m, left after levelling.
        local order
        case $c in
        A) order="tA1 lA2 tA3 lA1 tA2 lA3" ;;
        B) order="lB1 tB1 lB2 tB2 lB3 tB3" ;;
        C) order="tC1 lC1 tC2 lC2 tC3 lC3" ;;
        D) order="tD1 lD1 tD3 lD2 tD2 lD3" ;;
        esac
        local n=0 id
        for id in $order; do
            [ $n -lt 3 ] && grep -q "^$id " "$P"/data/*-cameras.txt && echo "$id" && n=$((n + 1))
        done
    done
}

riders() { # n: a made-up look per example
    case $1 in
    0) printf 'name = "Bea Climber"\nweight_kg = 63.0\nftp_w = 230\nbike = "road"\nframe_color = "#00897B"\njersey_color = "#FDD835"\nhelmet_color = "#212121"\nkit = "sash"\n' ;;
    1) printf 'name = "Cleo Sprint"\nweight_kg = 71.0\nftp_w = 260\nbike = "road"\nframe_color = "#C62828"\njersey_color = "#1E88E5"\nhelmet_color = "#FAFAFA"\nkit = "stripes"\n' ;;
    2) printf 'name = "Dora Descent"\nweight_kg = 58.0\nftp_w = 205\nbike = "road"\nframe_color = "#5E35B1"\njersey_color = "#43A047"\nhelmet_color = "#FB8C00"\nkit = "plain"\n' ;;
    3) printf 'name = "Ada Rider"\nweight_kg = 82.0\nftp_w = 280\nbike = "road"\nframe_color = "#F4511E"\njersey_color = "#263238"\nhelmet_color = "#E53935"\nkit = "stripes"\n' ;;
    4) printf 'name = "Finn Tempo"\nweight_kg = 76.0\nftp_w = 250\nbike = "road"\nframe_color = "#FFFFFF"\njersey_color = "#8E24AA"\nhelmet_color = "#FFEB3B"\nkit = "sash"\n' ;;
    *) printf 'name = "Gus Gravel"\nweight_kg = 88.0\nftp_w = 240\nbike = "road"\nframe_color = "#6D4C41"\njersey_color = "#FF7043"\nhelmet_color = "#1565C0"\nkit = "plain"\n' ;;
    esac
}

shots() {
    cargo build --release -p ocw-desktop 2>&1 | tail -1
    local app=$PWD/target/release/ocw-desktop
    export OCW_FPS=0 OCW_APP=$app
    local s k=0
    s=$(mktemp -d)
    trap 'rm -rf "$s"' RETURN
    # This run's index (an earlier run's pictures of the same ids are
    # overwritten).
    printf '| date | time | commit | machine, tool | - | what | file |\n|---|---|---|---|---|---|---|\n' >"$P/index.md"
    for id in $(chosen); do
        local w=tenerife
        [ "${id:0:1}" = l ] && w=liechtenstein
        # The sketch as PNG too.
        if command -v rsvg-convert >/dev/null; then
            rsvg-convert "$P/data/$id-sketch.svg" -o "$P/$id-sketch.png"
        else
            convert "$P/data/$id-sketch.svg" "$P/$id-sketch.png"
        fi
        cp "$P/data/$id-sketch.svg" "$P/$id-sketch.svg"
        [ -f "$P/$id-sketch.png" ] && row "world-builder touch-pairs sketch" "$id plan sketch ($w): centre lines, bands, shared vertex, separators" "$id-sketch.png"
        local rider=$((k % 6))
        k=$((k + 1))
        grep -h "^$id " "$P"/data/*-cameras.txt | while read -r _ view x y z yaw pitch sx sz _; do
            # A fresh, empty config / data / home per shot (never the
            # build account's: no real trainer, no microphone); the
            # virtual trainer, no sound, the app's window only.
            local h=$s/$id-$view
            mkdir -p "$h/config/ocw" "$h/data" "$h/home"
            export XDG_CONFIG_HOME=$h/config XDG_DATA_HOME=$h/data OCW_HOME=$h/home OCW_CONFIG_DIR=$h/config/ocw
            {
                echo "active = \"$(riders "$rider" | sed -n 's/^name = "\(.*\)"/\1/p')\""
                echo
                echo "[[rider]]"
                riders "$rider"
            } >"$OCW_CONFIG_DIR/riders.toml"
            local f=$P/$id-$view.jpg
            .claude/skills/run-ocw/drive.sh shot-wayland "$f" 18 -- --world "$O/jh/$w-places.ocwpkg" \
                --free-ride --bots 0 --virtual --window 1600x900 \
                --start "$sx,$sz" --power 0 --at "0.5=time pause" --at "0.5=time 2026-11-13 12:00" \
                --at "0.6=weather clear" --at "0.8=hud off" \
                --at "2=camera.path key $x $y $z $yaw $pitch" --at "2.5=camera.path play --seconds 600" \
                </dev/null >"$h.log" 2>&1 || echo "FAILED $id-$view"
            [ -f "$f" ] && row "ocw-desktop (Wayland shot, app window)" "$id $view view ($w, junction-heights package)" "$(basename "$f")"
            rm -rf "$h"
        done
    done
    ls "$P"
}

for st in $STAGES; do
    case $st in
    measure) measure ;;
    shots) shots ;;
    all) measure && shots ;;
    *) echo "unknown stage $st" >&2 ;;
    esac
done
