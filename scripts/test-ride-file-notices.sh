#!/usr/bin/env bash
# Headless run of the ride's FIT file notices (spec 3.2.4a): every ride
# records to disk from the start; a short ride is not kept ("Short ride –
# not saved (under 5 min and 1 km).") and a ride a crash left unfinished is
# closed at the next start ("Recovered an unfinished ride from … (N min).").
# Everything goes to a throwaway folder (XDG_CONFIG_HOME, XDG_DATA_HOME,
# OCW_DATA_DIR, OCW_CONFIG_DIR): never the build account's own config or
# rides. Made-up rider.
#
#   scripts/test-ride-file-notices.sh OUT_DIR [x11|wayland]
#
# Writes OUT_DIR/short-ride-<ws>.jpg, OUT_DIR/recovered-<ws>.jpg, their
# logs and OUT_DIR/listing-<ws>.txt (the test folder's rides).
set -euo pipefail
out=${1:?OUT_DIR}
ws=${2:-wayland}
case $ws in
  x11) mode=shot ;;
  wayland) mode=shot-wayland ;;
  *) echo "x11 or wayland, not $ws" >&2; exit 2 ;;
esac
mkdir -p "$out"
out=$(cd "$out" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export XDG_CONFIG_HOME=$work/xdg-config XDG_DATA_HOME=$work/xdg-data
export OCW_DATA_DIR=$work/data OCW_CONFIG_DIR=$work/config
export OCW_ACTIVITIES_DIR=$work/Activities/OCW
export OCW_AUDIO=off OCW_TEST_OUTPUT=off OCW_SIZE=${OCW_SIZE:-1920x1080}
mkdir -p "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$OCW_DATA_DIR" "$OCW_CONFIG_DIR"
rides=$OCW_DATA_DIR/rides
common=(--name "Ada Rider" --virtual --bots 0 --no-hearts --record true
  --cmd "time golden-hour" --cmd "weather clear")
slow=$([ "$ws" = x11 ] && echo 4 || echo 1)
export OCW_SHOT_TIMEOUT=$((600 * slow))

# 1. A short ride: 6 s, then a switch to another route ends it – not kept.
.claude/skills/run-ocw/drive.sh "$mode" "$out/short-ride-$ws-end.jpg" $((30 * slow)) -- \
  "${common[@]}" --power 250 \
  --at "6=ride.switch --route hills" --at "9=screenshot $out/short-ride-$ws.jpg"
ls "$rides" 2>/dev/null | grep -q '\.fit' && { echo "a short ride left a file" >&2; exit 1; }

# 2. A ride of 75 s, saved; then the crash is simulated: its file cut in
# the middle of a record, back to `.fit.part`, older than 3 minutes.
.claude/skills/run-ocw/drive.sh "$mode" "$out/ride-$ws-end.jpg" $((110 * slow)) -- \
  "${common[@]}" --power 400 --at "75=ride.save"
fit=$(ls "$rides"/*.fit | head -1)
size=$(stat -c %s "$fit")
head -c $((size - 230)) "$fit" > "${fit}.part"
rm "$fit"
touch -d '10 minutes ago' "${fit}.part"

# 3. The next start closes it (a 1-minute ride: kept with the limit at
# 1 min, so the notice shows).
printf '[settings.activities]\nmin_duration = 1\n' > "$OCW_CONFIG_DIR/ocw.toml"
.claude/skills/run-ocw/drive.sh "$mode" "$out/recovered-$ws-end.jpg" $((20 * slow)) -- \
  "${common[@]}" --power 250 --at "3=screenshot $out/recovered-$ws.jpg"
{
  echo "# The test folder's rides after the run ($ws; made-up rider Ada Rider)"
  (cd "$work" && find data/rides -type f | sort)
} > "$out/listing-$ws.txt"
grep -hE 'Short ride|Recovered an unfinished' "$out"/*-"$ws"-end.log | sed "s|$work/||g" | tail -5 || true
cat "$out/listing-$ws.txt"
