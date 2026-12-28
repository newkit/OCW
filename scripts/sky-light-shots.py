#!/usr/bin/env python3
"""Before / after pictures of the hemisphere sky light (spec 4.6.7, realism
plan stage L2): every place stands still and saves the same view with
`light.hemisphere off` (the flat ambient light of before) and `on`.
`--riders` (stage L2b): places close to the rider and to parked cars, with
`light.hemisphere world` (the riders and vehicles in the flat light, the
world as it is) and `on`.

    scripts/remote.sh leela run 'scripts/sky-light-shots.py [--only GLOB,...]'
        a GPU build machine, High, 2560x1440: OUT/PLACE-LIGHT-{before,after}.png
    make web && scripts/sky-light-shots.py --web [--only GLOB,...]
        the browser app on WebGL 2 at Low in a phone's window

OUT: --out, default test-output/sky-light. Each place has its own seeded
rider. The streamed worlds stay in OCW_SCENES_WORLD_CACHE (default
~/.cache/ocw-look/worlds)."""

import argparse
import fnmatch
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts"))
import earth_place  # noqa: E402
import look_suite  # noqa: E402

# The regions of the places (scripts/earth_place.py).
BF, LI, TF = "blackforest", "liechtenstein", "tenerife"

# place, what it shows, world, start, camera commands,
# lights: (name, local time, weather commands)
PLACES = [
    ("meadow", "Meadow and forest edge at the Schwarzwaldhochstrasse", BF, "-12902,30167",
     ["camera.orbit 200 9 14"],
     [("noon", "2026-06-15 13:20", ["weather clear"]),
      ("overcast", "2026-06-15 13:20", ["weather overcast"]),
      ("dusk", "2026-06-15 21:50", ["weather clear"])]),
    ("forest-road", "Forest road at the Rote Lache, Black Forest", BF, "-4415,17981",
     ["camera.orbit 160 6 6.5", "camera.aim 6 2"],
     [("noon", "2026-07-05 13:20", ["weather clear"]),
      ("overcast", "2026-07-05 13:20", ["weather overcast"]),
      ("new-moon", "2026-07-14 23:50", ["weather clear"])]),
    ("village", "Village street in Baiersbronn, Black Forest", BF, "-574,41710",
     ["camera.orbit 160 9 14"],
     [("noon", "2026-06-15 13:20", ["weather clear"]),
      ("rain", "2026-06-15 15:00", ["weather rain", "weather wet=1 puddles=0.6"]),
      ("snow", "2027-01-20 13:00", ["weather clear", "weather snowcover=1"])]),
    ("old-street", "Cobbled street below Vaduz castle", LI, "-2219,2091",
     ["camera.orbit 165 5 6.5", "camera.aim 8 3"],
     [("noon", "2026-08-25 13:20", ["weather clear"]),
      ("evening", "2026-08-25 19:40", ["weather clear"])]),
    ("snow", "The meadow at the Schwarzwaldhochstrasse under snow", BF, "-12902,30167",
     ["camera.orbit 200 9 14"],
     [("noon", "2027-01-20 13:00", ["weather clear", "weather snowcover=1"]),
      ("full-moon", "2026-12-24 23:50", ["weather clear", "weather snowcover=1"])]),
    ("coast", "The coast road at Almaciga, Tenerife", TF, "32079,-31318",
     ["camera.orbit 203 8 7", "camera.aim -6 2"],
     [("noon", "2026-05-15 14:00", ["weather clear"])]),
    ("bridge", "A stone bridge of three arches, Black Forest", BF, "22826,1020",
     ["camera.orbit 90 4 35"],
     [("noon", "2026-06-15 13:20", ["weather clear"])]),
]
STATES = [("before", "off"), ("after", "on")]
# Close to the riders and the vehicles: the camera within a few metres, the
# road traffic on where the place has parked cars.
CARS = ["traffic road normal"]
RIDER_PLACES = [
    ("rider-forest", "A rider on the forest road at the Rote Lache, Black Forest", BF,
     "-4415,17981", ["camera.orbit 150 4 3.6"],
     [("overcast", "2026-07-05 13:20", ["weather overcast"]),
      ("noon", "2026-07-05 13:20", ["weather clear"])]),
    ("rider-snow", "A rider at the snowy meadow at the Schwarzwaldhochstrasse", BF,
     "-12902,30167", ["camera.orbit 215 3 3.6"],
     [("noon", "2027-01-20 13:00", ["weather clear", "weather snowcover=1"])]),
    ("rider-street", "A rider on the cobbled street below Vaduz castle", LI, "-2219,2091",
     ["camera.orbit 150 4 3.6"],
     [("evening", "2026-08-25 19:40", ["weather clear"])]),
    ("rider-village", "A rider under the street lamps in Baiersbronn, Black Forest", BF,
     "-574,41710", ["camera.orbit 150 5 5"],
     [("night", "2026-07-14 23:50", ["weather clear"]),
      ("overcast", "2026-06-15 13:20", ["weather overcast"])]),
    ("cars-kerb", "Cars parked at the kerb, Black Forest", BF, "22872.2,979.9",
     ["camera.orbit 200 7 9", "camera.aim 25 0"],
     [("overcast", "2026-06-21 12:00", ["weather overcast"]),
      ("evening", "2026-06-21 20:30", ["weather clear"])]),
    ("cars-street", "Parked cars in a village street, Black Forest", BF, "13003.3,12948.0",
     ["camera.orbit 200 7 9", "camera.aim 25 0"],
     [("overcast", "2026-06-21 12:00", ["weather overcast"]),
      ("night", "2026-07-14 23:50", ["weather clear"])]),
    # No world: the built-in route with a car, a van, a bus and a lorry
    # standing round the rider, their lamps on at night.
    ("lamps", "A car, a van, a bus and a lorry round the rider on the built-in Hills route", None,
     "hills", ["camera.orbit 20 14 16", "traffic.demo on"],
     [("overcast", "2026-06-21 12:00", ["weather overcast"]),
      ("night", "2026-07-14 23:50", ["weather clear"])]),
]
RIDER_STATES = [("before", "world"), ("after", "on")]
SEED = 20261223


def light(local, weather):
    """The commands of one light: the date's clock reaches the app with the
    next snapshot, so the pause and the weather come after it."""
    return [f"time {local}"], ["time pause", *weather]


def scene(place, raw, states):
    name, title, world, start, camera, lights = place
    at = [f"1={c}" for c in camera]
    if name.startswith("cars-"):
        # Once the tiles they stand on are there.
        at += [f"14={c}" for c in CARS]
    at.append("3=key.hold Down on")
    t = 4.0
    for k, (label, local, weather) in enumerate(lights):
        first, then = light(local, weather)
        # The first light twice: the world is still loading.
        for again in ([t, t + 4] if k == 0 else [t]):
            at += [f"{again:g}={c}" for c in first] + [f"{again + 0.7:g}={c}" for c in then]
        t += 26 if k == 0 else 12
        for state, switch in states:
            at += [f"{t:g}=light.hemisphere {switch}", f"{t + 0.5:g}=light.hemisphere",
                   f"{t + 1.5:g}=screenshot {raw}/{name}-{label}-{state}.png"]
            t += 2.5
    ride = ["--world", earth_place.world(world, start), "--free-ride", f"--start={start}"] if world else ["--route", start]
    return {
        "name": name, "description": title,
        "args": ["--no-args-file", "--virtual", "--no-audio", "--bots", "0", "--power", "0",
                 "--real-weather", "false", "--random-start", "false", "--window", "2560x1536",
                 *ride],
        "cmds": ["view auto off", "set display.quality high", "traffic road off",
                 "traffic air off", "traffic ufo off", "hud off", "hud.profile off",
                 "hud.photo_preview off"],
        "at": at, "video": 1, "warmup": t + 1, "riders": look_suite.rider_look(SEED, name),
    }


def desktop(places, out, states):
    raw = out / "raw"
    shutil.rmtree(raw, ignore_errors=True)
    raw.mkdir(parents=True)
    rel = os.path.relpath(raw, ROOT)
    (raw / "scenes.toml").write_text(look_suite.scenes_toml([scene(p, rel, states) for p in places]))
    env = dict(os.environ, OCW_AUDIO="off", OCW_FPS="0", OCW_PROFILE="release",
               OCW_TEST_OUTPUT="off", OCW_FLASH_CHECK="off")
    cache = env.setdefault("OCW_SCENES_WORLD_CACHE",
                           str(Path.home() / ".cache/ocw-look/worlds"))
    Path(cache).mkdir(parents=True, exist_ok=True)
    rc = subprocess.run(["scripts/render-scenes.sh", "--scenes", f"{rel}/scenes.toml",
                         "--out", rel], cwd=ROOT, env=env).returncode
    made = 0
    for f in sorted(raw.glob("*.png")):
        # Without the time stamp and the build label (48 px above, below).
        subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-i", str(f), "-vf",
                        "crop=2560:1440:0:48", "-pix_fmt", "rgb24", str(out / f.name)], check=True)
        made += 1
    want = sum(len(p[5]) * len(states) for p in places)
    for log in sorted(raw.glob("*.log")):
        for line in log.read_text(errors="replace").splitlines():
            if "hemisphere light on" in line:
                print(f"{log.stem}: {line.strip()}")
    print(f"sky light: {made} of {want} pictures in {out}")
    return rc or (0 if made >= want else 1)


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, ROOT / "scripts" / file)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def web(places, out, folder, size, states):
    import web_browser
    # The public key the published earth is signed under.
    roots = (ROOT / "crates/ocw-worldstore/keys/preview-roots.json").read_text()
    root_key = re.search(r'"public_key"\s*:\s*"([0-9a-fA-F]{64})"', roots).group(1)
    webgl2 = load("test_web_webgl2", "test-web-webgl2.py")
    tw = webgl2.test_web()
    out.mkdir(parents=True, exist_ok=True)
    httpd = tw.web_serve().server(folder, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    w, h = map(int, size.split("x"))
    profile = tempfile.mkdtemp(prefix="ocw-chromium-")
    cmd_r, cmd_w = os.pipe()
    res_r, res_w = os.pipe()
    os.set_inheritable(cmd_r, True)
    os.set_inheritable(res_w, True)

    def child_fds():
        os.dup2(cmd_r, 3)
        os.dup2(res_w, 4)

    lines, runs = [], []
    with open(out / "browser.log", "w") as log:
        proc = subprocess.Popen(
            [web_browser.find(), "--headless=new", "--remote-debugging-pipe",
             f"--user-data-dir={profile}", "--no-first-run", "--no-default-browser-check",
             "--disable-extensions", "--password-store=basic", f"--window-size={w},{h}",
             "--hide-scrollbars", "--mute-audio", "--use-fake-device-for-media-stream",
             "--ignore-gpu-blocklist", "--enable-gpu-rasterization", "--use-angle=vulkan",
             "about:blank"],
            preexec_fn=child_fds, close_fds=False, stdout=log, stderr=subprocess.STDOUT,
            env=web_browser.browser_env())
        os.close(cmd_r)
        os.close(res_w)
        cdp = tw.Cdp(proc, cmd_w, res_r)
        try:
            targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
            page = next(t for t in targets if t["type"] == "page")
            cdp.session = cdp.call("Target.attachToTarget",
                                   {"targetId": page["targetId"], "flatten": True},
                                   session=False)["sessionId"]
            for m in ("Runtime.enable", "Log.enable", "Page.enable"):
                cdp.call(m)
            cdp.call("Emulation.setDeviceMetricsOverride",
                     {"width": w, "height": h, "deviceScaleFactor": 1, "mobile": False})

            def say(commands):
                for c in commands:
                    cdp.eval(f"window.ocw.console({json.dumps(c)})")

            def frames(n, longest=240.0):
                end, last = time.time() + longest, cdp.eval("window.ocwFrames") + n
                while time.time() < end and cdp.eval("window.ocwFrames") < last:
                    cdp.pump(0.2)
                    time.sleep(0.2)

            for name, _, world, start, camera, lights in places:
                label = f"phone-webgl2-{name}"
                url = (f"{root}?gpu=webgl2&quality=low&bots=0&power=0&world={urllib.parse.quote(earth_place.world(world, start), safe='')}"
                       f"&trust-root={root_key}&free=1&near={start}")
                r = webgl2.ride(tw, cdp, url, label, lines, timeout=180.0)
                say(["view auto off", *(CARS if name.startswith("cars-") else ["traffic road off"]),
                     "traffic air off", "hud off", *camera])
                for i, (what, local, weather) in enumerate(lights):
                    first, then = light(local, weather)
                    say(first)
                    frames(20)
                    say(then)
                    time.sleep(20.0 if i == 0 else 5.0)
                    frames(120)
                    for state, switch in states:
                        say([f"light.hemisphere {switch}"])
                        frames(12)
                        cdp.screenshot(str(out / f"{label}-{what}-{state}.jpg"))
                for e in cdp.events:
                    if e["method"] == "Runtime.consoleAPICalled":
                        text = tw.console_text(e)
                        if any(k in text for k in webgl2.RENDER_ERRORS):
                            r["errors"].append(text[:400])
                runs.append(r)
        finally:
            try:
                cdp.send("Browser.close", session=False)
                proc.wait(timeout=10)
            except Exception:  # noqa: BLE001
                proc.kill()
            httpd.shutdown()
            shutil.rmtree(profile, ignore_errors=True)
            log.write("\n".join(lines) + "\n")
    print(json.dumps(runs, indent=2))
    return 1 if any(r["errors"] or (r.get("chosen") or {}).get("api") != "webgl2"
                    for r in runs) else 0


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--only", default="*", help="places (globs, comma-separated)")
    p.add_argument("--out", default="test-output/sky-light")
    p.add_argument("--riders", action="store_true",
                   help="the riders' and vehicles' places against their flat light")
    p.add_argument("--web", action="store_true")
    p.add_argument("--dir", default="target/web")
    p.add_argument("--size", default="430x932")
    a = p.parse_args()
    all_places, states = (RIDER_PLACES, RIDER_STATES) if a.riders else (PLACES, STATES)
    # The browser rides streamed worlds only.
    all_places = [q for q in all_places if q[2] or not a.web]
    places = [q for q in all_places if any(fnmatch.fnmatch(q[0], g) for g in a.only.split(","))]
    if not places:
        sys.exit("no such place")
    out = (ROOT / a.out).resolve()
    sys.exit(web(places, out, a.dir, a.size, states) if a.web
             else desktop(places, out, states))


if __name__ == "__main__":
    main()
