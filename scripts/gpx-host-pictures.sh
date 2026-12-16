#!/usr/bin/env bash
# Pictures of Ride -> Host a ride from a GPX on the desktop (spec 2.7 *GPX
# routes for hosted rides*, stage 2), on a Linux build machine:
#
#   scripts/remote.sh marge run 'scripts/gpx-host-pictures.sh [OUT]'
#
# On the made-up strip grid (ocw-worldstore's example made_up_grid, with a
# made-up GPX that has an off-road bow and leaves the world): the route page
# with *Import GPX ...*, the preview (map with the off-road part, the cut),
# hosting (the join link page), a rider who joins an `ocw-server` riding the
# saved route (off-road), Navi -> Routes with *Save this route* and after it.
# Every app run has fresh config / data folders, the virtual trainer, no
# sound, made-up riders. Pictures go to OUT (default
# test-output/<date>/gpx-host-desktop/) and test-output/index.md.
set -euo pipefail
cd "$(dirname "$0")/.."
source ~/.cargo/env 2>/dev/null || true
export OCW_AUDIO=off
OUT=${1:-test-output/$(date +%F)/gpx-host-desktop}
G=${OCW_GPX_GRID:-$HOME/ocw-gpx-host}
rm -rf "$G"
mkdir -p "$OUT"
SPEC=$(cargo run -q -p ocw-worldstore --example made_up_grid -- "$G")
cargo build -q -p ocw-server
D=.claude/skills/run-ocw/drive.sh
TMPS=()
fresh() { # NAME BIKE: fresh folders with one made-up rider
  local t
  t=$(mktemp -d)
  TMPS+=("$t")
  export OCW_CONFIG_DIR=$t/config OCW_DATA_DIR=$t/data OCW_WORLD_CACHE=$t/worlds
  mkdir -p "$OCW_CONFIG_DIR"
  printf 'active = "%s"\n[[rider]]\nname = "%s"\nweight_kg = %s\nheight_cm = %s\nbike = "%s"\n' \
    "$1" "$1" "$3" "$4" "$2" > "$OCW_CONFIG_DIR/riders.toml"
}
COMMON=(--virtual --no-args-file --window 1920x1080 --world "$SPEC" --free-ride --bots 2)
note() { echo "| $(date +%F) | marge | gpx-host-desktop | $1 | $2 |" >> "$OUT/index.md"; }
[ -f "$OUT/index.md" ] || echo "| date | machine | run | file | what it shows |" > "$OUT/index.md"

fresh "Ada Rider" road 61 168
$D shot-wayland "$OUT/01-host-route-import-gpx.jpg" 9 -- "${COMMON[@]}" \
  --at "3=host.plan world 0" --at "3.5=menu host-route"
note 01-host-route-import-gpx.jpg "Host a ride -> route page on the made-up grid: Free ride, Import GPX ..., the grid's route"

fresh "Bea Climber" gravel 68 175
$D shot-wayland "$OUT/02-gpx-preview.jpg" 11 -- "${COMMON[@]}" \
  --at "3=host.plan world 0" --at "3.2=host.gpx import $G/ada-bow.gpx" --at "4=menu host-gpx"
note 02-gpx-preview.jpg "The GPX preview: the route on the map (blue on roads, orange off-road), distance, climb, the cut at the world's edge, trim, blocks"

fresh "Cleo Sprint" tt 57 162
$D shot-wayland "$OUT/03-hosting-join-link.jpg" 16 -- "${COMMON[@]}" \
  --at "3=host.plan world 0" --at "3.2=host.gpx import $G/ada-bow.gpx" \
  --at "5=host.gpx host" --at "5.5=host.plan bots 2" \
  --at "6=host start --port 47871 --upnp off --voice off" --at "12=menu host-link"
note 03-hosting-join-link.jpg "Hosting the imported route: the join link page"
ROUTE=$(find "$OCW_DATA_DIR" -name '*.ocw-graph-route' -not -path '*/joined/*' | head -1)
[ -n "$ROUTE" ] || { echo "no saved route in $OCW_DATA_DIR" >&2; exit 1; }
cp "$ROUTE" "$G/hosted.ocw-graph-route"

# A server riding the saved route; riders join it.
target/debug/ocw-server --listen 127.0.0.1:47872 --world "$SPEC" --route "$G/hosted.ocw-graph-route" \
  --bots 3 > "$G/server.log" 2>&1 &
SERVER=$!
trap 'kill $SERVER 2>/dev/null || true; rm -rf "${TMPS[@]}"' EXIT
for _ in $(seq 1 120); do grep -q 'ocw://' "$G/server.log" && break; sleep 1; done
LINK=$(grep -o 'ocw://[^ ]*' "$G/server.log" | head -1 | sed -E 's#ocw://[^:/?]+#ocw://127.0.0.1#')
echo "join link: $LINK"
JOIN=(--virtual --no-args-file --window 1920x1080 --world "$SPEC" --free-ride --power 420)

fresh "Dana Hill" mtb 74 181
$D shot-wayland "$OUT/04-joiner-off-road.jpg" 45 -- "${JOIN[@]}" --at "3=join \"$LINK\""
note 04-joiner-off-road.jpg "A rider who joined rides the host's GPX route on its off-road part"

fresh "Emil Rider" road 80 186
$D shot-wayland "$OUT/05-save-this-route.jpg" 20 -- "${JOIN[@]}" --at "3=join \"$LINK\"" --at "15=menu routes"
note 05-save-this-route.jpg "The joiner's Navi -> Routes: Save this route (the host's route)"

fresh "Fay Climber" gravel 63 170
$D shot-wayland "$OUT/06-route-saved.jpg" 22 -- "${JOIN[@]}" --at "3=join \"$LINK\"" \
  --at "15=ride.save-route" --at "16=menu routes"
note 06-route-saved.jpg "After Save this route: the route saved in the joiner's routes, listed as theirs"
ls -la "$OUT"
