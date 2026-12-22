#!/usr/bin/env python3
"""Roads by distance: counters and pictures before / after (spec 4.5
*Roads by distance*).

    scripts/road-lod-shots.py [--only GLOB,...] [--presets high,medium,...]
                              [--lod full,auto] [--size 1920x1080]
                              [--out DIR] [--app PATH]

Renders every scene of scripts/road-lod-scenes.toml on a headless weston
(drive.sh shot-wayland) for each quality preset and each `road.lod` mode:
`full` the full road meshes at every distance (the look before), `auto` the
preset's levels. The same place, time, weather and rider look in every
picture of a scene. Writes `SCENE-PRESET-LOD.jpg` and `.log`, and
`counters.json` / `counters.md`: triangles and meshes by kind (`perf
counters kinds`) and the draws of the frame (`perf counters`). Run it on a
Linux build machine with a GPU, through remote.sh.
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
    """The last counters in an app log."""
    text = ANSI.sub("", text)
    r = {}
    for line in text.splitlines():
        if "render counters by kind" in line:
            r["kinds"] = parse_kinds(line.split("(triangles/meshes): ", 1)[1])
        m = re.search(r"last frame: (\d+) triangles \((\d+) shadow\), (\d+) / (\d+) draws", line)
        if m:
            r.update(tris_main=int(m[1]), tris_shadow=int(m[2]), draws_main=int(m[3]), draws_shadow=int(m[4]))
        m = re.search(r"last frame:.*GPU (\d+) MB", line)
        if m:
            r["gpu_mb"] = int(m[1])
    return r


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


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--only", default="*")
    p.add_argument("--presets", default="high")
    p.add_argument("--lod", default="full,auto")
    p.add_argument("--size", default="1920x1080")
    p.add_argument("--out", default=os.path.join(ROOT, "test-output/road-lod"))
    p.add_argument("--app", default=os.path.join(ROOT, "target/release/ocw-desktop"))
    p.add_argument("--grids", default=os.path.expanduser("~/ocw-two-pass"))
    p.add_argument("--video", type=float, default=0.0, help="record this many seconds of the scene instead of a picture")
    a = p.parse_args()
    with open(os.path.join(ROOT, "scripts/road-lod-scenes.toml"), "rb") as f:
        scenes = tomllib.load(f)["scene"]
    os.makedirs(a.out, exist_ok=True)
    path = os.path.join(a.out, "counters.json")
    rows = json.load(open(path)) if os.path.exists(path) else []
    failed = 0
    for s in scenes:
        if not any(fnmatch.fnmatch(s["name"], g) for g in a.only.split(",")):
            continue
        grid = os.path.join(a.grids, s["grid"], "grid")
        if not os.path.exists(os.path.join(grid, "grid.json")):
            print(f"{s['name']}: no world {s['grid']}: skipped", flush=True)
            continue
        for preset in a.presets.split(","):
            for lod in a.lod.split(","):
                name = f"{s['name']}-{preset}-{lod}"
                work = tempfile.mkdtemp(prefix="ocw-road-lod-", dir=os.environ.get("TMPDIR"))
                cfg, data = os.path.join(work, "cfg"), os.path.join(work, "data")
                os.makedirs(cfg)
                os.makedirs(data)
                with open(os.path.join(cfg, "riders.toml"), "w") as f:
                    f.write(riders_toml(s["rider"]))
                shot = s["shot"]
                common = ["hud off", "hud.profile off", "view auto off", f"quality {preset}",
                          "time pause", "time 2026-06-21 11:00", "weather clear"]
                if lod != "none":
                    common.append(f"road.lod {lod}")
                args = ["--world", grid, "--virtual", "--no-args-file", "--no-audio", "--bots", "0",
                        "--real-weather", "false", "--random-start", "false", "--name", RIDERS[s["rider"]][0],
                        "--no-vsync"] + s["args"]
                for t in (0.5, 2):
                    for c in common:
                        args += ["--at", f"{t}={c}"]
                for c in s.get("at", []):
                    args += ["--at", c]
                # On first, so the frame counted has its sums.
                args += ["--at", f"{shot - 3}=perf counters on", "--at", f"{shot - 1.5}=perf counters on",
                         "--at", f"{shot - 1.2}=perf counters kinds"]
                env = dict(os.environ, OCW_CONFIG_DIR=cfg, OCW_DATA_DIR=data, OCW_APP=a.app, OCW_SIZE=a.size,
                           OCW_AUDIO="off", OCW_FPS="0")
                if a.video:
                    out = os.path.join(a.out, name + ".mp4")
                    cmd = [DRIVE, "video-wayland", out, str(int(a.video)), "--", "--capture-warmup", str(shot)] + args
                else:
                    out = os.path.join(a.out, name + ".jpg")
                    cmd = [DRIVE, "shot-wayland", out, str(shot), "--"] + args
                r = subprocess.run(cmd, env=env, cwd=ROOT, capture_output=True, text=True)
                shutil.rmtree(work, ignore_errors=True)
                log = os.path.splitext(out)[0] + ".log"
                c = parse_log(open(log, errors="replace").read()) if os.path.exists(log) else {}
                print(f"{name}: exit {r.returncode}, main {c.get('tris_main', 0):,} shadow {c.get('tris_shadow', 0):,} "
                      f"draws {c.get('draws_main', 0)}/{c.get('draws_shadow', 0)} "
                      + ", ".join(f"{k} {v[0]:,}/{v[1]}" for k, v in c.get("kinds", {}).items()), flush=True)
                if r.returncode:
                    failed += 1
                    print(r.stdout[-1500:], r.stderr[-1500:], sep="\n", flush=True)
                if a.video:
                    print("\n".join(x for x in r.stdout.splitlines() if "flash" in x.lower()), flush=True)
                    continue
                rows = [x for x in rows if (x["scene"], x["preset"], x["lod"]) != (s["name"], preset, lod)]
                rows.append({"scene": s["name"], "preset": preset, "lod": lod, **c})
                with open(path, "w") as f:
                    json.dump(rows, f, indent=1)
                with open(os.path.join(a.out, "counters.md"), "w") as f:
                    f.write(table(rows))
    print(table(rows))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
