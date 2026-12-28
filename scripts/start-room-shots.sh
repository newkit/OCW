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
#        relative to $HOME unless absolute), or an earth of some regions
#        (scripts/start-room-site.sh), served on loopback
# SCENE  ride | failed | hosted | card | mem (default: all of these) |
#        many (ten rides, 7 min: the memory of the room after each) |
#        open (the room at 16:9, 4:3 and 21:9) | pages (each row's page) |
#        question (without a trainer: the list, the question, a ride with
#        the test rider and *Ride again* after it) | bike (a plain start's
#        bike in the room and ridden) | start (the video of the start) |
#        board (the board of open rooms and its page in every state, from a
#        made-up list: scripts/fake-rooms.py) | join (a video: from the list
#        through *Join* into a ride on a server on this computer) |
#        where (Where to ride: the globe on the wall, the page, a card, its
#        routes, a chosen one on the globe, offline, the strip; an earth
#        site; OCW_SHOTS_SIZES="2520x1080 ...": only those windows) | where-ride (a video: from the list over the globe and a route
#        into the ride; an earth site) |
#        where-offline (a ride at Vaduz, then the map server stops: the
#        list, the card, and the same ride without it; an earth site) |
#        planned (the wall calendar and Planned rides, from the same made-up
#        list: the wall with its three things, the page, a day, a card
#        before and after its room opens, nothing planned, an older server,
#        offline, a narrow window; OCW_SHOTS_SIZES as for where) |
#        planned-changed (a saved ride that moves, one more than a week
#        away, a full room) |
#        planned-video (a video: from the list over the page to a day and one of its rides) |
#        wait (waiting for a planned ride's room on its card: over an hour
#        before, counting down, stopped, long due, and each other end; OCW_SHOTS_SIZES: only the count in those windows) |
#        wait-last (the last seconds and the opening) | wait-video (a video as the screen shows it, in real
#        time: the last half minute, the room opens, the ride) |
#        subscribe (a planned ride's card with *Subscribe*, the marks in the
#        list and on the wall) | line (the line of such a ride whose room
#        has opened: over the list, a page, in the workshop; full) |
#        line-ends (it is moved, cancelled) | line-ride (in a ride, beside a junction choice, the
#        question; OCW_SHOTS_SIZES: only those windows) | line-video (a video
#        in real time: a ride, the line comes, *Join*, the question, the
#        other ride) |
#        load (how long a route loads beside a free ride at its start, new
#        and with its files kept; an earth site)
#
# OCW_SHOTS_TRUST=FILE: the public key of a site signed with a test root.
# Never asks the public server: the lists come from this computer.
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
EARTH=
if [ -f "$SITE/worlds/earth/root.json" ]; then EARTH=1
elif [ ! -f "$SITE/grid/latest" ]; then echo "$SITE/grid/latest missing" >&2; exit 2; fi
SCENES=("$@"); [ $# -gt 0 ] || SCENES=(ride failed hosted card mem)
OUT=${OCW_SHOTS_OUT:-test-output/start-room}
PORT=${OCW_SHOTS_PORT:-47931} HOST_PORT=${OCW_SHOTS_HOST_PORT:-47932}
ROUTE=${OCW_SHOTS_ROUTE:-Vaduz - Malbun}
ROUTE_END=${OCW_SHOTS_ROUTE_END:-13.25} # km, just before its end
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
TRAINER=(--virtual --power 230) TRUST=()
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
export OCW_AUDIO=off OCW_PROFILE=release OCW_FPS=0 OCW_TEST_OUTPUT=off OCW_SIZE=1920x1080
cargo build -q --release -p ocw-desktop -p world-builder -p ocw-bot
bin=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/release
W=$(mktemp -d "${OCW_SCRATCH_DIR:-$HOME/.cache}/ocw-room-shots.XXXXXX")
PIDS=()
# The open rooms of the room's board: made up.
ROOMS_PORT=${OCW_SHOTS_ROOMS_PORT:-47933}
python3 scripts/fake-rooms.py "$ROOMS_PORT" "http://127.0.0.1:$((HOST_PORT + 2))/join.json" >/dev/null 2>&1 & PIDS+=($!)
ROOMS=http://127.0.0.1:$ROOMS_PORT
trap 'kill "${PIDS[@]}" 2>/dev/null || true; rm -rf "$W"' EXIT
index=grid/latest; [ -z "$EARTH" ] || index=worlds/earth/root.json
# A grid signed with a made-up test root: that root's public key.
[ -z "${OCW_SHOTS_TRUST:-}" ] || TRUST=(--trust-root "$OCW_SHOTS_TRUST")
serve_site() {
  "$bin/world-builder" serve "$SITE" --bind "127.0.0.1:$PORT" >>"$OUT/serve.log" 2>&1 &
  SERVER=$!; PIDS+=("$SERVER")
  for _ in $(seq 50); do curl -sf -o /dev/null "http://127.0.0.1:$PORT/$index" && break; sleep 0.2; done
}
serve_site
WORLD=http://127.0.0.1:$PORT/grid/latest
if [ -n "$EARTH" ]; then
  TRUST=(--trust-root "$SITE/root.pub.json")
  # The list of maps: this site's, never the public one.
  export OCW_WORLD_CATALOGUE=http://127.0.0.1:$PORT/worlds/catalogue.json
fi

# drive.sh runs this in the app's place: the app, with its memory noted.
cat >"$W/app.sh" <<'E'
#!/usr/bin/env bash
# (Its OCW folder in the run's own home.)
[ -z "${OWN_FOLDER:-}" ] || unset OCW_DATA_DIR
HOME=$APP_HOME "$REAL_APP" "$@" & p=$!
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
  run_env APP_HOME="$W/run" MEM_CSV="$OUT/$name.mem.csv" OCW_APP="$W/app.sh" \
    .claude/skills/run-ocw/drive.sh shot-wayland "$OUT/$name-last.jpg" "$s" -- \
    --no-args-file --start-room "${TRAINER[@]}" "${TRUST[@]}" --bots 0 --record true "$@"
  local_only "$OUT/$name-last.log"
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
  # (A settings group outside [settings] makes it an old file: the rest of it
  # is not read, and the app would ask the public server.)
  printf '[settings.activities]\nmin_duration = 0\nmin_distance = 0\n[settings.net]\npublic_server = "%s"\n[settings.worlds]\nextra_hosts = "127.0.0.1:%s"\n' "${LIST:-$ROOMS/normal/join.json}" "$PORT" >"$W/run/config/ocw.toml"
  python3 -I - "$W/run/config/ocw.toml" <<'P' || { echo "the rooms' list is not on this computer" >&2; exit 3; }
import sys, tomllib
c = tomllib.load(open(sys.argv[1], "rb"))
assert set(c) == {"settings"}, sorted(c)
assert c["settings"]["net"]["public_server"].startswith("http://127.0.0.1:")
P
  [ "$rider" != new ] || return 0
  case $rider in
    ada) look='bike = "road"\nframe_color = "#C62828"\njersey_color = "#FFC107"\nhelmet_color = "#212121"\nkit = "band"\nbody_build = "slim"\nskin = 2\nhair = 3\nglasses = 1'; who="Ada Rider" ;;
    bea) look='bike = "road-aero"\nframe_color = "#1565C0"\njersey_color = "#43A047"\nhelmet_color = "#F5F5F5"\nkit = "band"\nbody_build = "athletic"\nskin = 7\nface = 2\nhair = 1\nglasses = 2'; who="Bea Climber" ;;
    cy) look='bike = "gravel"\nframe_color = "#212121"\njersey_color = "#8E24AA"\nhelmet_color = "#FF7043"\nkit = "band"\nskin = 4\nface = 1\nhair = 5'; who="Cy Sprinter" ;;
    dee) look='bike = "mtb"\nframe_color = "#00897B"\njersey_color = "#D81B60"\nhelmet_color = "#ECEFF1"\nkit = "band"\nskin = 5\nhair = 2'; who="Dee Tempo" ;;
  esac
  printf 'active = "%s"\n\n[[rider]]\nname = "%s"\nweight_kg = 68.0\nheight_cm = 175.0\n%b\n' "$who" "$who" "$look" >"$W/run/config/riders.toml"
}
# local_only LOG: the app read the list's address (else it asked the public
# server: stop before the next scene).
local_only() {
  if grep -q "unknown setting" "$1"; then
    echo "$1: the settings were not read, stopping" >&2; exit 3
  fi
}
shot() { echo "$1=screenshot $OUT/$2.jpg"; }

# waits WHAT S: a list with one planned ride to which that happens in S s;
# open: from the room's list to its card.
waits() { echo "$ROOMS/wait-$1-$(($(date +%s) + $2))/join.json"; }
open=(--at "9=menu down" --at "9.4=menu down" --at "9.8=menu down" --at "10.4=menu select" --at "13=menu select")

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
        --no-args-file --start-room --capture-warmup 0 "${TRAINER[@]}" --bots 0
      local_only "$OUT/start.log" ;;
    board)
      # The wall and the page in every state, then two cards, at 16:9.
      a=(); t=8
      at() { a+=(--at "$t=$1"); t=$(awk -v t="$t" -v w="${2:-0.4}" 'BEGIN{print t+w}'); }
      pic() { a+=(--at "$(shot "$t" "$1")"); t=$(awk -v t="$t" 'BEGIN{print t+0.5}'); }
      list() { case $1 in offline) at "set net.public_server http://127.0.0.1:9/join.json" 2 ;; off) at "set net.public_server off" 2 ;; *) at "set net.public_server $ROOMS/$1/join.json" 2 ;; esac; }
      for s in normal many full empty unknown odd slow offline off; do list $s; pic "wall-$s"; done
      list normal; at "menu down"; at "menu down"; pic wall-focus; at "menu select" 2.5
      for s in normal many full empty unknown odd slow offline off; do list $s; pic "page-$s"; done
      list many; for _ in 1 2 3 4; do at "menu down"; done; at "menu select" 0.6; pic page-many-2
      list normal; at "menu back" 2; at "menu select" 2.5; at "menu select" 1; pic card
      at "menu back"; list full; at "menu down"; at "menu down"; pic page-full-row; at "menu select" 1; pic card-full
      at "menu back"; list once; at "room.ask" 2; pic page-last-seen; at "menu back" 2; pic wall-last-seen
      list odd; at "room.join room3" 2; pic join-ended
      room board "$(awk -v t="$t" 'BEGIN{print int(t+2)}')" cy "${a[@]}"
      for size in 1440x1080 2520x1080 1280x720; do
        OCW_SIZE=$size room "board-$size" 18 dee --at "$(shot 9 "wall-$size")" --at "9.4=menu down" --at "9.8=menu down" \
          --at "10.2=menu select" --at "$(shot 13 "page-$size")" --at "13.4=menu select" --at "$(shot 16 "card-$size")"
      done ;;
    join)
      cargo build -q --release -p ocw-server
      J=$((HOST_PORT + 2)) B="47.1410,9.5209"
      "$bin/ocw-server" --listen "127.0.0.1:$HOST_PORT" --webtransport "127.0.0.1:$((HOST_PORT + 3))" --join-http "127.0.0.1:$J" \
        --join-upstream none --voice-public-host 127.0.0.1 --tls-dir "$W/tls" --bots 3 "${TRUST[@]}" \
        --world "$SITE/grid/latest#$B" --world-manifest-url "http://127.0.0.1:$PORT/grid/<grid-version>/root.json" \
        --room "tuesday=#$B,Vaduz" >"$OUT/join-server.log" 2>&1 & PIDS+=($!)
      for _ in $(seq 240); do
        curl -fsS "http://127.0.0.1:$J/join.json" 2>/dev/null | tee "$OUT/join-info.json" | grep -q '"state": *"open"' && break; sleep 0.5
      done
      LIST=http://127.0.0.1:$J/join.json folders ada
      run_env OCW_APP="$REAL_APP" .claude/skills/run-ocw/drive.sh video-wayland "$OUT/join.mp4" 32 -- \
        --no-args-file --start-room --capture-warmup 0 "${TRAINER[@]}" --bots 0 \
        --at "7=menu down" --at "7.6=menu down" --at "8.4=menu select" --at "11.5=menu select" --at "13.5=menu select"
      local_only "$OUT/join.log" ;;
    where)
      # (The rooms are the made-up ones: one is at Vaduz.)
      if [ -z "${OCW_SHOTS_SIZES:-}" ]; then
      a=(); t=9
      at() { a+=(--at "$t=$1"); t=$(awk -v t="$t" -v w="${2:-0.4}" 'BEGIN{print t+w}'); }
      pic() { a+=(--at "$(shot "$t" "$1")"); t=$(awk -v t="$t" 'BEGIN{print t+0.5}'); }
      at "menu down" 0.8; pic wall-focus
      at "menu select" 4; at "menu down"; at "menu down"; at "menu down" 6; pic page
      at "menu up" 6; pic page-teide
      at "menu down"; at "menu down" 1; pic page-more; at "menu select" 3; pic more; at "menu back" 1
      at "menu worlds"; at "place.search Vad" 3; pic search; at "place.search" 1
      at "menu worlds"; at "menu down"; at "menu down"; at "menu select" 5; pic card
      at "menu down"; at "menu select" 2; pic routes; at "menu down" 1; pic routes-row
      at "menu select" 14; pic route-on-globe
      at "menu back" 4; pic back-on-the-list; at "menu worlds"; at "menu down"; at "menu down"; at "menu select" 2
      at "menu down"; at "menu select" 1; at "menu down"; at "menu select" 10
      at "menu down"; at "menu select" 1; pic with-host
      at "place.with alone"; at "menu back"; at "menu down"; at "menu down"; at "menu down"
      at "place.card Vaduz 47.141 9.5209"; at "menu worlds"
      at "menu down"; at "menu down"; at "menu down"; at "menu select" 5; at "place.with others" 1; pic card-room
      at "menu back"; at "menu worlds"; at "menu down" 3; at "menu select" 5; pic no-routes
      room where "$(awk -v t="$t" 'BEGIN{print int(t+2)}')" bea "${a[@]}"
      fi
      for size in ${OCW_SHOTS_SIZES:-1440x1080 2520x1080 1100x1080}; do
        OCW_SIZE=$size room "where-$size" 34 cy --at "10.4=menu down" --at "$(shot 11 "wall-$size")" --at "11.4=menu select" \
          --at "14=menu down" --at "14.4=menu down" --at "$(shot 18 "page-$size")" --at "18.5=menu select" --at "$(shot 23 "card-$size")" \
          --at "23.5=menu down" --at "24=menu select" --at "$(shot 26 "routes-$size")"
      done
      [ -z "${OCW_SHOTS_SIZES:-}" ] || continue
      # The strip: a route in the big region.
      long=$(python3 scripts/start-room-loads.py lines "$SITE/worlds/earth/root.json" "http://127.0.0.1:$PORT/worlds/earth/versions" | sed -n 's/^tenerife|route|//p')
      a=(--at "9.4=$long")
      for i in $(seq 1 6); do a+=(--at "$(shot "$(awk -v i="$i" 'BEGIN{printf "%.2f",9.4+i*0.2}')" "strip-$(printf %02d "$i")")"); done
      room where-strip 60 dee "${a[@]}"
      ;;
    where-offline)
      room where-offline 118 ada --at "9=menu down" --at "9.4=menu select" --at "12=place.card Vaduz 47.141 9.5209" --at "13=place.ride" \
        --at "50=ride.end room --yes" --at "64=world.list-refresh" --at "66=menu down" --at "66.4=menu select" \
        --at "72=menu down" --at "$(shot 74 offline)" --at "75=menu select" --at "$(shot 77 offline-card)" --at "78=menu select" \
        --at "$(shot 114 offline-ride)" &
      run=$!
      # (The ride has ended by then, and nothing asks for more.)
      for _ in $(seq 400); do
        [ "$(tail -n 1 "$OUT/where-offline.mem.csv" 2>/dev/null | cut -d. -f1)" -ge 61 ] 2>/dev/null && break; sleep 0.5
      done
      kill "$SERVER"; echo "the map server is stopped"
      wait $run; serve_site ;;
    where-ride)
      folders dee
      run_env OCW_APP="$REAL_APP" .claude/skills/run-ocw/drive.sh video-wayland "$OUT/where-ride.mp4" 46 -- \
        --no-args-file --start-room --capture-warmup 0 "${TRAINER[@]}" "${TRUST[@]}" --bots 0 \
        --at "7=menu down" --at "8=menu select" --at "11=menu down" --at "11.8=menu down" --at "14.5=menu down" \
        --at "18=menu select" --at "20=menu down" --at "20.8=menu select" --at "22.5=menu down" --at "23.5=menu select" \
        --at "30=menu up" --at "31=menu select"
      local_only "$OUT/where-ride.log" ;;
    planned)
      export OWN_FOLDER=1 # ~/OCW, as a rider's: a card names the file there
      if [ -z "${OCW_SHOTS_SIZES:-}" ]; then
      a=(); t=9
      at() { a+=(--at "$t=$1"); t=$(awk -v t="$t" -v w="${2:-0.4}" 'BEGIN{print t+w}'); }
      pic() { a+=(--at "$(shot "$t" "$1")"); t=$(awk -v t="$t" 'BEGIN{print t+0.5}'); }
      list() { case $1 in offline) at "set net.public_server http://127.0.0.1:9/join.json" 2.5 ;; off) at "set net.public_server off" 2.5 ;; *) at "set net.public_server $ROOMS/$1/join.json" 2.5 ;; esac; }
      list planned; pic wall
      at "menu down"; at "menu down"; at "menu down" 0.8; pic wall-focus
      at "menu select" 3; pic page
      at "menu down" 1.5; pic page-second
      at "menu up"; at "menu select" 2; pic card-open
      at "menu back"; at "menu down"; at "menu select" 2; pic card
      at "menu select" 1.5; pic card-saved; at "menu back"
      # (More than five rides: *Choose a day* is before them.)
      at "menu up"; at "menu up" 0.6; pic page-choose; at "menu select" 1; pic days
      at "menu down"; at "menu select" 1.5; pic day
      at "menu down" 0.8; pic day-second
      at "menu back"; at "menu back"; for _ in 1 2 3 4; do at "menu down"; done; at "menu select" 1.5; pic page-next
      at "menu up" 1.5; pic page-next-month; at "menu back" 1.5
      list empty; pic wall-none; at "menu select" 2.5; pic page-none
      list normal; pic page-old-server
      list planned-once; at "planned.ask" 2; pic page-offline
      at "menu down" 1.5; pic page-offline-ride
      list offline; pic page-offline-new; list off; pic page-off
      room planned "$(awk -v t="$t" 'BEGIN{print int(t+2)}')" bea "${a[@]}"
      fi
      for size in ${OCW_SHOTS_SIZES:-1440x1080 2520x1080 900x1080}; do
        LIST=$ROOMS/planned/join.json OCW_SIZE=$size room "planned-$size" 24 cy --at "9.4=menu down" --at "9.8=menu down" \
          --at "10.2=menu down" --at "$(shot 11 "wall-$size")" --at "11.4=menu select" --at "$(shot 15 "page-$size")" \
          --at "15.5=menu down" --at "16=menu select" --at "$(shot 18.5 "card-$size")" --at "19=menu back" --at "$(shot 21 "page-second-$size")"
      done
      unset OWN_FOLDER ;;
    planned-changed)
      # A ride that moves after its calendar file was saved, one more than a
      # week away, and one whose room is full.
      export OWN_FOLDER=1
      LIST=$ROOMS/planned-moved/join.json room planned-changed 46 dee --at "9=menu down" --at "9.4=menu down" --at "9.8=menu down" \
        --at "10.4=menu select" --at "13=menu down" --at "13.6=menu select" --at "15=menu select" --at "$(shot 17 card-before-move)" \
        --at "17.5=planned.ask" --at "$(shot 20 card-moved)" --at "20.5=menu select" --at "$(shot 22.5 card-added-again)" \
        --at "23=menu back" --at "23.6=menu down" --at "24.2=menu down" --at "24.8=menu select" --at "25.6=menu up" --at "$(shot 28 page-far-ride)" \
        --at "28.5=menu back" --at "29=set net.public_server $ROOMS/planned-full/join.json" --at "$(shot 34 wall-full)" \
        --at "34.5=menu select" --at "$(shot 38 page-full)"
      unset OWN_FOLDER ;;
    planned-video)
      LIST=$ROOMS/planned/join.json folders dee
      run_env OCW_APP="$REAL_APP" .claude/skills/run-ocw/drive.sh video-wayland "$OUT/planned.mp4" 30 -- \
        --no-args-file --start-room --capture-warmup 0 "${TRAINER[@]}" --bots 0 \
        --at "7=menu down" --at "7.8=menu down" --at "8.6=menu down" --at "10=menu select" --at "13=menu down" \
        --at "14.5=menu down" --at "16.5=menu up" --at "17.1=menu up" --at "17.7=menu up" --at "19=menu select" \
        --at "21=menu down" --at "22.5=menu select" --at "25=menu select" --at "28=menu back"
      local_only "$OUT/planned.log" ;;
    wait)
      for size in ${OCW_SHOTS_SIZES:-}; do
        LIST=$(waits open 760) OCW_SIZE=$size room "wait-$size" 20 bea "${open[@]}" --at "$(shot 18 "count-$size")"
      done
      [ -z "${OCW_SHOTS_SIZES:-}" ] || continue
      LIST=$(waits open 4500) room wait-far 20 ada "${open[@]}" --at "$(shot 12.6 list-beside)" --at "$(shot 18 far)"
      LIST=$(waits open 760) room wait-count 24 bea "${open[@]}" --at "$(shot 16 count)" --at "16.5=menu select" \
        --at "$(shot 18 stopped)"
      LIST=$(waits late -360) room wait-late 20 cy "${open[@]}" --at "$(shot 18 late)"
      for what in full moved cancelled failed ended gone offline; do
        LIST=$(waits "$what" 28) room "wait-$what" 66 dee "${open[@]}" --at "$(shot 64 "end-$what")"
      done ;;
    wait-last)
      a=()
      for i in $(seq 0 19); do a+=(--at "$(shot "$((22 + i / 2)).$((i % 2 * 5))" "last-$(printf %02d "$i")")"); done
      LIST=$(waits open 32) room wait-last 38 cy "${open[@]}" "${a[@]}" ;;
    wait-video)
      cargo build -q --release -p ocw-server
      J=$((HOST_PORT + 2)) B="47.1410,9.5209"
      "$bin/ocw-server" --listen "127.0.0.1:$HOST_PORT" --webtransport "127.0.0.1:$((HOST_PORT + 3))" --join-http "127.0.0.1:$J" \
        --join-upstream none --voice-public-host 127.0.0.1 --tls-dir "$W/tls" --bots 3 "${TRUST[@]}" \
        --world "$SITE/grid/latest#$B" --world-manifest-url "http://127.0.0.1:$PORT/grid/<grid-version>/root.json" \
        --room "ride-51=#$B,Vaduz" >"$OUT/wait-server.log" 2>&1 & PIDS+=($!)
      for _ in $(seq 240); do
        curl -fsS "http://127.0.0.1:$J/join.json" 2>/dev/null | grep -q '"state": *"open"' && break; sleep 0.5
      done
      mkdir -p "$OUT/video"
      LIST=$ROOMS/wait-open-$(($(date +%s) + 40))/join.json room wait-video 80 ada --video-dir "$OUT/video" \
        --at "9=video start" --at "10=menu down" --at "10.8=menu down" --at "11.6=menu down" --at "13=menu select" --at "16=menu select" \
        --at "70=video stop" ;;
    subscribe)
      LIST=$ROOMS/planned/join.json room subscribe 28 bea --at "9=menu down" --at "9.4=menu down" --at "9.8=menu down" \
        --at "10.4=menu select" --at "13=menu down" --at "13.4=menu down" --at "13.8=menu select" --at "$(shot 16 card-subscribe)" \
        --at "16.5=menu select" --at "$(shot 18 card-subscribed)" --at "18.5=menu back" --at "$(shot 21 list-marked)" \
        --at "21.5=menu back" --at "$(shot 24 wall-marked)" ;;
    line)
      # (Subscribed through the card: *Do not join* is its first row.)
      sub=("${open[@]}" --at "15=menu down" --at "15.4=menu select" --at "16=menu back" --at "16.6=menu back")
      LIST=$(waits open 30) room line 76 ada "${sub[@]}" --at "$(shot 60 line-room)" --at "60.5=menu voice" --at "$(shot 63 line-page)" \
        --at "63.5=menu close" --at "64.5=workshop open" --at "$(shot 69 line-workshop)"
      a=(); for i in $(seq 0 9); do a+=(--at "$(shot "$((34 + i * 2))" "line-full-$i")"); done
      LIST=$(waits full 30) room line-full 56 dee "${sub[@]}" "${a[@]}"
      ;;
    line-ends)
      sub=("${open[@]}" --at "15=menu down" --at "15.4=menu select" --at "16=menu back" --at "16.6=menu back")
      for what in then off; do
        a=(); for i in $(seq 0 19); do a+=(--at "$(shot "$((70 + i * 4))" "line-$what-$(printf %02d "$i")")"); done
        LIST=$(waits $what 30) room "line-$what" 162 cy "${sub[@]}" "${a[@]}" \
          --at "$(shot 152 "line-$what-wall")" --at "152.4=menu select" --at "$(shot 156 "line-$what-list")" --at "156.5=menu select" --at "$(shot 159 "line-$what-card")"
      done ;;
    line-ride)
      sub=("${open[@]}" --at "15=menu down" --at "15.4=menu select" --at "16=menu back")
      ride=(--at "17=ride.switch --world $WORLD --route \"$ROUTE\"" --at "40=time 2026-06-20 11:00" --at "40.2=weather clear")
      for size in ${OCW_SHOTS_SIZES:-}; do
        LIST=$(waits open 40) OCW_SIZE=$size room "line-ride-$size" 80 dee "${sub[@]}" "${ride[@]}" --at "$(shot 70 "ride-line-$size")" \
          --at "71=dev.junction 4" --at "$(shot 74 "ride-line-junction-$size")"
      done
      [ -z "${OCW_SHOTS_SIZES:-}" ] || continue
      LIST=$(waits open 40) room line-ride 92 bea "${sub[@]}" "${ride[@]}" --at "$(shot 50 ride-before)" --at "$(shot 70 ride-line)" \
        --at "71=dev.junction 4" --at "$(shot 74 ride-line-junction)" --at "75=dev.junction off" --at "78=planned.line join" --at "$(shot 80 ride-question)" \
        --at "81=menu select" --at "$(shot 84 ride-goes-on)" ;;
    line-video)
      cargo build -q --release -p ocw-server
      J=$((HOST_PORT + 2)) B="47.1410,9.5209"
      "$bin/ocw-server" --listen "127.0.0.1:$HOST_PORT" --webtransport "127.0.0.1:$((HOST_PORT + 3))" --join-http "127.0.0.1:$J" \
        --join-upstream none --voice-public-host 127.0.0.1 --tls-dir "$W/tls" --bots 3 "${TRUST[@]}" \
        --world "$SITE/grid/latest#$B" --world-manifest-url "http://127.0.0.1:$PORT/grid/<grid-version>/root.json" \
        --room "ride-51=#$B,Vaduz" >"$OUT/line-server.log" 2>&1 & PIDS+=($!)
      for _ in $(seq 240); do
        curl -fsS "http://127.0.0.1:$J/join.json" 2>/dev/null | grep -q '"state": *"open"' && break; sleep 0.5
      done
      mkdir -p "$OUT/video"
      LIST=$(waits open 60) room line-video 125 ada --video-dir "$OUT/video" "${open[@]}" --at "15=menu down" --at "15.4=menu select" \
        --at "17=ride.switch --world $WORLD --route \"$ROUTE\"" --at "40=time 2026-06-20 11:00" --at "40.2=weather clear" \
        --at "56=video start" --at "90=planned.line join" --at "93=menu up" --at "94.5=menu select" --at "120=video stop" ;;
    load)
      python3 scripts/start-room-loads.py lines "$SITE/worlds/earth/root.json" "http://127.0.0.1:$PORT/worlds/earth/versions" >"$W/load.txt"
      for n in $(seq "${OCW_SHOTS_LOADS:-2}"); do
        while IFS='|' read -r region mode line <&3; do
          room "load-$region-$mode-$n" 100 ada --at "8=$line" --at "50=ride.end" --at "58=$line"
        done 3<"$W/load.txt"
      done
      python3 scripts/start-room-loads.py times "$OUT" ;;
    *) echo "unknown scene $scene" >&2; exit 2 ;;
  esac
done
