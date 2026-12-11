#!/bin/bash
# Before / after check of the rule for roads that only touch (spec 4.8.10
# *Roads that only touch*): Liechtenstein (or WORLDS=tenerife) built twice
# from its sources with this checkout's world-builder – "before" with
# OCW_TOUCH_RULE=off (every touching pair treated as connected), "after"
# with the rule – then the counts and the same camera set on both. SCRATCH
# BUILDS: never published, never copied to a kiosk or the deploy server.
#
# Run on the Linux machine that has the sources, from a checkout:
#   scripts/remote.sh marge run 'bash scripts/touching-rule-check.sh [STAGE...]'
# STAGE: build, measure, shots (default: all three). ONLY="path1 gap1" picks
# the camera places shot. OUT (default ~/src/OCW/data/touching-rule) holds
# the packages and reports; pictures go to test-output/touching-rule/ with
# its index.md (fetch them back to deb).
set -u
D=$HOME/src/OCW/data
O=${OUT:-$D/touching-rule}
P=test-output/touching-rule
WORLDS=${WORLDS:-liechtenstein}
STAGES=${*:-build measure shots}
export OCW_AUDIO=off
WB=$PWD/target/release/world-builder
mkdir -p "$O/before" "$O/after" "$P"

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
rule() { [ "$1" = before ] && echo off || echo on; }

build() {
    cargo build --release -p world-builder 2>&1 | tail -1
    for w in $WORLDS; do
        for v in before after; do
            echo "=== build $w $v"
            local t0=$SECONDS
            # shellcheck disable=SC2046
            OCW_TOUCH_RULE=$(rule "$v") "$WB" --invariants report package $(src "$w") \
                --name "$w (touching rule check, $v)" --out "$O/$v/$w.ocwpkg" \
                >"$O/$v/$w.build.log" 2>&1 || echo "FAILED package $w $v"
            echo "$w $v: package $((SECONDS - t0)) s"
            grep -E "junction heights:|places \(|roads that only touch|separator lines" "$O/$v/$w.build.log"
        done
    done
}

measure() {
    cargo build --release -p world-builder 2>&1 | tail -1
    for w in $WORLDS; do
        local r=$O/report-$w.txt
        {
            for v in before after; do
                echo "=== $w $v: build"
                grep -E "junction heights:|places \(|roads that only touch" "$O/$v/$w.build.log"
                echo "=== $w $v: grouping"
                OCW_TOUCH_RULE=$(rule "$v") "$WB" road-places --world "$O/$v/$w.ocwpkg" \
                    --pbf "$(pbf "$w")" --top 0 --max-minutes 60 |
                    grep -E "^places|^kept apart|^roads that only touch"
                echo "=== $w $v: steps between touching roads"
                "$WB" junction-steps --world "$O/$v/$w.ocwpkg" --pbf "$(pbf "$w")" --list 0
                echo "=== $w $v: road rules (the drawn meshes)"
                OCW_TOUCH_RULE=$(rule "$v") "$WB" road-rules --world "$O/$v/$w.ocwpkg" --top 0 |
                    grep -E "^road rules|^  [a-z]"
                echo "=== $w $v: cliffs"
                OCW_PLACES_PKG=$O/$v/$w.ocwpkg \
                    cargo test -p ocw-worldgen --release --lib cliffs_of_a_package -- --ignored --nocapture 2>&1 |
                    grep -E "^cliffs:|panicked"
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
    *) printf 'name = "Finn Tempo"\nweight_kg = 76.0\nftp_w = 250\nbike = "road"\nframe_color = "#FFFFFF"\njersey_color = "#8E24AA"\nhelmet_color = "#FFEB3B"\nkit = "sash"\n' ;;
    esac
}

shots() {
    cargo build --release -p ocw-desktop 2>&1 | tail -1
    local app=$PWD/target/release/ocw-desktop
    export OCW_FPS=0 OCW_APP=$app
    local s font commit
    s=$(mktemp -d)
    font=$(fc-match -f '%{file}' "DejaVu Sans:bold" 2>/dev/null)
    commit=touching-rule
    for w in $WORLDS; do
        OCW_PLACES_PKG=$O/after/$w.ocwpkg OCW_SEP_PBF=$(pbf "$w") \
            cargo test -p ocw-worldgen --release --lib cameras_of_the_touching_rule -- --ignored --nocapture 2>&1 |
            grep -E "^(CAM|#)|panicked" >"$P/cameras-$w.txt"
        cat "$P/cameras-$w.txt"
        while read -r tag place view x y z yaw pitch sx sz rider; do
            [ "$tag" = CAM ] || continue
            [ -n "${ONLY:-}" ] && [[ " $ONLY " != *" $place "* ]] && continue
            for v in before after; do
                # A fresh, empty config / data / home per shot (never the
                # build account's: no real trainer, no microphone); the
                # virtual trainer, no sound, the app's window only.
                local h=$s/$place-$view-$v
                mkdir -p "$h/config/ocw" "$h/data" "$h/home"
                {
                    echo "active = \"$(riders "$rider" | sed -n 's/^name = "\(.*\)"/\1/p')\""
                    echo
                    echo "[[rider]]"
                    riders "$rider"
                } >"$h/config/ocw/riders.toml"
                local f=$P/$w-$place-$view-$v.jpg
                OCW_TOUCH_RULE=$(rule "$v") XDG_CONFIG_HOME=$h/config \
                    XDG_DATA_HOME=$h/data OCW_HOME=$h/home OCW_CONFIG_DIR=$h/config/ocw \
                    .claude/skills/run-ocw/drive.sh shot-wayland "$f" 18 -- --world "$O/$v/$w.ocwpkg" \
                    --free-ride --bots 0 --virtual --window 1600x900 \
                    --start "$sx,$sz" --power 0 --at "0.5=time pause" --at "0.5=time 2026-11-13 12:00" \
                    --at "0.6=weather clear" --at "0.8=hud off" \
                    --at "2=camera.path key $x $y $z $yaw $pitch" --at "2.5=camera.path play --seconds 600" \
                    </dev/null >"$h.log" 2>&1 || echo "FAILED $place-$view-$v"
                [ -f "$f" ] && echo "| $(date +%F) | $(date +%T) | $commit | marge, ocw-desktop (Wayland shot, app window) | - | roads that only touch: $w $place, $view view, $v the rule | [$(basename "$f")]($(basename "$f")) |" >>"$P/index.md"
                rm -rf "$h"
            done
            local b=$P/$w-$place-$view
            [ -f "$b-before.jpg" ] && [ -f "$b-after.jpg" ] || continue
            ffmpeg -loglevel error -nostdin -y -i "$b-before.jpg" -i "$b-after.jpg" -filter_complex \
                "[0:v]scale=960:-2,drawtext=fontfile=$font:text='$place $view  before':x=16:y=16:fontsize=26:fontcolor=white:box=1:boxcolor=black@0.6:boxborderw=8[v0];[1:v]scale=960:-2,drawtext=fontfile=$font:text='$place $view  after':x=16:y=16:fontsize=26:fontcolor=white:box=1:boxcolor=black@0.6:boxborderw=8[v1];[v0][v1]hstack=inputs=2" \
                -q:v 3 "$b-compare.jpg" &&
                echo "| $(date +%F) | $(date +%T) | $commit | marge, ffmpeg | - | roads that only touch: $w $place, $view view, side by side before / after | [$(basename "$b")-compare.jpg]($(basename "$b")-compare.jpg) |" >>"$P/index.md"
        done <"$P/cameras-$w.txt"
    done
    rm -rf "$s"
    ls "$P"
}

for st in $STAGES; do
    case $st in
    build) build ;;
    measure) measure ;;
    shots) shots ;;
    *) echo "unknown stage $st" >&2 ;;
    esac
done
