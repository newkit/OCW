#!/usr/bin/env python3
"""World-switch memory run (spec 11.4.2 S9 *World switch frees the old
world*): the desktop app rides world A, switches to world B and back N
times, and reads `perf memory` (RSS, VRAM, entities, assets, the world sets
still alive) after the start and after every round trip.

Headless on a real GPU (weston --backend=headless, like test-perf.py) or on
lavapipe (--gpu software). Run it on a build machine with the two worlds:

  scripts/world-switch-memory.py --a ~/ocw-two-pass/blackforest-north-cb-20261220/grid \\
      --a-ride="--free-ride --start 4950,8560" \\
      --b ~/ocw-two-pass/tenerife-main-20261221/grid \\
      --b-ride='--route "Puerto de la Cruz - Teide"' --rounds 5 --out test-output/perf/leak

Writes OUT/memory.json (one row per reading), OUT/run.log and, with
--shots, a screenshot of each world in the last round; prints a table.
Rule (the stage's goal): after a round trip RSS within 10 % of the start's,
and no growth over the rounds."""

import argparse
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

MEM = re.compile(
    r"memory: RSS (?P<rss>[\d?]+)(?: MB)?, VRAM (?P<vram>[\d?]+)(?: MB)?(?: \(this process\), GPU VRAM (?P<gpu>[\d?]+)(?: MB)? \(all apps\))?; entities (?P<entities>\d+) \(world (?P<scene>\d+)\), "
    r"meshes (?P<meshes>\d+) \((?P<mesh_mb>\d+) MB in RAM\), images (?P<images>\d+) \((?P<image_mb>\d+) MB\), "
    r"materials (?P<materials>\d+), world sets alive (?P<sets>\d+), home packages alive (?P<homes>\d+)(?:, mesh kinds (?P<kinds>\d+))?"
    r"(?:; GPU allocated (?P<gpu_alloc>\d+) MB \(peak (?P<gpu_peak>\d+) MB\), mesh slabs (?P<slabs>\d+) \((?P<slab_mb>\d+) MB\))?"
)


def schedule(a):
    """The timed commands: (seconds, command, label of the reading)."""
    out = []
    t = a.dwell
    out.append((t, "perf memory", "start (A)"))
    for r in range(1, a.rounds + 1):
        last = r == a.rounds
        t += 2
        out.append((t, f"ride.switch --world {shlex.quote(a.b)} {a.b_ride}", None))
        out.append((t + 12, "time 2026-06-20 11:00", None))
        t += a.dwell
        out.append((t, "perf memory", f"round {r}: in B"))
        if last and a.shots:
            out.append((t + 1, f"screenshot {os.path.join(a.out, 'world-b-round%d.png' % r)}", None))
            t += 3
        t += 2
        out.append((t, f"ride.switch --world {shlex.quote(a.a)} {a.a_ride}", None))
        out.append((t + 12, "time 2026-06-20 11:00", None))
        t += a.dwell
        out.append((t, "perf memory", f"round {r}: back in A"))
        if last and a.shots:
            out.append((t + 1, f"screenshot {os.path.join(a.out, 'world-a-round%d.png' % r)}", None))
            t += 3
    out.append((t + 3, "quit", None))
    return out


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--app", default=os.path.join(ROOT, "target/release/ocw-desktop"))
    p.add_argument("--a", required=True, help="world A (a grid folder, a package or a URL)")
    p.add_argument("--a-ride", default="--free-ride", help="ride.switch arguments for A")
    p.add_argument("--b", required=True, help="world B")
    p.add_argument("--b-ride", default="--free-ride", help="ride.switch arguments for B")
    p.add_argument("--app-args", default="", help="more ocw-desktop arguments at the start (e.g. --no-neighbours)")
    p.add_argument("--rounds", type=int, default=5)
    p.add_argument("--dwell", type=float, default=45.0, help="seconds in each world before the reading")
    p.add_argument("--size", default="1280x720")
    p.add_argument("--gpu", choices=["real", "software"], default="real")
    p.add_argument("--shots", action="store_true", help="a screenshot of each world in the last round")
    p.add_argument("--out", required=True)
    a = p.parse_args(argv)
    a.out = os.path.abspath(os.path.expanduser(a.out))
    a.a = os.path.expanduser(a.a)
    a.b = os.path.expanduser(a.b)
    os.makedirs(a.out, exist_ok=True)

    plan = schedule(a)
    args = ["--virtual", "--no-args-file", "--no-audio", "--power", "250", "--name", "Ada Rider",
            "--real-weather", "false", "--random-start", "false", "--bots", "0",
            "--world", a.a] + shlex.split(a.a_ride) + shlex.split(a.app_args) + ["--window", a.size, "--perf-log", os.path.join(a.out, "perf")]
    for c in ["view auto off", "time 2026-06-20 11:00", "weather clear"]:
        args += ["--cmd", c, "--at", f"2={c}"]
    for t, c, _ in plan:
        args += ["--at", f"{t:g}={c}"]
    labels = [lab for _, c, lab in plan if c == "perf memory"]

    env = dict(os.environ)
    work = tempfile.mkdtemp(prefix="ocw-leak-")
    env.update({"OCW_CONFIG_DIR": os.path.join(work, "cfg"), "OCW_DATA_DIR": os.path.join(work, "data"),
                "OCW_ACTIVITIES_DIR": os.path.join(work, "Activities", "OCW"),
                "OCW_AUDIO": "off", "RUST_LOG": env.get("RUST_LOG", "info,wgpu=warn,naga=warn"),
                "WGPU_BACKEND": "vulkan"})
    os.makedirs(env["OCW_CONFIG_DIR"])
    os.makedirs(env["OCW_DATA_DIR"])
    os.makedirs(env["OCW_ACTIVITIES_DIR"])
    w, h = a.size.split("x")
    log_path = os.path.join(a.out, "run.log")
    weston = None
    timeout = plan[-1][0] + 300
    try:
        with open(log_path, "w") as log:
            if a.gpu == "real":
                runtime = tempfile.mkdtemp(prefix="ocw-leak-rt-")
                os.chmod(runtime, 0o700)
                socket = f"ocw-leak-{os.getpid()}"
                weston = subprocess.Popen(
                    ["weston", "--backend=headless", "--renderer=gl", f"--socket={socket}", f"--width={w}",
                     f"--height={h}", "--idle-time=0"],
                    env={**env, "XDG_RUNTIME_DIR": runtime}, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                for _ in range(50):
                    if os.path.exists(os.path.join(runtime, socket)):
                        break
                    time.sleep(0.1)
                env.pop("DISPLAY", None)
                env.update({"XDG_RUNTIME_DIR": runtime, "WAYLAND_DISPLAY": socket})
                cmd = [a.app] + args
            else:
                env.pop("WAYLAND_DISPLAY", None)
                env["WGPU_ADAPTER_NAME"] = env.get("WGPU_ADAPTER_NAME", "llvmpipe")
                cmd = ["xvfb-run", "-a", "-s", f"-screen 0 {w}x{h}x24", a.app] + args
            log.write("[world-switch-memory] " + " ".join(shlex.quote(x) for x in cmd) + "\n")
            log.flush()
            try:
                code = subprocess.run(cmd, env=env, stdout=log, stderr=subprocess.STDOUT, timeout=timeout).returncode
            except subprocess.TimeoutExpired:
                code = 124
    finally:
        if weston:
            weston.terminate()
        shutil.rmtree(work, ignore_errors=True)

    rows = []
    with open(log_path, errors="replace") as f:
        for line in f:
            m = MEM.search(line)
            if m:
                d = {k: (None if v in ("?", None) else int(v)) for k, v in m.groupdict().items()}
                d["label"] = labels[len(rows)] if len(rows) < len(labels) else f"reading {len(rows) + 1}"
                rows.append(d)
    with open(os.path.join(a.out, "memory.json"), "w") as f:
        json.dump({"exit": code, "a": a.a, "b": a.b, "rounds": a.rounds, "dwell_s": a.dwell, "rows": rows}, f, indent=1)
    print(f"exit {code}; {len(rows)} readings of {len(labels)}")
    print(f"{'reading':22} {'RSS MB':>7} {'VRAM MB':>8} {'GPU MB':>7} {'entities':>9} {'world':>6} {'meshes':>7} {'mesh MB':>7} "
          f"{'images':>7} {'img MB':>6} {'mats':>6} {'sets':>4} {'homes':>5} {'kinds':>7} {'alloc':>6} {'peak':>6} {'slabs':>5} {'slabMB':>6}")
    for r in rows:
        print(f"{r['label']:22} {r['rss'] or 0:7} {r['vram'] or 0:8} {r.get('gpu') or 0:7} {r['entities']:9} {r['scene']:6} {r['meshes']:7} "
              f"{r['mesh_mb']:7} {r['images']:7} {r['image_mb']:6} {r['materials']:6} {r['sets']:4} {r['homes']:5} {r['kinds'] if r['kinds'] is not None else '-':>7} {r.get('gpu_alloc') or 0:6} {r.get('gpu_peak') or 0:6} {r.get('slabs') or 0:5} {r.get('slab_mb') or 0:6}")
    return 0 if code == 0 and len(rows) == len(labels) else 1


if __name__ == "__main__":
    sys.exit(main())
