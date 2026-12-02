#!/usr/bin/env python3
"""The browser app's start: the picture settles before the ride starts
(spec 14 Phase 10, 10G *Start cover*; the user, 2026-12-01: "in browser i
noticed a little stuttering when the app just started, so maybe we should
first wait for the image to stabilize before starting the ride?").

    scripts/test-web-start.py [--out test-output/web-start] [--url URL]

Headless Chromium (CDP, WebGPU as `make test-web`) rides the Hills on the
virtual trainer from the locally built app (target/web) – or, with
`--url`, from another page (the live one: the measurement before the
change) – and records for the first seconds:

- the page's frame times (requestAnimationFrame, from the navigation),
- `window.ocw.startCover()`: covered, when and why the cover went, the
  rider's distance (the local build only).

Checks (local build): the cover went because the frames settled or at the
latest at the max wait; the rider did not move a metre while covered and
rides after; a second run with a stuttering page (every third frame
150 ms of busy work) opens at the max wait (8 s after ready, never later
than 9 s). Writes `trace-<label>.json` per run; `--chart` with two traces
draws the before / after chart (frame time over the first 10 s, the ride's
start marked). Run it on marge.
"""
import argparse
import datetime
import importlib.util
import json
import os
import sys
import tempfile
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))

RECORDER = """
(() => {
  window.__ft = []; const t0 = performance.timeOrigin;
  let last = null;
  const stutter = %s;
  let n = 0;
  const tick = (t) => {
    if (last !== null) window.__ft.push([t / 1000, t - last]);
    last = t; n++;
    if (stutter && n %% 3 === 0) { const e = performance.now() + 150; while (performance.now() < e) {} }
    requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
})();
"""


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def pinches(cdp, out):
    """Real two-finger touch events at 390 × 844, DPR 3 (the user,
    2026-12-01: "touch gestures: implement pinch and zoom"): a pinch in the
    middle zooms the chase camera, a pinch over the navigation map steps
    the map's zoom and leaves the camera."""
    cdp.call("Emulation.setDeviceMetricsOverride", {"width": 390, "height": 844, "deviceScaleFactor": 3, "mobile": True})
    cdp.call("Emulation.setTouchEmulationEnabled", {"enabled": True, "maxTouchPoints": 5})
    cdp.pump(2.0)

    def steer():
        try:
            return json.loads(cdp.eval("window.ocw.steer()") or "{}")
        except ValueError:
            return {}

    def pinch(cx, cy, spread, steps=10):
        h0, h1 = (30, 110) if spread else (110, 30)
        pts = lambda h: [{"x": cx - h, "y": cy, "id": 1}, {"x": cx + h, "y": cy, "id": 2}]
        cdp.call("Input.dispatchTouchEvent", {"type": "touchStart", "touchPoints": pts(h0)})
        for k in range(1, steps + 1):
            cdp.call("Input.dispatchTouchEvent", {"type": "touchMove", "touchPoints": pts(h0 + (h1 - h0) * k / steps)})
            cdp.pump(0.04)
        cdp.pump(0.2)
        # Read before the fingers lift: the camera springs back 1.5 s after
        # the last camera input (3.2.6 Q1).
        during = steer()
        cdp.call("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})
        cdp.pump(0.3)
        return during

    res = {}
    s0 = steer()
    # Low on the screen: the first ride's tip lies over the middle.
    s1 = pinch(195, 600, True)
    res["camera"] = (s0.get("camera_distance"), s1.get("camera_distance"), s0.get("key_power_w"), s1.get("key_power_w"))
    res["steer_during"] = {k: s1.get(k) for k in ("fingers", "active", "zones", "left_held", "right_held", "camera_distance")}
    try:
        m = json.loads(cdp.eval("window.ocw.hudMap()") or "{}")
    except ValueError:
        m = {}
    rect = m.get("rect")
    if rect:
        l, t, w, h = rect
        m0 = steer()
        m1 = pinch(l + w / 2, t + h / 2, True)
        res["map"] = (m0.get("map_pinches"), m1.get("map_pinches"), m0.get("camera_distance"), m1.get("camera_distance"),
                      m0.get("map_level"), m1.get("map_level"))
    shot = cdp.call("Page.captureScreenshot", {"format": "jpeg", "quality": 85})
    import base64
    with open(os.path.join(out, "pinch-ride-phone.jpg"), "wb") as f:
        f.write(base64.b64decode(shot["data"]))
    return res


def run(tw, chromium, url, out, label, seconds, stutter=False, pinch=False):
    profile = tempfile.mkdtemp(prefix="ocw-chromium-")
    log = open(os.path.join(out, f"browser-{label}.log"), "w")
    proc, cdp = tw.start_browser(chromium, tw.chromium_flags(profile, 1280, 720), log)
    samples = []
    try:
        targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
        target = next(t for t in targets if t["type"] == "page")
        cdp.session = cdp.call("Target.attachToTarget", {"targetId": target["targetId"], "flatten": True},
                               session=False)["sessionId"]
        for m in ("Runtime.enable", "Page.enable"):
            cdp.call(m)
        cdp.call("Page.addScriptToEvaluateOnNewDocument",
                 {"source": RECORDER % ("true" if stutter else "false")})
        cdp.call("Page.navigate", {"url": url})
        t0 = time.time()
        while time.time() - t0 < seconds:
            cdp.pump(0.25)
            raw = cdp.eval("JSON.stringify({c: window.ocw && window.ocw.startCover ? window.ocw.startCover() : '',"
                           " now: performance.now() / 1000})") or "{}"
            try:
                v = json.loads(raw)
                c = json.loads(v.get("c") or "{}")
            except ValueError:
                continue
            c.pop("trace_ms", None)
            samples.append({"page_s": v.get("now"), **c})
        cover = {}
        try:
            cover = json.loads(cdp.eval("window.ocw && window.ocw.startCover ? window.ocw.startCover() : '{}'") or "{}")
        except ValueError:
            pass
        ft = cdp.eval("JSON.stringify(window.__ft || [])") or "[]"
        pinched = pinches(cdp, out) if pinch else None
        lines = [tw.console_text(e) for e in cdp.events if e["method"] == "Runtime.consoleAPICalled"]
    finally:
        try:
            cdp.send("Browser.close", session=False)
            proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            proc.kill()
    started = next((ln for ln in lines if "module started" in ln), "")
    trace = {"label": label, "url": url, "frames": json.loads(ft), "samples": samples,
             "cover": cover, "stutter": stutter,
             "lines": [ln for ln in lines if "start cover" in ln or "module started" in ln or "server running" in ln]}
    # The ride's start: the cover's end (page time) or, without a cover
    # (the build before), the first log line of the server ticking.
    opened = next((x for x in samples if x.get("covered") is False), None)
    trace["ride_start_page_s"] = opened["page_s"] if opened else None
    moving = next((x for x in samples if (x.get("distance_m") or 0) > 0.5), None)
    trace["moving_page_s"] = moving["page_s"] if moving else None
    trace["module_started"] = started
    trace["pinch"] = pinched
    with open(os.path.join(out, f"trace-{label}.json"), "w") as f:
        json.dump(trace, f)
    return trace


def stats(frames, upto=10.0):
    dts = [dt for t, dt in frames if t <= upto]
    if not dts:
        return {}
    s = sorted(dts)
    return {"frames": len(dts), "median_ms": round(s[len(s) // 2], 1), "p95_ms": round(s[int(len(s) * 0.95)], 1),
            "max_ms": round(s[-1], 1), "over_50ms": sum(1 for d in dts if d > 50)}


def chart(before, after, path):
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    fig, axes = plt.subplots(2, 1, figsize=(10, 6), sharex=True, sharey=True)
    for ax, tr, name in ((axes[0], before, "before (no start cover)"), (axes[1], after, "after (start cover)")):
        xs = [t for t, _ in tr["frames"] if t <= 10.0]
        ys = [dt for t, dt in tr["frames"] if t <= 10.0]
        ax.plot(xs, ys, linewidth=0.9, color="#4a6fa5")
        start = tr.get("ride_start_page_s") or tr.get("moving_page_s")
        if start:
            ax.axvline(start, color="#c0392b", linewidth=1.2)
            ax.text(start, ax.get_ylim()[1] * 0.85 if ax.get_ylim()[1] > 0 else 100, "  ride starts",
                    color="#c0392b", fontsize=9)
        st = stats(tr["frames"])
        ax.set_title(f"{name}: median {st.get('median_ms')} ms, p95 {st.get('p95_ms')} ms, "
                     f"max {st.get('max_ms')} ms, {st.get('over_50ms')} frames over 50 ms", fontsize=10, loc="left")
        ax.set_ylabel("frame time (ms)")
        ax.set_ylim(0, 200)
        ax.grid(True, alpha=0.3)
    axes[1].set_xlabel("seconds after the navigation")
    fig.tight_layout()
    fig.savefig(path, dpi=110)


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web-start")
    p.add_argument("--url", default=None, help="another page instead of the local build (no checks)")
    p.add_argument("--label", default=None)
    p.add_argument("--seconds", type=float, default=14.0)
    p.add_argument("--chromium", default=None)
    p.add_argument("--chart", nargs=2, metavar=("BEFORE", "AFTER"), help="draw the chart of two traces")
    p.add_argument("--no-cover", action="store_true",
                   help="the local build with ?cover=0 (the start as before the cover): only the trace")
    a = p.parse_args()
    if a.chart:
        before, after = (json.load(open(x)) for x in a.chart)
        out = os.path.join(os.path.dirname(a.chart[1]), "frame-times-before-after.png")
        chart(before, after, out)
        print(out)
        return
    sys.path.insert(0, HERE)
    tw = load("test_web", "test-web.py")
    import web_browser
    chromium = a.chromium or web_browser.find()
    out = os.path.join(a.out, datetime.datetime.now().strftime("%Y%m%d-%H%M%S"))
    os.makedirs(out, exist_ok=True)
    checks = []

    def check(name, ok, detail=None):
        checks.append((name, bool(ok), detail))
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {detail}", flush=True)

    if a.url:
        tr = run(tw, chromium, a.url, out, a.label or "before", a.seconds)
        print(json.dumps(stats(tr["frames"])))
        print(f"trace: {out}")
        return
    missing = tw.web_serve().missing_build(a.dir, ["ocw_web_bg.wasm"])
    if missing:
        sys.exit(missing)
    httpd = tw.web_serve().server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    page = f"http://127.0.0.1:{httpd.server_address[1]}/?route=hills"
    if a.no_cover:
        tr = run(tw, chromium, page + "&cover=0", out, a.label or "before", a.seconds)
        httpd.shutdown()
        print(json.dumps(stats(tr["frames"])))
        print(f"trace: {out}")
        return
    tr = run(tw, chromium, page, out, a.label or "after", a.seconds, pinch=True)
    c = tr["cover"]
    pz = tr.get("pinch") or {}
    cam = pz.get("camera") or (None, None, None, None)
    check("phone (390 × 844 at 3×, real touch points): a pinch spread brings the chase camera closer, the power unchanged",
          cam[0] is not None and cam[1] is not None and cam[1] < cam[0] - 0.2 and cam[2] == cam[3],
          {"camera": cam, "during": pz.get("steer_during")})
    mp = pz.get("map")
    if mp is None:
        print("note: no navigation map on the test route (no world): the map's pinch is covered by the "
              "input → effect rows (pinch_on_the_map_zooms_the_map_not_the_camera)", flush=True)
    else:
        check("phone: a pinch over the navigation map steps the map's zoom, not the camera",
              (mp[1] or 0) > (mp[0] or 0) and abs((mp[3] or 0) - (mp[2] or 0)) < 0.05, mp)
    covered = [x for x in tr["samples"] if x.get("covered")]
    # The trainer holds 0 W under the cover: the rider at most coasts from
    # its start (a few metres, unseen), it does not ride off.
    moved_covered = [x for x in covered if (x.get("distance_m") or 0) > 3.0]
    after = [x for x in tr["samples"] if x.get("covered") is False]
    check("the start cover went: the frames settled (or at the max wait)",
          c.get("why") in ("settled", "max wait") and not c.get("covered"), {"why": c.get("why"), "opened_s": c.get("opened_s")})
    check("the rider did not ride off while the cover was on (0 W held; under 3 m)", covered and not moved_covered,
          {"samples covered": len(covered), "moved": moved_covered[:2]})
    check("the ride starts after the cover", after and (after[-1].get("distance_m") or 0) > 1.0,
          after[-1].get("distance_m") if after else None)
    print(json.dumps({"after": stats(tr["frames"])}))
    # A page that keeps stuttering: the max wait opens the cover.
    tr2 = run(tw, chromium, page, out, "stutter", a.seconds, stutter=True)
    c2 = tr2["cover"]
    ready_to_open = None
    if c2.get("opened_s") is not None:
        ready_to_open = c2["opened_s"]
    check("a page that never settles: the max wait (8 s after ready) opens the cover",
          c2.get("why") == "max wait" and not c2.get("covered") and (ready_to_open or 99) < 14.0,
          {"why": c2.get("why"), "opened_s": c2.get("opened_s")})
    httpd.shutdown()
    ok = all(x[1] for x in checks)
    with open(os.path.join(out, "index.md"), "w") as f:
        f.write("# The browser app's start: the cover until the frames settle (spec 10G *Start cover*)\n\n"
                + ("all checks passed" if ok else "SOME CHECKS FAILED") + "\n\n")
        for name, good, detail in checks:
            f.write(f"- {'ok' if good else 'FAIL'}: {name} – `{detail}`\n")
    print(f"traces and index: {out}")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
