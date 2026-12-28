#!/usr/bin/env python3
"""Before / after pictures of the road vehicles' materials (spec 14 Phase 18,
18E *Materials*, realism plan TX30): every place stands still and saves the
same view with `traffic.look plain` (one flat colour a part, as before the
materials) and `full`, with the light grid shown in both.

    scripts/remote.sh leela run 'scripts/vehicle-shots.py [--only GLOB,...]'
        a GPU build machine, High, 2560x1440: OUT/PLACE-{before,after}.png
        and both joined, OUT/PLACE-compare.png
    scripts/remote.sh leela run 'scripts/vehicle-shots.py --one NAME [...]'
        only with the materials, OUT/PLACE-NAME.png: the same command on two
        checkouts compares their shapes
    make web && scripts/vehicle-shots.py --web [--gpu webgl2] [--only ...]
        the materials in the browser app (it draws no road traffic of its
        own, but the demo's): OUT/web-PLACE-{before,after}.png with
        `light.grid` off and on, any error of the page in OUT/web.json

    scripts/remote.sh leela run 'scripts/vehicle-shots.py --shapes --only "bus-*"'
        the models' shapes: every place once, as it is drawn (OUT/PLACE.png),
        for comparisons between two builds; SHAPES are its places too

OUT: --out, default test-output/vehicle-materials. Each place has its own
seeded rider and vehicles; the worlds are cached as by light-grid-shots.py."""

import argparse
import fnmatch
import importlib.util
import math
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
_spec = importlib.util.spec_from_file_location("light_grid_shots", ROOT / "scripts/light-grid-shots.py")
grid = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(grid)
LI, CLEAR = grid.LI, grid.CLEAR

TOWN = "-2430,2220"
NOON = "2026-06-21 13:20"
STATES = [("-before", "plain"), ("-after", "full")]


def look(eye, at, fov):
    """The camera commands that put the eye at `eye` and look at `at` (metres
    right of the rider, ahead of them, over the road): `camera.orbit` looks
    at the rider or, from behind, up to 6 m ahead of them."""
    (r, a, h), (tr, ta, th) = eye, at
    dist = math.dist((r, a, h), (0, 0, 0))
    yaw = math.atan2(r, -a)
    ahead = 6 * max(0, math.cos(yaw))

    def bearing(x, z, y):
        x, z, y = x - r, z - a, y - h
        return math.degrees(math.atan2(x, z)), math.degrees(math.atan2(y, math.hypot(x, z)))

    (b0, p0), (b1, p1) = bearing(0, ahead, 1), bearing(tr, ta, th)
    turn = (b1 - b0 + 180) % 360 - 180
    return [f"camera.orbit {math.degrees(yaw):.1f} {math.degrees(math.asin(h / dist)):.1f} {dist:.2f}",
            f"camera.aim {turn:.1f} {p1 - p0:.1f}", f"camera.fov {fov}"]


# place, what it shows, world, start, commands (camera, vehicles), local
# time, weather commands. (The demo's vehicle: 1.8 m right, 14 m ahead.)
FRONT = look((6.2, 20.0, 1.7), (1.8, 14.0, 0.8), 38)
# (`camera.aim` turns up to 60 degrees: the vehicle 6 m ahead.)
REAR = look((5.4, -0.6, 1.7), (1.8, 6.0, 0.8), 40)
SIDE = look((8.2, 13.9, 1.3), (1.8, 14.0, 0.7), 36)
VAN_REAR = look((5.8, -0.6, 1.8), (1.8, 7.0, 1.1), 44)
NIGHT = "2026-06-21 23:20"
PLACES = [
    ("hatchback-side", "A hatchback from the side", LI, TOWN, ["traffic.demo car 20", *SIDE], NOON, CLEAR),
    ("hatchback-rear", "A hatchback as the rider behind sees it", LI, TOWN,
     ["traffic.demo car 34 --at 6", *REAR], NOON, CLEAR),
    ("saloon-front", "A saloon in the sun", LI, TOWN, ["traffic.demo car 11", *FRONT], NOON, CLEAR),
    ("saloon-side", "A saloon from the side", LI, TOWN, ["traffic.demo car 16", *SIDE], NOON, CLEAR),
    ("saloon-rear", "A saloon as the rider behind sees it", LI, TOWN,
     ["traffic.demo car 37 --at 6", *REAR], NOON, CLEAR),
    ("suv-front", "An SUV in the sun", LI, TOWN, ["traffic.demo car 19", *FRONT], NOON, CLEAR),
    ("suv-side", "An SUV from the side", LI, TOWN, ["traffic.demo car 33", *SIDE], NOON, CLEAR),
    ("van-side", "A van from the side", LI, TOWN,
     ["traffic.demo van 12", *look((9.6, 13.9, 1.5), (1.8, 14.0, 1.1), 42)], NOON, CLEAR),
    ("van-rear", "A van as the rider behind sees it", LI, TOWN, ["traffic.demo van 9 --at 7", *VAN_REAR],
     NOON, CLEAR),
    ("van-night", "A van at night with its lamps", LI, TOWN, ["traffic.demo van 9 --at 7", *VAN_REAR],
     NIGHT, CLEAR),
    ("car-front-night", "A car's head lamps at night", LI, TOWN, ["traffic.demo car 24", *FRONT], NIGHT, CLEAR),
    # (The near model reaches 150 m; the camera at most 80 m from the rider.)
    ("car-far", "A car's second level of detail, 157 m away through a long lens", LI, TOWN,
     ["traffic.demo car 23 --at 78", *look((-1.0, -79.0, 3.0), (3.0, 78.0, 0.8), 10)], NOON, CLEAR),
    ("car-sun", "A car in the sun", LI, TOWN, ["traffic.demo car 23", *FRONT], NOON, CLEAR),
    ("car-rear-sun", "A car from behind in the sun", LI, TOWN, ["traffic.demo car 7 --at 6", *REAR], NOON, CLEAR),
    ("van-sun", "A van in the sun", LI, TOWN,
     ["traffic.demo van 12", *look((6.6, 21.5, 1.8), (1.8, 14.0, 1.1), 40)], NOON, CLEAR),
    ("lorry-sun", "An articulated lorry in the sun", LI, TOWN,
     ["traffic.demo lorry 2", *look((9.5, 27.0, 2.4), (1.8, 15.5, 1.7), 48)], NOON, CLEAR),
    ("lorry-rear-sun", "A lorry from behind in the sun", LI, TOWN,
     ["traffic.demo lorry 16 --at 14", *look((7.0, -2.0, 1.9), (1.8, 11.0, 1.6), 46)], NOON, CLEAR),
    ("bus-sun", "A bus in the sun", LI, TOWN,
     ["traffic.demo bus 5", *look((8.5, 25.0, 2.2), (1.8, 15.0, 1.5), 48)], NOON, CLEAR),
    ("motorbike-sun", "A motorbike in the sun", LI, TOWN,
     ["traffic.demo motorbike 3", *look((4.6, 17.0, 1.5), (1.8, 14.0, 0.7), 34)], NOON, CLEAR),
    ("motorbike-side-sun", "A motorbike from the side", LI, TOWN,
     ["traffic.demo motorbike 12", *look((6.3, 15.6, 1.1), (1.8, 14.0, 0.85), 30)], NOON, CLEAR),
    ("motorbike-rear-sun", "A motorbike as a rider behind it sees it", LI, TOWN,
     ["traffic.demo motorbike 21 --at 6", *look((3.6, -0.4, 1.7), (1.8, 6.0, 0.85), 24)], NOON, CLEAR),
    ("motorbike-wet", "A motorbike in the rain", LI, TOWN,
     ["traffic.demo motorbike 34", *look((4.6, 17.0, 1.5), (1.8, 14.0, 0.8), 34)], NOON, ["weather rain"]),
    ("motorbike-shade", "A motorbike in the evening shade of the houses", LI, TOWN,
     ["traffic.demo motorbike 45 --at 6", *look((3.6, -0.4, 1.7), (1.8, 6.0, 0.85), 24)], "2026-06-21 19:40", CLEAR),
    ("motorbike-night", "A motorbike at night with its lamps", LI, TOWN,
     ["traffic.demo motorbike 58 --at 6", *look((3.6, -0.4, 1.7), (1.8, 6.0, 0.85), 24)], "2026-06-21 23:20", CLEAR),
    ("motorbike-night-front", "A motorbike coming at night", LI, TOWN,
     ["traffic.demo motorbike 66", *look((4.6, 18.5, 1.5), (1.8, 14.0, 0.8), 34)], "2026-06-21 23:20", CLEAR),
    ("motorbike-street", "Motorbikes between cars in both lanes", LI, TOWN,
     ["traffic.demo street", *look((0.9, -2.0, 2.1), (0.0, 14.0, 0.9), 42)], NOON, CLEAR),
    # (The path of a free ride ends some 60 m ahead. The levels go by a
    # vehicle's size in the picture: a 120 degree lens makes it as small as
    # 240 m do in the ride's. A few pixels; enlarge the middle.)
    ("motorbike-far", "A motorbike's second level: as small as 240 m away", LI, TOWN,
     ["traffic.demo motorbike 3 --at 58", *look((3.0, -5.0, 1.8), (1.8, 58.0, 0.9), 120)], NOON, CLEAR),
    ("tractor-sun", "A tractor in the sun", LI, TOWN,
     ["traffic.demo tractor 4", *look((6.4, 20.0, 1.8), (1.8, 14.0, 1.2), 42)], NOON, CLEAR),
    ("car-shade", "A car in the shade of a road bridge in Santa Cruz, Tenerife", grid.TF, "25453,-19461",
     ["traffic.demo car 41 --at 6", *REAR], "2026-06-21 13:00", CLEAR),
    ("car-wet", "A car in the rain", LI, TOWN, ["traffic.demo car 23", *FRONT], NOON, ["weather rain"]),
    ("car-night", "A car at night with its lamps", LI, TOWN, ["traffic.demo car 18 --at 6", *REAR],
     "2026-06-21 23:20", CLEAR),
    ("bus-night", "A bus at night, its windows lit", LI, TOWN,
     ["traffic.demo bus 5", *look((8.5, 25.0, 2.2), (1.8, 15.0, 1.5), 48)], "2026-06-21 23:20", CLEAR),
    ("street-parked", "A street in Vaduz with parked cars", LI, TOWN,
     ["traffic.demo parked", *look((-2.6, 34.0, 1.9), (2.0, 21.0, 0.8), 42)], NOON, CLEAR),
]
# The heavy vehicles' shapes (realism plan VS3): from in front, the side,
# behind as a rider sees them, at night, in the rain, in the shade.
RAIN = ["weather rain"]


def around(name, demo, front, side, rear, night, behind=None):
    """The views of one vehicle: `demo` its command, the others (eye, at,
    field of view); `behind`: how far ahead it stands for those from behind."""
    kind = demo.split(" --at")[0]

    def place(view, title, cam, local, weather):
        go = f"traffic.demo {f'{kind} --at {behind}' if behind and cam == rear else demo}"
        return f"{name}-{view}", f"{title}: {name}", LI, TOWN, [go, *look(*cam)], local, weather

    return [place("front", "From in front", front, NOON, CLEAR),
            place("side", "From the side", side, NOON, CLEAR),
            place("rear", "From behind", rear, NOON, CLEAR),
            place("dark", "At night", night, NIGHT, CLEAR),
            place("wet", "In the rain", front, NOON, RAIN),
            (f"{name}-shade", f"In the shade of a bridge: {name}", grid.TF, "25453,-19461",
             [f"traffic.demo {kind} --at 4", *look((-1.5, 17.0, 1.7), (1.8, 7.0, 1.5), 50)],
             "2026-06-21 13:00", CLEAR)]


# (Houses and trees stop the camera some 9 m beside the road.)
BEHIND = ((5.0, -1.0, 1.7), (1.8, 8.0, 1.5), 50)
CORNER = ((6.2, 23.0, 1.7), (1.8, 15.0, 1.5), 48)
BACK = ((5.0, -1.0, 1.9), (1.8, 10.5, 1.3), 32)
SHAPES = [
    *around("bus", "bus 5 --at 12", CORNER, ((8.2, 11.5, 1.6), (1.8, 11.5, 1.5), 76), BEHIND, CORNER),
    *around("rigid", "lorry 1 --at 12", ((5.6, 20.5, 1.7), (1.8, 14.0, 1.7), 48),
            ((8.2, 12.0, 1.7), (1.8, 12.0, 1.7), 62), BEHIND, BEHIND),
    # (Its middle stands at `--at`: the cab some 8 m further ahead.)
    *around("artic", "lorry 2 --at 9", CORNER, ((8.2, 14.0, 1.8), (1.8, 14.0, 1.9), 62), BEHIND, BEHIND, 21),
    *around("tractor", "tractor 4 --at 11", ((5.4, 15.6, 1.7), (1.8, 11.0, 1.3), 46),
            ((7.6, 11.0, 1.6), (1.8, 11.0, 1.4), 46), BACK, BACK),
    ("heavy-far", "A bus, far away: the second level", LI, TOWN,
     ["traffic.demo bus 5 --at 170", *look((3.4, -1.0, 1.7), (1.8, 170.0, 1.5), 14)], NOON, CLEAR),
    ("traffic-street", "A car, a bus, a van and a lorry on the street", LI, TOWN,
     ["traffic.demo ahead", *look((0.0, -2.0, 1.8), (0.4, 14.0, 1.4), 58)], NOON, CLEAR),
]


def scene(place, raw, states=STATES):
    name, title, world, start, commands, local, weather = place
    at = [f"1={c}" for c in commands]
    first, then = grid.light(local, weather)
    # Twice: the world is still loading.
    for t in (4.0, 8.0):
        at += [f"{t:g}={c}" for c in first] + [f"{t + 0.7:g}={c}" for c in then]
    t = float(grid.LOAD_S + grid.GRID_S)
    for state, dressed in states:
        at.append(f"{t:g}=traffic.look {dressed}")
        # (The materials' pipelines are built at the first switch.)
        t += 3
        at += [f"{t:g}=light.grid", f"{t:g}=traffic.look",
               f"{t + 0.5:g}=screenshot {raw}/{name}{state}.png"]
        t += 1.5
    at += grid.stay(start, 4.0, t)
    return grid.base(name, title, world, start, 0) | {"at": at, "video": 1, "warmup": t + 1}


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--only", default="*", help="places (globs, comma-separated)")
    p.add_argument("--out", default="test-output/vehicle-materials")
    p.add_argument("--one", metavar="NAME", help="one picture a place, with its materials")
    p.add_argument("--web", action="store_true", help="the browser app instead")
    p.add_argument("--shapes", action="store_true", help="one picture a place, SHAPES too")
    p.add_argument("--gpu", choices=["webgpu", "webgl2"], default="webgpu", help="--web: its build")
    a = p.parse_args()
    places = PLACES + (SHAPES if a.shapes else [])
    states = [(f"-{a.one}", "full")] if a.one else [("", "full")] if a.shapes else STATES
    chosen = [q for q in places if any(fnmatch.fnmatch(q[0], g) for g in a.only.split(","))]
    if not chosen:
        sys.exit("no such place")
    out = (ROOT / a.out).resolve()
    if a.web:
        out.mkdir(parents=True, exist_ok=True)
        places = [(n, title, world, start, commands, [("light", local, weather)])
                  for n, title, world, start, commands, local, weather in chosen]
        sys.exit(0 if grid.web(places, out, grid.STATES, a.gpu) else 1)
    raw = out / "raw"
    shutil.rmtree(raw, ignore_errors=True)
    raw.mkdir(parents=True)
    rel = os.path.relpath(raw, ROOT)
    (raw / "scenes.toml").write_text(grid.look_suite.scenes_toml([scene(q, rel, states) for q in chosen]))
    env = dict(os.environ, OCW_AUDIO="off", OCW_FPS="0", OCW_PROFILE="release",
               OCW_TEST_OUTPUT="off", OCW_FLASH_CHECK="off")
    cache = env.setdefault("OCW_SCENES_WORLD_CACHE", str(Path.home() / ".cache/ocw-look/worlds"))
    Path(cache).mkdir(parents=True, exist_ok=True)
    rc = subprocess.run(["scripts/render-scenes.sh", "--scenes", f"{rel}/scenes.toml", "--out", rel],
                        cwd=ROOT, env=env).returncode
    made = []
    for f in sorted(raw.glob("*.png")):
        # Without the time stamp and the build label (48 px above, below).
        subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-i", str(f), "-vf",
                        "crop=2560:1440:0:48", "-pix_fmt", "rgb24", str(out / f.name)], check=True)
        made.append(out / f.name)
    for f in made:
        b = f.with_name(f.name.replace("-after", "-before"))
        if f.stem.endswith("-after") and b.exists():
            subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-i", str(b), "-i", str(f),
                            "-filter_complex", "hstack", "-pix_fmt", "rgb24",
                            str(out / f.name.replace("-after", "-compare"))], check=True)
    for log in sorted(raw.glob("*.log")):
        for line in log.read_text(errors="replace").splitlines():
            if "light grid o" in line or "vehicles' materials" in line or "wgpu error" in line:
                print(f"{log.stem}: {line.strip()[:300]}")
    want = len(states) * len(chosen)
    print(f"vehicle materials: {len(made)} of {want} in {out}")
    sys.exit(rc or (0 if len(made) >= want else 1))


if __name__ == "__main__":
    main()
