#!/usr/bin/env python3
"""Before / after pictures of the light grid (spec 4.6.6, realism plan stage
GI3): every place stands still and saves the same view with `light.grid off`
(the hemisphere light alone) and `on`; `--ride` records rides instead.

    scripts/remote.sh leela run 'scripts/light-grid-shots.py [--only GLOB,...]'
        a GPU build machine, High, 2560x1440: OUT/PLACE-LIGHT-{before,after}.png
    scripts/remote.sh leela run 'scripts/light-grid-shots.py --ride [--only ...]'
        OUT/ride-NAME-{before,after}.mp4
    scripts/light-grid-shots.py --riders [--ride | --web] [--only ...]
        stage GI4: the grid lights the world in both pictures, `before` the
        riders, bikes and vehicles without it (`light.grid world`)
    scripts/light-grid-shots.py --night before|after [--ride] [--only ...]
        stage GI5a: the moon in the grid. The grid is on in both, so `before`
        is made by the build without the stage and `after` by the one with
        it: OUT/PLACE-LIGHT-LABEL.png, with --ride OUT/ride-NAME-LABEL.mp4
    make web && scripts/light-grid-shots.py --web [--only ...]
        the browser app on WebGPU at High in headless Chromium, the first
        light of each place: OUT/web-PLACE-{before,after}.png, the frame times
        and any error of the page in OUT/web.json

and how much darker or brighter each picture got (mean luminance of the
displayed picture, linear, whole and lower half) in OUT/brightness.txt.

OUT: --out, default test-output/light-grid. Each place has its own seeded
rider. The streamed worlds stay in OCW_SCENES_WORLD_CACHE (default
~/.cache/ocw-look/worlds)."""

import argparse
import fnmatch
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts"))
import earth_place  # noqa: E402
import look_suite  # noqa: E402

# The regions of the places (scripts/earth_place.py).
BF, AD, LI, TF = "blackforest", "andorra", "liechtenstein", "tenerife"
CLEAR, GREY = ["weather clear"], ["weather overcast"]

# place, what it shows, world, start (lat,lon), camera commands,
# lights: (name, local time, weather commands)
PLACES = [
    ("bridge", "Under a road bridge in Santa Cruz, Tenerife", TF, "25453,-19461",
     ["camera.orbit 165 5 7"],
     [("noon", "2026-06-21 13:00", CLEAR), ("dusk", "2026-06-21 21:00", CLEAR)]),
    ("tunnel", "Inside the mouth of the tunnel to Steg, Liechtenstein", LI, "47.11594,9.56015",
     ["camera.orbit 165 5 7"], [("noon", "2026-06-21 13:20", CLEAR)]),
    ("tunnel-mouth", "Before the lower portal of the tunnel to Steg, Liechtenstein", LI, "47.11624,9.55930",
     ["camera.orbit 12 7 11"], [("noon", "2026-06-21 13:20", CLEAR), ("dusk", "2026-06-21 21:10", CLEAR)]),
    ("gorge", "A gorge road in Andorra", AD, "42.56638,1.59373",
     ["camera.orbit 160 6 8"], [("noon", "2026-06-21 13:30", CLEAR)]),
    ("street", "A narrow street, northern Black Forest", BF, "48.9410,8.4075",
     ["camera.orbit 165 5 7"],
     [("noon", "2026-06-21 13:25", CLEAR), ("morning", "2026-06-21 07:30", CLEAR)]),
    ("old-street", "Cobbled street below Vaduz castle", LI, "-2219,2091",
     ["camera.orbit 165 5 6.5", "camera.aim 8 3"],
     [("noon", "2026-08-25 13:20", CLEAR), ("evening", "2026-08-25 19:40", CLEAR)]),
    ("forest-road", "A forest road, northern Black Forest", BF, "6831,8577",
     ["camera.orbit 160 6 6.5"],
     [("noon", "2026-06-21 13:25", CLEAR), ("overcast", "2026-06-21 13:25", GREY)]),
    ("meadow", "Open land at the Schwarzwaldhochstrasse", BF, "-12902,30167",
     ["camera.orbit 200 9 14"],
     [("noon", "2026-06-15 13:20", CLEAR), ("dusk", "2026-06-15 21:50", CLEAR)]),
    # Ways under roads without a bridge of the map (spec 4.8.6 *Rule: a way
    # under a road stays open*), along the road as the rider sees it.
    ("underpass", "The road under the first bridge in Santa Cruz, Tenerife", TF, "25418,-19489",
     [], [("noon", "2026-06-21 13:00", CLEAR)]),
    ("underpass-ordino", "A rider in the underpass beside the roundabout in Ordino, Andorra", AD, "-5428,-1533",
     ["camera.path key -5412 1289.1 -1527 290 -3", "camera.path key -5412 1289.1 -1527 290 -3",
      "camera.path play --seconds 600"], [("noon", "2026-06-21 13:30", CLEAR)]),
    # Two roads beside each other at different heights (spec 4.8.6 *Rule: the
    # wall stands beside the lower road*), from the lower one.
    ("twin-carriageways", "The lower of the twin carriageways in Andorra la Vella", AD, "-6700,3",
     [], [("noon", "2026-06-21 12:00", CLEAR)]),
    ("llorts-cycleway", "The cycleway beside and under the CG-3 near Llorts, Andorra", AD, "-5998,-5647",
     [], [("noon", "2026-06-21 12:00", CLEAR)]),
]
# ride, what it shows, world, start (lat,lon), local time, watts, commands
# before the ride, seconds
RIDES = [
    ("underpass", "Riding under two road bridges in Santa Cruz, Tenerife", TF,
     "25418,-19489", "2026-06-21 13:00", 220, [], 14),
    ("forest", "Riding a forest road, northern Black Forest", BF,
     "6831,8577", "2026-06-21 13:25", 260, [], 14),
    ("old-town", "Riding down through Vaduz below the castle", LI,
     "-2219,2091", "2026-08-25 13:20", 220, [], 14),
    ("twin-carriageways", "Riding the lower of the twin carriageways in Andorra la Vella", AD,
     "-6700,3", "2026-06-21 12:00", 260, [], 14),
    ("llorts-cycleway", "Riding the cycleway beside the CG-3 near Llorts, Andorra", AD,
     "-5998,-5647", "2026-06-21 12:00", 260, [], 14),
]
STATES = [("before", "off"), ("after", "on")]
SEED = 20261224
# What riders and vehicles look like in the grid's light (`--riders`, stage
# GI4). `cars`: a car, a van, a lorry and a bus ahead of the rider.
CARS = "traffic.demo ahead"
RIDER_STATES = [("before", "world"), ("after", "on")]
RIDER_PLACES = [
    ("rider-bridge", "A rider under a road bridge in Santa Cruz, Tenerife", TF, "25453,-19461",
     ["camera.orbit 165 5 5"],
     [("noon", "2026-06-21 13:00", CLEAR), ("dusk", "2026-06-21 21:00", CLEAR)]),
    ("cars-bridge", "Cars, a lorry and a bus under the road bridge in Santa Cruz", TF, "25453,-19461",
     ["camera.orbit 12 8 8", CARS],
     [("noon", "2026-06-21 13:00", CLEAR), ("dusk", "2026-06-21 21:00", CLEAR)]),
    ("rider-street", "A rider in a narrow street in the shade, northern Black Forest", BF, "48.9410,8.4075",
     ["camera.orbit 165 5 5"], [("morning", "2026-06-21 07:30", CLEAR)]),
    ("cars-street", "Cars in the narrow street in the shade", BF, "48.9410,8.4075",
     ["camera.orbit 12 8 8", CARS], [("morning", "2026-06-21 07:30", CLEAR)]),
    ("rider-forest", "A rider on a forest road, northern Black Forest", BF, "6831,8577",
     ["camera.orbit 160 6 5"],
     [("noon", "2026-06-21 13:25", CLEAR), ("overcast", "2026-06-21 13:25", GREY)]),
    ("cars-forest", "Cars on the forest road", BF, "6831,8577",
     ["camera.orbit 12 8 8", CARS], [("overcast", "2026-06-21 13:25", GREY)]),
    ("rider-tunnel-mouth", "A rider before the lower portal of the tunnel to Steg, Liechtenstein", LI,
     "47.11624,9.55930", ["camera.orbit 12 7 6"],
     [("noon", "2026-06-21 13:20", CLEAR), ("dusk", "2026-06-21 21:10", CLEAR)]),
    ("rider-tunnel", "A rider inside the tunnel to Steg (lamps: no grid, must not change)", LI,
     "47.11594,9.56015", ["camera.orbit 165 5 5"], [("noon", "2026-06-21 13:20", CLEAR)]),
    ("cars-tunnel", "Cars inside the tunnel to Steg (lamps: no grid, must not change)", LI,
     "47.11594,9.56015", ["camera.orbit 12 8 8", CARS], [("noon", "2026-06-21 13:20", CLEAR)]),
    ("gallery", "A rider in an avalanche gallery on the road to Arcalis, Andorra", AD, "-6660,-10113",
     ["camera.orbit 165 5 6"], [("noon", "2026-07-02 14:00", CLEAR)]),
    ("cars-gallery", "Cars in the avalanche gallery on the road to Arcalis", AD, "-6660,-10113",
     ["camera.orbit 12 8 8", CARS], [("noon", "2026-07-02 14:00", CLEAR)]),
    ("workshop", "The workshop while the ride stands under the bridge (its own light, must not change)", TF,
     "25453,-19461", ["workshop open"], [("noon", "2026-06-21 13:00", CLEAR)]),
    ("rider-open", "A rider on open land at the Schwarzwaldhochstrasse", BF, "-12902,30167",
     ["camera.orbit 200 9 6"], [("noon", "2026-06-15 13:20", CLEAR)]),
    ("cars-open", "Cars on open land at the Schwarzwaldhochstrasse", BF, "-12902,30167",
     ["camera.orbit 12 8 8", CARS], [("noon", "2026-06-15 13:20", CLEAR)]),
]
# Moonlight (`--night`, stage GI5a). The nights of the full moon of 24
# November and of the new moon of 9 December 2026. The bike lamps are off
# where only the moon is meant to light.
FULL, NEW, DARK = "2026-11-25", "2026-12-09", "sky.lights off"
SNOW = ["weather clear", "weather snowcover=1"]
NIGHT_PLACES = [
    ("snow-field", "A snow field at the Schwarzwaldhochstrasse", BF, "-12902,30167",
     ["camera.orbit 200 9 8", DARK],
     [("full-moon", f"{FULL} 01:00", SNOW), ("new-moon", f"{NEW} 01:00", SNOW)]),
    ("narrow-street", "A narrow street, northern Black Forest", BF, "48.9410,8.4075",
     ["camera.orbit 165 5 7"],
     [("evening-moon", f"{FULL} 21:00", CLEAR), ("full-moon", f"{FULL} 01:00", CLEAR),
      ("late-moon", f"{FULL} 04:30", CLEAR), ("new-moon", f"{NEW} 01:00", CLEAR)]),
    ("village-street", "Cobbled street below Vaduz castle", LI, "-2219,2091",
     ["camera.orbit 165 5 6.5", "camera.aim 8 3"],
     [("full-moon", f"{FULL} 01:00", CLEAR), ("evening-moon", f"{FULL} 20:30", CLEAR),
      ("new-moon", f"{NEW} 01:00", CLEAR), ("cloudy-new-moon", f"{NEW} 01:00", GREY),
      # As beyond the grid, or without one (it counts 1 %).
      ("cloudy-beyond-grid", f"{NEW} 01:00", [*GREY, "light.grid 1"]),
      # The menu's "realistic darkness".
      ("cloudy-dark-setting", f"{NEW} 01:00", [*GREY, "light.grid 100", "set display.night_brightness 0"])]),
    # The sun 2.8° down, the moon 18° high in the east.
    ("valley-dusk", "The Rhine valley's far side from above Vaduz in the dusk", LI,
     "47.1310,9.5420", ["camera.orbit 180 12 14", DARK],
     [("west", "2026-11-22 16:54", CLEAR),
      ("north", "2026-11-22 16:54", [*CLEAR, "camera.orbit 270 12 14"])]),
    ("teide-sand", "Sand and gravel in the Llano de Ucanca below the Teide", TF, "-11351,7961",
     ["camera.orbit 207 5 6.5", "camera.aim -5 2", DARK], [("full-moon", f"{FULL} 01:00", CLEAR)]),
    ("forest-road", "A forest road, northern Black Forest", BF, "6831,8577",
     ["camera.orbit 160 6 6.5", DARK],
     [("full-moon", f"{FULL} 01:00", CLEAR), ("new-moon", f"{NEW} 01:00", CLEAR)]),
]
# The dusk of 22 November: the sun sets at 16:34, the moon is up in the east.
# 100 minutes in the ride's 20 seconds.
NIGHT_RIDES = [
    ("dusk", "From the sun to the moon on snow at the Schwarzwaldhochstrasse", BF,
     "-12902,30167", "2026-11-22 16:15", 130,
     ["camera.orbit 200 9 8", DARK, "time speed 300"], 20),
]
# Game seconds: the world loads; the grid is measured and shown.
LOAD_S, GRID_S = 26, 14


def light(local, weather):
    """The commands of one light: the date's clock reaches the app with the
    next snapshot, so the pause and the weather come after it."""
    return [f"time {local}"], ["time pause", *weather]


def stay(start, t, end):
    """Keeps the rider at a place in metres: rolling, they brake (the second
    press of the key) and stand; put back every second."""
    if "." in start:
        return []
    spot = start.replace(",", " ")
    brake = [f"{t:g}=key.hold Down on", f"{t + 1:g}=key.hold Down off", f"{t + 1.4:g}=key.hold Down on"]
    return brake + [f"{k + 0.3:g}=teleport.xz {spot}" for k in range(int(t), int(end))]


def earth(region, start):
    """The published earth at a start: degrees ("." in it) or metres."""
    return (f"{earth_place.EARTH}#{start}" if "." in start else earth_place.world(region, start))


def base(name, title, world, start, power):
    # Local metres, or degrees.
    at = "--start-at" if "." in start else "--start"
    return {
        "name": name, "description": title,
        "args": ["--no-args-file", "--virtual", "--no-audio", "--bots", "0",
                 "--power", str(power), "--real-weather", "false", "--random-start", "false",
                 "--window", "2560x1536", "--world", earth(world, start), "--free-ride", f"{at}={start}"],
        "cmds": ["view auto off", "set display.quality high", "traffic road off",
                 "traffic air off", "traffic ufo off", "hud off", "hud.profile off",
                 "hud.photo_preview off"],
        "riders": look_suite.rider_look(SEED, name.removesuffix("-after").removesuffix("-before")),
    }


def still(place, raw, states):
    name, title, world, start, camera, lights = place
    at = [f"1={c}" for c in camera]
    # The state of each light that starts the grid anew.
    measured = {(label, next(st for st, sw in states if sw != "off")) for label, _, _ in lights}
    t = 4.0
    for k, (label, local, weather) in enumerate(lights):
        first, then = light(local, weather)
        at.append(f"{t:g}=light.grid off")
        # The first light twice: the world is still loading.
        for again in ([t, t + 4] if k == 0 else [t]):
            at += [f"{again:g}={c}" for c in first] + [f"{again + 0.7:g}={c}" for c in then]
        t += LOAD_S if k == 0 else 12
        for state, switch in states:
            at.append(f"{t:g}=light.grid {switch}")
            # From off the grid is measured first; between `world` and `on`
            # only the switch changes.
            t += 1.0 if switch == "off" else GRID_S if (label, state) in measured else 1.5
            at += [f"{t:g}=light.grid", f"{t:g}=rider.gps", f"{t:g}=rider.state",
                   f"{t + 0.5:g}=screenshot {raw}/{name}-{label}-{state}.png"]
            t += 1.5
    at += stay(start, 4.0, t)
    return base(name, title, world, start, 0) | {"at": at, "video": 1, "warmup": t + 1}


def ride(r, state, switch, night=False):
    name, title, world, start, local, power, before, seconds = r
    first, then = light(local, SNOW if night else CLEAR)
    at = [f"1={c}" for c in before]
    for t in (4.0, 8.0):
        at += [f"{t:g}={c}" for c in first] + [f"{t + 0.7:g}={c}" for c in then]
    at += [f"10=light.grid {switch}", f"{LOAD_S - 1}=light.grid", f"{LOAD_S}=key.hold Down off",
           f"{LOAD_S}=sim.power {power}",
           f"{LOAD_S}=rider.gps", f"{LOAD_S + seconds - 2}=rider.gps"]
    if night:
        at += [f"{LOAD_S}=time resume"] + [f"{LOAD_S + k}=sky" for k in range(0, seconds, 2)]
    at += stay(start, 4.0, LOAD_S)
    title = f"{title}, light grid {switch}"
    return base(f"ride-{name}-{state}", title, world, start, 0) | {
        "at": at, "video": seconds, "warmup": LOAD_S}


def web(places, out, states, gpu):
    """The same in the browser app (WebGPU); whether no page had an error."""
    import importlib.util
    import json
    import re
    import threading
    import urllib.parse

    def load(name, file):
        spec = importlib.util.spec_from_file_location(name, ROOT / "scripts" / file)
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        return mod

    shots = load("material_web_shots", "material-web-shots.py")
    sync_playwright = shots.playwright()
    import web_browser
    key = re.search(r'"public_key"\s*:\s*"([0-9a-fA-F]{64})"', Path(shots.ROOTS).read_text()).group(1)
    httpd = load("test_web_ios", "test-web-ios.py").web_serve().server(str(ROOT / "target/web"), stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    report = []
    with sync_playwright() as pw:
        browser = web_browser.mute_browser(pw.chromium.launch(
            executable_path=web_browser.find(), env=web_browser.browser_env(),
            args=["--ignore-gpu-blocklist", "--enable-gpu-rasterization", "--use-angle=vulkan",
                  "--enable-features=Vulkan,WebGPUService", "--enable-unsafe-webgpu",
                  "--disable-frame-rate-limit", "--disable-gpu-vsync", *web_browser.MUTE_FLAGS]))
        for name, _, world, start, camera, lights in places:
            _, local, weather = lights[0]
            pg = browser.new_context(viewport={"width": 1600, "height": 900}).new_page()
            lines = []
            pg.on("console", lambda m, lines=lines: lines.append(f"{m.type}: {m.text[:600]}"))
            pg.on("pageerror", lambda e, lines=lines: lines.append(f"PAGEERROR {e}"))
            q = {"gpu": gpu, "quality": "high", "bots": 0, "power": 0, "world": earth(world, start),
                 "trust-root": key, "name": "Ada Rider", "free": 1, "near": start}
            pg.goto(f"http://127.0.0.1:{httpd.server_address[1]}/?" + urllib.parse.urlencode(q))

            def say(*commands, pg=pg):
                for c in commands:
                    pg.evaluate("(c) => window.ocw.console(c)", c)

            def draw(seconds, frames, pg=pg):
                # Frames drawn, not only time: a page that loads draws few.
                pg.wait_for_timeout(seconds * 1000)
                last = pg.evaluate("window.ocwFrames || 0") + frames
                for _ in range(1200):
                    if pg.evaluate("window.ocwFrames || 0") >= last:
                        break
                    pg.wait_for_timeout(100)

            riding = False
            for _ in range(480):
                pg.wait_for_timeout(500)
                riding = pg.evaluate("!!window.ocw && (window.ocwFrames || 0) > 30"
                                     " && document.getElementById('ocw-status').hidden")
                if riding:
                    break
            say("view auto off", "traffic road off", "traffic air off", "traffic ufo off", "hud off", *camera)
            draw(30, 300)
            say(f"time {local}", "time pause", *weather)
            draw(5, 120)
            r = {"place": name, "riding": bool(riding), "frames": {}}
            for state, switch in states:
                say(f"light.grid {switch}")
                draw(2, 60)
                say("light.grid")
                # Until the grid is measured and shown, two minutes at most.
                for k in range(0 if switch == "off" or gpu == "webgl2" else 120):
                    if any("counts 100 %" in x for x in lines[-20:]):
                        r["shown_after_s"] = 2 + k
                        break
                    pg.wait_for_timeout(1000)
                    say("light.grid")
                draw(12, 60)
                pg.screenshot(path=str(out / f"web-{name}-{state}.png"))
                r["frames"][state] = pg.evaluate(shots.FRAMES_JS, 10)
            pg.wait_for_timeout(500)
            r["light"] = [x for x in lines if "light grid o" in x][-1:]
            r["errors"] = [x for x in lines if re.search(r"PAGEERROR|panicked|wgpu error|Validation", x)
                           and "openid-configuration" not in x][:5]
            (out / f"web-{name}.log").write_text("\n".join(lines) + "\n")
            report.append(r)
            print(json.dumps(r), flush=True)
            pg.context.close()
        browser.close()
    httpd.shutdown()
    (out / "web.json").write_text(json.dumps(report, indent=1))
    return all(r["riding"] and not r["errors"] for r in report)


def brightness(path):
    """Mean displayed luminance (linear) of a picture and of its lower half."""
    out = []
    for crop in ("", "crop=iw:ih/2:0:ih/2,"):
        rgb = subprocess.run(["ffmpeg", "-loglevel", "error", "-i", str(path), "-vf",
                              crop + "scale=160:-1:flags=area", "-pix_fmt", "rgb24", "-f",
                              "rawvideo", "-"], check=True, capture_output=True).stdout
        lin = [((v / 255 + 0.055) / 1.055) ** 2.4 if v > 10 else v / 3294.6 for v in rgb]
        out.append(sum(0.2126 * lin[i] + 0.7152 * lin[i + 1] + 0.0722 * lin[i + 2]
                       for i in range(0, len(lin), 3)) / (len(lin) / 3))
    return out


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--only", default="*", help="places (globs, comma-separated)")
    p.add_argument("--out", default="test-output/light-grid")
    p.add_argument("--ride", action="store_true", help="the rides' videos")
    p.add_argument("--web", action="store_true", help="the browser app (WebGPU) instead")
    p.add_argument("--gpu", choices=["webgpu", "webgl2"], default="webgpu",
                   help="--web: the browser's build (webgl2: never the grid)")
    p.add_argument("--riders", action="store_true",
                   help="the grid's light on riders and vehicles: `light.grid world` against `on`")
    p.add_argument("--night", metavar="LABEL", choices=["before", "after"],
                   help="the moon in the grid: this build's pictures, called so")
    a = p.parse_args()
    states = [(a.night, "on")] if a.night else RIDER_STATES if a.riders else STATES
    places = NIGHT_PLACES if a.night else RIDER_PLACES if a.riders else PLACES
    chosen = [q for q in ((NIGHT_RIDES if a.night else RIDES) if a.ride else places)
              if any(fnmatch.fnmatch(q[0], g) for g in a.only.split(","))]
    if not chosen:
        sys.exit("no such place")
    out = (ROOT / a.out).resolve()
    if a.web:
        out.mkdir(parents=True, exist_ok=True)
        # The browser starts at local metres only.
        sys.exit(0 if web([q for q in chosen if "." not in q[3]], out, states, a.gpu) else 1)
    raw = out / "raw"
    shutil.rmtree(raw, ignore_errors=True)
    raw.mkdir(parents=True)
    rel = os.path.relpath(raw, ROOT)
    scenes = ([ride(r, *s, night=bool(a.night)) for r in chosen for s in states] if a.ride
              else [still(q, rel, states) for q in chosen])
    (raw / "scenes.toml").write_text(look_suite.scenes_toml(scenes))
    env = dict(os.environ, OCW_AUDIO="off", OCW_FPS="0", OCW_PROFILE="release",
               OCW_TEST_OUTPUT="off")
    if not a.ride:
        env["OCW_FLASH_CHECK"] = "off"
    cache = env.setdefault("OCW_SCENES_WORLD_CACHE", str(Path.home() / ".cache/ocw-look/worlds"))
    Path(cache).mkdir(parents=True, exist_ok=True)
    rc = subprocess.run(["scripts/render-scenes.sh", "--scenes", f"{rel}/scenes.toml",
                         "--out", rel], cwd=ROOT, env=env).returncode
    made = []
    for f in sorted(raw.glob("*.mp4" if a.ride else "*.png")):
        if a.ride:
            shutil.copy(f, out / f.name)
        else:
            # Without the time stamp and the build label (48 px above, below).
            subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-i", str(f), "-vf",
                            "crop=2560:1440:0:48", "-pix_fmt", "rgb24", str(out / f.name)],
                           check=True)
        made.append(out / f.name)
    for log in sorted(raw.glob("*.log")):
        for line in log.read_text(errors="replace").splitlines():
            if "light grid on" in line:
                print(f"{log.stem}: {line.strip()}")
    if not a.ride and not a.night:
        lines = []
        for f in made:
            if f.stem.endswith("-after") and (b := f.with_name(f.name.replace("after", "before"))).exists():
                (w0, l0), (w1, l1) = brightness(b), brightness(f)
                lines.append(f"{f.stem.removesuffix('-after'):24} whole {w1 / w0 - 1:+.0%}, lower half {l1 / l0 - 1:+.0%}")
        (out / "brightness.txt").write_text("\n".join(lines) + "\n")
        print("\n".join(lines))
    want = len(states) * (len(chosen) if a.ride else sum(len(q[5]) for q in chosen))
    print(f"light grid: {len(made)} of {want} in {out}")
    sys.exit(rc or (0 if len(made) >= want else 1))


if __name__ == "__main__":
    main()
