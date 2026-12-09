#!/bin/bash
# W2c rule variants: one labelled side-by-side picture per place and view
# from <place>-<view>-{strict,cap05,cap10}.jpg (w2c-cliff-variant-shots.sh).
#   bash scripts/w2c-cliff-variant-compare.sh DIR
# Writes DIR/<place>-<view>-compare.jpg (three 960 px panels).
set -u
D=${1:?dir}
FONT=$(fc-match -f '%{file}' "DejaVu Sans:bold" 2>/dev/null)
for s in "$D"/*-strict.jpg; do
    b=${s%-strict.jpg}
    [ -f "$b-cap05.jpg" ] && [ -f "$b-cap10.jpg" ] || continue
    n=$(basename "$b")
    lab() { # input index, label
        echo "[$1:v]scale=960:-2,drawtext=fontfile=$FONT:text='$n  $2':x=16:y=16:fontsize=26:fontcolor=white:box=1:boxcolor=black@0.6:boxborderw=8[v$1]"
    }
    ffmpeg -loglevel error -y -i "$s" -i "$b-cap05.jpg" -i "$b-cap10.jpg" -filter_complex \
        "$(lab 0 'strict 0.3 m');$(lab 1 'cap 0.5 m');$(lab 2 'cap 1.0 m (branch)');[v0][v1][v2]hstack=inputs=3" \
        -q:v 3 "$b-compare.jpg"
done
ls "$D"/*-compare.jpg
