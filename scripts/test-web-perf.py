#!/usr/bin/env python3
"""The browser app's frame rate (spec 11.4.2 S7, `make test-web-perf`).

    scripts/test-web-perf.py [--machine NAME] [--builds webgpu,webgl2] [--runs 3]
                             [--seconds 60] [--engine chromium|webkit] [--write-baseline REASON]

The pinned headless Chromium (as `make test-web`) rides the Hills with four
bots from target/web/ on each build – WebGPU (High) and WebGL 2 (Low, the
page option `gpu=webgl2`), or with `--engine webkit` Playwright's WebKit
(`make deps-webkit`; WebKit takes the WebGL 2 build) – for `--seconds`
(20 s warm-up), `--runs` times. Two independent records per run:

- the app's own frame-time recorder through `window.ocw.frames()` (the
  summary, the rules for the build's target – WebGPU 60 fps, WebGL 2 30
  fps, 11.4.2 Q1 –, the last 600 frames with their markers), and
- the page's `requestAnimationFrame` times (independent of the wasm side),
  summarised the same way (p50 / p99, 1 % low, hitches over twice the
  target's period).

The runs' median against the baseline (tests/perf-baselines/) as in
`make test-perf` (scripts/perf_baseline.py); on a machine without a usable
GPU (SwiftShader) only the relative rules count. Then one more short run
with the performance graph on (`perf graph on`) for the screenshot, and
*Save performance report* (`perf report`: the page's download, kept here
as `report.json`) with its chart. Warns only (11.4.2 Q3), exit 0 unless
`--strict`. Into `--out` (default test-output/perf/DATE/web-ENGINE-…).
Run it on marge (GPU); the Mac for WebKit.
"""
import argparse
import datetime
import importlib.util
import json
import os
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)
import perf_baseline as pb  # noqa: E402
from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)

VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")

RAF = """
(() => {
  window.__raf = []; let last = null;
  const tick = (t) => { if (last !== null) window.__raf.push([t / 1000, t - last]); last = t; requestAnimationFrame(tick); };
  requestAnimationFrame(tick);
})();
"""

# Keeps the report's bytes when the page downloads it.
HOOK = """
(() => {
  if (window.__dlHooked || !window.ocwDownload) return !!window.__dlHooked;
  const orig = window.ocwDownload;
  window.ocwDownload = (name, mime, bytes) => {
    if (name.startsWith('ocw-perf-')) window.__report = {name, text: new TextDecoder().decode(bytes)};
    return orig(name, mime, bytes);
  };
  window.__dlHooked = true; return true;
})()
"""

BUILDS = {
    # name: (page options, target fps)
    "webgpu": ("gpu=webgpu&quality=high", 60.0),
    "webgl2": ("gpu=webgl2&quality=low", 30.0),
}


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def raf_summary(frames, warmup_s, target_fps, start_s):
    """The page's rAF frame times summarised as the app does (after the
    warm-up from the ride's start)."""
    dts = sorted(dt for t, dt in frames if t - start_s > warmup_s)
    if not dts:
        return {}
    pct = lambda q: dts[max(1, min(len(dts), int(-(-q * len(dts) // 1)))) - 1]  # noqa: E731
    n = max(1, len(dts) // 100)
    slow = dts[-n:]
    period = 1000.0 / target_fps
    counted_s = sum(dts) / 1000.0
    hitches = sum(1 for d in dts if d > 2 * period)
    return {
        "frames": len(dts), "p50_ms": pct(0.5), "p95_ms": pct(0.95), "p99_ms": pct(0.99), "max_ms": dts[-1],
        "low1_fps": 1000.0 / (sum(slow) / n), "hitches": hitches,
        "hitches_per_min": hitches / (counted_s / 60.0) if counted_s else 0.0,
        "big_hitches": sum(1 for d in dts if d > 100.0), "mean_fps": len(dts) / counted_s if counted_s else 0.0,
    }


class ChromiumPage:
    """One headless Chromium page over the DevTools pipe (scripts/test-web.py)."""

    def __init__(self, tw, chromium, url, size, gpu, log, software=False):
        w, h = size.split("x")
        self.profile = tempfile.mkdtemp(prefix="ocw-chromium-perf-")
        flags = tw.chromium_flags(self.profile, int(w), int(h), gpu=gpu, software=software)
        # Never a sound on a real speaker (user rule, 2026-12-05).
        if "--mute-audio" not in flags:
            flags.append("--mute-audio")
        self.proc, self.cdp = tw.start_browser(chromium, flags, log)
        targets = self.cdp.call("Target.getTargets", session=False)["targetInfos"]
        target = next(t for t in targets if t["type"] == "page")
        self.cdp.session = self.cdp.call("Target.attachToTarget", {"targetId": target["targetId"], "flatten": True},
                                         session=False)["sessionId"]
        for m in ("Runtime.enable", "Page.enable"):
            self.cdp.call(m)
        self.cdp.call("Page.addScriptToEvaluateOnNewDocument", {"source": RAF})
        self.cdp.call("Page.navigate", {"url": url})

    def eval(self, js):
        return self.cdp.eval(js)

    def wait(self, s):
        t0 = time.time()
        while time.time() - t0 < s:
            self.cdp.pump(0.25)

    def shot(self, path):
        # Guarded against the garbled 3D view (scripts/shot_check.py,
        # spec 11.4.4): the graph shots of 2026-12-03 on leela were mosaics.
        self.cdp.screenshot(path, {"format": "jpeg", "quality": 88})

    def close(self):
        try:
            self.cdp.send("Browser.close", session=False)
            self.proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            self.proc.kill()
        import shutil
        shutil.rmtree(self.profile, ignore_errors=True)


class WebKitPage:
    """Playwright's WebKit (the venv of `make deps-webkit`)."""

    def __init__(self, pw, url, size):
        w, h = size.split("x")
        self.browser = mute_browser(pw.webkit.launch())
        self.page = self.browser.new_page(viewport={"width": int(w), "height": int(h)})
        self.page.add_init_script(RAF)
        self.page.goto(url)

    def eval(self, js):
        return self.page.evaluate(f"() => {{ return ({js}); }}")

    def wait(self, s):
        self.page.wait_for_timeout(s * 1000)

    def shot(self, path):
        self.page.screenshot(path=path, type="jpeg", quality=88)

    def close(self):
        self.browser.close()


def requests_map(url):
    query = urllib.parse.urlsplit(url).query
    return "world" in urllib.parse.parse_qs(query, keep_blank_values=True)


def drawn_tiles(page):
    """The renderer's loaded tiles, the same count the phone memory test reads."""
    try:
        heap = json.loads(page.eval("window.ocw && window.ocw.heap ? window.ocw.heap() : '{}'") or "{}")
    except (ValueError, TypeError):
        return 0
    count = heap.get("tiles_meshed") if isinstance(heap, dict) else None
    return count if type(count) is int and count > 0 else 0


def ride_started(page, timeout=90.0, require_map=False):
    """Waits for the ride (the recorder has frames, the cover is gone)."""
    t0 = time.time()
    while time.time() - t0 < timeout:
        page.wait(1.0)
        try:
            cover = json.loads(page.eval("window.ocw && window.ocw.startCover ? window.ocw.startCover() : '{}'") or "{}")
        except (ValueError, TypeError):
            cover = {}
        if page.eval("!!(window.ocw && window.ocw.frames)") and cover.get("covered") is False:
            if not require_map or drawn_tiles(page):
                return page.eval("performance.now() / 1000")
    return None


def frames_now(page):
    """`window.ocw.frames()` renewed (it is renewed a second after asked)."""
    page.eval("window.ocw.frames()")
    page.wait(1.6)
    try:
        return json.loads(page.eval("window.ocw.frames()") or "{}")
    except ValueError:
        return {}


def one_run(make_page, url, a, run_dir, target_fps, graph=False):
    page = make_page(url)
    try:
        world = requests_map(url)
        start = ride_started(page, require_map=world)
        if start is None:
            return None, "the requested map never appeared" if world else "the ride did not start"
        if graph:
            page.eval("window.ocw.console('perf graph on')")
        page.wait(a.seconds)
        rec = frames_now(page)
        if world:
            tiles = drawn_tiles(page)
            if not tiles:
                return None, "no map tile drawn at the end of the run"
            rec.setdefault("meta", {})["tiles_meshed"] = tiles
        raf = json.loads(page.eval("JSON.stringify(window.__raf || [])") or "[]")
        report = None
        shot = None
        if graph:
            shot = os.path.join(run_dir, "graph.jpg")
            page.shot(shot)
            page.eval(HOOK)
            page.eval("window.ocw.console('perf report')")
            page.wait(2.0)
            try:
                report = json.loads(page.eval("JSON.stringify(window.__report || null)") or "null")
            except ValueError:
                report = None
        return {"rec": rec, "raf": raf, "start": start, "shot": shot, "report": report}, None
    finally:
        page.close()


def pictures(a, label, url, build, target_fps, make_page, index):
    """A short run with the graph on: its screenshot and the saved report."""
    pic_dir = os.path.join(a.out, f"{label}-{a.scene}-graph")
    os.makedirs(pic_dir, exist_ok=True)
    short = argparse.Namespace(**{**vars(a), "seconds": 25.0})
    res, why = one_run(lambda u: make_page(u, build), url, short, pic_dir, target_fps, graph=True)
    if not res:
        print(f"{label} graph: {why}")
        return False
    lines = []
    if res.get("shot"):
        lines.append(f"  - [{label}-{a.scene}-graph/graph.jpg]({label}-{a.scene}-graph/graph.jpg): the browser ({build}) with the performance graph on")
    if res.get("report"):
        rep = json.loads(res["report"]["text"])
        path = os.path.join(pic_dir, "report.json")
        with open(path, "w") as f:
            json.dump(rep, f, indent=1)
        with open(os.path.join(pic_dir, "frames.json"), "w") as f:
            json.dump(rep["frames"], f)
        try:
            pb.chart(os.path.join(pic_dir, "frames.json"), os.path.join(pic_dir, "report.png"),
                     f"Save performance report: {res['report']['name']} ({a.engine}, {build})", target_fps, rep)
            lines.append(f"  - [{label}-{a.scene}-graph/report.png]({label}-{a.scene}-graph/report.png): the saved performance report ({res['report']['name']}) as a chart")
        except Exception as e:  # noqa: BLE001
            print(f"no chart: {e}")
    elif res:
        print(f"{label}: the report was not downloaded")
    with open(index, "a") as f:
        f.write("".join(x + "\n" for x in lines))
    return True


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--machine", default=os.environ.get("OCW_MACHINE", "local"))
    p.add_argument("--builds", default="webgpu,webgl2")
    p.add_argument("--engine", choices=["chromium", "webkit"], default="chromium")
    p.add_argument("--runs", type=int, default=3)
    p.add_argument("--seconds", type=float, default=60.0, help="riding per run after the ride starts (20 s warm-up)")
    p.add_argument("--size", default="1280x720")
    p.add_argument("--gpu-times", action="store_true",
                   help="the GPU's time per pass too (11.4.2 *GPU pass times*; WebGPU, unrounded timestamps; WebGL 2 has none)")
    p.add_argument("--uncapped", action="store_true", help="no frame cap in Chromium (what the GPU has left)")
    p.add_argument("--query", default="route=hills&bots=4", help="the scene's page options (world= requires a drawn map)")
    p.add_argument("--scene", default="hills")
    p.add_argument("--dir", default=os.path.join(ROOT, "target/web"))
    p.add_argument("--out", default=os.path.join(ROOT, "test-output/perf", datetime.date.today().isoformat()))
    p.add_argument("--baselines", default=os.path.join(ROOT, "tests/perf-baselines"))
    p.add_argument("--write-baseline", metavar="REASON")
    p.add_argument("--chromium", default=None)
    p.add_argument("--no-pictures", action="store_true")
    p.add_argument("--software", action="store_true",
                   help="Chromium on SwiftShader (no GPU: only the relative rules count; pictures where the GPU's headless capture is broken)")
    p.add_argument("--only-pictures", action="store_true", help="no measured runs: the graph's picture and the report only")
    p.add_argument("--strict", action="store_true")
    p.add_argument("--busy-max", type=float, default=float(os.environ.get("OCW_PERF_BUSY", "1.0")),
                   help="cores in use above which the machine counts as busy (as make test-perf)")
    p.add_argument("--max-wait", type=float, default=float(os.environ.get("OCW_PERF_MAX_WAIT", "600")),
                   help="wait at most this long for a quiet machine (s, default 600), then run beside the other work (not measured)")
    p.add_argument("--no-wait", action="store_true", help="do not wait for a quiet machine (a busy run is marked, not measured)")
    p.add_argument("--python", default=None, help="WebKit: a Python with Playwright (default: make deps-webkit's venv)")
    a = p.parse_args(argv)
    # Chromium rounds timestamps to 0.1 ms without its developer features.
    more = (["--enable-webgpu-developer-features"] if a.gpu_times else []) + (
        ["--disable-gpu-vsync", "--disable-frame-rate-limit"] if a.uncapped else [])
    if more:
        os.environ["OCW_CHROMIUM_FLAGS"] = " ".join([os.environ.get("OCW_CHROMIUM_FLAGS", ""), *more]).strip()
    if a.engine == "webkit":
        try:
            import playwright  # noqa: F401
        except ImportError:
            py = a.python or os.path.join(VENV, "bin", "python")
            if not os.path.exists(py):
                print("test-web-perf: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
                return 2
            return subprocess.call([py, os.path.abspath(__file__), *(argv if argv is not None else sys.argv[1:])])
    tw = load("test_web", "test-web.py")
    tp = load("test_perf", "test-perf.py")
    ws = tw.web_serve()
    missing = ws.missing_build(a.dir, ["ocw_web_bg.wasm"])
    if missing:
        print(missing, file=sys.stderr)
        return 2
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    os.makedirs(a.out, exist_ok=True)
    index = os.path.join(a.out, "index.md")
    if not os.path.exists(index):
        with open(index, "w") as f:
            f.write("# Frame-rate tests (spec 11.4.2 S6 / S7 / S9)\n\n")
    pw_ctx = None
    if a.engine == "webkit":
        from playwright.sync_api import sync_playwright
        pw_ctx = sync_playwright().start()

    def make_page(url, gpu):
        if a.engine == "webkit":
            return WebKitPage(pw_ctx, url, a.size)
        import web_browser
        log = open(os.path.join(a.out, f"web-{a.engine}-{gpu}-browser.log"), "a")
        return ChromiumPage(tw, a.chromium or web_browser.find(), url, a.size, gpu, log, a.software)

    results = []
    builds = ["webgl2"] if a.engine == "webkit" else [b.strip() for b in a.builds.split(",")]
    for build in builds:
        opts, target_fps = BUILDS[build]
        label = f"web-{a.engine}-{build}"
        url = f"{root}?{a.query}&{opts}" + ("&gputimes=1" if a.gpu_times else "")
        runs = []
        raf_runs = []
        world = requests_map(url)
        for r in range(1, 0 if a.only_pictures else a.runs + 1):
            # A quiet machine first, as make test-perf (11.4.2 *Baselines and
            # comparison*): a build beside the browser is in its numbers.
            quiet = (tp.others_running() is None) if a.no_wait else tp.wait_quiet(a.busy_max, a.max_wait)
            run_dir = os.path.join(a.out, f"{label}-{a.scene}-r{r}")
            os.makedirs(run_dir, exist_ok=True)
            res, why = one_run(lambda u: make_page(u, build), url, a, run_dir, target_fps)
            if not res or not res["rec"].get("summary"):
                print(f"{label} run {r}: {why or 'no record from window.ocw.frames()'}")
                continue
            rec = res["rec"]
            rec.setdefault("meta", {}).update({"machine": a.machine, "scene": a.scene, "engine": a.engine, "build": build,
                                              "busy": not quiet})
            raf = raf_summary(res["raf"], 20.0, target_fps, res["start"])
            rec["page_raf"] = raf
            with open(os.path.join(run_dir, "perf.json"), "w") as f:
                json.dump(rec, f, indent=1)
            with open(os.path.join(run_dir, "raf.json"), "w") as f:
                json.dump({"start_s": res["start"], "frames": res["raf"]}, f)
            s = rec["summary"]
            print(f"{label} run {r}: app p50 {s['p50_ms']:.1f} ms, p99 {s['p99_ms']:.1f} ms, 1 % low {s['low1_fps']:.0f} fps, "
                  f"{s['hitches_per_min']:.1f} hitches/min, {rec.get('verdict')}; page rAF p50 {raf.get('p50_ms', 0):.1f} ms, "
                  f"p99 {raf.get('p99_ms', 0):.1f} ms{' (busy: not measured)' if not quiet else ''}")
            rec["meta"]["capped"] = not a.uncapped
            gpu = pb.gpu_text(pb.gpu_medians([rec])) if a.gpu_times else ""
            if gpu:
                print(f"  {gpu}")
            runs.append(rec)
            if raf:
                raf_runs.append(raf)
        if not world and not runs and not a.only_pictures:
            results.append((label, "NO RUN"))
            with open(index, "a") as f:
                f.write(f"- {a.machine} {label} {a.scene}: no run finished\n")
            continue
        # Losing one of the requested rides would bias the median. Check
        # the graph run too, before publishing a verdict or a baseline.
        failed = None
        if world and not a.only_pictures and (not runs or len(runs) != a.runs):
            failed = f"only {len(runs)} of {a.runs} runs finished"
        elif a.only_pictures or not a.no_pictures:
            if not pictures(a, label, url, build, target_fps, make_page, index):
                failed = "the graph ride did not start or lost its map"
        if world and failed:
            results.append((label, "INCOMPLETE MAP RUN"))
            with open(index, "a") as f:
                f.write(f"- {a.machine} {label} {a.scene}: INCOMPLETE MAP RUN ({failed})\n")
            continue
        if not runs:
            results.append((label, "PICTURES"))
            continue
        app = runs[0]["meta"].get("app", build)
        bpath = os.path.join(a.baselines, pb.baseline_name(a.machine, f"{a.engine}-{app}", runs[0]["meta"].get("preset", ""), a.scene, a.size, uncapped=a.uncapped))
        base = pb.load(bpath) if os.path.exists(bpath) else None
        result = pb.evaluate(runs, base, beside_work=a.gpu_times)
        result.update(pb.result_meta(a.machine, f"{a.engine}-{app}", a.scene, runs, "web"))
        raf_med = {k: statistics.median([r[k] for r in raf_runs if k in r]) for k in ("p50_ms", "p99_ms", "low1_fps", "hitches_per_min") if raf_runs}
        result["page_raf"] = raf_med
        text = pb.report_text(a.machine, f"{label} {a.scene}", runs, result, base)
        if raf_med:
            text += (f"\n  page rAF (median of {len(raf_runs)}): p50 {raf_med['p50_ms']:.1f} ms, p99 {raf_med['p99_ms']:.1f} ms, "
                     f"1 % low {raf_med['low1_fps']:.0f} fps, {raf_med['hitches_per_min']:.1f} hitches/min")
        print(text)
        with open(os.path.join(a.out, f"{label}-{a.scene}.txt"), "w") as f:
            f.write(text + "\n")
        with open(os.path.join(a.out, f"{label}-{a.scene}.json"), "w") as f:
            json.dump(result, f, indent=1)
        with open(index, "a") as f:
            f.write(pb.index_line(a.machine, f"{label} {a.scene}", runs, result) + f" – [{label}-{a.scene}.txt]({label}-{a.scene}.txt)\n")
        if a.write_baseline:
            measured = [r for r in runs if not r["meta"].get("busy")]
            if measured:
                b = pb.make_baseline(measured, a.machine, a.scene, a.write_baseline)
                os.makedirs(a.baselines, exist_ok=True)
                with open(bpath, "w") as f:
                    json.dump(b, f, indent=1, sort_keys=True)
                    f.write("\n")
                print(f"baseline written: {os.path.relpath(bpath, ROOT)} ({len(measured)} runs)")
            else:
                print(f"{label}: every run was on a busy machine – no baseline written")
        results.append((label, result["status"]))
    httpd.shutdown()
    if pw_ctx:
        pw_ctx.stop()
    print("; ".join(f"{n}: {s}" for n, s in results))
    if any(s == "INCOMPLETE MAP RUN" for _, s in results):
        return 1
    return 1 if a.strict and any(s in ("FAIL", "REGRESSION") for _, s in results) else 0


if __name__ == "__main__":
    sys.exit(main())
