#!/usr/bin/env python3
"""The start and the first ride of the browser app on a slow device, as
numbers (spec 14I *The start on a standalone headset*, 11.4.2): the VR page
in headless Chromium with the emulated Quest 3 present, the page thread
slowed down.

    scripts/measure-web-start.py --label before [--dir target/web-preview-xr]
        [--query 'world=…/root.json%2332N&free=1&quality=low'] [--slow 4]
        [--kbps 20000 --latency 30] [--ride 30] [--cpu-profile 15]
        [--software] [--shot-at 4] [--no-headset] [--out DIR]

It rides flat (Enter VR is never pressed) and prints one JSON line, also
in OUT/LABEL.json: when the world was asked for, there, ridden, when the
start cover went and the headset view was ready; the page's longest gaps
between two animation frames (`gaps`: [at, seconds]; `ride_gaps` those
after the cover: --ride 70 with `&power=1000` crosses a tile border); the pipelines and
their time; the last `prof` lines of the ride (time per part, draw calls,
entities). OUT/LABEL.log is the console, OUT/LABEL.jpg the picture at the
end (OUT/LABEL-start.jpg --shot-at seconds after the cover went, the rider
still at the start: the same place in two runs), OUT/LABEL-cpu.txt the functions by time with --cpu-profile (a build
with names: WEB_KEEP_NAMES=1).

--software draws on the CPU (SwiftShader): machines without a graphics
card, where the GPU's own time says nothing but the page thread's does.
Times compare only between runs with the same options on the same machine.
"""

import argparse
import importlib.util
import json
import os
import re
import sys
import tempfile
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import web_browser  # noqa: E402

# Every gap between two animation frames of the page over 0.15 s.
GAPS = """(() => { let last = performance.now(); window.ocwGaps = [];
  const raf = window.requestAnimationFrame.bind(window);
  const tick = () => { const t = performance.now();
    if (t - last > 150) window.ocwGaps.push([Math.round(last) / 1000, Math.round(t - last) / 1000]);
    last = t; raf(tick); }; raf(tick); })();"""

# The page's own list of its requests: start, first byte, end (s), bytes, file.
REQUESTS = """JSON.stringify(performance.getEntriesByType("resource").map(e =>
  [e.startTime / 1000, e.responseStart / 1000, e.responseEnd / 1000, e.encodedBodySize, e.name.split("/").pop()]))"""

# The Quest's browser says what it is: the app decides by it (14I).
QUEST3 = ("Mozilla/5.0 (X11; Linux x86_64; Quest 3) AppleWebKit/537.36 (KHTML, like Gecko) "
          "OculusBrowser/35.0 Chrome/128.0 VR Safari/537.36")

# What the summary's times are: the first console line that has the text.
MARKS = {
    "module": "module started",
    "blocks": "grid zone",
    "tiles_asked": "first tiles asked for",
    "tiles_here": "first tiles here",
    "joined": "joined the",
    "cover_off": "start cover off",
    "headset_ready": "the headset view is prepared after",
}
PIPELINE = re.compile(r"pipeline \d+ ok in (\d+) ms")


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def summary(lines, gaps):
    """The numbers from the console `lines` ((s, text)) and the `gaps`."""
    times = {}
    for t, text in lines:
        for key, what in MARKS.items():
            if key not in times and what in text:
                times[key] = round(t, 1)
    compiles = [(t, int(m.group(1))) for t, text in lines for m in [PIPELINE.search(text)] if m]
    off = times.get("cover_off")
    prof = {}
    for t, text in lines:
        for kind in ("prof flat view", "prof cpu", "prof gl per", "prof visible"):
            if kind in text:
                prof[kind] = text[text.index("prof"):]
    return {
        "times": times,
        "longest_gap_s": max((g[1] for g in gaps), default=0),
        "gaps_over_1s": len([g for g in gaps if g[1] > 1]),
        "gaps": sorted(gaps, key=lambda g: -g[1])[:12],
        "ride_gaps": sorted((g for g in gaps if off is not None and g[0] > off), key=lambda g: -g[1])[:12],
        "pipelines": len(compiles),
        "pipelines_s": round(sum(ms for _, ms in compiles) / 1000, 1),
        "pipelines_after_cover": len([1 for t, _ in compiles if off is not None and t > off]),
        "empty_meshes": len([1 for _, text in lines if "contains no vertices" in text]),
        "last_prof": prof,
    }


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web-preview-xr")
    p.add_argument("--query", default="world=https://ocw-files.newk.it/worlds/grid/bf-north-20261220-p13/root.json"
                                      "%2332N&free=1&quality=low")
    p.add_argument("--label", default="run")
    p.add_argument("--out", default="test-output/web-start")
    p.add_argument("--size", default="1280x720")
    p.add_argument("--slow", type=float, default=4.0, help="the page thread this many times slower")
    p.add_argument("--kbps", type=float, default=0.0, help="downloads limited to this many kbit/s")
    p.add_argument("--latency", type=float, default=30.0, help="with --kbps: ms per request")
    p.add_argument("--ride", type=float, default=25.0, help="seconds of riding after the start cover went")
    p.add_argument("--limit", type=float, default=300.0, help="end the run after this many seconds")
    p.add_argument("--cpu-profile", type=float, default=0.0, metavar="S",
                   help="the page's CPU profile over the last S seconds of the ride")
    p.add_argument("--start-profile", action="store_true",
                   help="the page's CPU profile of the start instead (until the cover goes)")
    p.add_argument("--shot-at", type=float, default=0.0, metavar="S",
                   help="a picture this long after the start cover went (0: none)")
    p.add_argument("--no-headset", action="store_true",
                   help="the same page on a computer: no headset is there")
    p.add_argument("--software", action="store_true", help="draw on the CPU (no graphics card)")
    p.add_argument("--commands", default="view 1 auto off;weather.transition instant;weather clear;time 2026-06-21 12:00;time pause",
                   help="console commands once the app runs and again in the ride, separated by ;")
    a = p.parse_args()
    tw, xr = load("test_web", "test-web.py"), load("test_web_xr", "test-web-xr.py")
    import subprocess
    iwer = subprocess.run([os.path.join(HERE, "fetch-iwer.sh")], check=True, capture_output=True,
                          text=True).stdout.strip().splitlines()[-1]
    os.makedirs(a.out, exist_ok=True)
    base = os.path.join(a.out, a.label)
    httpd = tw.web_serve().server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{httpd.server_address[1]}/?xr=1&{a.query}&name=Ada%20Rider"
    w, h = (int(v) for v in a.size.split("x"))
    profile = tempfile.mkdtemp(prefix="ocw-chromium-")
    flags = tw.chromium_flags(profile, w, h, gpu="webgl2", software=a.software)
    lines, gaps = [], []
    with open(base + "-browser.log", "w") as log:
        proc, cdp = tw.start_browser(web_browser.find(), flags, log)
        cdp.strict = False
        # A frame of a slowed page takes longer than the usual answer time.
        call = cdp.call
        cdp.call = lambda *args, **kw: call(*args, **{"timeout": 240, **kw})
        try:
            page = next(t for t in cdp.call("Target.getTargets", session=False)["targetInfos"]
                        if t["type"] == "page")
            cdp.session = cdp.call("Target.attachToTarget", {"targetId": page["targetId"], "flatten": True},
                                   session=False)["sessionId"]
            for m in ("Runtime.enable", "Page.enable", "Network.enable"):
                cdp.call(m)
            cdp.call("Emulation.setDeviceMetricsOverride",
                     {"width": w, "height": h, "deviceScaleFactor": 1, "mobile": False})
            if not a.no_headset:
                cdp.call("Emulation.setUserAgentOverride", {"userAgent": QUEST3})
            if a.kbps > 0:
                cdp.call("Network.emulateNetworkConditions",
                         {"offline": False, "latency": a.latency, "downloadThroughput": a.kbps * 125,
                          "uploadThroughput": a.kbps * 125})
            cdp.call("Emulation.setCPUThrottlingRate", {"rate": a.slow})
            for source in [GAPS] if a.no_headset else [GAPS, xr.emulator_script(iwer, 1.45, "metaQuest3")]:
                cdp.call("Page.addScriptToEvaluateOnNewDocument", {"source": source})
            def start_profile():
                cdp.call("Profiler.enable")
                cdp.call("Profiler.setSamplingInterval", {"interval": 1000})
                cdp.call("Profiler.start")

            seen = len(cdp.events)
            if a.start_profile:
                start_profile()
            cdp.call("Page.navigate", {"url": url})
            t0, told, off, profiling = time.time(), 0, None, a.start_profile
            shot = a.shot_at <= 0
            while True:
                cdp.pump(0.2)
                now = time.time() - t0
                for e in cdp.events[seen:]:
                    if e["method"] == "Runtime.consoleAPICalled":
                        text = tw.console_text(e)
                        # The page's own time: a line of a long frame comes late.
                        at = e["params"].get("timestamp", (t0 + now) * 1000) / 1000 - t0
                        lines.append((at, text))
                        if off is None and MARKS["cover_off"] in text:
                            off = at
                seen = len(cdp.events)
                # Once the app runs (the view), and again in the ride (the
                # time and the weather are the ride's).
                marks = ("module started", MARKS["joined"])
                if told < len(marks) and any(marks[told] in t for _, t in lines):
                    told += 1
                    for c in filter(None, (c.strip() for c in a.commands.split(";"))):
                        cdp.send("Runtime.evaluate",
                                 {"expression": f"window.ocw && window.ocw.console({json.dumps(c)})"})
                if not shot and off is not None and now - off >= a.shot_at:
                    shot = True
                    cdp.screenshot(base + "-start.jpg", {"format": "jpeg", "quality": 90})
                if a.cpu_profile and off is not None and not profiling and now - off >= a.ride - a.cpu_profile:
                    profiling = True
                    start_profile()
                if (off is not None and (a.start_profile or now - off >= a.ride)) or now >= a.limit:
                    break
            if profiling:
                prof = cdp.call("Profiler.stop")["profile"]
                with open(base + ".cpuprofile", "w") as f:
                    json.dump(prof, f)
                with open(base + "-cpu.txt", "w") as f:
                    f.write(load("web_lean_grid", "web-lean-grid.py").cpu_top(prof))
            gaps = json.loads(cdp.eval("JSON.stringify(window.ocwGaps || [])") or "[]")
            requests = json.loads(cdp.eval(REQUESTS) or "[]")
            cdp.screenshot(base + ".jpg", {"format": "jpeg", "quality": 90})
        finally:
            try:
                cdp.send("Browser.close", session=False)
                proc.wait(timeout=10)
            except Exception:  # noqa: BLE001
                proc.kill()
            httpd.shutdown()
            import shutil
            shutil.rmtree(profile, ignore_errors=True)
    with open(base + ".log", "w") as f:
        f.writelines(f"{t:8.2f} {text}\n" for t, text in lines)
    with open(base + "-requests.json", "w") as f:
        json.dump(requests, f)
    s = {"label": a.label, "slow": a.slow, "kbps": a.kbps, "software": a.software, **summary(lines, gaps)}
    with open(base + ".json", "w") as f:
        json.dump(s, f, indent=1)
    print(json.dumps(s))


if __name__ == "__main__":
    main()
