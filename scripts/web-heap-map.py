#!/usr/bin/env python3
"""Where the browser ride's memory goes (spec 14 Phase 10, 10G *Where a
phone's memory goes*): a phone's ride on a streamed region in Chromium with
the page's allocator sampled by call stack.

    WEB_GPU=webgl2 WEB_KEEP_NAMES=1 WEB_FEATURES=heap-map WEB_OUT=target/web-heap scripts/build-web.sh
    scripts/web-heap-map.py [--dir target/web-heap] [--out DIR] [--seconds 60]
        [--region NAME ... | --route hills]
    scripts/web-heap-map.py --report FILE.json [--at peak|start|end|N] [--top 40] [--under TEXT]

The build tells `window.ocwHeapMap` every block of 32 KB or more and one
small block per 32 KB allocated (crates/ocw-heap-map); this script takes the
stacks and keeps what is live at the heap's peak, when the ride shows, every
--every seconds and at the end. The report sums the live bytes by the first
function of ours in each stack (and the first of all, and the chain above
it), so a table says which data holds how much. Never a build that is
served; the ride is a phone's (saver mode, WebGL 2, 430 x 932 at 3).
"""
import argparse
import collections
import importlib.util
import json
import os
import re
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
MB = 1 << 20
MAP_JS = r"""
Error.stackTraceLimit = 120;
window.ocwHeapMap = (() => {
  const ids = new Map(), stacks = [], at = new Map();
  let live = new Float64Array(4096), blocks = new Uint32Array(4096);
  let total = 0, peak = 0, fresh = false, kept = 0, peakLive = null, peakTotal = 0;
  const big = [], t0 = performance.now();
  return {
    took(p, size, w) {
      p >>>= 0;
      const s = new Error().stack;
      let id = ids.get(s);
      if (id === undefined) {
        id = stacks.length; ids.set(s, id); stacks.push(s);
        if (id >= live.length) {
          const l = new Float64Array(live.length * 2); l.set(live); live = l;
          const b = new Uint32Array(blocks.length * 2); b.set(blocks); blocks = b;
        }
      }
      at.set(p, [id, w]); live[id] += w; blocks[id]++; total += w;
      if (size >= 2 * 1048576) big.push([Math.round(performance.now() - t0), size, id, total]);
      if (total > peak) { peak = total; fresh = true; }
    },
    gave(p) {
      p >>>= 0;
      const e = at.get(p);
      if (!e) return;
      if (fresh && peak > kept + 262144) { peakLive = live.slice(0, stacks.length); kept = peakTotal = peak; }
      fresh = false;
      at.delete(p); live[e[0]] -= e[1]; blocks[e[0]]--; total -= e[1];
    },
    now() { return {total, live: sparse(live), blocks: stacks.length}; },
    // The stacks as lists of function names (one table of names), in parts:
    // a page's answer of some 100 MB ends the driver.
    dump(from, n, seen) {
      const names = new Map(), list = [], out = {};
      const top = {total: peakTotal, live: sparse(peakLive || live)};
      const want = [...new Set([...seen, ...top.live.map((e) => e[0]), ...big.map((b) => b[2])])].sort((a, b) => a - b);
      for (const id of want.slice(from, from + n)) {
        out[id] = stacks[id].split("\n").slice(1).map((l) => {
          const f = l.trim().replace(/^at /, "").replace(/ \((?:https?|wasm):.*$/, "").replace(/::h[0-9a-f]{16}$/, "");
          if (!names.has(f)) { names.set(f, list.length); list.push(f); }
          return names.get(f);
        });
      }
      return JSON.stringify({names: list, stacks: out, more: from + n < want.length, peak: from ? null : top, big: from ? null : big});
    },
  };
  function sparse(a) { const o = []; for (let i = 0; i < a.length; i++) if (a[i] > 0) o.push([i, a[i]]); return o; }
})();
"""


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


NOISE = re.compile(r"^(?:Object\.|window\.|__|<?&?(?:mut )?<?(?:alloc|core|std|hashbrown|dlmalloc|cap|ocw_heap_map|indexmap|smallvec|foldhash)\b|"
                   r"(?:<_ as|raw_vec|wasm-function|imports|http|Error|ocw_web\w*\.wasm$))")


def frames(stack):
    """The stack's function names, innermost first, without the allocator."""
    out = []
    for name in stack:
        name = re.sub(r"\[[0-9a-f]{12,16}\]", "", re.sub(r"^ocw_web[a-z0-9_]*\.wasm\.", "", name))
        if not NOISE.match(name):
            out.append(name)
    return out


def ours(name):
    return "ocw_" in name.split(" as ")[0] or name.startswith("ocw_") or "<ocw_" in name


def report(data, at="peak", top=40, under=None, chain=6):
    """Text: the live bytes of a snapshot by the first function of ours,
    then by its chain."""
    snap = data["peak"] if at == "peak" else next(s for s in data["snaps"] if s["step"] == at) if not str(at).isdigit() else data["snaps"][int(at)]
    fr = {int(k): frames(s) for k, s in data["stacks"].items()}
    by, chains, all_first = collections.Counter(), collections.Counter(), collections.Counter()
    total = 0
    for i, w in snap["live"]:
        f = fr[i]
        if under and not any(under in x for x in f):
            continue
        total += w
        mine = [x for x in f if ours(x)]
        by[mine[0] if mine else "(" + (f[0] if f else "?") + ")"] += w
        chains[" < ".join(x[:90] for x in (mine[:chain] or f[:chain]))] += w
        all_first[f[0] if f else "?"] += w
    out = [f"{at}: {snap['total'] / MB:.1f} MB sampled live" + (f", {total / MB:.1f} MB under {under}" if under else "")]
    for title, c in (("by the first function of ours", by), ("by the first function", all_first), ("by chain", chains)):
        out.append(f"-- {title}")
        out += [f"{w / MB:8.2f} MB  {k[:chain * 95]}" for k, w in c.most_common(top)]
    return "\n".join(out)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--dir", default="target/web-heap")
    ap.add_argument("--out", default="test-output/heap-map")
    ap.add_argument("--seconds", type=float, default=60)
    ap.add_argument("--every", type=float, default=20)
    ap.add_argument("--region", action="append")
    ap.add_argument("--materials", default="off")
    ap.add_argument("--gl", default="vulkan", help="ANGLE backend: vulkan, swiftshader")
    ap.add_argument("--report")
    ap.add_argument("--at", default="peak")
    ap.add_argument("--top", type=int, default=40)
    ap.add_argument("--under")
    a = ap.parse_args()
    if a.report:
        with open(a.report) as f:
            print(report(json.load(f), a.at, a.top, a.under))
        return
    phone = load("phone", "test-ride-phone-memory.py")
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        py = os.path.join(phone.VENV, "bin", "python")
        if os.environ.get("OCW_HEAP_MAP_REEXEC") or not os.path.exists(py):
            sys.exit("web-heap-map: Playwright cannot be imported (make deps-webkit makes its venv)")
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]], env=dict(os.environ, OCW_HEAP_MAP_REEXEC="1")))
    sys.path.insert(0, HERE)
    import web_browser  # noqa: E402
    ws = load("web_serve", "web-serve.py")
    directory = a.dir if os.path.isabs(a.dir) else os.path.join(ROOT, a.dir)
    os.makedirs(a.out, exist_ok=True)
    h = ws.server(directory, stats={})
    threading.Thread(target=h.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{h.server_address[1]}/"
    for region in a.region or ["hills"]:
        q = "route=hills&bots=1&touch=on&gpu=webgl2&quality=low&memory=saver" if region == "hills" else phone.region_query(region, a.materials)
        lines, snaps, t0 = [], [], time.time()
        with sync_playwright() as pw:
            browser = web_browser.mute_browser(pw.chromium.launch(
                executable_path=web_browser.find(), env=web_browser.browser_env(),
                args=[*web_browser.MUTE_FLAGS, "--ignore-gpu-blocklist", "--no-proxy-server", "--password-store=basic",
                      "--use-fake-device-for-media-stream", f"--use-angle={a.gl}", "--enable-features=Vulkan"]))
            ctx = browser.new_context(viewport={"width": 430, "height": 932}, screen={"width": 430, "height": 932},
                                      device_scale_factor=3, is_mobile=True, has_touch=True, user_agent=phone.UA)
            ctx.add_init_script(MAP_JS)
            pg = ctx.new_page()
            pg.on("console", lambda m: lines.append(f"{time.time() - t0:7.2f} {m.type}: {m.text[:600]}"))
            pg.on("pageerror", lambda e: lines.append(f"{time.time() - t0:7.2f} PAGEERROR {e}"))

            def snap(step):
                m = json.loads(pg.evaluate(phone.SAMPLE_JS))
                s = pg.evaluate("window.ocwHeapMap.now()")
                s.update(step=step, wasm=m.get("wasm"), heap=m.get("live"), gpu=m.get("gpu"), net=m.get("net"),
                         kinds=m.get("kinds"), tiles=m.get("tiles"), guard=m.get("guard"), materials=(m.get("materials") or {}).get("bytes"))
                snaps.append(s)
                print(f"{region} {step}: wasm {(m.get('wasm') or 0) / MB:.0f} MB, live {(m.get('live') or 0) / MB:.0f} MB, "
                      f"sampled {s['total'] / MB:.0f} MB, "
                      f"graphics {((m.get('gpu') or {}).get('total') or 0) / MB:.0f} MB (peak {((m.get('gpu') or {}).get('peak') or 0) / MB:.0f}), frames {m.get('frames')}, at {(m.get('net') or {}).get('distance_m')} m", flush=True)

            pg.goto(root + "?" + q)
            try:
                pg.wait_for_function("() => window.ocwGpu && document.getElementById('ocw-status').hidden"
                                     " && window.ocwFrames > 20", timeout=400000)
            except Exception as e:  # noqa: BLE001
                lines.append(f"wait: {e}")
            snap("start")
            end, n = time.time() + a.seconds, 0
            while time.time() < end:
                pg.wait_for_timeout(min(a.every, max(end - time.time(), 0.1)) * 1000)
                n += 1
                snap(f"+{n}")
            snap("end")
            data = {"stacks": {}}
            seen, at, more = sorted({i for x in snaps for i, _ in x["live"]}), 0, True
            while more:
                part = json.loads(pg.evaluate("([a, s]) => window.ocwHeapMap.dump(a, 2000, s)", [at, seen]))
                data["stacks"].update({k: [part["names"][n] for n in v] for k, v in part["stacks"].items()})
                if at == 0:
                    data.update(peak=part["peak"], big=part["big"])
                at, more = at + 2000, part["more"]
            pg.screenshot(path=os.path.join(a.out, f"heap-map-{region}.jpg"), type="jpeg", quality=80)
            browser.close()
        data.update(region=region, snaps=snaps, log=[x for x in lines if "world load" in x or "changed" in x or "guard" in x or "ERROR" in x or "streaming" in x])
        with open(os.path.join(a.out, f"heap-map-{region}.json"), "w") as f:
            json.dump(data, f)
        with open(os.path.join(a.out, f"heap-map-{region}.txt"), "w") as f:
            f.write("\n\n".join(report(data, at) for at in ("peak", "start", "end")))
    h.shutdown()


if __name__ == "__main__":
    main()
