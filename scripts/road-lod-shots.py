#!/usr/bin/env python3
"""Roads by distance: counters and pictures before / after (spec 4.5
*Roads by distance*).

    scripts/road-lod-shots.py [--only GLOB,...] [--presets high,medium,...]
                              [--size 1920x1080] [--out DIR] [--app PATH]
                              [--grids DIR] [--video SECONDS] [--frames]

Renders every scene of scripts/road-lod-scenes.toml on a headless weston
(drive.sh shot-wayland). One run per scene: the camera stands still, and on
each quality preset the roads are drawn in full at every distance
(`road.lod full`, the look before), by distance (`auto`) and, on the first
preset, from the far meshes everywhere (`far`, to look at them closely), so
the pictures differ in nothing else. Writes `SCENE-PRESET-LOD.jpg`,
`SCENE-end.log`, and `counters.json` / `counters.md`: triangles and meshes by
kind (`perf counters kinds`) and the draws of the frame (`perf counters`).
`--video`: the scene's `video` arguments ridden this long instead, one video
per mode. `--frames`: the mean frame time of `full` and `auto` instead, in
turns of 6 s, no pictures. Run it on a Linux build machine with a GPU, through remote.sh.
"""
import argparse
import fnmatch
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DRIVE = os.path.join(ROOT, ".claude/skills/run-ocw/drive.sh")
ANSI = re.compile(r"\x1b\[[0-9;]*m")

# Made-up riders, one look per scene.
RIDERS = {
    "ada": ("Ada Rider", 58, 164, "road-climbing", "#1565C0", "#FFB300", "#ECEFF1", "sash", "slim"),
    "bea": ("Bea Climber", 66, 172, "gravel", "#6A1B9A", "#26A69A", "#FFF176", "chevrons", "medium"),
    "cy": ("Cy Paceline", 84, 188, "road-aero", "#212121", "#E53935", "#212121", "stripes", "strong"),
    "dee": ("Dee Sprinter", 72, 178, "road", "#FDD835", "#3949AB", "#FAFAFA", "band", "medium"),
}


def riders_toml(key):
    name, kg, cm, bike, frame, jersey, helmet, kit, build = RIDERS[key]
    return "\n".join([
        f'active = "{name}"', "[[rider]]", f'name = "{name}"', f"weight_kg = {kg}.0", f"height_cm = {cm}.0",
        f'bike = "{bike}"', f'frame_color = "{frame}"', f'jersey_color = "{jersey}"',
        f'helmet_color = "{helmet}"', f'kit = "{kit}"', f'body_build = "{build}"', ""])


def parse_kinds(line):
    """`KIND T/M (+ shadow T/M); …` -> {kind: [tris, meshes, shadow tris, shadow meshes]}."""
    out = {}
    for m in re.finditer(r"(?:^|; )([^;/]+?) (\d+)/(\d+)(?: \(\+ shadow (\d+)/(\d+)\))?", line):
        out[m[1]] = [int(m[2]), int(m[3]), int(m[4] or 0), int(m[5] or 0)]
    return out


def parse_log(text):
    """The counters of an app log: {(preset, lod): counters}."""
    out, preset, r = {}, None, {}
    for line in ANSI.sub("", text).splitlines():
        if m := re.search(r"> quality (\w+)", line):
            preset = m[1]
        elif m := re.search(r"> road\.lod (\w+)", line):
            r = out.setdefault((preset, m[1]), {})
        elif "render counters by kind" in line:
            r["kinds"] = parse_kinds(line.split("(triangles/meshes): ", 1)[1])
        elif m := re.search(r"last frame: (\d+) triangles \((\d+) shadow\), (\d+) / (\d+) draws.*GPU (\d+) MB", line):
            r.update(zip(("tris_main", "tris_shadow", "draws_main", "draws_shadow", "gpu_mb"), map(int, m.groups())))
    return {k: v for k, v in out.items() if v}


ROADS = ("roads", "roads far", "road overlays")


def table(rows):
    out = ["| Scene | Preset | Roads | Triangles main | of them roads | Triangles shadow | Draws main / shadow | Road meshes | GPU MB |",
           "|---|---|---|---|---|---|---|---|---|"]
    for r in rows:
        k = r.get("kinds", {})
        t = sum(k.get(x, [0])[0] for x in ROADS)
        n = sum(k.get(x, [0, 0])[1] for x in ROADS)
        out.append(f"| {r['scene']} | {r['preset']} | {r['lod']} | {r.get('tris_main', 0):,} | {t:,} | "
                   f"{r.get('tris_shadow', 0):,} | {r.get('draws_main', 0)} / {r.get('draws_shadow', 0)} | {n} | {r.get('gpu_mb', 0)} |")
    return "\n".join(out) + "\n"


COMMON = ["hud off", "hud.profile off", "view auto off", "time pause", "time 2026-06-21 11:00", "weather clear"]


FRAMES_S, TURNS = 6, 5


def frame_times(a, s, presets, at, t):
    """`full` and `auto` in turns on each preset: the mean ms a frame."""
    order = []
    for q in presets:
        at.append(f"{t}=quality {q}")
        t += 8
        for lod in ("full", "auto") * TURNS:
            at += [f"{t}=road.lod {lod}", f"{t + 1}=perf start", f"{t + 1 + FRAMES_S}=perf summary"]
            order.append((q, lod))
            t += FRAMES_S + 2
    args = [str(int(t + 25))] + s["args"] + [x for c in at for x in ("--at", c)]
    code, log = run(a, s, f"{s['name']}-frames.jpg", 0, args)
    n = [int(x) for x in re.findall(r"target \(.*?: (\d+) frames in", ANSI.sub("", log))]
    for q in presets:
        for lod in ("full", "auto"):
            ms = [1000.0 * FRAMES_S / x for k, x in zip(order, n) if k == (q, lod)]
            if ms:
                print(f"{s['name']} {q} {lod}: {sum(ms) / len(ms):.2f} ms a frame ({', '.join(f'{x:.2f}' for x in ms)})", flush=True)
    return code != 0


def run(a, s, name, video, args):
    """One run of the app; returns its log."""
    work = tempfile.mkdtemp(prefix="ocw-road-lod-", dir=os.environ.get("TMPDIR"))
    cfg, data = os.path.join(work, "cfg"), os.path.join(work, "data")
    os.makedirs(cfg)
    os.makedirs(data)
    with open(os.path.join(cfg, "riders.toml"), "w") as f:
        f.write(riders_toml(s["rider"]))
    env = dict(os.environ, OCW_CONFIG_DIR=cfg, OCW_DATA_DIR=data,
               OCW_ACTIVITIES_DIR=os.path.join(work, "Activities", "OCW"), OCW_APP=a.app, OCW_SIZE=a.size,
               OCW_AUDIO="off", OCW_FPS="0")
    env.setdefault("OCW_SHOT_TIMEOUT", "900")  # --frames on three presets takes over 5 minutes
    out = os.path.join(a.out, name)
    grid = os.path.join(a.grids, s["grid"], "grid")
    cmd = [DRIVE, "video-wayland" if video else "shot-wayland", out, str(video or args.pop(0)), "--",
           "--world", grid, "--virtual", "--no-args-file", "--no-audio", "--bots", "0", "--real-weather", "false",
           "--random-start", "false", "--name", RIDERS[s["rider"]][0], "--no-vsync"] + args
    r = subprocess.run(cmd, env=env, cwd=ROOT, capture_output=True, text=True)
    shutil.rmtree(work, ignore_errors=True)
    if r.returncode:
        print(r.stdout[-1500:], r.stderr[-1500:], sep="\n", flush=True)
    print(f"{name}: exit {r.returncode}", *[x for x in (r.stdout + r.stderr).splitlines() if "flash" in x.lower()],
          sep="\n  ", flush=True)
    log = os.path.splitext(out)[0] + ".log"
    return r.returncode, open(log, errors="replace").read() if os.path.exists(log) else ""


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--only", default="*")
    p.add_argument("--presets", default="high,medium,low,vr,quest1,headset")
    p.add_argument("--size", default="1920x1080")
    p.add_argument("--out", default=os.path.join(ROOT, "test-output/road-lod"))
    p.add_argument("--app", default=os.path.join(ROOT, "target/release/ocw-desktop"))
    p.add_argument("--grids", default=os.path.expanduser("~/ocw-two-pass"))
    p.add_argument("--video", type=int, default=0, help="record this many seconds of the scenes that ride")
    p.add_argument("--frames", action="store_true", help="frame times instead of pictures")
    a = p.parse_args()
    a.out = os.path.abspath(a.out)
    with open(os.path.join(ROOT, "scripts/road-lod-scenes.toml"), "rb") as f:
        scenes = tomllib.load(f)["scene"]
    os.makedirs(a.out, exist_ok=True)
    path = os.path.join(a.out, "counters.json")
    rows = json.load(open(path)) if os.path.exists(path) else []
    failed = 0
    for s in scenes:
        if not any(fnmatch.fnmatch(s["name"], g) for g in a.only.split(",")):
            continue
        if not os.path.exists(os.path.join(a.grids, s["grid"], "grid", "grid.json")):
            print(f"{s['name']}: no world {s['grid']}: skipped", flush=True)
            continue
        at = [f"{t}={c}" for t in (0.5, 2) for c in COMMON]
        presets = a.presets.split(",")
        if a.video:
            if "video" not in s:
                continue
            for lod in ("full", "auto"):
                cmds = at + [f"0.6=quality {presets[0]}", f"0.6=road.lod {lod}"]
                args = ["--capture-warmup", "12"] + s["video"] + [x for c in cmds for x in ("--at", c)]
                failed += run(a, s, f"{s['name']}-{presets[0]}-{lod}.mp4", a.video, args)[0] != 0
            continue
        at += s.get("at", [])
        # The place's tiles first, then every preset time to settle.
        t = 22.0
        if a.frames:
            failed += frame_times(a, s, presets, at, t)
            continue
        for q in presets:
            at.append(f"{t}=quality {q}")
            t += 8
            for lod in ("full", "auto", "far")[: 3 if q == presets[0] else 2]:
                shot = os.path.join(a.out, f"{s['name']}-{q}-{lod}.jpg")
                at += [f"{t}=road.lod {lod}", f"{t}=perf counters on", f"{t + 1.5:.1f}=perf counters on",
                       f"{t + 1.7:.1f}=perf counters kinds", f"{t + 1.9:.1f}=screenshot {shot}"]
                t += 4
        # The commands' clock starts when the world is there, later than the run's.
        args = [str(int(t + 25))] + s["args"] + [x for c in at for x in ("--at", c)]
        code, log = run(a, s, f"{s['name']}-end.jpg", 0, args)
        failed += code != 0
        for (q, lod), c in parse_log(log).items():
            if "tris_main" not in c:
                continue
            rows = [x for x in rows if (x["scene"], x["preset"], x["lod"]) != (s["name"], q, lod)]
            rows.append({"scene": s["name"], "preset": q, "lod": lod, **c})
        with open(path, "w") as f:
            json.dump(rows, f, indent=1)
        with open(os.path.join(a.out, "counters.md"), "w") as f:
            f.write(table(rows))
    print(table(rows))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
