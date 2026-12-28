#!/usr/bin/env python3
"""Does the ride start on the road? (spec 3.2 *Start*: the cover goes only
when the ground and the road around the rider are drawn, and nothing lies over
them; the report of 2026-12-27: the rider in green ground for 10 s.)

    scripts/test-web-start-ground.py --out DIR [--dir target/web]
        [--gpu webgpu,webgl2] [--places crossing,corner,tenerife,town]
        [--shots 0,1,2,4,8,12] [--earth URL] [--size 1920x1080] [--runs 1]
        [--query '&quality=low&memory=saver']

Serves the built page (`make web`) on 127.0.0.1 and starts a free ride at
each place of PLACES on the published earth's map files; no game room is
joined (the page's own local server). Writes per run OUT/GPU-PLACE-RUN-Ts.jpg
(T seconds after the cover went), the console as .log, and summary.json: the
cover's time and reason and the rider's place (metres in the world, and how
far it is to the edges of its 1 km tile). Look at the pictures: the rider on
the road in every one. Exits 1 when a ride did not start.
Muted, fresh profiles, the virtual trainer. Needs Playwright
(`make deps-webkit`).
"""

import argparse
import asyncio
import json
import os
import subprocess
import sys
import threading
import time

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import web_browser  # noqa: E402

VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
EARTH = "https://ocw-files.newk.it/worlds/earth/root.json"
PLACES = {
    # The report's: a crossing in the forest, Black Forest north.
    "crossing": "48.875640,8.406130",
    # On the edge of a 1 km tile, near its corner.
    "corner": "48.877430,8.399930",
    "tenerife": "28.413900,-16.548500",
    "town": "48.796600,8.439000",
}
RIDER = """() => { try { const h = window.ocw.heap(); return (typeof h === 'string' ? JSON.parse(h) : h).rider; } catch (e) { return null; } }"""
MARKS = ("module started", "joined the")
DAY = ("weather.transition instant", "weather clear", "time 2026-06-21 12:00", "time pause")
COVER = """() => { try { return JSON.parse(window.ocw.startCover()); } catch (e) { return null; } }"""


def trust_root():
    with open(os.path.join(HERE, "..", "crates", "ocw-worldstore", "keys", "preview-roots.json")) as f:
        return json.load(f)[0]["public_key"]


def serve(directory):
    import importlib.util
    spec = importlib.util.spec_from_file_location("web_serve", os.path.join(HERE, "web-serve.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    httpd = mod.server(directory, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    return httpd


async def run(pw, a, base, gpu, place, n):
    name = f"{gpu}-{place}-{n}"
    w, h = (int(v) for v in a.size.split("x"))
    args = ["--mute-audio", "--use-fake-device-for-media-stream", "--ignore-gpu-blocklist", "--use-angle=vulkan"]
    if gpu == "webgpu":
        args += ["--enable-unsafe-webgpu", "--enable-features=Vulkan,WebGPU"]
    opts = {"executable_path": web_browser.find(), "args": args, "env": web_browser.browser_env()}
    browser = web_browser.mute_browser(await pw.chromium.launch(**opts))
    lines, out = [], {"run": name}
    try:
        page = await (await browser.new_context(viewport={"width": w, "height": h})).new_page()
        t0 = time.time()
        page.on("console", lambda m: lines.append((time.time() - t0, m.text)))
        page.on("pageerror", lambda e: lines.append((time.time() - t0, f"PAGE ERROR {e}")))
        url = (f"{base}?world={a.earth}%23{PLACES[place]}&free=1&bots=0&power=180&gpu={gpu}"
               f"&trust-root={trust_root()}&name=Ada%20Rider{a.query}")
        await page.goto(url, wait_until="commit")
        cover, told = None, 0
        while time.time() - t0 < a.wait:
            await asyncio.sleep(0.1)
            # By day (once the app runs, and again in the ride: its clock).
            if told < len(MARKS) and any(MARKS[told] in x for _, x in lines):
                told += 1
                for c in DAY:
                    await page.evaluate("c => { try { window.ocw.console(c); } catch (e) {} }", c)
            try:
                cover = await page.evaluate(COVER)
            except Exception:  # noqa: BLE001 (the page is busy)
                continue
            if cover and not cover["covered"]:
                break
        off = time.time()
        out["cover_off_s"] = round(off - t0, 1) if cover and not cover["covered"] else None
        out["why"] = (cover or {}).get("why")
        out["shots"] = []
        for s in a.shots.split(","):
            await asyncio.sleep(max(0.0, off + float(s) - time.time()))
            path = os.path.join(a.out, f"{name}-{s}s.jpg")
            await page.screenshot(path=path, type="jpeg", quality=88)
            out["shots"].append(round(time.time() - off, 1))
            if "rider" not in out and (at := await page.evaluate(RIDER)):
                edge = [round(min(v % 1000, 1000 - v % 1000)) for v in at]
                out["rider"], out["to_tile_edge_m"] = [round(v) for v in at], edge
    finally:
        await browser.close()
        with open(os.path.join(a.out, f"{name}.log"), "w") as f:
            f.writelines(f"{t:8.2f} {text}\n" for t, text in lines)
    out["errors"] = [t[:200] for _, t in lines if "PAGE ERROR" in t][:3]
    print(json.dumps(out), flush=True)
    return out


async def main_async(a, base):
    from playwright.async_api import async_playwright
    async with async_playwright() as pw:
        return [await run(pw, a, base, g, p, n)
                for n in range(a.runs) for g in a.gpu.split(",") for p in a.places.split(",")]


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--out", required=True)
    p.add_argument("--dir", default="target/web")
    p.add_argument("--gpu", default="webgpu")
    p.add_argument("--places", default="crossing")
    p.add_argument("--shots", default="0,1,2,4,8,12")
    p.add_argument("--earth", default=EARTH)
    p.add_argument("--size", default="1920x1080")
    p.add_argument("--query", default="", help="more page options, e.g. '&quality=low&memory=saver' (a phone's)")
    p.add_argument("--wait", type=float, default=150.0)
    p.add_argument("--runs", type=int, default=1)
    a = p.parse_args()
    try:
        import playwright  # noqa: F401
    except ImportError:
        py = os.path.join(VENV, "bin", "python")
        if not os.path.exists(py) or os.path.realpath(sys.prefix) == os.path.realpath(VENV):
            sys.exit("no Playwright: make deps-webkit")
        sys.exit(subprocess.run([py, *sys.argv], check=False).returncode)
    os.makedirs(a.out, exist_ok=True)
    httpd = serve(a.dir)
    try:
        runs = asyncio.run(main_async(a, f"http://127.0.0.1:{httpd.server_address[1]}/"))
    finally:
        httpd.shutdown()
    with open(os.path.join(a.out, "summary.json"), "w") as f:
        json.dump(runs, f, indent=1)
    bad = [r["run"] for r in runs if r["cover_off_s"] is None or r["why"] not in ("settled", "max wait")]
    if bad:
        print("the ride did not start:", ", ".join(bad))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
