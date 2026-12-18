#!/usr/bin/env bash
# Pictures of the globe's place and road names (spec 4.7.5 *E4's name
# index*, 3.2.1 Q1) on a Linux build machine: a served grid version is
# linked (hard links, nothing of it changes) into a scratch site, its name
# index added there (`world-builder grid-names`, an unsigned root: a local
# test site), the site served on loopback (`world-builder serve`), and the
# desktop app – riding another world (a package), fresh config / data /
# cache dirs, a made-up rider, the virtual trainer, no sound – opens
# World -> Change world with the server's list from that site and shows the
# globe at a few altitudes, and a picked start point named from the index.
#
#   scripts/globe-names-shots.sh GRID PORT RIDE_WORLD [-- SHOT...]
#
# GRID        a grid folder with `latest` (relative to $HOME unless
#             absolute), e.g. ocw-two-pass/site/grid
# RIDE_WORLD  the package the app rides meanwhile (not in GRID's zone)
# SHOT = NAME:SECONDS:RIDER:LAT,LON,ALT_KM[:PICK_LAT,PICK_LON]; RIDER
#        ada|bea|cy|dee. Writes $OUT/NAME.jpg and .log (OUT: OCW_SHOTS_OUT,
#        default test-output/globe-names). OCW_SHOT_ARGS: more app
#        arguments (e.g. --allow-unsigned: the globe's graph blocks of
#        spec 3.2.1 from the unsigned test root). Run it through remote.sh, e.g.
#   scripts/remote.sh marge run 'scripts/globe-names-shots.sh \
#     ocw-two-pass/site/grid 47895 ~/src/OCW/data/pilot/liechtenstein-freeride.ocwpkg'
set -euo pipefail
cd "$(dirname "$0")/.."
GRID=${1:?usage: globe-names-shots.sh GRID PORT RIDE_WORLD [-- SHOT...]}
PORT=${2:?port}
RIDE=${3:?the world the app rides}
shift 3
[ "${1:-}" = -- ] && shift
case $GRID in /*) ;; *) GRID=$HOME/$GRID ;; esac
V=$(tr -d '[:space:]' <"$GRID/latest")
[ -f "$GRID/$V/root.json" ] || { echo "$GRID/$V/root.json missing" >&2; exit 2; }
SHOTS=("$@")
if [ ${#SHOTS[@]} -eq 0 ]; then
  # Karlsruhe and the Black Forest north: places only, places and major
  # roads, streets close up, a picked start point.
  SHOTS=(
    "names-places:14:ada:48.86,8.45,140"
    "names-major-roads:14:bea:48.995,8.40,22"
    "names-streets:16:cy:49.009,8.403,3.4"
    "names-pick:18:dee:48.940,8.420,9:48.9405,8.4215"
  )
fi
S=${OCW_NAMES_SITE:-$HOME/ocw-e4-names}
OUT=${OCW_SHOTS_OUT:-test-output/globe-names}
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
scripts/capped.sh --max 12G --name globe-names -- \
  "$tdir/release/world-builder" grid-names "$S/site/grid/$V" 2>&1 | tee "$OUT/grid-names.log"
du -sh "$S/site/grid/$V/names" "$S/site/grid/$V/blocks" | tee -a "$OUT/grid-names.log"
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
rc=0
for s in "${SHOTS[@]}"; do
  IFS=: read -r name secs who cam pick <<<"$s"
  IFS=, read -r lat lon alt <<<"$cam"
  c=$T/cfg-$name d=$T/data-$name k=$T/cache-$name
  rm -rf "$c" "$d" "$k"
  mkdir -p "$c" "$d" "$k"
  rider "$who" "$c"
  args=(--no-args-file --world "$RIDE" --free-ride --virtual --bots 0 --no-audio
        --cmd "menu worlds" --at "3=globe goto $lat $lon $alt")
  if [ -n "${pick:-}" ]; then
    IFS=, read -r plat plon <<<"$pick"
    args+=(--at "6=world.pick $plat $plon")
  fi
  args+=(--at "$((secs - 2))=globe.names" --at "$((secs - 1))=globe.roads")
  # shellcheck disable=SC2206 # words on purpose
  [ -n "${OCW_SHOT_ARGS:-}" ] && args+=(${OCW_SHOT_ARGS})
  echo "== $name ($secs s, rider $who): globe at $lat $lon $alt km ${pick:+, pick $pick}"
  if OCW_CONFIG_DIR=$c OCW_DATA_DIR=$d OCW_WORLD_CACHE=$k OCW_AUDIO=off OCW_TEST_OUTPUT=off \
    OCW_WORLD_CATALOGUE="http://127.0.0.1:$PORT/catalogue.json" \
    .claude/skills/run-ocw/drive.sh shot-wayland "$OUT/$name.jpg" "$secs" -- "${args[@]}"; then
    ls -l "$OUT/$name.jpg"
  else
    echo "FAILED: $name" >&2
    rc=1
  fi
  grep -E "globe names|globe roads|name files|named from the name index|start point|world list|drawn:" "$OUT/$name.log" | head -12 || true
done
exit $rc
