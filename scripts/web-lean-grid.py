#!/usr/bin/env python3
"""The browser app riding a grid zone (spec 4.7.4 *The browser's lean grid
ride*): time to the connection, to the first frame of riding, wasm memory
at its peak and after riding, measured in headless Chromium (muted, a fake
microphone):

    scripts/web-lean-grid.py --url 'https://SITE/ride/?together=1&quality=low&memory=saver' \\
        --label before [--seconds 300] [--ride 120] [--out DIR] [--gpu webgl2]

    scripts/web-lean-grid.py --dir target/web --config CONFIG.json \\
        --query 'together=1&quality=low&memory=saver' --label after

The second form serves the local build (`make web`) with CONFIG.json as
its config.json (the server's join info, its worlds), so the page rides
together as the site does.

    scripts/web-lean-grid.py --dir target/web-preview --local-server GRID_DIR \
        [--server-bin target/release/ocw-server] --label after

rides together on a game server of this checkout started here on the
grid version GRID_DIR (its `root.json`; zone 32N): the page is served
over https:// on 127.0.0.1 (a throwaway certificate) with the grid under
worlds/grid/VERSION/ and the server's join info under /join.json, as the
test server's site serves them.

    scripts/web-lean-grid.py --dir target/web-preview --local-server EARTH_DIR \
        --earth-start 47.141,9.521 --bots 3 --label earth-vaduz

the same on an earth folder (spec 4.7.5 *E4e – built*: `root.json`,
`latest`, `versions/`): the server rides `EARTH_DIR/latest#LAT,LON`, the
earth is served under worlds/earth/, where the page looks for it.

    scripts/web-lean-grid.py --dir target/web-preview --grid GRID_DIR \
        --query 'gpu=webgl2' --label before-webgl2

rides the grid version GRID_DIR alone on the page's own local server
(`world=/worlds/grid/VERSION/root.json#ZONE&free=1`, as a free ride opened
from the site's world list), the grid served under worlds/grid/VERSION/.
Rides until --ride seconds after the ride
started (or --seconds after the start, whatever comes first), with the
rider's name made up. Writes OUT/LABEL.json (timeline: wasm memory, heap,
the stage and streaming lines, the times), OUT/LABEL-*.jpg (the loading
screen, the ride after 10 s, at the end) and the console log; prints one
summary line as JSON.
"""
import argparse
import atexit
import base64
import datetime
import importlib.util
import json
import os
import re
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))

_SCRATCH = []


def scratch(prefix: str) -> str:
    """A temp folder removed at exit (the lean site, keys and browser profile
    were left behind in the RAM-backed /tmp of the build machines)."""
    d = tempfile.mkdtemp(prefix=prefix)
    _SCRATCH.append(d)
    return d


atexit.register(lambda: [shutil.rmtree(d, ignore_errors=True) for d in _SCRATCH])


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


# What the log says when the page is connected, and when it rides.
CONNECTED = re.compile(r"joined the (remote |game )?server|solo ride: session started|world load: session started", re.I)
RIDING = re.compile(r"world load: scene rebuilt: riding|world ready:", re.I)


def spki(cert):
    """The certificate's SPKI hash for --ignore-certificate-errors-spki-list."""
    pub = subprocess.run(["openssl", "x509", "-in", cert, "-pubkey", "-noout"],
                         check=True, capture_output=True).stdout
    der = subprocess.run(["openssl", "pkey", "-pubin", "-outform", "der"], input=pub,
                         check=True, capture_output=True).stdout
    dig = subprocess.run(["openssl", "dgst", "-sha256", "-binary"], input=der,
                         check=True, capture_output=True).stdout
    return base64.b64encode(dig).decode()


def free_port(kind=socket.SOCK_STREAM):
    with socket.socket(socket.AF_INET, kind) as so:
        so.bind(("127.0.0.1", 0))
        return so.getsockname()[1]


def local_server(a, tw, out):
    """The game server of this checkout on the grid `a.local_server` and an
    https:// site on 127.0.0.1 with the page, the grid and /join.json
    (passed on to the server's join info). Returns (url, httpd, server
    process, Chromium flags)."""
    grid = os.path.abspath(a.local_server)
    version = json.load(open(os.path.join(grid, "root.json")))["signed"]["version"]
    site = scratch("ocw-lean-site-")
    site_dir = os.path.join(site, "web")
    shutil.copytree(a.dir, site_dir, symlinks=True, ignore=shutil.ignore_patterns("worlds"))
    os.makedirs(os.path.join(site_dir, "worlds", "grid"))
    if a.earth_start:
        os.symlink(grid, os.path.join(site_dir, "worlds", "earth"))
        world = f"{grid}/latest#{a.earth_start}"
    else:
        os.symlink(grid, os.path.join(site_dir, "worlds", "grid", version))
        world = f"{grid}/root.json#{a.zone}"
    port = free_port()
    with open(os.path.join(site_dir, "config.json"), "w") as f:
        json.dump({"server": f"https://127.0.0.1:{port}/join.json"}, f)
    quic, wt, join = free_port(socket.SOCK_DGRAM), free_port(socket.SOCK_DGRAM), free_port()
    slog = open(os.path.join(out, f"{a.label}-server.log"), "w")
    server = subprocess.Popen(
        [a.server_bin, "--world", world, "--bots", str(a.bots)]
        # An earth is only followed when its signature is trusted.
        + ([] if a.earth_start else ["--allow-unsigned"]) + [
         "--listen", f"127.0.0.1:{quic}", "--webtransport", f"127.0.0.1:{wt}",
         "--join-http", f"127.0.0.1:{join}", "--join-upstream", "none",
         "--voice", "off", "--voice-public-host", "127.0.0.1", "--seconds", str(int(a.seconds) + 120)]
        + (["--start", a.start] if getattr(a, "start", None) else [])
        # More rooms and a limit of riders (scripts/test-web-room-pick.py).
        + [x for r in getattr(a, "rooms", []) for x in ("--room", r)]
        + (["--max-riders", str(a.max_riders)] if getattr(a, "max_riders", None) else []),
        stdout=slog, stderr=subprocess.STDOUT, env=dict(os.environ, OCW_AUDIO="off"))
    # Until its join info answers (the zone's graph blocks loaded).
    deadline = time.time() + 600
    info = None
    while time.time() < deadline and server.poll() is None:
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{join}/join.json", timeout=2) as r:
                info = json.load(r)
                break
        except Exception:  # noqa: BLE001
            time.sleep(1)
    if not info:
        server.kill()
        sys.exit(f"the local server did not answer (see {a.label}-server.log)")
    print(f"local server: world {info.get('world')} version "
          f"{info.get('world_grid_version') or info.get('earth_version')} "
          f"start {info.get('world_start') or info.get('start')}", flush=True)
    serve = tw.web_serve()

    def with_address(body, site):
        """The join info with where the grid is (as a server says it: the
        page looks for none itself)."""
        d = json.loads(body)
        for x in [d, *d.get("rooms", [])]:
            v = x.get("world_grid_version")
            if v and not x.get("earth_version"):
                x.setdefault("world_manifest", f"{site}/worlds/grid/{v}/root.json")
        return json.dumps(d).encode()

    class Site(serve.Handler):
        def do_GET(self):
            if self.path.split("?")[0] == "/join.json":
                status = 200
                try:
                    with urllib.request.urlopen(f"http://127.0.0.1:{join}{self.path}", timeout=5) as r:
                        body = r.read()
                except urllib.error.HTTPError as e:
                    # A room that is not open: the server's 404 with its state.
                    status, body = e.code, e.read()
                body = with_address(body, f"https://127.0.0.1:{port}")
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return
            super().do_GET()

    httpd = serve.http.server.ThreadingHTTPServer(
        ("127.0.0.1", port), serve.functools.partial(type("S", (Site,), {"stats": {}}), directory=site_dir))
    keys = scratch("ocw-https-")
    cert, key = os.path.join(keys, "cert.pem"), os.path.join(keys, "key.pem")
    subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                    "-nodes", "-days", "2", "-subj", "/CN=127.0.0.1", "-addext",
                    "subjectAltName=IP:127.0.0.1", "-keyout", key, "-out", cert],
                   check=True, capture_output=True)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(cert, key)
    httpd.socket = ctx.wrap_socket(httpd.socket, server_side=True)
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    url = f"https://127.0.0.1:{port}/?{a.query}"
    return url, httpd, server, [f"--ignore-certificate-errors-spki-list={spki(cert)}"]


def serve_plain(httpd):
    """The same site over http:// (the desktop app takes this computer's
    http, not a throwaway certificate)."""
    import http.server
    plain = http.server.ThreadingHTTPServer(("127.0.0.1", 0), httpd.RequestHandlerClass)
    threading.Thread(target=plain.serve_forever, daemon=True).start()
    return plain


# The 2 s ride line: "… distance_m=… speed_kmh=12.3 power_w=200 …".
SPEED = re.compile(r"distance_m=([0-9.]+) speed_kmh=([0-9.]+)")

# "far view 82.8 MB (… ; 8133)" in the renderer's mesh line every 10 s (`reports=1`).
FAR_VIEW = re.compile(r"far view ([0-9.]+) MB \([^;]*; (\d+)\)")


def far_view_churn(lines, ride_start):
    """The far view's mesh churn while riding (spec 4.7.4 S-3b): its mesh
    counts from the mesh lines, how often the count fell (a rebuild
    despawns them) and by how many meshes in all; the render distance's
    steps ("view distance: …")."""
    counts = []
    steps = []
    for t, text in lines:
        if ride_start is None or t < ride_start:
            continue
        m = FAR_VIEW.search(text)
        if m and "gpu meshes by kind" in text:
            counts.append(int(m.group(2)))
        if "view distance:" in text:
            steps.append(text[text.index("view distance:"):][:120])
    drops = [a - b for a, b in zip(counts, counts[1:]) if b < a]
    return {
        "samples": len(counts),
        "meshes_min": min(counts) if counts else None,
        "meshes_max": max(counts) if counts else None,
        "falls": len(drops),
        "meshes_dropped": sum(drops),
        "view_steps": len(steps),
        "view_step_lines": steps[:40],
    }


def cpu_top(prof, n=80):
    """The functions by self time and by total time (inclusive, each
    function once per sample) of a CDP CPU profile."""
    nodes = {x["id"]: x for x in prof["nodes"]}
    parent = {}
    for x in prof["nodes"]:
        for c in x.get("children", []):
            parent[c] = x["id"]
    name = {i: (x["callFrame"]["functionName"] or "(anon)") for i, x in nodes.items()}
    counts = {}
    for sid in prof.get("samples", []):
        counts[sid] = counts.get(sid, 0) + 1
    total = sum(counts.values()) or 1
    self_t, incl = {}, {}
    for sid, c in counts.items():
        self_t[name[sid]] = self_t.get(name[sid], 0) + c
        seen, at = set(), sid
        while at is not None:
            nm = name[at]
            if nm not in seen:
                seen.add(nm)
                incl[nm] = incl.get(nm, 0) + c
            at = parent.get(at)
    lines = [f"samples: {total}", "", "self %  function"]
    for nm, c in sorted(self_t.items(), key=lambda kv: -kv[1])[:n]:
        lines.append(f"{100 * c / total:6.2f}  {nm[:200]}")
    lines += ["", "total %  function"]
    for nm, c in sorted(incl.items(), key=lambda kv: -kv[1])[:n * 2]:
        lines.append(f"{100 * c / total:6.2f}  {nm[:200]}")
    return "\n".join(lines) + "\n"


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--url", default=None, help="the page (e.g. the live site) instead of --dir")
    p.add_argument("--dir", default="target/web")
    p.add_argument("--config", default=None, help="with --dir: the config.json to serve")
    p.add_argument("--query", default="together=1&quality=low&memory=saver")
    p.add_argument("--label", default="run")
    p.add_argument("--out", default=None)
    p.add_argument("--seconds", type=float, default=360.0)
    p.add_argument("--ride", type=float, default=120.0)
    p.add_argument("--gpu", default="webgpu", choices=["webgpu", "webgl2"])
    p.add_argument("--size", default="1280x720")
    p.add_argument("--name", default="Ada Rider")
    p.add_argument("--chromium", default=None)
    p.add_argument("--local-server", default=None, metavar="GRID_DIR")
    p.add_argument("--earth-start", default=None, metavar="LAT,LON",
                   help="with --local-server: it is an earth folder, ridden from here")
    p.add_argument("--bots", type=int, default=0, help="with --local-server: the server's bot riders")
    p.add_argument("--grid", default=None, metavar="GRID_DIR",
                   help="a solo free ride on this grid version (the page's local server)")
    p.add_argument("--cpu-profile", type=float, default=0.0, metavar="S",
                   help="record the page's CPU profile for S seconds from 40 s after the ride started "
                        "(LABEL.cpuprofile and the top functions by self time in LABEL-cpu.txt; a build "
                        "with names: WEB_KEEP_NAMES=1)")
    p.add_argument("--time", default=None,
                   help="the time machine once the ride runs (console `time …`, e.g. noon)")
    p.add_argument("--server-bin", default="target/release/ocw-server")
    p.add_argument("--zone", default="32N")
    p.add_argument("--start", default=None, metavar="X,Z",
                   help="with --local-server: the free ride's start (the server's --start, package metres)")
    p.add_argument("--shots-at", default="", metavar="S,S,…",
                   help="screenshots of the loading screen at these seconds after the start, while it shows "
                        "(LABEL-load-Ss.jpg; 10G *One loading screen*)")
    p.add_argument("--throttle-kbps", type=float, default=0.0,
                   help="the page's HTTP downloads limited to this many kbit/s (Chromium's network "
                        "emulation; a slow line, to see a long load)")
    a = p.parse_args()
    sys.path.insert(0, HERE)
    tw = load("test_web", "test-web.py")
    import web_browser
    chromium = a.chromium or web_browser.find()
    out = a.out or os.path.join("test-output", datetime.date.today().isoformat(), "web-lean-grid")
    os.makedirs(out, exist_ok=True)
    httpd = None
    server = None
    extra_flags = []
    if a.local_server:
        url, httpd, server, extra_flags = local_server(a, tw, out)
    elif a.url:
        url = a.url
    else:
        site = scratch("ocw-lean-site-")
        site_dir = os.path.join(site, "web")
        shutil.copytree(a.dir, site_dir, symlinks=True, ignore=shutil.ignore_patterns("worlds"))
        if a.config:
            shutil.copy(a.config, os.path.join(site_dir, "config.json"))
        world_q = ""
        if a.grid:
            grid = os.path.abspath(a.grid)
            version = json.load(open(os.path.join(grid, "root.json")))["signed"]["version"]
            os.makedirs(os.path.join(site_dir, "worlds", "grid"))
            os.symlink(grid, os.path.join(site_dir, "worlds", "grid", version))
            world_q = f"world=/worlds/grid/{version}/root.json%23{a.zone}&free=1&"
        httpd = tw.web_serve().server(site_dir, stats={})
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        url = f"http://127.0.0.1:{httpd.server_address[1]}/?{world_q}{a.query}"
    # Speeds, far-view changes, draws and meshes come from the reports.
    url = tw.with_reports(url) + f"&name={a.name.replace(' ', '%20')}"
    w, h = (int(x) for x in a.size.split("x"))
    profile = scratch("ocw-chromium-")
    log = open(os.path.join(out, f"{a.label}-browser.log"), "w")
    proc, cdp = tw.start_browser(chromium, tw.chromium_flags(profile, w, h, gpu=a.gpu) + extra_flags, log)
    cdp.strict = False
    timeline = []
    lines = []
    times = {}
    seen = 0
    shots = []
    frame_summaries = []
    cover_raw = "{}"
    try:
        targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
        target = next(t for t in targets if t["type"] == "page")
        cdp.session = cdp.call("Target.attachToTarget", {"targetId": target["targetId"], "flatten": True},
                               session=False)["sessionId"]
        for m in ("Runtime.enable", "Page.enable"):
            cdp.call(m)
        if a.throttle_kbps > 0:
            cdp.call("Network.enable")
            bps = a.throttle_kbps * 1000 / 8
            cdp.call("Network.emulateNetworkConditions", {"offline": False, "latency": 40,
                                                         "downloadThroughput": bps, "uploadThroughput": bps})
        shots_at = sorted(float(x) for x in a.shots_at.split(",") if x.strip())
        load_shots = []
        cdp.call("Page.navigate", {"url": url})
        t0 = time.time()
        last_sample = 0.0
        while True:
            now = time.time() - t0
            cdp.pump(0.25)
            evs = cdp.events
            while seen < len(evs):
                e = evs[seen]
                seen += 1
                if e["method"] != "Runtime.consoleAPICalled":
                    continue
                text = tw.console_text(e)
                lines.append((round(now, 2), text))
                if "connected" not in times and CONNECTED.search(text):
                    times["connected"] = now
                if "riding" not in times and RIDING.search(text):
                    times["riding"] = now
                    if a.time:
                        cdp.eval(f"window.ocw && window.ocw.console('time {a.time}')")
                if "cover_off" not in times and "start cover off" in text:
                    times["cover_off"] = now
            while shots_at and now >= shots_at[0]:
                at = shots_at.pop(0)
                st = cdp.eval("(() => { const s = document.getElementById('ocw-status');"
                              " return s && !s.hidden ? s.innerText : ''; })()") or ""
                if st:
                    name = os.path.join(out, f"{a.label}-load-{int(at)}s.jpg")
                    shots.append(cdp.screenshot(name))
                    load_shots.append({"at_s": at, "taken_s": round(time.time() - t0, 1),
                                       "file": os.path.basename(name), "status": st[:600]})
            if now - last_sample >= 1.0:
                last_sample = now
                raw = cdp.eval("JSON.stringify({w: window.ocw && window.ocw.wasmMemory ? window.ocw.wasmMemory() : null,"
                               " h: window.ocw && window.ocw.heap ? window.ocw.heap() : null,"
                               " s: (document.getElementById('ocw-status') || {}).textContent || ''})") or "{}"
                try:
                    v = json.loads(raw)
                    heap = json.loads(v.get("h") or "{}")
                except ValueError:
                    v, heap = {}, {}
                timeline.append({"t": round(now, 1), "wasm": v.get("w"), "live": heap.get("live"),
                                 "peak": heap.get("peak"), "status": (v.get("s") or "")[:400]})
                # The loading screen, once it shows the load's lines.
                if ("screen" not in times and "riding" not in times
                        and ("map blocks" in (v.get("s") or "") or now > 20)):
                    times["screen"] = now
                    shots.append(cdp.screenshot(os.path.join(out, f"{a.label}-loading.jpg")))
            # The frame-time recorder's summary every 10 s of riding (its
            # first answer may be an older record).
            if "riding" in times and now - times.get("frames_at", 0) >= 10:
                times["frames_at"] = now
                got = cdp.eval("window.ocw && window.ocw.frames ? window.ocw.frames() : ''") or ""
                try:
                    fs = json.loads(got).get("summary") or {}
                    if fs.get("frames"):
                        frame_summaries.append(fs)
                except ValueError:
                    pass
            if (a.cpu_profile > 0 and "riding" in times and "prof_on" not in times
                    and now - times["riding"] >= 40):
                times["prof_on"] = now
                cdp.call("Profiler.enable")
                cdp.call("Profiler.setSamplingInterval", {"interval": 500})
                cdp.call("Profiler.start")
            if "prof_on" in times and "prof_off" not in times and now - times["prof_on"] >= a.cpu_profile:
                times["prof_off"] = now
                prof = cdp.call("Profiler.stop")["profile"]
                with open(os.path.join(out, f"{a.label}.cpuprofile"), "w") as f:
                    json.dump(prof, f)
                with open(os.path.join(out, f"{a.label}-cpu.txt"), "w") as f:
                    f.write(cpu_top(prof))
            # 10 s after the start cover went (the ride as drawn).
            if "cover_off" in times and "shot10" not in times and now - times["cover_off"] >= 10:
                times["shot10"] = now
                shots.append(cdp.screenshot(os.path.join(out, f"{a.label}-riding-10s.jpg")))
            if "riding" in times and now - times["riding"] >= a.ride:
                break
            if now >= a.seconds:
                break
        shots.append(cdp.screenshot(os.path.join(out, f"{a.label}-end.jpg")))
        # The pipelines compiled after the start cover went (10G
        # *Pipelines under the cover*).
        cover_raw = cdp.eval("window.ocw && window.ocw.startCover ? window.ocw.startCover() : '{}'") or "{}"
        # The first call may return an older record (renewed once a second).
        frames = "{}"
        for _ in range(3):
            frames = cdp.eval("window.ocw && window.ocw.frames ? window.ocw.frames() : '{}'") or "{}"
            cdp.pump(1.2)
    finally:
        try:
            cdp.send("Browser.close", session=False)
            proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            proc.kill()
        if httpd:
            httpd.shutdown()
        if server:
            server.terminate()
            try:
                server.wait(timeout=10)
            except Exception:  # noqa: BLE001
                server.kill()
    with open(os.path.join(out, f"{a.label}-console.log"), "w") as f:
        for t, text in lines:
            f.write(f"{t:8.2f} {text}\n")
    wasm = [x["wasm"] for x in timeline if x.get("wasm")]
    ride_start = times.get("riding")
    after = [x for x in timeline if ride_start is not None and x["t"] >= ride_start]
    try:
        summary_fps = json.loads(frames).get("summary") or {}
    except ValueError:
        summary_fps = {}
    if not summary_fps.get("frames") and frame_summaries:
        summary_fps = frame_summaries[-1]
    stream_lines = [t[t.index("world streaming:"):] for _, t in lines if "world streaming:" in t]
    try:
        cover = json.loads(cover_raw)
    except ValueError:
        cover = {}
    after_open = cover.get("compiled_after_open")
    pipelines = {
        "total": cover.get("pipelines_compiled"),
        "at_cover_off": cover.get("compiled_at_open"),
        "cover_off_s": cover.get("opened_s"),
        "cover_why": cover.get("why"),
        "after_cover": (cover["pipelines_compiled"] - cover["compiled_at_open"])
        if cover.get("compiled_at_open") is not None and cover.get("pipelines_compiled") is not None else None,
        "after_cover_list": after_open,
        "all": cover.get("compiles"),
    }
    summary = {
        "label": a.label,
        "pipelines": pipelines,
        "url": re.sub(r"(server|cert-hash)=[^&]*", r"\1=…", url),
        "connected_s": round(times["connected"], 1) if "connected" in times else None,
        "riding_s": round(ride_start, 1) if ride_start is not None else None,
        "wasm_peak_mb": round(max(wasm) / 1048576) if wasm else None,
        "wasm_end_mb": round(wasm[-1] / 1048576) if wasm else None,
        "heap_live_end_mb": round(timeline[-1]["live"] / 1048576) if timeline and timeline[-1].get("live") else None,
        "rode_s": round(after[-1]["t"] - ride_start, 1) if after else 0,
        "last_streaming": stream_lines[-1] if stream_lines else None,
        "fps": {k: summary_fps.get(k) for k in ("mean_fps", "low1_fps", "p50_ms", "p95_ms", "p99_ms",
                                                "max_ms", "hitches_per_min")},
        "far_view": far_view_churn(lines, ride_start),
        "last_draws": next((t[t.index("draws:"):] for _, t in reversed(lines) if "draws:" in t), None),
        "last_meshes": next((t[t.index("gpu meshes by kind"):] for _, t in reversed(lines)
                             if "gpu meshes by kind" in t), None),
        "speeds": [(t, m.group(1), m.group(2)) for t, text in lines
                   for m in [SPEED.search(text)] if m][-60:],
        "shots": shots,
        "load_shots": load_shots,
    }
    with open(os.path.join(out, f"{a.label}.json"), "w") as f:
        json.dump({"summary": summary, "times": times, "timeline": timeline}, f, indent=1)
    print(json.dumps(summary))


if __name__ == "__main__":
    main()
