#!/usr/bin/env bash
# The places of scripts/sky-dome-shots.json on the desktop app, each view with
# Bevy's atmosphere, with the sky dome (`sky.mode simple`) and with the flat
# colour of before (spec 14 Phase 9, 9B; realism plan L1), on a GPU build machine:
#   scripts/remote.sh leela run 'scripts/sky-dome-shots.sh [--only PLACE]'
# OUT (OCW_SKY_OUT, default test-output/sky-dome/desktop): PLACE-SHOT-
# {atmosphere,dome,flat}.png in a phone's shape. OCW_APP=PATH: a built app.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${OCW_SKY_OUT:-test-output/sky-dome/desktop}
RAW=test-output/sky-dome/raw
rm -rf "$RAW"
mkdir -p "$OUT" "$RAW"
export OCW_SCENES_WORLD_CACHE=${OCW_SCENES_WORLD_CACHE:-$HOME/.cache/ocw-look/worlds}
mkdir -p "$OCW_SCENES_WORLD_CACHE"
python3 - "$RAW" > "$RAW/scenes.toml" <<'PY'
import json, sys
sys.path.insert(0, "scripts")
import earth_place
raw = sys.argv[1]
conf = json.load(open("scripts/sky-dome-shots.json"))
print('[defaults]')
print('args = ["--no-args-file", "--virtual", "--no-audio", "--bots", "0", "--power", "0", "--real-weather", "false", "--random-start", "false", "--window", "804x1844"]')
print('cmds = ["view auto off", "set display.quality high", "traffic road off", "traffic air off", "traffic ufo off", "hud off", "hud.profile off", "hud.photo_preview off"]')
print('pick = false')
for p in conf["places"]:
    # The simple sky once before the pictures: its pipelines take a while.
    at, t = ["3=key.hold Down on", "18=sky.mode simple", "26=sky.mode atmosphere"], 28.0
    for s in p["shots"]:
        at += [f"{t}=time {s['time']}", f"{t + 0.5}=time pause", f"{t + 0.5}=weather {s['weather']} wind=0",
               f"{t + 0.6}=camera.look {s['look']}"]
        t += 7
        for state, cmds in (("atmosphere", ["sky.mode atmosphere"]), ("dome", ["sky.mode simple", "sky.dome on"]),
                            ("flat", ["sky.dome off"])):
            at += [f"{t}={c}" for c in cmds]
            at += [f"{t + 2.5}=screenshot {raw}/{p['name']}-{s['name']}-{state}.png"]
            t += 3
        at += [f"{t}=sky.mode atmosphere", f"{t}=sky.dome on"]
        t += 0.5
    print("\n[[scene]]")
    print(f'name = "{p["name"]}"')
    print(f'description = "The sky dome beside the atmosphere: {p["name"]}"')
    print("args = " + json.dumps(["--world", earth_place.world(p["world"], p["near"]), "--free-ride", f"--start={p['near']}"]))
    print("at = " + json.dumps(at))
    print(f"video = 1\nwarmup = {int(t) + 2}")
PY
rc=0
OCW_AUDIO=off OCW_FPS=0 OCW_PROFILE=release OCW_TEST_OUTPUT=off OCW_FLASH_CHECK=off \
  scripts/render-scenes.sh --scenes "$RAW/scenes.toml" --out "$RAW" "$@" || rc=$?
for f in "$RAW"/*.png; do
  [ -e "$f" ] || { echo "no pictures in $RAW" >&2; exit 1; }
  # Without the rows of the time stamp and the build label.
  ffmpeg -loglevel error -y -i "$f" -vf crop=804:1748:0:48 -pix_fmt rgb24 "$OUT/$(basename "$f")"
  echo "$OUT/$(basename "$f")"
done
exit "$rc"
