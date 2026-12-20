#!/usr/bin/env bash
# Pictures of in-place letters in the desktop app's text fields (spec 3.2.1
# *Text fields*) on a Linux build machine: World -> Where to ride, the search
# field typed in place with the arrow keys (`key.tap`, as the keyboard or a
# pad's d-pad would): up/down turn the cursor letter, right moves on.
# Two runs: the place half typed (the cursor letter highlighted, the hint
# under the rows) and the results after Enter. A made-up rider, the virtual
# trainer, no sound, fresh config / data dirs.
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
# "Bade" in place: B (Up: a, Up: b), Right, a (Up: b, Down: a), Right, d (Up:
# a, Up x3: d), Right, e (Up: d, Up: e) – the e is the highlighted cursor
# letter of the half-typed name.
half=(Up Up Right Up Down Right Up Up Up Up Right Up Up)
shots() {
  local name=$1 end=$2
  shift 2
  local at=() t=8
  for k in "$@"; do
    at+=(--at "$t=key.tap $k")
    t=$(python3 -c "print(round($t + 0.35, 2))")
  done
  OCW_CONFIG_DIR=$T/cfg OCW_DATA_DIR=$T/data OCW_AUDIO=off OCW_SIZE=${OCW_SIZE:-1600x900} \
    .claude/skills/run-ocw/drive.sh shot-wayland "$OUT/$name" "$end" -- \
    --no-args-file --virtual --bots 2 --no-audio \
    --cmd "menu worlds" --at "6=place.type" "${at[@]}"
}
shots desktop-inplace-half-typed.jpg 18 "${half[@]}"
# "Baden": Right, n (Up: e, Up x9: n), Enter.
shots desktop-inplace-results.jpg 26 "${half[@]}" Right Up Up Up Up Up Up Up Up Up Up Enter
