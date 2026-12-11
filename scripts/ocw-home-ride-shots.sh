#!/usr/bin/env bash
# Pictures of a finished ride in the OCW folder (spec 3.2.4a *Joined*):
# a ride with a screenshot in its media/, saved; the folder's listing as
# text and the training history showing the ride. Everything in a scratch
# OCW folder (OCW_HOME) with scratch XDG folders and the virtual trainer –
# never the build account's config, rides or devices. Made-up rider.
#
#   scripts/ocw-home-ride-shots.sh OUT_DIR
#
# Writes OUT_DIR/ride-folder-listing.txt, OUT_DIR/history-ride.jpg (the
# ride's page of the training history) and OUT_DIR/history-list.jpg
# (the run's last frame), with logs.
set -euo pipefail
out=${1:?OUT_DIR}
mkdir -p "$out"
out=$(cd "$out" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export XDG_CONFIG_HOME=$work/xdg-config XDG_DATA_HOME=$work/xdg-data
export OCW_HOME=$work/OCW
unset OCW_CONFIG_DIR OCW_DATA_DIR OCW_ACTIVITIES_DIR
export OCW_AUDIO=off OCW_TEST_OUTPUT=off OCW_SIZE=${OCW_SIZE:-1920x1080}
mkdir -p "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$OCW_HOME"
common=(--name "Bea Climber" --virtual --bots 0 --no-hearts --record true
  --cmd "time golden-hour" --cmd "weather clear")
export OCW_SHOT_TIMEOUT=600
drive=.claude/skills/run-ocw/drive.sh

# 1. A ride of 100 s at 400 W with a screenshot into its media/, saved.
"$drive" shot-wayland "$out/ride-end.jpg" 130 -- "${common[@]}" --power 400 \
  --at "40=screenshot" --at "100=ride.save"
acts=$OCW_HOME/Activities
fit=$(find "$acts" -name '*.fit' | head -1)
[ -n "$fit" ] || { echo "no ride file in $acts" >&2; exit 1; }
folder=$(dirname "$fit")
find "$folder/media" -type f | grep -q . || { echo "no media in $folder" >&2; exit 1; }
{
  echo "# A finished ride's folder in a scratch OCW folder (made-up rider Bea Climber)"
  echo "# OCW/Activities/$(basename "$folder")/"
  (cd "$OCW_HOME/.." && find OCW -type f | sort)
} > "$out/ride-folder-listing.txt"

# 2. The next start: the training history's page of the ride.
"$drive" shot-wayland "$out/history-list.jpg" 12 -- "${common[@]}" --power 150 \
  --at "3=menu ride 1" --at "6=screenshot $out/history-ride.jpg" --at "8=menu back"
cat "$out/ride-folder-listing.txt"
