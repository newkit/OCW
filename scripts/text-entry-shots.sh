#!/usr/bin/env bash
# Pictures of the menu's letter grid in the desktop app (spec 3.2.1 *Text
# fields*) on a Linux build machine: World -> Where to ride, the search
# field typed with the on-screen letter grid driven by the arrow keys
# (`key.tap`, as the keyboard would), a made-up rider, the virtual trainer,
# no sound, fresh config / data dirs.
#
#   scripts/text-entry-shots.sh [OUT_DIR]   (default test-output/text-entry)
#
# Run it through remote.sh.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${1:-test-output/text-entry}
T=${OCW_SCRATCH_DIR:-$HOME/.cache/ocw-scratch}/text-entry-shots
rm -rf "$T"
mkdir -p "$OUT" "$T/cfg" "$T/data"
printf 'active = "Gus Pacer"\n\n[[rider]]\nname = "Gus Pacer"\nweight_kg = 79.0\nheight_cm = 183.0\nbike = "road-aero"\nframe_color = "#F57C00"\njersey_color = "#1E88E5"\nskin = 5\nhair = 4\n' >"$T/cfg/riders.toml"
# a -> b (Right, Enter), a (Left, Enter), d (Right x3, Enter), e (Right,
# Enter), n (down a row, left, Enter): "baden", the grid stays open.
keys=(Right Enter Left Enter Right Right Right Enter Right Enter Down Left Enter)
at=()
t=8
for k in "${keys[@]}"; do
  at+=(--at "$t=key.tap $k")
  t=$(python3 -c "print(round($t + 0.6, 1))")
done
OCW_CONFIG_DIR=$T/cfg OCW_DATA_DIR=$T/data OCW_AUDIO=off OCW_SIZE=${OCW_SIZE:-1600x900} \
  .claude/skills/run-ocw/drive.sh shot-wayland "$OUT/desktop-letter-grid-arrows.jpg" 20 -- \
  --no-args-file --virtual --bots 2 --no-audio \
  --cmd "menu worlds" --at "5=text.grid on" --at "6=place.type" "${at[@]}"
