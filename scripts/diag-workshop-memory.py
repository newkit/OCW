#!/usr/bin/env python3
"""The workshop app's memory on a phone (spec 14 Phase 4, 4Q *The phone's
memory*): the dressing-room path in headless WebKit as an iPhone (430 x 932
CSS px at 3, touch, a Firefox-iOS user agent, the WebGL 2 build) and, for
the pictures, in Chromium as a desktop (1280 x 800, WebGPU).

    scripts/diag-workshop-memory.py --out DIR [--devices iphone,desktop]
        [--signin] [--hold 20] [--check] [--dir target/web-workshop]

Each session opens the workshop (a made-up rider with its own bike, body
and colours per device), the dressing room (`workshop mirror`), holds
there and opens a picker (the jersey); it samples the wasm memory and the
GPU memory the renderer allocated (`window.ocw.wasmMemory()`,
`window.ocw.gpuAllocated()`: textures, buffers, the peak) and counts the
lost-lights warnings of the WebGL 2 clusters. Pictures (one per file),
samples.json and the console logs go to DIR.

`--check` (`make test-workshop-phone-memory`): exits 1 unless the iPhone
session stays within the budget – GPU peak <= 60 MB, wasm memory <= 150 MB
(MB = 2^20 bytes) – with no cluster warning, and the still workshop's
lower half stays steady over consecutive frames (the user's iPhone,
2026-12-19: dark blocks flickered over the floor when the scene's camera
kept Bevy's light clusters on WebGL 2; `--frames N` pictures, 0: no
check).

Needs Playwright (`make deps-webkit` makes its venv) with its WebKit (a
Debian machine: marge; Fedora's WebKit does not start) and, for the
desktop, the pinned Chromium (scripts/web_browser.py). Run it with the
venv's Python, or plain: then it starts the venv's Python once – and exits
with an error, never starting itself again, when Playwright cannot be
imported there either (an older copy looped and filled leela's memory).
"""
import argparse
import datetime
import importlib.util
import json
import os
import subprocess
import sys
import threading
import time
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
REEXEC = "OCW_DIAG_WORKSHOP_MEMORY_REEXEC"
FXIOS_UA = ("Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 "
            "(KHTML, like Gecko) FxiOS/145.0 Mobile/15E148 Safari/605.1.15")
MB = 1 << 20
# The steadiness check: the still workshop's lower half in a grid of
# cells; a cell whose mean brightness changes by more than this share
# from one picture to the next flickers.
FLICKER_GRID = 12
FLICKER_SHARE = 0.3
# The phone budget (spec 4Q *The phone's memory*).
GPU_MAX_MB = 60
WASM_MAX_MB = 150
CLUSTER_WARNINGS = ("Clusterable object index lists are full", "lights dropped")
# The devices: the browser engine, the page's window and the made-up rider
# (CLAUDE.md: vary the riders between pictures).
DEVICES = {
    "iphone": {
        "engine": "webkit", "viewport": (430, 932), "scale": 3, "mobile": True, "ua": FXIOS_UA,
        "rider": "Ines Climber", "bike": "road", "kit": "stripes", "paint": "#C62828", "jersey": "#00838F",
    },
    "desktop": {
        "engine": "chromium", "viewport": (1280, 800), "scale": 1, "mobile": False, "ua": None,
        "rider": "Jo Domestique", "bike": "gravel", "kit": "gradient", "paint": "#283593", "jersey": "#F9A825",
    },
}
SAMPLE_JS = """() => {
  const o = window.ocw || {};
  const j = (f) => { try { return f ? JSON.parse(f()) : null; } catch (e) { return String(e); } };
  const c = document.querySelector('canvas');
  return JSON.stringify({
    wasm: o.wasmMemory ? o.wasmMemory() : null,
    gpu: j(o.gpuAllocated), top: j(o.gpuTextures),
    canvas: c ? [c.width, c.height] : null,
    pixel_ratio: window.ocwPixelRatio || null,
  });
}"""


def playwright_importable():
    try:
        import playwright  # noqa: F401
        return True
    except ImportError:
        return False


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def start_issuer(log):
    p = subprocess.Popen(["cargo", "run", "-q", "-p", "ocw-test-issuer", "--example", "serve"], stdin=subprocess.PIPE,
                         stdout=subprocess.PIPE, stderr=log, text=True, cwd=ROOT, env=dict(os.environ, OCW_AUDIO="off"))
    line = p.stdout.readline().strip()
    if not line.startswith("http"):
        raise RuntimeError(f"issuer: {line!r}")
    return p, line


def png_gray(data):
    """(width, height, rows of brightness 0..255) of an 8-bit RGB / RGBA
    PNG, non-interlaced (Playwright's screenshots; no PIL needed)."""
    import struct
    import zlib
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "not a PNG"
    pos, idat, w = 8, b"", 0
    while pos < len(data):
        n, kind = struct.unpack(">I4s", data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + n]
        if kind == b"IHDR":
            w, h, depth, ctype = struct.unpack(">IIBB", body[:10])
            assert depth == 8 and ctype in (2, 6), f"PNG depth {depth} type {ctype}"
            bpp = 3 if ctype == 2 else 4
        elif kind == b"IDAT":
            idat += body
        pos += 12 + n
    raw = zlib.decompress(idat)
    stride = w * bpp
    prev = bytearray(stride)
    rows = []
    for y in range(h):
        f = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        if f == 1:
            for i in range(bpp, stride):
                line[i] = (line[i] + line[i - bpp]) & 255
        elif f == 2:
            for i in range(stride):
                line[i] = (line[i] + prev[i]) & 255
        elif f == 3:
            for i in range(stride):
                left = line[i - bpp] if i >= bpp else 0
                line[i] = (line[i] + ((left + prev[i]) >> 1)) & 255
        elif f == 4:
            for i in range(stride):
                a = line[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[i] = (line[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        rows.append([(line[i] * 3 + line[i + 1] * 6 + line[i + 2]) // 10 for i in range(0, stride, bpp)])
        prev = line
    return w, h, rows


def cell_means(w, h, rows, grid=FLICKER_GRID):
    """Mean brightness of each cell of a grid × grid split."""
    out = []
    for cy in range(grid):
        for cx in range(grid):
            y0, y1 = cy * h // grid, (cy + 1) * h // grid
            x0, x1 = cx * w // grid, (cx + 1) * w // grid
            tot = sum(sum(r[x0:x1]) for r in rows[y0:y1])
            out.append(tot / max(1, (y1 - y0) * (x1 - x0)))
    return out


def flicker(frames, share=FLICKER_SHARE):
    """(flickering changes, worst share) over consecutive pictures' cell
    means: a change counts when a cell's brightness moves by more than
    `share` of the brighter of the two (cells darker than 24 are left
    out: black stays black)."""
    count, worst = 0, 0.0
    for a, b in zip(frames, frames[1:]):
        for x, y in zip(a, b):
            top = max(x, y)
            if top < 24:
                continue
            d = abs(x - y) / top
            worst = max(worst, d)
            count += d > share
    return count, worst


def verdict(samples, lines, steady=None):
    """(ok, text) of the phone budget for one session's samples and log."""
    gpu_peak = max((((s.get("gpu") or {}).get("peak") or 0) if isinstance(s.get("gpu"), dict) else 0)
                   for s in samples) if samples else 0
    gpu_now = max((((s.get("gpu") or {}).get("total") or 0) if isinstance(s.get("gpu"), dict) else 0)
                  for s in samples) if samples else 0
    wasm = max((s.get("wasm") or 0) for s in samples) if samples else 0
    warns = sum(any(w in l for w in CLUSTER_WARNINGS) for l in lines)
    problems = []
    if not samples or not wasm or not gpu_peak:
        problems.append("no memory numbers (window.ocw.wasmMemory / gpuAllocated missing?)")
    if max(gpu_peak, gpu_now) > GPU_MAX_MB * MB:
        problems.append(f"GPU peak {max(gpu_peak, gpu_now) / MB:.1f} MB > {GPU_MAX_MB} MB")
    if wasm > WASM_MAX_MB * MB:
        problems.append(f"wasm {wasm / MB:.1f} MB > {WASM_MAX_MB} MB")
    if warns:
        problems.append(f"{warns} cluster warnings")
    text = (f"GPU peak {max(gpu_peak, gpu_now) / MB:.1f} MB (<= {GPU_MAX_MB}), wasm {wasm / MB:.1f} MB "
            f"(<= {WASM_MAX_MB}), cluster warnings {warns}")
    if steady is not None:
        n, worst = steady
        text += f", floor flicker {n} (worst {worst * 100:.0f} %)"
        if n:
            problems.append(f"the still workshop's lower half flickers ({n} cell changes > {FLICKER_SHARE * 100:.0f} %)")
    return not problems, text + ("" if not problems else " – " + "; ".join(problems))


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", required=True)
    ap.add_argument("--dir", default="target/web-workshop")
    ap.add_argument("--devices", default="iphone,desktop")
    ap.add_argument("--signin", action="store_true", help="sign in at the fake issuer (else signed out, auth=off)")
    ap.add_argument("--hold", type=float, default=20)
    ap.add_argument("--check", action="store_true", help="exit 1 unless the iPhone stays within the budget")
    ap.add_argument("--label", default="", help="a word in the pictures' names (before / after)")
    ap.add_argument("--frames", type=int, default=16,
                    help="consecutive pictures of the still workshop for the steadiness check (0: none)")
    a = ap.parse_args()
    if not playwright_importable():
        # Once into the venv's Python; never again from there.
        py = os.path.join(VENV, "bin", "python")
        in_venv = os.path.realpath(sys.prefix) == os.path.realpath(VENV)
        if os.environ.get(REEXEC) or in_venv or not os.path.exists(py):
            sys.exit("diag-workshop-memory: Playwright cannot be imported (make deps-webkit makes its venv)")
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]], env=dict(os.environ, **{REEXEC: "1"})))
    from playwright.sync_api import sync_playwright
    sys.path.insert(0, HERE)
    from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)
    ws = load("web_serve", "web-serve.py")
    directory = os.path.join(ROOT, a.dir) if not os.path.isabs(a.dir) else a.dir
    missing = ws.missing_build(directory, ["ocw-gpu.js", "ocw_workshop_bg.wasm", "ocw_workshop_webgl2_bg.wasm"])
    if missing:
        sys.exit(missing)
    os.makedirs(a.out, exist_ok=True)
    h = ws.server(directory, stats={})
    threading.Thread(target=h.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{h.server_address[1]}/"
    ilog = open(os.path.join(a.out, "issuer.log"), "w") if a.signin else None
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    results, rows, verdicts = [], [], {}

    def session(pw, device):
        d = DEVICES[device]
        issuer_p, issuer = start_issuer(ilog) if a.signin else (None, "off")
        lines, samples = [], []
        t0 = time.time()
        if d["engine"] == "webkit":
            browser = mute_browser(pw.webkit.launch())
        else:
            exe = load("web_browser", "web_browser.py").find()
            browser = mute_browser(pw.chromium.launch(executable_path=exe, args=[
                "--enable-unsafe-webgpu", "--enable-features=Vulkan,WebGPUService", "--use-angle=vulkan",
                "--ignore-gpu-blocklist", "--no-proxy-server", "--password-store=basic",
                "--use-fake-device-for-media-stream", *MUTE_FLAGS]))
        vw, vh = d["viewport"]
        opts = {"viewport": {"width": vw, "height": vh}, "screen": {"width": vw, "height": vh},
                "device_scale_factor": d["scale"]}
        if d["mobile"]:
            opts.update(is_mobile=True, has_touch=True, user_agent=d["ua"])
        ctx = browser.new_context(**opts)
        pg = ctx.new_page()
        pg.on("console", lambda m: lines.append(f"{time.time() - t0:7.2f} {m.type}: {m.text[:600]}"))
        pg.on("pageerror", lambda e: lines.append(f"{time.time() - t0:7.2f} PAGEERROR {e}"))
        pg.on("crash", lambda: lines.append("CRASH"))
        tag = f"{stamp}-{device}" + (f"-{a.label}" if a.label else "")

        def sample(step):
            try:
                m = json.loads(pg.evaluate(SAMPLE_JS))
            except Exception as e:  # noqa: BLE001
                m = {"error": repr(e)}
            m["step"], m["t"] = step, round(time.time() - t0, 1)
            m["cluster_warnings"] = sum(any(w in l for w in CLUSTER_WARNINGS) for l in lines)
            samples.append(m)
            w = m.get("wasm") or 0
            g = m.get("gpu") if isinstance(m.get("gpu"), dict) else {}
            print(f"[{device}] {step}: wasm {w / MB:.1f} MB gpu {g.get('total', 0) / MB:.1f} MB (peak {g.get('peak', 0) / MB:.1f})"
                  f" tex {g.get('texture_bytes', 0) / MB:.1f}/{g.get('textures')} buf {g.get('buffer_bytes', 0) / MB:.1f}/{g.get('buffers')}"
                  f" canvas {m.get('canvas')} cluster-warn {m['cluster_warnings']}", flush=True)
            return m

        def state():
            try:
                return json.loads(pg.evaluate("window.ocw && window.ocw.state ? window.ocw.state() : '{}'") or "{}")
            except Exception:  # noqa: BLE001
                return {}

        def wait(pred, secs):
            end = time.time() + secs
            while time.time() < end:
                try:
                    if pred(state()):
                        return True
                except Exception:  # noqa: BLE001
                    pass
                pg.wait_for_timeout(300)
            return False

        def shot(name, caption):
            p = os.path.join(a.out, f"workshop-memory-{tag}-{name}.jpg")
            try:
                pg.screenshot(path=p, type="jpeg", quality=88)
                rows.append((os.path.basename(p), caption))
            except Exception as e:  # noqa: BLE001
                lines.append(f"shot {name}: {e!r}")

        def console(line, settle=0):
            pg.evaluate("(l) => window.ocw.console(l)", line)
            if settle:
                pg.wait_for_timeout(settle)

        pg.goto(f"{root}?auth={urllib.parse.quote(issuer, safe='')}")
        wait(lambda s: s.get("open") and s.get("view"), 120)
        sample("module started, workshop open")
        if a.signin:
            console("account signin google")
            wait(lambda s: s.get("signed_in"), 120)
            wait(lambda s: s.get("open") and not s.get("connecting"), 60)
            sample("signed in")
        console(f'riders.add "{d["rider"]}" --bike {d["bike"]} --kit {d["kit"]}', 600)
        console(f'riders.select "{d["rider"]}"', 1500)
        console(f"workshop.paint {d['paint']}", 1500)
        console(f"kit.design --jersey {d['jersey']} --pattern {d['kit']}", 1500)
        pg.wait_for_timeout(3000)
        sample("workshop +5 s")
        what = "WebKit as an iPhone (430 x 932 at 3, WebGL 2)" if device == "iphone" else "Chromium desktop (1280 x 800, WebGPU)"
        steady = None
        if a.frames > 1:
            # At the stand (the bike close up, the floor below and right of
            # the stand in the lower half), as in the user's recording.
            console("workshop station 3", 3000)
            shot("stand", f"The workshop's stand: {d['rider']}'s {d['bike']} bike in {d['paint']}: {what}"
                 f"{' – ' + a.label if a.label else ''}")
            # The still workshop (no drag): its lower half – the floor
            # below and right of the stand – picture after picture.
            frames, clip = [], {"x": 0, "y": vh / 2, "width": vw, "height": vh / 2}
            for i in range(a.frames):
                try:
                    png = pg.screenshot(type="png", clip=clip, scale="css")
                except Exception as e:  # noqa: BLE001
                    lines.append(f"steady {i}: {e!r}")
                    break
                frames.append(cell_means(*png_gray(png)))
                pg.wait_for_timeout(40)
            if len(frames) > 1:
                steady = flicker(frames)
                print(f"[{device}] floor flicker over {len(frames)} pictures: {steady[0]} cell changes, "
                      f"worst {steady[1] * 100:.0f} %", flush=True)
            # Turned by a slow drag, as the user does (the clusters change
            # with the view): a few pictures on the way, then back.
            try:
                pg.mouse.move(vw * 0.7, vh * 0.55)
                pg.mouse.down()
                for i in range(1, 25):
                    pg.mouse.move(vw * (0.7 - 0.4 * i / 24), vh * 0.55)
                    pg.wait_for_timeout(50)
                    if i % 8 == 0:
                        shot(f"turn-{i // 8}", f"The workshop turned by a drag, step {i // 8} of 3 ({d['rider']}'s "
                             f"{d['bike']} bike): {what}{' – ' + a.label if a.label else ''}")
                pg.mouse.up()
                pg.wait_for_timeout(500)
            except Exception as e:  # noqa: BLE001
                lines.append(f"drag: {e!r}")
        shot("workshop", f"The workshop app's workshop, {d['rider']}'s {d['bike']} bike in {d['paint']}: {what}{' – ' + a.label if a.label else ''}")
        console("workshop mirror")
        pg.wait_for_timeout(4000)
        sample("dressing room arrived")
        shot("dressing-room", f"The dressing room: {d['rider']} at the mirror, jersey {d['kit']} in {d['jersey']}: {what}{' – ' + a.label if a.label else ''}")
        for i in range(int(a.hold // 10)):
            pg.wait_for_timeout(10000)
            sample(f"dressing room +{(i + 1) * 10} s")
        console("workshop.dress torso jersey")
        pg.wait_for_timeout(8000)
        sample("jersey picker +8 s")
        shot("picker", f"The dressing room's jersey picker ({d['rider']}): {what}{' – ' + a.label if a.label else ''}")
        ok, text = verdict(samples, lines, steady)
        verdicts[device] = (ok, text)
        print(f"[{device}] {'ok  ' if ok else 'OVER'} {text}", flush=True)
        results.append({"device": device, "engine": d["engine"], "samples": samples, "verdict": text, "ok": ok,
                        "console_lines": len(lines)})
        with open(os.path.join(a.out, f"workshop-memory-{tag}-console.log"), "w") as f:
            f.write("\n".join(lines))
        ctx.close()
        browser.close()
        if issuer_p:
            try:
                issuer_p.stdin.close()
                issuer_p.wait(10)
            except Exception:  # noqa: BLE001
                issuer_p.kill()

    with sync_playwright() as pw:
        for device in [x.strip() for x in a.devices.split(",") if x.strip()]:
            try:
                session(pw, device)
            except Exception as e:  # noqa: BLE001
                print(f"[{device}] FAILED {e!r}", flush=True)
                results.append({"device": device, "error": repr(e)})
                verdicts[device] = (False, f"the run failed: {e!r}")
    h.shutdown()
    with open(os.path.join(a.out, f"workshop-memory-{stamp}{'-' + a.label if a.label else ''}-samples.json"), "w") as f:
        json.dump(results, f, indent=1)
    with open(os.path.join(a.out, "index.md"), "a") as f:
        for name, caption in rows:
            f.write(f"| {name} | {caption} |\n")
    if a.check:
        ok, text = verdicts.get("iphone", (False, "no iPhone session (--devices iphone)"))
        print(f"phone budget: {'ok' if ok else 'FAILED'} – {text}")
        sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
