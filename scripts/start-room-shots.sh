#!/usr/bin/env bash
# Pictures and numbers of the way between the start room and a ride (spec
# 3.2.8 stage 2) on a Linux build machine with a graphics card, headless
# (Wayland), with fresh empty folders, made-up riders, the virtual trainer
# and no sound (OCW_AUDIO=off). Each scene starts with no tiles and no
# compiled shaders kept, as on a new computer.
#
#   scripts/start-room-shots.sh SITE [SCENE...]
#
# SITE   a region's site folder with grid/latest (scripts/two-pass-build.sh;
#        relative to $HOME unless absolute), served on loopback
# SCENE  ride | failed | hosted | card | mem (default: all of these) |
#        many (ten rides, 7 min: the memory of the room after each)
#
# Writes $OUT/NAME.jpg and the logs (OUT: OCW_SHOTS_OUT, default
# test-output/start-room), and for each scene $OUT/NAME.mem.csv: the app's memory
# (RSS, MB) every 0.25 s since its start. A ride takes as long to load as it
# takes, so the shots of the strip are a row of pictures to choose from.
set -euo pipefail
export LC_ALL=C # numbers with a point
cd "$(dirname "$0")/.."
SITE=${1:?usage: start-room-shots.sh SITE [SCENE...]}; shift
case $SITE in /*) ;; *) SITE=$HOME/$SITE ;; esac
[ -f "$SITE/grid/latest" ] || { echo "$SITE/grid/latest missing" >&2; exit 2; }
SCENES=("$@"); [ $# -gt 0 ] || SCENES=(ride failed hosted card mem)
OUT=${OCW_SHOTS_OUT:-test-output/start-room}
PORT=${OCW_SHOTS_PORT:-47931} HOST_PORT=${OCW_SHOTS_HOST_PORT:-47932}
ROUTE=${OCW_SHOTS_ROUTE:-Vaduz - Malbun}
ROUTE_END=${OCW_SHOTS_ROUTE_END:-13.25} # km, just before its end
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
export OCW_AUDIO=off OCW_PROFILE=release OCW_FPS=0 OCW_TEST_OUTPUT=off OCW_SIZE=1920x1080
cargo build -q --release -p ocw-desktop -p world-builder -p ocw-bot
bin=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/release
W=$(mktemp -d "${OCW_SCRATCH_DIR:-$HOME/.cache}/ocw-room-shots.XXXXXX")
PIDS=()
trap 'kill "${PIDS[@]}" 2>/dev/null || true; rm -rf "$W"' EXIT
"$bin/world-builder" serve "$SITE" --bind "127.0.0.1:$PORT" >"$OUT/serve.log" 2>&1 &
PIDS+=($!)
for _ in $(seq 50); do curl -sf -o /dev/null "http://127.0.0.1:$PORT/grid/latest" && break; sleep 0.2; done
WORLD=http://127.0.0.1:$PORT/grid/latest

# drive.sh runs this in the app's place: the app, with its memory noted.
cat >"$W/app.sh" <<'E'
#!/usr/bin/env bash
"$REAL_APP" "$@" & p=$!
trap 'kill $p 2>/dev/null' TERM INT
t0=$(date +%s.%N)
echo "s,rss_mb" >"$MEM_CSV"
while kill -0 $p 2>/dev/null; do
  r=$(awk '/^VmRSS/{print $2/1024}' /proc/$p/status 2>/dev/null) || break
  [ -n "$r" ] && echo "$(date +%s.%N | awk -v a="$t0" '{printf "%.2f",$1-a}'),$r" >>"$MEM_CSV"
  sleep 0.25
done
wait $p
E
chmod +x "$W/app.sh"
export REAL_APP=$bin/ocw-desktop

# room NAME SECONDS RIDER [app arguments...]: starts in the room.
room() {
  local name=$1 s=$2 rider=$3; shift 3
  rm -rf "$W/run"; mkdir -p "$W/run/config"
  case $rider in
    ada) look='bike = "road"\nframe_color = "#C62828"\njersey_color = "#FFC107"\nhelmet_color = "#212121"\nkit = "band"\nbody_build = "slim"\nskin = 2\nhair = 3\nglasses = 1'; who="Ada Rider" ;;
    bea) look='bike = "road-aero"\nframe_color = "#1565C0"\njersey_color = "#43A047"\nhelmet_color = "#F5F5F5"\nkit = "band"\nbody_build = "athletic"\nskin = 7\nface = 2\nhair = 1\nglasses = 2'; who="Bea Climber" ;;
    cy) look='bike = "gravel"\nframe_color = "#212121"\njersey_color = "#8E24AA"\nhelmet_color = "#FF7043"\nkit = "band"\nskin = 4\nface = 1\nhair = 5'; who="Cy Sprinter" ;;
    dee) look='bike = "mtb"\nframe_color = "#00897B"\njersey_color = "#D81B60"\nhelmet_color = "#ECEFF1"\nkit = "band"\nskin = 5\nhair = 2'; who="Dee Tempo" ;;
  esac
  printf 'active = "%s"\n\n[[rider]]\nname = "%s"\nweight_kg = 68.0\nheight_cm = 175.0\n%b\n' "$who" "$who" "$look" >"$W/run/config/riders.toml"
  printf '[activities]\nmin_duration = 0\nmin_distance = 0\n' >"$W/run/config/ocw.toml"
  OCW_CONFIG_DIR=$W/run/config OCW_DATA_DIR=$W/run/data OCW_WORLD_CACHE=$W/run/worlds MESA_SHADER_CACHE_DIR=$W/run/shaders OCW_ACTIVITIES_DIR=$W/run/Activities/OCW \
    MEM_CSV=$OUT/$name.mem.csv OCW_APP=$W/app.sh \
    .claude/skills/run-ocw/drive.sh shot-wayland "$OUT/$name-last.jpg" "$s" -- \
    --no-args-file --start-room --virtual --power 230 --bots 0 --record true "$@"
}
shot() { echo "$1=screenshot $OUT/$2.jpg"; }

for scene in "${SCENES[@]}"; do
  echo "== $scene"
  case $scene in
    ride)
      a=(--at "6=ride.switch --world $WORLD --route \"$ROUTE\"")
      for i in $(seq 1 16); do
        a+=(--at "$(shot "$(awk -v i="$i" 'BEGIN{printf "%.2f",6+(i<9?i*0.05:0.4+(i-8)*0.2)}')" "strip-$(printf %02d "$i")")")
      done
      a+=(--at "40=menu open" --at "40.4=menu up" --at "40.8=menu select" --at "$(shot 42 end-ride)")
      a+=(--at "42.4=set activities.min_duration 5" --at "42.6=set activities.min_distance 1000" --at "$(shot 43 end-ride-short)")
      a+=(--at "43.6=set activities.min_duration 0" --at "44=menu close" --at "45=ride.end")
      for i in 1 2 3 4 5 6 8 10 15 20 30; do
        a+=(--at "$(shot "$(awk -v i="$i" 'BEGIN{printf "%.2f",45+i*0.1}')" "back-$(printf %02d "$i")")")
      done
      room ride 52 ada "${a[@]}" ;;
    failed)
      room failed 14 bea --at "6=ride.switch --world http://127.0.0.1:9/grid/latest --route \"$ROUTE\"" \
        --at "$(shot 12 failed)" ;;
    hosted)
      room hosted 34 cy --at "5=host.plan world 0" --at "5.2=host.plan route hills" --at "5.4=host.plan bots 0" \
        --at "6=host start --port $HOST_PORT --upnp off --voice off" \
        --at "26=ride.end" --at "$(shot 28 hosted)" --at "29=ride.end room --yes" --at "$(shot 32 hosted-after)" &
      run=$!
      sleep 14
      "$bin/ocw-bot" --server "127.0.0.1:$HOST_PORT" --insecure-dev --route hills --riders 3 --seconds 30 >"$OUT/hosted-guests.log" 2>&1 &
      PIDS+=($!)
      wait $run ;;
    card)
      # In steps: a jump past roads that are not loaded yet leaves the route.
      jumps=()
      for km in $(seq "${ROUTE_END%.*}"); do jumps+=(--at "$((16 + km * 3))=teleport $km"); done
      room card 100 dee --at "5=ride.switch --world $WORLD --route \"$ROUTE\"" --at "14=sim.power 900" \
        "${jumps[@]}" --at "64=teleport $ROUTE_END" \
        --at "$(shot 84 end-card)" --at "86=menu up" --at "86.4=menu up" --at "86.8=menu select" --at "$(shot 90 room-after)" ;;
    mem)
      room mem 170 ada --at "10=ride.switch --world $WORLD --route \"$ROUTE\"" --at "50=ride.end" \
        --at "70=ride.switch --world $WORLD --route \"$ROUTE\"" --at "110=ride.end" \
        --at "130=ride.switch --world $WORLD --route \"$ROUTE\"" --at "155=ride.end" ;;
    many)
      # Ten rides of 25 s with 15 s of the room after each: does it grow?
      a=()
      for i in $(seq 0 9); do
        a+=(--at "$((10 + i * 40))=ride.switch --world $WORLD --route \"$ROUTE\"" --at "$((35 + i * 40))=ride.end")
      done
      room many 415 bea "${a[@]}" ;;
    *) echo "unknown scene $scene" >&2; exit 2 ;;
  esac
done
