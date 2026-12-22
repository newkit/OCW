#!/usr/bin/env bash
# Pictures of World -> Where to ride (spec 4.7.5 E6 part 1) on a Linux build
# machine: a served grid version is linked (hard links, nothing of it
# changes) into a scratch site with its name index (`world-builder
# grid-names`, the root signed with the preview test key when it is here), served on loopback,
# and the desktop app – fresh config / data / cache dirs, a made-up rider,
# the virtual trainer, no sound – shows the page's search, featured and
# recent places, rides from a featured place (the streamed world opened at
# the road nearest it), shows About this place there, and the HUD's clock
# in another zone (`sky.at`, a made-up position across the Portuguese
# border).
#
#   scripts/where-to-ride-shots.sh GRID PORT RIDE_WORLD
#
# GRID        a grid folder with `latest` (relative to $HOME unless
#             absolute), e.g. ocw-two-pass/site/grid
# RIDE_WORLD  the package the app rides first (not in GRID's zone)
# Writes $OUT/NAME.jpg and .log (OUT: OCW_SHOTS_OUT, default
# test-output/where-to-ride; OCW_SHOT_ONLY=REGEX picks shots). Run it
# through remote.sh.
set -euo pipefail
cd "$(dirname "$0")/.."
GRID=${1:?usage: where-to-ride-shots.sh GRID PORT RIDE_WORLD}
PORT=${2:?port}
RIDE=${3:?the world the app rides first}
case $GRID in /*) ;; *) GRID=$HOME/$GRID ;; esac
V=$(tr -d '[:space:]' <"$GRID/latest")
[ -f "$GRID/$V/root.json" ] || { echo "$GRID/$V/root.json missing" >&2; exit 2; }
S=${OCW_NAMES_SITE:-$HOME/ocw-e6-places}
OUT=${OCW_SHOTS_OUT:-test-output/where-to-ride}
T=$S/shots-run
rm -rf "$S/site"
mkdir -p "$S/site/grid" "$OUT" "$T"
cp -al "$GRID/$V" "$S/site/grid/$V"
echo "$V" >"$S/site/grid/latest"
rm -rf "$S/site/grid/$V/names"
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
tdir=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
cargo build -q --release -p world-builder -p ocw-desktop
export OCW_APP=$tdir/release/ocw-desktop
# Signed with the preview test key (a made-up root the apps trust, as the
# live test grid) when it is here, so the ride from a place opens it.
KEY=${OCW_PREVIEW_SIGNING_KEY:-$HOME/.config/ocw/preview-keys/web-preview-2026.key}
SIGN=()
[ -f "$KEY" ] && SIGN=(--key "$KEY")
scripts/capped.sh --max 12G --name where-to-ride -- \
  "$tdir/release/world-builder" grid-names "$S/site/grid/$V" "${SIGN[@]}" >"$OUT/grid-names.log" 2>&1
"$tdir/release/world-builder" serve "$S/site" --bind "127.0.0.1:$PORT" >"$T/serve.log" 2>&1 &
SERVE=$!
trap 'kill $SERVE 2>/dev/null || true' EXIT
for _ in $(seq 50); do
  curl -sf -o /dev/null "http://127.0.0.1:$PORT/grid/latest" && break
  sleep 0.2
done
rider() { # NAME DIR
  case $1 in
    ada) printf 'active = "Ada Rider"\n\n[[rider]]\nname = "Ada Rider"\nweight_kg = 62.0\nheight_cm = 168.0\nbike = "road"\nframe_color = "#C62828"\njersey_color = "#FFC107"\nskin = 2\nhair = 3\n' >"$2/riders.toml" ;;
    bea) printf 'active = "Bea Climber"\n\n[[rider]]\nname = "Bea Climber"\nweight_kg = 74.0\nheight_cm = 181.0\nbike = "road-aero"\nframe_color = "#1565C0"\njersey_color = "#43A047"\nskin = 7\nhair = 1\n' >"$2/riders.toml" ;;
    cy) printf 'active = "Cy Sprinter"\n\n[[rider]]\nname = "Cy Sprinter"\nweight_kg = 85.0\nheight_cm = 188.0\nbike = "road"\nframe_color = "#212121"\njersey_color = "#8E24AA"\nskin = 4\nhair = 5\n' >"$2/riders.toml" ;;
    dee) printf 'active = "Dee Tempo"\n\n[[rider]]\nname = "Dee Tempo"\nweight_kg = 58.0\nheight_cm = 160.0\nbike = "road"\nframe_color = "#00897B"\njersey_color = "#F06292"\nskin = 9\nhair = 2\n' >"$2/riders.toml" ;;
  esac
}
RECENT='Vaduz|47.141|9.5209;Andorra la Vella|42.5063|1.5218;Puerto de la Cruz|28.4142|-16.5487'
# NAME SECONDS RIDER ARGS...
shot() {
  local name=$1 secs=$2 who=$3
  shift 3
  # OCW_SHOT_ONLY=REGEX: only the shots whose names match.
  [[ -z ${OCW_SHOT_ONLY:-} || $name =~ $OCW_SHOT_ONLY ]] || return 0
  local c=$T/cfg-$name d=$T/data-$name k=$T/cache-$name
  rm -rf "$c" "$d" "$k"
  mkdir -p "$c" "$d" "$k"
  rider "$who" "$c"
  echo "== $name ($secs s, rider $who)"
  if OCW_CONFIG_DIR=$c OCW_DATA_DIR=$d OCW_WORLD_CACHE=$k OCW_AUDIO=off OCW_TEST_OUTPUT=off \
    OCW_WORLD_CATALOGUE="http://127.0.0.1:$PORT/catalogue.json" \
    .claude/skills/run-ocw/drive.sh shot-wayland "$OUT/$name.jpg" "$secs" -- \
    --no-args-file --virtual --bots 0 --no-audio "$@"; then
    ls -l "$OUT/$name.jpg"
  else
    echo "FAILED: $name" >&2
    rc=1
  fi
  grep -E "place|world list|name files|zone|opened|start" "$OUT/$name.log" | head -12 || true
}
rc=0
base=(--world "$RIDE" --free-ride --allow-unsigned)
shot where-search 16 ada "${base[@]}" --cmd "menu worlds" --at "10=place.search Baden" --at "14=place.list"
shot where-featured 14 bea "${base[@]}" --cmd "menu places-featured" --at "12=place.list"
shot where-recent 12 cy "${base[@]}" --cmd "set world.recent_places $RECENT" --at "3=menu places-recent"
# Ride from a featured place: the streamed Black Forest north opened at the
# road nearest Baden-Baden, then About this place there.
shot about-baden-baden 90 dee "${base[@]}" --cmd "menu worlds" --at "10=place.go Baden-Baden 48.7606 8.2398" \
  --at "43=menu place-info" --at "47=place.list"
shot recent-after-ride 85 ada "${base[@]}" --cmd "menu worlds" --at "10=place.go Baden-Baden 48.7606 8.2398" \
  --at "41=menu places-recent"
# The HUD's clock in the rider's zone: made-up positions on both sides of the
# Portuguese border (Badajoz, Spain; Elvas, Portugal).
shot hud-zone-spain 12 bea "${base[@]}" --cmd "hud on" --at "4=sky.at 38.878 -6.970"
shot hud-zone-portugal 12 bea "${base[@]}" --cmd "hud on" --at "4=sky.at 38.881 -7.163"
exit $rc
