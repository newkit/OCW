#!/usr/bin/env bash
# Headless photo run of the ride photographer (spec §2.11) and the Strava
# recording (spec §2.8.1) – on marge (the GPU, headless weston):
#
#   scripts/test-photographer.sh [OUT_DIR] [SECONDS] [drone]
#       (default test-output/photographer, 480 s; `drone`: the photos by the
#       drone – `photographer drone` after 25 s and 170 s, up to speed)
#
# Rides Tenerife (Buenavista - Masca - Santiago del Teide: cliffs and the
# sea) on the virtual trainer at 350 W with the photographer's time 10×
# faster (--photo-time-scale 10: 2 minutes between photos instead of 20),
# a Strava recording from the start (--strava-dry-run: saved, never
# uploaded) and a throwaway data folder (OCW_DATA_DIR). Whenever the
# photographer or the drone is in the rider's view the window is saved
# (--photo-chase-shots). Writes to OUT_DIR:
#
#   photos/OCW-…-photo-N.jpg, photo-N.toml  the ride photos and their sidecars
#   chase/chase-NN-photographer|drone.jpg  the rider's view with them in it
#   strava/*.fit                        the Strava recording's activity
#   end.jpg, end.log                    the last frame and the app's log
#
# OCW_WORLD_DATA: the folder with tenerife/ (default ~/src/OCW/data);
# OCW_PHOTO_ROUTE: another of the package's routes (default Buenavista -
# Masca - Santiago del Teide); OCW_PHOTO_TIME: the time of day (default
# golden-hour); OCW_PHOTO_ARGS: more app arguments (split at spaces,
# e.g. "--at 3=teleport_25" with _ for a space inside one).
# OCW_PHOTO_CAPTURE=1: a frame-capture ride instead (drive.sh video-wayland:
# a fixed game-time step a frame, OCW_CAPTURE_FPS a second, default 10), so
# two builds ride exactly the same ride and their photos can be compared
# (realism plan O16: the planning off the frame must not change the picks);
# writes end.mp4 beside end.jpg and end.log.
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:-test-output/photographer}
seconds=${2:-480}
mode=${3:-}
extra=()
for a in ${OCW_PHOTO_ARGS:-}; do extra+=("${a//_/ }"); done
if [ "$mode" = drone ]; then
  extra+=(--at "25=photographer drone" --at "170=photographer drone")
fi
data=${OCW_WORLD_DATA:-$HOME/src/OCW/data}
pkg=$data/tenerife/tenerife.ocwpkg
[ -f "$pkg" ] || { echo "no $pkg (OCW_WORLD_DATA)" >&2; exit 2; }
mkdir -p "$out"
out=$(cd "$out" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export OCW_DATA_DIR=$work/data
export OCW_CONFIG_DIR=$work/config
export OCW_ACTIVITIES_DIR=$work/Activities/OCW
export OCW_TEST_OUTPUT=off
mkdir -p "$OCW_DATA_DIR" "$OCW_CONFIG_DIR"
export OCW_SHOT_TIMEOUT=$((seconds + 240))
export OCW_SIZE=${OCW_SIZE:-1920x1080}
drive=(shot-wayland "$out/end.jpg")
if [ -n "${OCW_PHOTO_CAPTURE:-}" ]; then
  export OCW_CAPTURE_FPS=${OCW_CAPTURE_FPS:-10}
  export OCW_VIDEO_TIMEOUT=${OCW_VIDEO_TIMEOUT:-$((seconds * 30 + 600))}
  drive=(video-wayland "$out/end.mp4")
fi
.claude/skills/run-ocw/drive.sh "${drive[@]}" "$seconds" -- \
  --world "$pkg" --route "${OCW_PHOTO_ROUTE:-Buenavista - Masca - Santiago del Teide}" \
  --name "Ada Rider" --virtual --power 350 --bots 0 --no-hearts \
  --record true --photo-time-scale 10 --strava-dry-run \
  --photo-chase-shots "$out/chase" \
  --cmd "time ${OCW_PHOTO_TIME:-golden-hour}" --cmd "weather clear" \
  --cmd "strava.record start" --cmd "photographer on" "${extra[@]}"
rm -rf "$out/photos" "$out/strava"
mkdir -p "$out/photos" "$out/strava"
find "$work" \( -path '*/photos/*' -o -path '*/Activities/OCW/*' \) -type f -exec cp {} "$out/photos/" \;
(cd "$work" && find Activities -type f | sort) > "$out/activities-folder.txt" 2>/dev/null || true
find "$OCW_DATA_DIR" -path '*/rides/strava/*' -type f -exec cp {} "$out/strava/" \;
echo "photos: $(find "$out/photos" -name '*.jpg' | wc -l), chase views: $(find "$out/chase" -name '*.jpg' 2>/dev/null | wc -l), Strava activities: $(find "$out/strava" -name '*.fit' | wc -l)"
grep -E 'ride photo|chase view|Strava recording' "$out/end.log" | sed 's|/[^ ]*/data/|DATA/|g' | tail -40 || true
