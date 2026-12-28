#!/usr/bin/env bash
# The places of scripts/sky-atmosphere-shots.json on the desktop app (spec 14
# Phase 9, 9B; realism plan L1b), each view with the flat colour behind Bevy's
# atmosphere (before: `sky.dome off`, `sky.backing on`), with the sky dome over
# it (after) and the dome alone (`sky.mode simple`: phones), on a GPU build machine
# (`own`: the atmosphere's own sky with nothing behind it):
#   scripts/remote.sh leela run 'scripts/sky-atmosphere-shots.sh [--only PLACE]'
# OUT (OCW_SKY_OUT, default test-output/sky-atmosphere): PLACE-SHOT-STATE.png
# in a phone's shape, joined/PLACE-SHOT.png (the states side by side) and
# numbers.txt (scripts/sky_numbers.py: the sky and the ground before the
# tonemapping). OCW_SKY_STATES="before after dome"; OCW_SKY_SHOTS="noon sunset":
# only these views; OCW_APP=PATH: a built app.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${OCW_SKY_OUT:-test-output/sky-atmosphere}
STATES=${OCW_SKY_STATES:-before after dome}
mkdir -p "$OUT/joined" "$HOME/.cache/ocw-scratch"
RAW=$(mktemp -d "$HOME/.cache/ocw-scratch/sky.XXXXXX")
trap 'rm -rf "$RAW"' EXIT
export OCW_SCENES_WORLD_CACHE=${OCW_SCENES_WORLD_CACHE:-$HOME/.cache/ocw-look/worlds}
mkdir -p "$OCW_SCENES_WORLD_CACHE"
python3 - "$RAW" "$STATES" "${OCW_SKY_SHOTS:-}" > "$RAW/scenes.toml" <<'PY'
import json, sys
sys.path.insert(0, "scripts")
import earth_place
raw, states, only = sys.argv[1], sys.argv[2].split(), sys.argv[3].split()
conf = json.load(open("scripts/sky-atmosphere-shots.json"))
COMMANDS = {
    "before": ["sky.mode atmosphere", "sky.dome off", "sky.backing on"],
    "own": ["sky.mode atmosphere", "sky.dome off", "sky.backing off"],
    "after": ["sky.mode atmosphere", "sky.dome on", "sky.backing off"],
    "dome": ["sky.mode simple", "sky.dome on"],
}
print('[defaults]')
print('args = ["--no-args-file", "--virtual", "--no-audio", "--bots", "0", "--power", "0", "--real-weather", "false", "--random-start", "false", "--window", "804x1844"]')
print('cmds = ["view auto off", "set display.quality high", "traffic road off", "traffic air off", "traffic ufo off", "hud off", "hud.profile off", "hud.photo_preview off"]')
print('pick = false')
for p in conf["places"]:
    # The simple sky once before the pictures: its pipelines take a while.
    at, t = ["3=key.hold Down on", "18=sky.mode simple", "26=sky.mode atmosphere"], 28.0
    for s in p["shots"]:
        if only and s["name"] not in only:
            continue
        at += [f"{t}=time {s['time']}", f"{t + 0.5}=time pause", f"{t + 0.5}=weather {s['weather']} wind=0",
               f"{t + 0.6}=camera.look {s['look']}"]
        t += 7
        for state in states:
            at += [f"{t}={c}" for c in COMMANDS[state]]
            shot = f"{raw}/{p['name']}-{s['name']}-{state}"
            # The simple sky's camera has 8 bits: no capture before the tonemapping.
            at += [f"{t + 2.5}=screenshot {shot}.png" if state == "dome" else f"{t + 2.5}=shot.hdr {shot}"]
            t += 3.5
        at += [f"{t}=sky.mode atmosphere", f"{t}=sky.dome on", f"{t}=sky.backing off"]
        t += 0.5
    print("\n[[scene]]")
    print(f'name = "{p["name"]}"')
    print(f'description = "The desktop sky: {p["name"]}"')
    print("args = " + json.dumps(["--world", earth_place.world(p["world"], p["near"]), "--free-ride", f"--start={p['near']}"]))
    r = p["rider"]
    print(f'riders = """\nactive = "{r["name"]}"\n\n[[rider]]')
    for k, v in r.items():
        print(f"{k} = {json.dumps(v)}")
    print('"""')
    print("at = " + json.dumps(at))
    print(f"video = 1\nwarmup = {int(t) + 2}")
PY
rc=0
OCW_AUDIO=off OCW_FPS=0 OCW_PROFILE=release OCW_TEST_OUTPUT=off OCW_FLASH_CHECK=off \
  scripts/render-scenes.sh --scenes "$RAW/scenes.toml" --out "$RAW" "$@" || rc=$?
python3 scripts/sky_numbers.py "$RAW" $STATES | tee "$OUT/numbers.txt"
for f in "$RAW"/*-"${STATES%% *}".png; do
  [ -e "$f" ] || { echo "no pictures in $RAW" >&2; exit 1; }
  view=$(basename "$f" "-${STATES%% *}.png")
  in=() n=0
  for s in $STATES; do
    # Without the rows of the time stamp and the build label.
    ffmpeg -loglevel error -y -i "$RAW/$view-$s.png" -vf crop=804:1748:0:48 -pix_fmt rgb24 "$OUT/$view-$s.png"
    in+=(-i "$OUT/$view-$s.png") n=$((n + 1))
  done
  ffmpeg -loglevel error -y "${in[@]}" -filter_complex "hstack=inputs=$n,scale=iw*0.6:-1" "$OUT/joined/$view.png"
  echo "$OUT/joined/$view.png"
done
exit "$rc"
