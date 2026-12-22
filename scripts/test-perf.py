#!/usr/bin/env python3
"""Frame-rate tests on fixed scenes (spec 11.4.2 S6, `make test-perf`) and
the soak (S9, `make test-soak`).

    scripts/test-perf.py [--machine NAME] [--only GLOB] [--runs 3] [--seconds 60]
                         [--gpu auto|real|software] [--write-baseline REASON] ...

Each scene of scripts/perf-scenes.toml is ridden `--runs` times by the
release desktop app with its frame-time recorder on (`--perf-log`): on a
real GPU on a headless weston with the GL renderer (as
scripts/measure-fps.sh), at the target's frame cap (`--no-vsync --max-fps
60`: the app as a rider sees it on a 60 Hz screen; `--uncapped` for A/B
comparisons), else on Xvfb with software Vulkan (lavapipe), where only the
relative rules count. Before every run it waits for a quiet machine (no
cargo / rustc / other ocw-desktop, at most `--busy-max` cores in use); a
run that still finds it busy after `--max-wait` is marked *not measured*.
The runs' median against the scene's baseline (tests/perf-baselines/,
11.4.2 Q7) gives PASS / FAIL / REGRESSION (scripts/perf_baseline.py); the
frame-rate tests warn only (Q3 (b)), the exit code is 0 unless `--strict`.

Writes into `--out` (default test-output/perf/DATE/): per scene and run
`SCENE-rN/perf.json`, `frames.json`, the app log; `SCENE.txt` (the
comparison), `SCENE.json` (the result), `SCENE-frames.png` (frame time
over the first run with the hitch causes marked; matplotlib), a screenshot
with the performance graph on (`SCENE-graph.jpg`, an extra short run that
is not measured) and a line per scene in `index.md`.

The render counters (11.4.2 *Render counters*): every run's perf.json has
the triangles, draw calls (main view / shadow maps), plants in view and the
GPU memory per frame (`--perf-log` takes them); `SCENE.txt` lists their
medians. `--uncapped` drops the frame cap (and vsync) to show the
headroom; `--tree-density N` multiplies the tree grid (OCW_TREE_DENSITY,
the forest test's stress step) and names the results `SCENE-xN`;
`--plant-split N` cuts the same trees into N^2 as many meshes
(OCW_PLANT_SPLIT, the draw call stress), named `SCENE-sN`.

The soak (`--soak`, scene `soak`): one long run (`--seconds`, 1800 nightly
and 3600 before a release, 11.4.2 Q4 (a)) with the scene's timed weather
changes and world switch (scaled to the run's length), a screenshot every
`--shot-every` seconds and a short video; the drift and memory rules apply
from 10 minutes on.
"""
import argparse
import datetime
import fnmatch
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import tomllib

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)
import perf_baseline as pb  # noqa: E402

# A test run: no sound on a real speaker, no real microphone (spec 11.4).
if os.environ.get("OCW_AUDIO") != "on":
    os.environ["OCW_AUDIO"] = "off"

SOAK_REFERENCE_S = 1800.0


def busy_cores(seconds=5.0):
    """Cores in use by everything over `seconds` (/proc/stat)."""
    def sample():
        with open("/proc/stat") as f:
            v = [int(x) for x in f.readline().split()[1:8]]
        return v[0] + v[1] + v[2] + v[5] + v[6]
    hz = os.sysconf("SC_CLK_TCK")
    a = sample()
    time.sleep(seconds)
    return (sample() - a) / hz / seconds


def others_running(allow_kiosk=False):
    """A build or another app (their CPU and GPU would be in the numbers);
    `allow_kiosk`: another user's app (the machine's kiosk) does not count."""
    for name in ("cargo", "rustc", "ocw-desktop"):
        own = ["-u", str(os.getuid())] if allow_kiosk and name == "ocw-desktop" else []
        if subprocess.run(["pgrep", "-x", *own, name], capture_output=True).returncode == 0:
            return name
    return None


def kiosk_running():
    """Another user's app is drawing on this machine's screen."""
    return others_running() == "ocw-desktop" and others_running(True) is None


class Watch:
    """Looks for a build while a run goes on: one that starts after
    [`wait_quiet`] is in the numbers too. `share()` is the share of the
    looks (every 2 s) that found one."""

    def __init__(self, probe, every=2.0):
        self.probe, self.every = probe, every
        self.looks = self.hits = 0
        self.stop = threading.Event()
        self.thread = threading.Thread(target=self.loop, daemon=True)

    def look(self):
        self.looks += 1
        self.hits += bool(self.probe())

    def loop(self):
        while not self.stop.wait(self.every):
            self.look()

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.stop.set()
        self.thread.join()

    def share(self):
        return self.hits / self.looks if self.looks else 0.0


def building():
    """A cargo or rustc runs."""
    return any(subprocess.run(["pgrep", "-x", n], capture_output=True).returncode == 0 for n in ("cargo", "rustc"))


# A run with a build beside it for more than this share is taken again.
DISTURBED_SHARE = 0.05


def wait_quiet(busy_max, max_wait_s, log=print, allow_kiosk=False):
    """Waits for a quiet machine; False if still busy after `max_wait_s`."""
    t0 = time.time()
    while True:
        other = others_running(allow_kiosk)
        busy = busy_cores()
        if not other and busy <= busy_max:
            return True
        if time.time() - t0 > max_wait_s:
            log(f"still busy after {max_wait_s:.0f} s ({other or f'{busy:.1f} cores'}): not measured")
            return False
        log(f"{time.strftime('%T')} busy ({other or f'{busy:.1f} cores in use'}), waiting")
        time.sleep(30)


def scenes(path):
    with open(path, "rb") as f:
        doc = tomllib.load(f)
    d = doc.get("defaults", {})
    out = []
    for s in doc.get("scene", []):
        s = dict(s)
        s["args"] = list(d.get("args", [])) + list(s.get("args", []))
        s["cmds"] = list(d.get("cmds", [])) + list(s.get("cmds", []))
        out.append(s)
    return out


def soak_events(scene, seconds):
    """The soak's `MINUTE=COMMAND` lines as `--at` times scaled to `seconds`."""
    k = seconds / SOAK_REFERENCE_S
    out = []
    for e in scene.get("soak", []):
        m, cmd = e.split("=", 1)
        out.append((round(float(m) * 60.0 * k, 1), cmd))
    return out


def scene_riders(name):
    """A seeded rider look per scene (riders.toml): every scene shows
    another body, kit and bike, and every run of a scene the same one
    (CLAUDE.md *Vary the riders*; the bikes are road profiles only, so the
    physics stay close). Made-up name."""
    import random
    rnd = random.Random("ocw-perf-" + name)
    col = lambda: "#%02X%02X%02X" % tuple(rnd.randrange(30, 240) for _ in range(3))  # noqa: E731
    return "\n".join([
        'active = "Ada Rider"', "", "[[rider]]", 'name = "Ada Rider"',
        f"weight_kg = {rnd.choice([58.0, 64.0, 70.0, 77.0, 84.0])}",
        f"height_cm = {rnd.choice([162.0, 170.0, 176.0, 183.0, 191.0])}",
        "ftp_w = 250",
        f'bike = "{rnd.choice(["road", "road-aero", "road-climbing", "gravel"])}"',
        f'frame_color = "{col()}"', f'jersey_color = "{col()}"', f'helmet_color = "{col()}"',
        f'kit = "{rnd.choice(["plain", "band", "sash", "stripes", "chevrons", "gradient"])}"',
        f'kit_second = "{col()}"', f'shorts_color = "{col()}"',
        f'body_build = "{rnd.choice(["slim", "medium", "strong"])}"',
        f"skin = {rnd.randrange(16)}", f"face = {rnd.randrange(7)}", f"hair = {rnd.randrange(21)}",
        f'hair_color = "{col()}"', f"glasses = {rnd.randrange(4)}",
        f"race_number = {rnd.randrange(1, 200)}", "",
    ])


def app_args(scene, data, a, run_dir, seconds, extra_at=(), graph=False):
    """The desktop app's arguments for one run."""
    sub = lambda s: s.replace("{data}", data)  # noqa: E731
    args = [sub(x) for x in scene["args"]]
    if scene.get("package"):
        # Only the scene's own package (no neighbours loaded beside it).
        args = ["--world", os.path.join(data, scene["package"]), "--no-neighbours"] + args
    elif scene.get("grid"):
        # A streamed grid version (its folder with grid.json, spec 4.7.4).
        args = ["--world", grid_dir(scene)] + args
    args += ["--window", a.size, "--perf-log", run_dir]
    if a.gpu_kind == "real" and not a.uncapped:
        args += ["--no-vsync", "--max-fps", str(a.target_fps)]
    elif a.gpu_kind == "real":
        args += ["--no-vsync"]
    cmds = [f"quality {a.preset}"] + [sub(c) for c in scene["cmds"]]
    if getattr(a, "close", "auto") != "auto":
        cmds.append(f"plants.close {a.close}")
    if graph:
        cmds.append("perf graph on")
    for c in cmds:
        args += ["--cmd", c]
    # Again once the settings' start values are applied.
    for c in cmds:
        args += ["--at", f"2={c}"]
    for t, c in extra_at:
        args += ["--at", f"{t}={sub(c)}"]
    args += ["--at", f"{seconds}=quit"]
    return args


def grid_dir(scene):
    """The scene's grid folder: its `grid` (~ expanded), or the environment
    variable its `grid_env` names when set."""
    path = os.environ.get(scene.get("grid_env", ""), "") or scene["grid"]
    return os.path.expanduser(path)


def result_name(name, density, split=1, close="auto"):
    """A scene's result name: `NAME`, `NAME-xN` with the trees × N,
    `NAME-sN` with the plant chunks split N × N, `NAME-close-off` /
    `-close-on` with the close plant level forced (spec 4.6.1 T2)."""
    if density > 1:
        name += f"-x{density}"
    if split > 1:
        name += f"-s{split}"
    if close != "auto":
        name += f"-close-{close}"
    return name


def weston_args(a, w, h, socket):
    """The headless weston for a real-GPU run (uncapped: the repaint
    clock at `--refresh-mhz` so the compositor does not hold the app at
    60 Hz)."""
    args = ["weston", "--backend=headless", "--renderer=gl", f"--socket={socket}",
            f"--width={w}", f"--height={h}", "--idle-time=0"]
    if a.uncapped and getattr(a, "refresh_mhz", 0):
        args.append(f"--refresh-rate={a.refresh_mhz}")
    return args


def run_app(a, args, log_path, timeout, riders=None):
    """Runs the app once on the chosen display; its exit code."""
    env = dict(os.environ)
    if getattr(a, "tree_density", 1) > 1:
        env["OCW_TREE_DENSITY"] = str(a.tree_density)
    if getattr(a, "plant_split", 1) > 1:
        env["OCW_PLANT_SPLIT"] = str(a.plant_split)
    work = tempfile.mkdtemp(prefix="ocw-perf-")
    env.update({"OCW_CONFIG_DIR": os.path.join(work, "cfg"), "OCW_DATA_DIR": os.path.join(work, "data"),
                "RUST_LOG": env.get("RUST_LOG", "info,wgpu=warn,naga=warn"), "WGPU_BACKEND": "vulkan"})
    os.makedirs(env["OCW_CONFIG_DIR"])
    os.makedirs(env["OCW_DATA_DIR"])
    if riders:
        with open(os.path.join(env["OCW_CONFIG_DIR"], "riders.toml"), "w") as f:
            f.write(riders)
    w, h = a.size.split("x")
    weston = None
    try:
        with open(log_path, "w") as log:
            if a.gpu_kind == "real":
                runtime = tempfile.mkdtemp(prefix="ocw-perf-rt-")
                os.chmod(runtime, 0o700)
                socket = f"ocw-perf-{os.getpid()}"
                weston = subprocess.Popen(
                    weston_args(a, w, h, socket),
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
            try:
                return subprocess.run(cmd, env=env, stdout=log, stderr=subprocess.STDOUT, timeout=timeout).returncode
            except subprocess.TimeoutExpired:
                log.write(f"\n[test-perf] timed out after {timeout} s\n")
                return 124
    finally:
        if weston:
            weston.terminate()
        shutil.rmtree(work, ignore_errors=True)


def index_header(path):
    if not os.path.exists(path):
        with open(path, "w") as f:
            f.write("# Frame-rate tests (spec 11.4.2 S6 / S9)\n\n"
                    "Machine, app, preset, scene, window (GPU, runs): p50 / p99 frame time, 1 % low, hitches a minute: "
                    "PASS / FAIL / REGRESSION / NOT MEASURED (the frame-rate tests warn only, 11.4.2 Q3).\n\n")


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--machine", default=os.environ.get("OCW_MACHINE", "local"), help="the machine's name (baselines, index)")
    p.add_argument("--only", default="*", help="scene names (glob, comma-separated)")
    p.add_argument("--runs", type=int, default=3)
    p.add_argument("--seconds", type=float, default=60.0, help="each run's length (s, with the 20 s warm-up)")
    p.add_argument("--size", default="1280x720")
    p.add_argument("--preset", default="high")
    p.add_argument("--gpu", choices=["auto", "real", "software"], default="auto")
    p.add_argument("--uncapped", action="store_true", help="no frame cap and no vsync (A/B comparisons, the headroom)")
    p.add_argument("--refresh-mhz", type=int, default=0,
                   help="uncapped: weston's headless repaint rate (mHz, e.g. 1000000 = 1000 Hz) where weston has --refresh-rate")
    p.add_argument("--tree-density", type=int, default=1,
                   help="every grid tree N times (1 - 32; OCW_TREE_DENSITY): the forest test's stress step")
    p.add_argument("--plant-split", type=int, default=1,
                   help="the plant chunks split N x N (1 - 8; OCW_PLANT_SPLIT): N^2 as many draws for the same trees")
    p.add_argument("--close", choices=["auto", "on", "off"], default="auto",
                   help="the close plant level (`plants.close`, spec 4.6.1 T2): the preset's (auto), or forced on / off (results NAME-close-on / -off)")
    p.add_argument("--app", default=os.path.join(ROOT, "target/release/ocw-desktop"))
    p.add_argument("--data", default=os.environ.get("OCW_WORLD_DATA", os.path.expanduser("~/src/OCW/data")))
    p.add_argument("--scenes", default=os.path.join(HERE, "perf-scenes.toml"))
    p.add_argument("--out", default=os.path.join(ROOT, "test-output/perf", datetime.date.today().isoformat()))
    p.add_argument("--baselines", default=os.path.join(ROOT, "tests/perf-baselines"))
    p.add_argument("--write-baseline", metavar="REASON", help="write the runs as the scenes' new baselines")
    p.add_argument("--busy-max", type=float, default=float(os.environ.get("OCW_PERF_BUSY", "1.0")))
    p.add_argument("--max-wait", type=float, default=1800.0, help="give up waiting for a quiet machine after (s)")
    p.add_argument("--allow-kiosk", action="store_true",
                   help="another user's app (the kiosk) does not hold the runs; it shares the GPU, so they are marked `kiosk` and give lower bounds")
    p.add_argument("--retries", type=int, default=6, help="a scene's runs taken again because a build started beside them")
    p.add_argument("--no-wait", action="store_true", help="do not wait for a quiet machine (runs count as busy if it is not)")
    p.add_argument("--no-pictures", action="store_true", help="no extra run with the graph on for the screenshot")
    p.add_argument("--soak", action="store_true", help="the soak: the scene's timed events, screenshots, a video")
    p.add_argument("--shot-every", type=float, default=180.0, help="soak: a screenshot every (s)")
    p.add_argument("--strict", action="store_true", help="exit 1 on FAIL / REGRESSION (default: warn, Q3)")
    a = p.parse_args(argv)
    if not os.access(a.app, os.X_OK):
        print(f"{a.app} missing: cargo build --release -p ocw-desktop", file=sys.stderr)
        return 2
    a.gpu_kind = a.gpu if a.gpu != "auto" else ("real" if os.access("/dev/dri/renderD128", os.R_OK) and shutil.which("weston") else "software")
    a.target_fps = 60
    os.makedirs(a.out, exist_ok=True)
    index = os.path.join(a.out, "index.md")
    index_header(index)
    wanted = [g.strip() for g in a.only.split(",")]
    results = []
    for scene in scenes(a.scenes):
        if not any(fnmatch.fnmatch(scene["name"], g) for g in wanted):
            continue
        name = result_name(scene["name"], a.tree_density, a.plant_split, a.close)
        if (scene["name"] == "soak") != a.soak:
            continue
        if scene.get("package") and not os.path.exists(os.path.join(a.data, scene["package"])):
            print(f"{name}: no package {scene['package']} under {a.data}: skipped")
            continue
        if scene.get("grid") and not os.path.exists(os.path.join(grid_dir(scene), "grid.json")):
            print(f"{name}: no grid under {grid_dir(scene)}: skipped")
            continue
        extra = soak_events(scene, a.seconds) if a.soak else []
        if a.soak:
            t = 60.0
            n = 0
            while t < a.seconds - 5:
                n += 1
                extra.append((t, f"screenshot {os.path.join(a.out, f'{name}-shot-{n:02d}.jpg')}"))
                t += a.shot_every
            v0 = min(120.0, a.seconds / 3)
            extra += [(v0, "video start"), (v0 + 20.0, "video stop")]
        runs = []
        r, retries = 1, a.retries
        while r <= a.runs:
            quiet = True if a.no_wait else wait_quiet(a.busy_max, a.max_wait, allow_kiosk=a.allow_kiosk)
            if a.no_wait:
                quiet = others_running(a.allow_kiosk) is None
            run_dir = os.path.join(a.out, f"{name}-r{r}")
            os.makedirs(run_dir, exist_ok=True)
            args = app_args(scene, a.data, a, run_dir, a.seconds, extra)
            if a.soak:
                args += ["--video-dir", a.out]
            kiosk = a.allow_kiosk and kiosk_running()
            t0 = time.time()
            with Watch(building) as watch:
                code = run_app(a, args, os.path.join(run_dir, "app.log"), timeout=a.seconds + 240,
                               riders=scene_riders(scene["name"]))
            if watch.share() > DISTURBED_SHARE and not a.no_wait:
                if retries > 0:
                    retries -= 1
                    print(f"{name} run {r}: a build ran beside it ({watch.share():.0%} of the time): again")
                    continue
                quiet = False
            r += 1
            n_run = r - 1
            perf_path = os.path.join(run_dir, "perf.json")
            if not os.path.exists(perf_path):
                print(f"{name} run {n_run}: no perf.json (exit {code}), see {run_dir}/app.log")
                continue
            run = pb.load(perf_path)
            run["meta"].update({"machine": a.machine, "scene": name, "busy": not quiet, "kiosk": kiosk, "exit": code,
                                "wall_s": round(time.time() - t0, 1), "capped": a.gpu_kind == "real" and not a.uncapped})
            with open(perf_path, "w") as f:
                json.dump(run, f, indent=1)
            s = run["summary"]
            print(f"{name} run {n_run}: p50 {s['p50_ms']:.1f} ms, p99 {s['p99_ms']:.1f} ms, 1 % low {s['low1_fps']:.0f} fps, "
                  f"{s['hitches_per_min']:.1f} hitches/min, {run['verdict']}{' (busy)' if not quiet else ''}")
            runs.append(run)
        if not runs:
            results.append((name, "NO RUN"))
            with open(index, "a") as f:
                f.write(f"- {a.machine} {name}: no run finished\n")
            continue
        meta = runs[0]["meta"]
        bname = pb.baseline_name(a.machine, meta.get("app", "desktop"), a.preset, name, a.size)
        bpath = os.path.join(a.baselines, bname)
        base = pb.load(bpath) if os.path.exists(bpath) else None
        result = pb.evaluate(runs, base)
        # What the dashboard's Smoothness card groups by (11.4.2 S10).
        result.update(pb.result_meta(a.machine, meta.get("app", "desktop"), name, runs,
                                     "soak" if a.soak else "scene"))
        text = pb.report_text(a.machine, name, runs, result, base)
        print(text)
        with open(os.path.join(a.out, f"{name}.txt"), "w") as f:
            f.write(text + "\n")
        with open(os.path.join(a.out, f"{name}.json"), "w") as f:
            json.dump(result, f, indent=1)
        try:
            pb.chart(os.path.join(a.out, f"{name}-r1", "frames.json"), os.path.join(a.out, f"{name}-frames.png"),
                     f"{a.machine} · {meta.get('app')} · {a.preset} · {name} · {a.size} ({meta.get('gpu')} GPU)",
                     meta.get("target_fps", 60), runs[0])
        except Exception as e:  # noqa: BLE001 – a chart is a picture, not the test
            print(f"{name}: no chart ({e})")
        with open(index, "a") as f:
            f.write(pb.index_line(a.machine, name, runs, result) + f" – [{name}.txt]({name}.txt), [chart]({name}-frames.png)\n")
        if a.write_baseline:
            measured = [r for r in runs if not r["meta"].get("busy")]
            if measured:
                b = pb.make_baseline(measured, a.machine, name, a.write_baseline)
                os.makedirs(a.baselines, exist_ok=True)
                with open(bpath, "w") as f:
                    json.dump(b, f, indent=1, sort_keys=True)
                    f.write("\n")
                print(f"baseline written: {os.path.relpath(bpath, ROOT)} ({len(measured)} runs)")
        if not a.no_pictures and not a.soak:
            shot = os.path.join(a.out, f"{name}-graph.jpg")
            pic_dir = os.path.join(a.out, f"{name}-graph")
            os.makedirs(pic_dir, exist_ok=True)
            secs = 28
            args = app_args(scene, a.data, a, pic_dir, secs, [(secs - 3, f"screenshot {shot}")], graph=True)
            run_app(a, args, os.path.join(pic_dir, "app.log"), timeout=secs + 180, riders=scene_riders(scene["name"]))
            if os.path.exists(shot):
                with open(index, "a") as f:
                    f.write(f"  - [{name}-graph.jpg]({name}-graph.jpg): the scene with the performance graph on (not measured)\n")
        if a.soak:
            shots = sorted(x for x in os.listdir(a.out) if re.match(rf"{re.escape(name)}-shot-\d+\.jpg$", x))
            vids = sorted(x for x in os.listdir(a.out) if x.endswith(".mp4"))
            with open(index, "a") as f:
                for x in shots:
                    f.write(f"  - [{x}]({x}): the soak's screenshot\n")
                for x in vids:
                    f.write(f"  - [{x}]({x}): 20 s of the soak (the app's own recorder)\n")
        results.append((name, result["status"]))
    print("; ".join(f"{n}: {s}" for n, s in results) or "no scene ran")
    bad = any(s in ("FAIL", "REGRESSION") for _, s in results)
    return 1 if a.strict and bad else 0


if __name__ == "__main__":
    sys.exit(main())
