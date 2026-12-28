#!/usr/bin/env python3
"""The look-regression suite's renders (spec 11.4 *Look suite*; realism plan T3).

Turns the fixed shot list (scripts/look-shots.toml: regions x presets, one
ride video) into a scene file of the scene harness (scripts/render-scenes.sh,
render_scenes.py) and renders it with drive.sh: every still HUD-free as the
last frame of a --capture run (game time stepped per frame, so both runs
draw the same moment; a lossless PNG, OCW_CAPTURE_PNG=1), the ride video
as a 25 fps --capture recording that drive.sh checks for flashes
(scripts/flash_detect.py, VIDEO.flashes.json). Each shot gets its own seeded rider look – the same
look in every run, so two runs compare the same rider – and its own empty
config and data dirs; the streamed worlds share one cache per machine
(OCW_LOOK_CACHE, default ~/.cache/ocw-look/worlds), filled by a warm-up
shot per region first, so both runs of a comparison find the tiles on disk.

    look_suite.py list                          the shots
    look_suite.py scenes [--out FILE]           the scene file (render-scenes.sh format)
    look_suite.py render --out DIR [--only GLOB,...] [--x11] [--no-video] [--no-warm]
                                                render into DIR (+ DIR/run.json)
    look_suite.py rider NAME                    the riders.toml of a shot

`render` builds the release app (drive.sh, OCW_PROFILE=release) unless
OCW_APP names one. Compare two runs with scripts/look_diff.py compare;
`make test-look BASE=REF HEAD=REF` (scripts/test-look.sh) does it all on a
GPU build machine.
"""

from __future__ import annotations

import argparse
import datetime as dt
import fnmatch
import hashlib
import json
import os
import random
import re
import shutil
import subprocess
import sys
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11
    sys.exit("look_suite.py needs Python 3.11+ (tomllib)")

ROOT = Path(__file__).resolve().parent.parent
SHOTS = ROOT / "scripts/look-shots.toml"
RENDER = ROOT / "scripts/render-scenes.sh"

# Made-up riders only (test data, user rule 2026-11-16).
NAMES = ["Ada Rider", "Bea Climber", "Cy Sprinter", "Dee Tempo", "Eli Grinder", "Fay Rolling",
         "Gus Cadence", "Hal Breakaway", "Ivy Tailwind", "Jo Switchback", "Kai Drafting",
         "Lu Descender", "Mo Echelon", "Nell Bidon", "Oli Saddle", "Pia Hairpin"]
BIKES = ["road", "road-aero", "road-climbing", "gravel", "mtb"]
KITS = ["plain", "band", "sash", "stripes", "chevrons", "gradient", "newkit"]
BUILDS = ["slim", "medium", "strong"]
COLOURS = ["#C62828", "#AD1457", "#6A1B9A", "#283593", "#1565C0", "#00838F", "#2E7D32",
           "#9E9D24", "#F9A825", "#EF6C00", "#4E342E", "#37474F", "#FAFAFA", "#212121",
           "#FF7043", "#26C6DA", "#FDD835", "#43A047", "#F06292", "#8E24AA"]
HAIR = ["#1B1B1B", "#3E2723", "#6B4426", "#B5651D", "#E0C080", "#B3482A", "#9E9E9E"]


def load(path: Path = SHOTS) -> dict:
    with open(path, "rb") as f:
        data = tomllib.load(f)
    for key in ("render", "region", "preset"):
        if key not in data:
            sys.exit(f"{path}: no [{key}]")
    # One version of the earth for every run of a comparison
    # (scripts/test-look.sh), whatever is published meanwhile.
    version = os.environ.get("OCW_LOOK_EARTH")
    for r in data["region"]:
        if version and "/earth/root.json#" in r.get("world", ""):
            r["world"] = r["world"].replace("/earth/root.json#", f"/earth/versions/{version}.json#")
    names = [r["name"] for r in data["region"]] + [p["name"] for p in data["preset"]]
    if len(set(names)) != len(names):
        sys.exit(f"{path}: region and preset names must be unique")
    return data


def rider_look(seed: int, shot: str) -> str:
    """The riders.toml of one shot: a seeded random rider (body, kit, bike),
    the same for the same seed and shot in every run."""
    r = random.Random(f"{seed}:{shot}")
    c = lambda: r.choice(COLOURS)  # noqa: E731
    name = r.choice(NAMES)
    lines = [
        f'active = "{name}"', "", "[[rider]]", f'name = "{name}"',
        f"weight_kg = {r.randint(52, 92)}.0", f"height_cm = {r.randint(158, 194)}.0",
        f"ftp_w = {r.randrange(180, 340, 10)}", f'bike = "{r.choice(BIKES)}"',
        f'frame_color = "{c()}"', f'jersey_color = "{c()}"', f'helmet_color = "{c()}"',
        f'kit = "{r.choice(KITS)}"', f'body_build = "{r.choice(BUILDS)}"',
        f"skin = {r.randint(0, 11)}", f"face = {r.randint(0, 6)}",
        f"face_slider = {r.randint(0, 10)}", f"hair = {r.randint(0, 6)}",
        f'hair_color = "{r.choice(HAIR)}"', f"glasses = {r.randint(0, 2)}",
        f'kit_second = "{c()}"', f'kit_third = "{c()}"', f'shorts_color = "{c()}"',
        f'helmet_finish = "{r.choice(["gloss", "matte"])}"',
    ]
    return "\n".join(lines) + "\n"


def place_cmds(region: dict, preset: dict, at: float) -> list[str]:
    """The `--at` entries that need the place: the date, the time, the
    weather. A time-machine preset is taken from the clock the app has, and
    a date set by `time` reaches that clock only with the server's next
    snapshot: so the date comes first and the preset a second later (both
    in one frame put the preset on the real date – the stills of
    2026-12-22's first runs were in December)."""
    t = preset["time"]
    if re.fullmatch(r"\d{1,2}:\d{2}", t):
        first, then = [f"time {region['date']} {t}"], []
    else:
        first, then = [f"time {region['date']} 12:00"], [f"time {t}"]
    then += ["time pause", f"weather {preset['weather']}"]
    return [f"{at:g}={c}" for c in first] + [f"{at + 1:g}={c}" for c in then]


def shots(data: dict) -> list[dict]:
    """Every still: region x preset (a region's `presets` names the ones it
    is shot in, default all), as `{name, region, preset}`."""
    return [{"name": f"{r['name']}-{p['name']}", "region": r, "preset": p}
            for r in data["region"] for p in data["preset"]
            if p["name"] in r.get("presets", [p["name"]])]


def scene_for(data: dict, region: dict, preset: dict, name: str, video: dict | None = None) -> dict:
    """One scene of the scene harness (render_scenes.py's keys)."""
    rd = data["render"]
    window = (video or {}).get("window", rd.get("window", "1920x1080"))
    # A streamed world, or a built-in test route (`route`), which has none.
    # `start`: metres of the world; `start_at`: degrees.
    if "route" in region:
        where = ["--route", region["route"]]
    else:
        place = ["--start-at", region["start_at"]] if "start_at" in region else ["--start", region["start"]]
        where = ["--world", region["world"], "--free-ride", *place]
    args = list(rd.get("args", [])) + where + ["--window", window]
    if video:
        # The ride: the video's power instead of 0 W.
        i = args.index("--power") if "--power" in args else -1
        if i >= 0:
            args[i + 1] = str(video.get("power", 300))
        else:
            args += ["--power", str(video.get("power", 300))]
    cmds = list(rd.get("cmds", []))
    if not rd.get("hud", False):
        cmds += ["hud off", "hud.profile off"]
    # A video rides with the chase camera, or with its own `camera`.
    orbit = video.get("camera") if video else region.get("camera")
    at = [f"1=camera.orbit {orbit}"] if orbit else []
    for t in rd.get("place_at", [4, 8]):
        at += place_cmds(region, preset, float(t))
    # A region's own commands (`at`, the scene harness's TIME=COMMAND).
    at += (video or region).get("at", [])
    scene = {
        "name": name,
        "description": f"{region['title']}; {preset['name']} ({preset['time']}, {preset['weather']})",
        "args": args,
        "cmds": cmds,
        "at": at,
        "riders": rider_look(int(rd.get("seed", 1)), name),
    }
    if video:
        scene["video"] = float(video.get("seconds", 20))
        scene["warmup"] = float(video.get("warmup", 10))
    else:
        # A still: one captured frame after `warmup` s of stepped game time.
        scene["video"] = 1.0 / float(rd.get("fps", 25))
        scene["warmup"] = float(rd.get("warmup", 30))
        scene["still"] = True
    return scene


def all_scenes(data: dict, only: list[str] | None = None, video: bool = True) -> list[dict]:
    out = [scene_for(data, s["region"], s["preset"], s["name"]) for s in shots(data)]
    # `[video]`, or `[[video]]` for several.
    videos = data.get("video") or []
    for v in (videos if isinstance(videos, list) else [videos]) if video else []:
        region = next(r for r in data["region"] if r["name"] == v["region"])
        preset = next(p for p in data["preset"] if p["name"] == v["preset"])
        out.append(scene_for(data, region, preset, v["name"], v))
    if only:
        pats = [p for o in only for p in o.split(",") if p]
        out = [s for s in out if any(fnmatch.fnmatch(s["name"], p) for p in pats)]
    return out


def warm_scenes(data: dict) -> list[dict]:
    """A short shot per region that fills the world cache (not compared)."""
    out = []
    for r in data["region"]:
        s = scene_for(data, r, data["preset"][0], f"warm-{r['name']}")
        for k in ("video", "warmup", "still"):
            s.pop(k, None)
        s["shot"] = 10.0
        out.append(s)
    return out


def _toml_str(s: str) -> str:
    return json.dumps(s, ensure_ascii=False)


def scenes_toml(scenes: list[dict]) -> str:
    """The scene file render_scenes.py reads."""
    out = ["# Made by scripts/look_suite.py from scripts/look-shots.toml – do not edit.", ""]
    for s in scenes:
        out.append("[[scene]]")
        for k in ("name", "description"):
            out.append(f"{k} = {_toml_str(s[k])}")
        for k in ("args", "cmds", "at"):
            out.append(f"{k} = [{', '.join(_toml_str(x) for x in s[k])}]")
        for k in ("shot", "video", "warmup"):
            if k in s:
                out.append(f"{k} = {s[k]:g}")
        out.append(f"riders = '''\n{s['riders']}'''")
        out.append("")
    return "\n".join(out)


def build_id() -> str:
    if os.environ.get("OCW_BUILD_ID"):
        return os.environ["OCW_BUILD_ID"].split()[0]
    try:
        return subprocess.run(["git", "-C", str(ROOT), "rev-parse", "HEAD"], capture_output=True,
                              text=True, check=True).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return "unknown"


def adapter_of(log: Path) -> str | None:
    """The GPU the app drew with (its AdapterInfo log line)."""
    try:
        text = log.read_text(errors="replace")
    except OSError:
        return None
    m = re.search(r'AdapterInfo \{ name: "([^"]+)"', text)
    return m.group(1) if m else None


def render(a: argparse.Namespace) -> int:
    data = load(Path(a.shots))
    out = Path(a.out)
    out = out if out.is_absolute() else ROOT / out
    out.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ)
    env.setdefault("OCW_PROFILE", "release")
    env["OCW_FPS"] = "0"
    env["OCW_TEST_OUTPUT"] = "off"  # the run folder is the archive (look_diff adds the index row)
    env["OCW_AUDIO"] = "off"
    env["OCW_CAPTURE_PNG"] = "1"
    env["OCW_CAPTURE_FPS"] = str(int(data["render"].get("fps", 25)))
    cache = Path(os.environ.get("OCW_LOOK_CACHE", Path.home() / ".cache/ocw-look/worlds"))
    cache.mkdir(parents=True, exist_ok=True)
    env["OCW_SCENES_WORLD_CACHE"] = str(cache)
    mode = ["--x11"] if a.x11 else []
    rc = 0
    if not a.no_warm:
        warm = out / "warm"
        warm.mkdir(exist_ok=True)
        (warm / "scenes.toml").write_text(scenes_toml(warm_scenes(data)))
        r = subprocess.run([str(RENDER), "--scenes", str(warm / "scenes.toml"), "--out", str(warm),
                            *mode], cwd=ROOT, env=env)
        if r.returncode:
            print(f"look suite: the warm-up failed (exit {r.returncode}); rendering anyway",
                  flush=True)
    scenes = all_scenes(data, a.only, video=not a.no_video)
    (out / "scenes.toml").write_text(scenes_toml(scenes))
    started = dt.datetime.now()
    r = subprocess.run([str(RENDER), "--scenes", str(out / "scenes.toml"), "--out", str(out),
                        *mode], cwd=ROOT, env=env)
    rc = r.returncode
    # A still's one-frame video and its flash check are no result: the
    # still is NAME.png (and NAME.jpg, the frame with its EXIF).
    for s in scenes:
        if s.get("still"):
            for f in (out / f"{s['name']}.mp4", out / f"{s['name']}.flashes.json"):
                f.unlink(missing_ok=True)
    logs = sorted(out.glob("*.log"))
    adapters = sorted({x for x in (adapter_of(p) for p in logs) if x})
    run = {
        "ref": os.environ.get("OCW_LOOK_REF", ""),
        "sha": build_id(),
        "machine": os.environ.get("OCW_LOOK_MACHINE", ""),
        "earth": os.environ.get("OCW_LOOK_EARTH", ""),
        "window_system": "x11" if a.x11 else "wayland",
        "adapters": adapters,
        "shots_sha256": hashlib.sha256(Path(a.shots).read_bytes()).hexdigest(),
        "started": started.isoformat(timespec="seconds"),
        "seconds": round((dt.datetime.now() - started).total_seconds()),
        "scenes": [s["name"] for s in scenes],
        "exit": rc,
    }
    (out / "run.json").write_text(json.dumps(run, indent=1) + "\n")
    print(f"look suite: {len(scenes)} scenes into {out} (exit {rc}, {run['seconds']} s, "
          f"{', '.join(adapters) or 'adapter unknown'})", flush=True)
    return rc


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--shots", default=str(SHOTS), help="the shot list")
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("list", help="the shots")
    s = sub.add_parser("scenes", help="the scene file")
    s.add_argument("--out")
    r = sub.add_parser("render", help="render the shots")
    r.add_argument("--out", required=True)
    r.add_argument("--only", action="append", default=[])
    r.add_argument("--x11", action="store_true", help="X11 (lavapipe) instead of Wayland")
    r.add_argument("--no-video", action="store_true")
    r.add_argument("--no-warm", action="store_true", help="no warm-up shot per region")
    d = sub.add_parser("rider", help="the riders.toml of a shot")
    d.add_argument("name")
    a = ap.parse_args(argv)
    data = load(Path(a.shots))
    if a.cmd == "list":
        for sc in all_scenes(data):
            kind = (f"still@{sc['warmup']:g}s" if sc.get("still") else f"video {sc['video']:g}s")
            print(f"{sc['name']:<18} {kind:<12} {sc['description']}")
        return 0
    if a.cmd == "scenes":
        text = scenes_toml(all_scenes(data))
        if a.out:
            Path(a.out).write_text(text)
        else:
            print(text)
        return 0
    if a.cmd == "rider":
        print(rider_look(int(data["render"].get("seed", 1)), a.name), end="")
        return 0
    if not shutil.which("ffmpeg"):
        print("look suite: ffmpeg is needed for the video", file=sys.stderr)
    return render(a)


if __name__ == "__main__":
    sys.exit(main())
