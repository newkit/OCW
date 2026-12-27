#!/usr/bin/env bash
# Pictures and numbers of the start room (spec 3.2.8): the room as the app
# opens it, its list's pages, the flight as a video (stage 3), and the way
# between the room and a ride (stage 2) on a Linux build machine with a graphics card, headless
# (Wayland), with fresh empty folders, made-up riders, the virtual trainer
# and no sound (OCW_AUDIO=off). Each scene starts with no tiles and no
# compiled shaders kept, as on a new computer.
#
#   scripts/start-room-shots.sh SITE [SCENE...]
#
# SITE   a region's site folder with grid/latest (scripts/two-pass-build.sh;
#        relative to $HOME unless absolute), served on loopback
# SCENE  ride | failed | hosted | card | mem (default: all of these) |
#        many (ten rides, 7 min: the memory of the room after each) |
#        open (the room at 16:9, 4:3 and 21:9) | pages (each row's page) |
#        question (without a trainer: the list, the question, a ride with
#        the test rider and *Ride again* after it) | bike (a plain start's
#        bike in the room and ridden) | start (the video of the start)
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
TRAINER=(--virtual --power 230)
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
  folders "$rider"
  run_env MEM_CSV="$OUT/$name.mem.csv" OCW_APP="$W/app.sh" \
    .claude/skills/run-ocw/drive.sh shot-wayland "$OUT/$name-last.jpg" "$s" -- \
    --no-args-file --start-room "${TRAINER[@]}" --bots 0 --record true "$@"
}
run_env() {
  env OCW_CONFIG_DIR="$W/run/config" OCW_DATA_DIR="$W/run/data" OCW_WORLD_CACHE="$W/run/worlds" \
    MESA_SHADER_CACHE_DIR="$W/run/shaders" OCW_ACTIVITIES_DIR="$W/run/Activities/OCW" "$@"
}
# folders RIDER: new folders, with a made-up rider in them ("new": none, as
# on a new computer).
folders() {
  local rider=$1 look who
  rm -rf "$W/run"; mkdir -p "$W/run/config"
  printf '[activities]\nmin_duration = 0\nmin_distance = 0\n' >"$W/run/config/ocw.toml"
  [ "$rider" != new ] || return 0
  case $rider in
    ada) look='bike = "road"\nframe_color = "#C62828"\njersey_color = "#FFC107"\nhelmet_color = "#212121"\nkit = "band"\nbody_build = "slim"\nskin = 2\nhair = 3\nglasses = 1'; who="Ada Rider" ;;
    bea) look='bike = "road-aero"\nframe_color = "#1565C0"\njersey_color = "#43A047"\nhelmet_color = "#F5F5F5"\nkit = "band"\nbody_build = "athletic"\nskin = 7\nface = 2\nhair = 1\nglasses = 2'; who="Bea Climber" ;;
    cy) look='bike = "gravel"\nframe_color = "#212121"\njersey_color = "#8E24AA"\nhelmet_color = "#FF7043"\nkit = "band"\nskin = 4\nface = 1\nhair = 5'; who="Cy Sprinter" ;;
    dee) look='bike = "mtb"\nframe_color = "#00897B"\njersey_color = "#D81B60"\nhelmet_color = "#ECEFF1"\nkit = "band"\nskin = 5\nhair = 2'; who="Dee Tempo" ;;
  esac
  printf 'active = "%s"\n\n[[rider]]\nname = "%s"\nweight_kg = 68.0\nheight_cm = 175.0\n%b\n' "$who" "$who" "$look" >"$W/run/config/riders.toml"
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
    open)
      for size in 1920x1080 1440x1080 2520x1080; do
        OCW_SIZE=$size room "open-$size" 9 ada
      done ;;
    pages)
      a=(); t=8
      step() { a+=(--at "$t=$1"); t=$(awk -v t="$t" 'BEGIN{print t+0.4}'); }
      snap() { t=$(awk -v t="$t" -v w="${2:-1.6}" 'BEGIN{print t+w}'); a+=(--at "$(shot "$t" "$1")"); t=$(awk -v t="$t" 'BEGIN{print t+0.4}'); }
      snap list
      for page in where:4 rooms:1.6 planned:1.6 workshop:2 trainer:1.6 more:1.6; do
        step "menu down"; step "menu select"; snap "page-${page%:*}" "${page#*:}"
        if [ "${page%:*}" = workshop ]; then step "workshop back"; t=$(awk -v t="$t" 'BEGIN{print t+1.5}'); else step "menu back"; fi
      done
      room pages "$(awk -v t="$t" 'BEGIN{print int(t+2)}')" bea "${a[@]}" ;;
    question)
      # No trainer; never the computer's own Bluetooth or ANT.
      TRAINER=(--no-ant --ble-sim "Made-up HR 0002:-58:77")
      room question 40 cy --at "$(shot 8 no-trainer-list)" --at "8.4=menu down" --at "8.8=menu select" \
        --at "$(shot 10 trainer-question)" --at "10.4=menu down" --at "10.8=menu select" \
        --at "$(shot 24 test-rider-ride)" --at "25=ride.end" --at "$(shot 28 again-list)"
      TRAINER=(--virtual --power 230) ;;
    bike)
      room bike 34 new --at "$(shot 8 bike-room-list)" --at "8.4=workshop open" --at "$(shot 11 bike-room)" \
        --at "12=ride.switch --route hills" --at "24=time 2026-06-20 11:00" --at "24.2=weather clear" --at "26=camera.orbit 100 8 5" --at "$(shot 29 bike-ridden)" ;;
    start)
      folders dee
      run_env OCW_APP="$REAL_APP" .claude/skills/run-ocw/drive.sh video-wayland "$OUT/start.mp4" 10 -- \
        --no-args-file --start-room --capture-warmup 0 "${TRAINER[@]}" --bots 0 ;;
    *) echo "unknown scene $scene" >&2; exit 2 ;;
  esac
done
