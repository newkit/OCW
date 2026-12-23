#!/usr/bin/env bash
# Pictures of a grid world built by the region driver
# (scripts/two-pass-build.sh, spec 4.7 *One build driver*) on a Linux build
# machine: serves its site folder (~/ocw-two-pass/NAME/site with
# grid/latest, `world-builder serve`, loopback only) and rides it there over
# HTTP (`--world URL/grid/latest`: the signed root, block manifests, blocks
# and tiles streamed), with fresh empty config / data / cache dirs, a
# made-up rider, the virtual trainer and no sound (OCW_AUDIO=off).
# OCW_SHOTS_WORLD=PATH rides PATH of the served site instead of
# grid/latest – an earth root (`earth/root.json#LAT,LON`, spec 4.7.5
# *E4c – built*); the site then needs no grid/. One
# script for every region; each region's shots are a list file.
#
#   scripts/grid-world-shots.sh SITE PORT [--list FILE] [--trust-root FILE] [-- SHOT...]
#
# SITE   the site folder (relative to $HOME unless absolute), e.g.
#        ocw-two-pass/liechtenstein-2pass/site – or one piece's package
#        (`…/pieces/P.ocwpkg`, ridden from the file; PORT unused)
# --list FILE  shots from a file, one per line (# comments), e.g.
#        scripts/two-pass/shots/liechtenstein.txt
# --trust-root FILE  the root key the grid is signed with, when the app
#        does not trust it already (a made-up test root)
# SHOT = MODE:NAME:SECONDS:RIDER:ARGS (ARGS: more ocw-desktop arguments,
# split on spaces; `+` stands for a space inside one argument), MODE shot
# or video (Wayland, headless weston), RIDER ada|bea|cy|dee|eli|fay|gus
# (the last three on a gravel, a mountain and a time-trial bike). Writes
# $OUT/NAME.jpg|.mp4 and .log (OUT: OCW_SHOTS_OUT, default
# test-output/grid-worlds/<the site's run name>). The app is built here
# (release) unless OCW_APP names one. Run it through remote.sh, e.g.
#   scripts/remote.sh marge run 'scripts/grid-world-shots.sh \
#     ocw-two-pass/tenerife-2pass/site 47892 --list scripts/two-pass/shots/tenerife.txt'
set -euo pipefail
cd "$(dirname "$0")/.."
SITE=${1:?usage: grid-world-shots.sh SITE PORT [--list FILE] [--trust-root FILE] [-- SHOT...]}
PORT=${2:?port}
shift 2
case $SITE in /*) ;; *) SITE=$HOME/$SITE ;; esac
PIECE=""
case $SITE in *.ocwpkg) PIECE=$SITE ;; esac
[ -n "$PIECE" ] && { [ -f "$PIECE" ] || { echo "$PIECE missing" >&2; exit 2; }; }
[ -n "$PIECE" ] || [ -n "${OCW_SHOTS_WORLD:-}" ] || [ -d "$SITE/grid" ] || { echo "$SITE/grid missing (the driver's sign stage writes it)" >&2; exit 2; }
SHOTS=() TRUST=()
while [ $# -gt 0 ]; do
  case $1 in
    --list) while IFS= read -r l; do
              case $l in ''|'#'*) ;; *) SHOTS+=("$l") ;; esac
            done <"${2:?--list FILE}"; shift 2 ;;
    --trust-root) TRUST=(--trust-root "${2:?--trust-root FILE}"); shift 2 ;;
    --) shift; SHOTS+=("$@"); break ;;
    *) SHOTS+=("$1"); shift ;;
  esac
done
[ ${#SHOTS[@]} -gt 0 ] || { echo "no shots (--list FILE or -- SHOT...)" >&2; exit 2; }
if [ -n "$PIECE" ]; then
  run=$(basename "$(dirname "$(dirname "$PIECE")")")-$(basename "$PIECE" .ocwpkg)
else
  run=$(basename "$(dirname "$SITE")")
fi
OUT=${OCW_SHOTS_OUT:-test-output/grid-worlds/$run}
T=$(dirname "$SITE")/shots-run
[ -n "$PIECE" ] && T=$(dirname "$PIECE")/shots-run-$(basename "$PIECE" .ocwpkg)
mkdir -p "$OUT" "$T"
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
tdir=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
cargo build -q --release -p world-builder
if [ -z "${OCW_APP:-}" ]; then
  cargo build -q --release -p ocw-desktop
  export OCW_APP=$tdir/release/ocw-desktop
fi
if [ -n "$PIECE" ]; then
  WORLD=$PIECE
  echo "riding the piece $PIECE"
else
  "$tdir/release/world-builder" serve "$SITE" --bind "127.0.0.1:$PORT" > "$T/serve.log" 2>&1 &
  SERVE=$!
  trap 'kill $SERVE 2>/dev/null || true' EXIT
  probe=grid/latest
  [ -n "${OCW_SHOTS_WORLD:-}" ] && probe=${OCW_SHOTS_WORLD%%#*}
  for _ in $(seq 50); do
    curl -sf -o /dev/null "http://127.0.0.1:$PORT/$probe" && break
    sleep 0.2
  done
  if [ -n "${OCW_SHOTS_WORLD:-}" ]; then
    WORLD=http://127.0.0.1:$PORT/$OCW_SHOTS_WORLD
    echo "serving $SITE: riding $WORLD"
  else
    echo "serving $SITE: latest = $(curl -sf "http://127.0.0.1:$PORT/grid/latest")"
    WORLD=http://127.0.0.1:$PORT/grid/latest
  fi
fi
rider() { # NAME DIR
  case $1 in
    ada) cat > "$2/riders.toml" <<'E'
active = "Ada Rider"

[[rider]]
name = "Ada Rider"
weight_kg = 62.0
height_cm = 168.0
ftp_w = 240
bike = "road"
frame_color = "#C62828"
jersey_color = "#FFC107"
helmet_color = "#212121"
kit = "band"
body_build = "slim"
skin = 2
hair = 3
hair_color = "#B5651D"
glasses = 1
shorts_color = "#1E1E22"
E
    ;;
    bea) cat > "$2/riders.toml" <<'E'
active = "Bea Climber"

[[rider]]
name = "Bea Climber"
weight_kg = 74.0
height_cm = 181.0
ftp_w = 280
bike = "road-aero"
frame_color = "#1565C0"
jersey_color = "#43A047"
helmet_color = "#F5F5F5"
kit = "band"
body_build = "athletic"
skin = 7
face = 2
hair = 1
hair_color = "#1B1B1B"
glasses = 2
kit_second = "#FDD835"
race_number = 17
shorts_color = "#0D47A1"
E
    ;;
    cy) cat > "$2/riders.toml" <<'E'
active = "Cy Sprinter"

[[rider]]
name = "Cy Sprinter"
weight_kg = 85.0
height_cm = 188.0
ftp_w = 300
bike = "road"
frame_color = "#212121"
jersey_color = "#8E24AA"
helmet_color = "#FF7043"
kit = "band"
skin = 4
face = 1
hair = 5
hair_color = "#E0C080"
glasses = 0
kit_second = "#FFFFFF"
kit_third = "#4A148C"
helmet_finish = "matte"
E
    ;;
    dee) cat > "$2/riders.toml" <<'E'
active = "Dee Tempo"

[[rider]]
name = "Dee Tempo"
weight_kg = 58.0
height_cm = 160.0
ftp_w = 210
bike = "road"
frame_color = "#00897B"
jersey_color = "#F06292"
helmet_color = "#FFFFFF"
kit = "band"
body_build = "slim"
skin = 9
face = 3
hair = 2
hair_color = "#3E2723"
glasses = 1
kit_second = "#26C6DA"
shorts_color = "#263238"
E
    ;;
    eli) cat > "$2/riders.toml" <<'E'
active = "Eli Gravel"

[[rider]]
name = "Eli Gravel"
weight_kg = 79.0
height_cm = 184.0
ftp_w = 270
bike = "gravel"
frame_color = "#6D4C41"
jersey_color = "#26A69A"
helmet_color = "#FFEB3B"
kit = "stripes"
skin = 5
hair = 4
hair_color = "#4E342E"
kit_second = "#ECEFF1"
shorts_color = "#37474F"
E
    ;;
    fay) cat > "$2/riders.toml" <<'E'
active = "Fay Trail"

[[rider]]
name = "Fay Trail"
weight_kg = 60.0
height_cm = 165.0
ftp_w = 220
bike = "mtb"
frame_color = "#F57C00"
jersey_color = "#3949AB"
helmet_color = "#D81B60"
kit = "chevrons"
body_build = "slim"
skin = 1
hair = 2
hair_color = "#8D6E63"
kit_second = "#FFCA28"
shorts_color = "#212121"
E
    ;;
    gus) cat > "$2/riders.toml" <<'E'
active = "Gus Aero"

[[rider]]
name = "Gus Aero"
weight_kg = 72.0
height_cm = 178.0
ftp_w = 320
bike = "tt"
frame_color = "#ECEFF1"
jersey_color = "#D32F2F"
helmet_color = "#212121"
kit = "band"
skin = 8
hair = 1
hair_color = "#1B1B1B"
kit_second = "#FFFFFF"
shorts_color = "#1E1E22"
E
    ;;
  esac
}
rc=0
for s in "${SHOTS[@]}"; do
  IFS=: read -r mode name secs who args <<<"$s"
  c=$T/cfg-$name d=$T/data-$name k=$T/cache-$name
  rm -rf "$c" "$d" "$k"
  mkdir -p "$c" "$d" "$k"
  rider "$who" "$c"
  extra=()
  for a in $args; do extra+=("${a//+/ }"); done
  common=(--no-args-file "${TRUST[@]}" --world "$WORLD" --virtual --bots 0 --no-audio)
  echo "== $mode $name ($secs s, rider $who): ${extra[*]}"
  case $mode in
    shot) m=shot-wayland f=$OUT/$name.jpg ;;
    video) m=video-wayland f=$OUT/$name.mp4 ;;
    *) echo "unknown mode $mode" >&2; exit 2 ;;
  esac
  if OCW_CONFIG_DIR=$c OCW_DATA_DIR=$d OCW_WORLD_CACHE=$k OCW_AUDIO=off OCW_TEST_OUTPUT=off \
    .claude/skills/run-ocw/drive.sh "$m" "$f" "$secs" -- "${common[@]}" "${extra[@]}"; then
    ls -l "$f"
  else
    echo "FAILED: $name" >&2
    rc=1
  fi
  # What the log says about the root's trust and the streamed world.
  grep -i -E "root|trust|signed|grid|stream" "${f%.*}.log" | grep -v -i "wgpu" | head -12 || true
done
exit $rc
