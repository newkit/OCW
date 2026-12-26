#!/usr/bin/env python3
"""Multiplayer in the browser, end to end (spec §14 Phase 10 B3; §11.4).

    scripts/test-web-multiplayer.py [--out test-output/web] [--seconds 30]
        [--bin target/release] [--riders 2] [--chromium chromium] [--software]
        [--net-worker auto|off|refuse] [--frame-ms 40] [--tag NAME]

On one machine (marge): starts `ocw-server --listen --webtransport` (the
test route Hills, no server bots), `ocw-bot` riders over native QUIC
(`--riders`, following the browser rider so they stay in its picture) and
one `ocw-bot` rider over WebTransport (the same transport as the browser,
for the comparison), serves target/web/ (`make web`) and starts headless
Chromium on WebGPU with `?server=https://127.0.0.1:PORT&cert-hash=…&name=
Browser&route=hills`. The browser rides `--seconds` after it joined, then
it saves:

  OUT/web-mp-<time>.jpg     the browser's view with the other riders (HUD
                            with the ISO timestamp)
  OUT/web-mp-<time>.log     browser console, server and bot output
  OUT/web-mp-<time>.json    the summary: what the browser saw, what the
                            server saw, snapshot timing browser vs native,
                            who read the connection (the network worker
                            or the page's thread), how long the worker's
                            messages waited for a frame, and how smoothly
                            the riders moved (10G B3 worker)

The game link is read on the page's thread by default (the sensor bridge
in the network worker); `--net-worker on` reads it in the worker, `off`
on the page's thread, `refuse` makes the worker refuse so the page's
thread takes over (the fallback);
`--frame-ms 40` paces the page to 25 fps, a busy slow machine.

With `--net-profile NAME` (spec 6.2.1 N12, 11.4.2 S8) every client – the
bots, the browser and the desktop app (`--desktop`) – reaches the server
through `ocw-bot relay` with that network profile (lan, home-wifi,
mobile-4g, transatlantic, bad, reference, reordering, drop-5s; one relay for QUIC,
one for WebTransport). The browser's and the desktop's network numbers
(`window.ocw.netStats().net`, `net.stats json`) are checked with `ocw-bot
net-verdict` against the profile's thresholds and kept as
OUT/web-mp-<time>-{browser,desktop}-net.json; `--overlay` turns the
network overlay on in both apps (`net.overlay on`).

Exits 0 when the browser joined over WebTransport (read where asked), saw at least --riders
other riders, rode, the server applied its inputs (the browser rider's
power on the server, `last_input_seq`, WebTransport datagrams in the
server statistics) and the bots saw the browser rider; 1 otherwise.
"""

import argparse
import datetime
import importlib.util
import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import web_browser  # noqa: E402  (scripts/web_browser.py: the pinned browser)

HERE = os.path.dirname(os.path.abspath(__file__))


def module(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


tw = module("test_web", "test-web.py")


def free_udp_port():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


# A relay's longest life beyond the ride: loading, the desktop's start and end.
RELAY_MAX_S = 3600


class Proc:
    """A child process whose output is collected line by line."""

    def __init__(self, label, cmd, env=None):
        self.label, self.cmd = label, cmd
        self.lines = []
        # Plain log lines (no ANSI colours) to parse.
        env = {**os.environ, "NO_COLOR": "1", **(env or {})}
        self.p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                  text=True, bufsize=1, env=env)
        self.t = threading.Thread(target=self._read, daemon=True)
        self.t.start()

    def _read(self):
        for line in self.p.stdout:
            self.lines.append((time.time(), line.rstrip("\n")))

    def text(self):
        return "\n".join(l for _, l in self.lines)

    def wait_for(self, pattern, timeout):
        deadline = time.time() + timeout
        while time.time() < deadline:
            for _, l in self.lines:
                m = re.search(pattern, l)
                if m:
                    return m
            if self.p.poll() is not None:
                break
            time.sleep(0.05)
        return None

    def stop(self, sig=signal.SIGTERM, timeout=10):
        if self.p.poll() is None:
            self.p.send_signal(sig)
            try:
                self.p.wait(timeout=timeout)
            except subprocess.TimeoutExpired:
                self.p.kill()
                self.p.wait()
        self.t.join(timeout=2)


def start_chromium(a, log):
    w, h = a.size.split("x")
    profile = tempfile.mkdtemp(prefix="ocw-chromium-")
    flags = [
        "--headless=new", "--remote-debugging-pipe", f"--user-data-dir={profile}",
        "--no-first-run", "--no-default-browser-check", "--disable-extensions",
        "--no-proxy-server", "--password-store=basic",
        f"--window-size={w},{h}", "--hide-scrollbars", "--mute-audio",
        # No real microphone either (spec 11.4): a fake capture device.
        "--use-fake-device-for-media-stream",
        "--enable-unsafe-webgpu", "--ignore-gpu-blocklist",
        "--enable-features=Vulkan,WebGPUService",
        "--use-angle=vulkan", "--enable-gpu-rasterization",
        # The test runs in the background: keep the page's timers and
        # frames at full rate.
        "--disable-background-timer-throttling", "--disable-renderer-backgrounding",
        "--disable-backgrounding-occluded-windows",
    ]
    if a.software:
        flags += ["--use-webgpu-adapter=swiftshader", "--enable-unsafe-swiftshader"]
    if a.frame_ms:
        # The page paces its frames itself (?frame-ms=): no vsync to wait for.
        flags += ["--disable-frame-rate-limit", "--disable-gpu-vsync"]
    cmd_r, cmd_w = os.pipe()
    res_r, res_w = os.pipe()
    os.set_inheritable(cmd_r, True)
    os.set_inheritable(res_w, True)

    def child_fds():
        os.dup2(cmd_r, 3)
        os.dup2(res_w, 4)

    proc = subprocess.Popen([a.chromium, *flags, "about:blank"], preexec_fn=child_fds,
                            close_fds=False, stdout=log, stderr=subprocess.STDOUT,
                            env=web_browser.browser_env())
    os.close(cmd_r)
    os.close(res_w)
    cdp = tw.Cdp(proc, cmd_w, res_r)
    targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
    page = next(t for t in targets if t["type"] == "page")
    cdp.session = cdp.call("Target.attachToTarget",
                           {"targetId": page["targetId"], "flatten": True},
                           session=False)["sessionId"]
    for m in ("Runtime.enable", "Log.enable", "Page.enable"):
        cdp.call(m)
    cdp.call("Emulation.setDeviceMetricsOverride",
             {"width": int(w), "height": int(h), "deviceScaleFactor": 1, "mobile": False})
    return proc, cdp, profile, flags


def server_rider_lines(server, name):
    """The server's once-a-second lines of rider `name`: (power, distance km)."""
    out = []
    for _, l in server.lines:
        if f"name={name} " not in l and not l.endswith(f"name={name}"):
            continue
        p = re.search(r"power_w=([\d.]+)", l)
        d = re.search(r'distance_km="?([\d.]+)', l)
        if p and d:
            out.append((float(p.group(1)), float(d.group(1))))
    return out


def record_video(cdp, base, seconds):
    """Screenshots for `seconds` into BASE.mp4 at the rate they came (None
    without ffmpeg or frames)."""
    frames = base + "-frames"
    os.makedirs(frames, exist_ok=True)
    t0 = time.time()
    n = 0
    while time.time() - t0 < seconds:
        cdp.screenshot(os.path.join(frames, f"{n:04d}.jpg"))
        n += 1
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg or n < 2:
        return None
    rate = max(1, round(n / (time.time() - t0)))
    mp4 = base + ".mp4"
    r = subprocess.run([ffmpeg, "-y", "-loglevel", "error", "-framerate", str(rate),
                        "-i", os.path.join(frames, "%04d.jpg"), "-c:v", "libx264", "-pix_fmt", "yuv420p",
                        "-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2", mp4])
    shutil.rmtree(frames, ignore_errors=True)
    return mp4 if r.returncode == 0 else None


# The network profiles of the relay (ocw_server::netsim, spec 11.4.2 Q5,
# 6.2.1).
PROFILES = ("lan", "home-wifi", "mobile-4g", "transatlantic", "bad", "reference", "reordering", "drop-5s")

# The desktop rider's profile in these runs (a made-up rider with its own
# look, not the default one: the pictures vary the riders, CLAUDE.md).
DESKTOP_RIDERS = """active = "{name}"

[[rider]]
name = "{name}"
weight_kg = 61.0
ftp_w = 240
bike = "gravel"
frame_color = "#00897B"
jersey_color = "#FDD835"
helmet_color = "#F2F2EE"
kit = "chevrons"
"""


def frame_record(perf):
    """The frame-time record's numbers for the run's summary (spec 11.4.2
    S8): p50 / p99 frame time, 1 % low, hitches a minute and their causes,
    the verdict of the frame-rate rules (a warning only)."""
    s = (perf or {}).get("summary") or {}
    if not s:
        return None
    return {
        "app": (perf.get("meta") or {}).get("app"), "gpu": (perf.get("meta") or {}).get("gpu"),
        "p50_ms": s.get("p50_ms"), "p99_ms": s.get("p99_ms"), "low1_fps": s.get("low1_fps"),
        "hitches_per_min": s.get("hitches_per_min"), "big_hitches": s.get("big_hitches"),
        "causes": s.get("causes"), "verdict": perf.get("verdict"),
        "failed": [c["name"] for c in perf.get("checks", []) if not c.get("pass")],
    }


def desktop_net(log):
    """The desktop app's `net.stats json` line from its log (None without)."""
    if not os.path.exists(log):
        return None
    found = None
    for line in open(log, errors="replace"):
        i = line.find("NET-JSON ")
        if i >= 0:
            try:
                found = json.loads(line[i + len("NET-JSON "):].strip())
            except ValueError:
                pass
    return found


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web")
    p.add_argument("--bin", default="target/release", help="where ocw-server and ocw-bot are")
    p.add_argument("--seconds", type=float, default=30.0,
                   help="seconds the browser rides after it joined")
    p.add_argument("--riders", type=int, default=2, help="ocw-bot riders over native QUIC")
    p.add_argument("--no-wt-bot", action="store_true",
                   help="no ocw-bot rider over WebTransport (the native comparison)")
    p.add_argument("--name", default="Browser")
    p.add_argument("--desktop-name", default="Desktop")
    p.add_argument("--desktop-size", default="1280x720", help="the desktop app's window (drive.sh OCW_SIZE)")
    p.add_argument("--desktop-mode", default="shot", choices=("shot", "shot-wayland"),
                   help="drive.sh mode of the desktop app: shot (X11, software Vulkan) or shot-wayland "
                        "(headless weston, the GPU on marge: the frame rate a rider has)")
    p.add_argument("--desktop", action="store_true",
                   help="also a desktop client (ocw-desktop --server, headless X11 via "
                        ".claude/skills/run-ocw/drive.sh) in the session, with its screenshot")
    p.add_argument("--timeout", type=float, default=120.0)
    p.add_argument("--time", default="noon",
                   help="the time machine once the browser joined (console `time …`; the server "
                        "runs with --time-control anyone), '' for the real time")
    p.add_argument("--chromium", default=None,
                   help="the browser (default: OCW_BROWSER, else the pinned Chromium of `make deps-browser`,"
                        " else the system's chromium; scripts/web_browser.py)")
    p.add_argument("--size", default="1280x720")
    p.add_argument("--software", action="store_true")
    p.add_argument("--net-worker", default="default", choices=("default", "on", "off", "refuse"),
                   help="who reads the game's WebTransport connection (10G B3 worker): the page's "
                        "default (the page's thread; the bridge in the worker), the network worker "
                        "(on), the page's thread (off), or the worker refuses and the page's thread "
                        "takes over (refuse: the fallback)")
    p.add_argument("--frame-ms", type=float, default=0.0,
                   help="pace the page's frames to this many ms each (40: a slow machine at 25 fps); "
                        "Chromium then draws without its frame limit")
    p.add_argument("--tag", default="", help="added to the output names")
    p.add_argument("--net-profile", default="",
                   help="every client through ocw-bot relay with this network profile (spec 6.2.1 N12)")
    p.add_argument("--relay-seed", type=int, default=1)
    p.add_argument("--clock-offset", type=float, default=0.0,
                   help="the relay's clock offset for the profile's outages (mobile-4g: 100 puts its "
                        "first 1 s outage 20 s into the run)")
    p.add_argument("--overlay", action="store_true", help="the network overlay on (net.overlay on)")
    p.add_argument("--browser-cmd", action="append", default=[],
                   help="a console command for the browser once it joined (repeatable)")
    p.add_argument("--desktop-seconds", type=float, default=0.0,
                   help="how long the desktop app rides before its screenshot (default: --seconds - 5, "
                        "at least 10; with --net-profile --seconds + 25)")
    p.add_argument("--video", type=float, default=0.0,
                   help="after the measurement, record this many seconds of the ride as OUT/web-mp-<time>.mp4 "
                        "(screenshots in a row, ffmpeg)")
    a = p.parse_args()
    a.chromium = a.chromium or web_browser.find()
    missing = tw.web_serve().missing_build(a.dir, ["ocw_web_bg.wasm"])
    if missing:
        sys.exit(missing)
    if a.net_profile and a.net_profile not in PROFILES:
        sys.exit(f"--net-profile: one of {', '.join(PROFILES)}")
    for f in (os.path.join(a.bin, "ocw-server"), os.path.join(a.bin, "ocw-bot")):
        if not os.path.exists(f):
            sys.exit(f"{f} missing: run `make web` and `cargo build --release -p ocw-server -p ocw-bot`")
    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(a.out, "web-mp-" + stamp + (f"-{a.tag}" if a.tag else ""))
    work = tempfile.mkdtemp(prefix="ocw-web-mp-")
    quic, wt = free_udp_port(), free_udp_port()
    stats_file = os.path.join(work, "server-stats.json")
    info_file = os.path.join(work, "web.json")
    # The bots ride until the server shuts down (then they report).
    bot_seconds = 0
    summary = {"ok": False, "seconds": a.seconds, "riders": a.riders,
               "browser": web_browser.describe(a.chromium)}
    lines = []
    procs = []
    # A TERM (remote.sh's client ended, a `timeout`) unwinds through the
    # `finally` below instead of leaving the children behind.
    ended = []

    def on_term(*_):
        ended.append(True)
        sys.exit(143)
    signal.signal(signal.SIGTERM, on_term)
    server = bots = wt_bot = desktop = None
    proc = cdp = profile = httpd = None
    log = open(base + ".log", "w")
    try:
        server = Proc("server", [
            os.path.join(a.bin, "ocw-server"), "--listen", f"127.0.0.1:{quic}",
            "--webtransport", f"127.0.0.1:{wt}", "--web-info-file", info_file,
            "--stats-file", stats_file, "--test-route", "hills", "--bots", "0",
            "--time-control", "anyone"])
        procs.append(server)
        if not server.wait_for(r"listening \(WebTransport", 20):
            raise RuntimeError("the server did not start:\n" + server.text())
        info = json.load(open(info_file))
        summary["webtransport"] = {k: info[k] for k in ("url", "cert_hash", "not_after_unix_s")}
        # The relays (spec 6.2.1 N12): every client goes through one.
        quic_in, wt_in = quic, wt
        if a.net_profile:
            quic_in, wt_in = free_udp_port(), free_udp_port()
            for label, port_in, port_up, seed in (("relay-quic", quic_in, quic, a.relay_seed),
                                                  ("relay-wt", wt_in, wt, a.relay_seed + 1000)):
                relay = Proc(label, [
                    os.path.join(a.bin, "ocw-bot"), "relay", "--listen", f"127.0.0.1:{port_in}",
                    "--upstream", f"127.0.0.1:{port_up}", "--profile", a.net_profile,
                    "--seed", str(seed), "--clock-offset", str(a.clock_offset),
                    # Ends by itself in any case (even after a KILL of this script).
                    "--seconds", str(RELAY_MAX_S + a.seconds),
                    "--stats-file", os.path.join(work, label + ".json")])
                procs.append(relay)
                if not relay.wait_for(r"ocw-bot relay: profile", 10):
                    raise RuntimeError("the relay did not start:\n" + relay.text())
            info["url"] = info["url"].replace(f":{wt}", f":{wt_in}")
            info["query"] = info["query"].replace(f":{wt}", f":{wt_in}").replace(f"%3A{wt}", f"%3A{wt_in}")
            summary["net_profile"] = a.net_profile
        follow = ["--follow", a.name]
        bots = Proc("bots-quic", [
            os.path.join(a.bin, "ocw-bot"), "--server", f"127.0.0.1:{quic_in}", "--insecure-dev",
            "--riders", str(a.riders), "--seconds", str(bot_seconds), "--route", "hills",
            "--label", "quic", "--name-prefix", "quic", *follow])
        procs.append(bots)
        if not a.no_wt_bot:
            wt_bot = Proc("bot-webtransport", [
                os.path.join(a.bin, "ocw-bot"), "--server", info["url"],
                "--server-cert", info["cert_hash"], "--riders", "1",
                "--seconds", str(bot_seconds), "--route", "hills", "--label", "webtransport",
                "--name-prefix", "wt", "--index", str(a.riders), *follow])
            procs.append(wt_bot)

        if a.desktop:
            # Started now, it rides while the browser loads and rides; its
            # screenshot comes after DELAY s, its network numbers 5 s
            # before (`net.stats json` into its log; a busy machine's game
            # clock runs a little late).
            delay = a.desktop_seconds or (a.seconds + 90 if a.net_profile else max(10, a.seconds - 5))
            extra = ["--at", f"{int(delay) - 5}=net.stats json",
                     # Its frame-time record (spec 11.4.2 S8).
                     "--perf-log", base + "-desktop-perf"]
            if a.overlay:
                extra += ["--cmd", "net.overlay on"]
            cfg = os.path.join(work, "desktop-config")
            os.makedirs(cfg, exist_ok=True)
            with open(os.path.join(cfg, "riders.toml"), "w") as f:
                f.write(DESKTOP_RIDERS.format(name=a.desktop_name))
            desktop = Proc("desktop", [
                os.path.join(HERE, "..", ".claude", "skills", "run-ocw", "drive.sh"), a.desktop_mode,
                base + "-desktop.jpg", str(int(delay)), "--", "--server", f"127.0.0.1:{quic_in}",
                "--insecure-dev", "--virtual", "--route", "hills", "--name", a.desktop_name,
                *extra], env={"OCW_CONFIG_DIR": cfg, "OCW_SIZE": a.desktop_size,
                              "OCW_PROFILE": os.environ.get("OCW_PROFILE", "release")})
            procs.append(desktop)
            if a.net_profile:
                # The browser starts once the desktop rides, so both ride
                # (and measure) together.
                if not server.wait_for(rf"rider joined rider=#\d+ name={re.escape(a.desktop_name)}", 600):
                    raise RuntimeError("the desktop app did not join:\n" + desktop.text()[-3000:])
        stats = {}
        httpd = tw.web_serve().server(a.dir, stats=stats)
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        query = f"{info['query']}&name={a.name}&route=hills"
        if a.net_worker != "default":
            query += f"&net-worker={a.net_worker}"
        if a.frame_ms:
            query += f"&frame-ms={a.frame_ms:g}"
        url = tw.with_reports(f"http://127.0.0.1:{httpd.server_address[1]}/?{query}")
        summary["url"] = url
        proc, cdp, profile, flags = start_chromium(a, log)
        summary["flags"] = flags
        t0 = time.time()
        cdp.call("Page.navigate", {"url": url})
        joined = connected = None
        errors = []
        last = {}
        shot_at = None
        deadline = t0 + a.timeout + a.seconds
        seen = 0
        net = None
        while time.time() < deadline:
            cdp.pump(0.2)
            for e in cdp.events[seen:]:
                now = time.time() - t0
                if e["method"] == "Runtime.consoleAPICalled":
                    text = tw.console_text(e)
                    lines.append(f"[browser] {now:7.2f} s  {e['params'].get('type', 'log'):7} {text}")
                    if "WebTransport: connected" in text and connected is None:
                        connected = now
                    if "joined the remote server" in text and joined is None:
                        joined = now
                        if a.time:
                            cdp.eval(f"window.ocw && window.ocw.console('time {a.time}')")
                        if a.overlay:
                            cdp.eval("window.ocw && window.ocw.console('net.overlay on')")
                        for c in a.browser_cmd:
                            cdp.eval(f"window.ocw && window.ocw.console({json.dumps(c)})")
                    if "remote server running" in text:
                        last = dict(re.findall(r'(\w+)\s*=\s*"?([\w.]+)', text))
                    if e["params"].get("type") == "error":
                        errors.append(text)
                elif e["method"] == "Runtime.exceptionThrown":
                    d = e["params"]["exceptionDetails"]
                    text = d.get("exception", {}).get("description") or d.get("text", "")
                    if "Using exceptions for control flow" not in text:
                        errors.append(text)
                    lines.append(f"[browser] {now:7.2f} s  EXCEPTION {text}")
                elif e["method"] == "Log.entryAdded":
                    entry = e["params"]["entry"]
                    lines.append(f"[browser] {now:7.2f} s  {entry['level']:7} [{entry['source']}] {entry['text']}")
            seen = len(cdp.events)
            now = time.time() - t0
            if joined is None and now > a.timeout:
                break
            if joined is not None and now >= joined + a.seconds:
                # The frame rate the page drew at (2 s of window.ocwFrames).
                summary["frames_per_s"] = cdp.eval(
                    "new Promise(r => { const f = window.ocwFrames, t = performance.now();"
                    " setTimeout(() => r((window.ocwFrames - f) * 1000 / (performance.now() - t)), 2000); })",
                    await_promise=True)
                net = cdp.eval("window.ocw && window.ocw.netStats ? window.ocw.netStats() : ''")
                # The page's frame-time record (spec 11.4.2 S5 / S8): asked
                # once, renewed a second later.
                frames = ""
                if cdp.eval("!!(window.ocw && window.ocw.frames)"):
                    cdp.eval("window.ocw.frames()")
                    cdp.pump(1.6)
                    frames = cdp.eval("window.ocw.frames()") or ""
                summary["browser_frames"] = frame_record(json.loads(frames)) if frames.startswith("{") else None
                summary["screenshot"] = cdp.screenshot(base + ".jpg")
                shot_at = now
                if a.video:
                    # After the measurement (the screenshots slow the page):
                    # a short video of the ride from screenshots in a row.
                    summary["video"] = record_video(cdp, base, a.video)
                break
            if any("Disconnected" in x or "WebTransport: closed" in x for x in errors):
                break
        summary.update({"connected_s": connected, "joined_s": joined, "screenshot_s": shot_at,
                        "browser_last": last, "errors": errors})
        browser = json.loads(net) if net else {}
        summary["browser"] = browser
        if shot_at is None:
            summary["screenshot_failed"] = cdp.screenshot(base + "-failed.jpg")
    except Exception as e:  # noqa: BLE001 – reported in the summary
        summary["error"] = repr(e)
    finally:
        if cdp is not None:
            try:
                cdp.send("Browser.close", session=False)
                proc.wait(timeout=10)
            except Exception:  # noqa: BLE001
                proc.kill()
        if httpd is not None:
            httpd.shutdown()
        if profile:
            shutil.rmtree(profile, ignore_errors=True)
        if ended:  # no reports to wait for
            for pr in procs:
                pr.stop(timeout=3)
        if a.desktop and desktop is not None:
            try:
                desktop.p.wait(timeout=a.seconds + 300)
            except subprocess.TimeoutExpired:
                desktop.stop(signal.SIGKILL)
        # The server (its statistics; it closes every connection), then the
        # bots end on their own with their reports.
        if server is not None:
            server.stop(signal.SIGTERM, timeout=15)
        for b in (bots, wt_bot):
            if b is not None:
                try:
                    b.p.wait(timeout=20)
                except subprocess.TimeoutExpired:
                    pass
                b.stop(signal.SIGKILL)
        # Whatever still runs: the relays (they never end on their own –
        # 44 of them were left on a build machine by 2026-12-24) and, after
        # an early end, the rest.
        for pr in procs:
            pr.stop()

    # What the server saw.
    srv = {}
    if os.path.exists(stats_file):
        srv = json.load(open(stats_file))
    browser_on_server = server_rider_lines(server, a.name) if server else []
    summary["server"] = {
        "joined": srv.get("joined"), "web_sessions": srv.get("web_sessions"),
        "web_messages_in": srv.get("web_messages_in"), "web_datagrams_in": srv.get("web_datagrams_in"),
        "peak_riders": srv.get("peak_riders"), "max_late_ms": srv.get("max_late_ms"),
        "browser_power_w": sorted({p for p, _ in browser_on_server}),
        "browser_distance_km": [browser_on_server[0][1], browser_on_server[-1][1]] if browser_on_server else None,
    }
    # What the bots saw (and their snapshot timing).
    reports = []
    for b in (bots, wt_bot):
        if b is None:
            continue
        for r in b.text().splitlines():
            if "OCW-BOT-REPORT " in r:
                reports.append(json.loads(r.split("OCW-BOT-REPORT ", 1)[1]))
    bot_riders = [r for rep in reports for r in rep["riders"]]
    summary["bots"] = [{
        "name": r["name"], "label": rep["label"], "snapshots": r["snapshots"],
        "saw_browser": a.name in r.get("others_seen", []), "others_seen": r.get("others_seen"),
        "timing": r.get("timing"), "rtt_ms_max": r.get("rtt_ms_max"),
    } for rep in reports for r in rep["riders"]]
    # Browser vs native: interval, jitter and age of the snapshots.
    def pick(t):
        if not t:
            return None
        return {k: round(t[k], 2) if isinstance(t.get(k), float) else t.get(k) for k in (
            "snapshots", "stale", "interval_mean_ms", "jitter_ms", "interval_p95_ms",
            "interval_p99_ms", "interval_max_ms", "age_mean_ms", "age_p95_ms", "age_max_ms")}
    summary["timing"] = {
        "browser_webtransport": pick(summary.get("browser", {}).get("timing")),
        **{f"bot_{b['label']}_{b['name']}": pick(b["timing"]) for b in summary["bots"]},
    }
    b = summary.get("browser", {})
    # Who read the connection, how long the worker's messages waited for
    # the page, and how smoothly the riders moved (10G B3 worker).
    summary["reader"] = b.get("reader")
    summary["worker"] = b.get("worker")
    summary["motion"] = b.get("motion")
    want_reader = "worker" if a.net_worker == "on" else "main thread"
    others = b.get("others_seen") or []
    checks = {
        f"the connection was read on the {want_reader}": b.get("reader") == want_reader,
        "browser joined over WebTransport": summary.get("joined_s") is not None,
        f"browser saw >= {a.riders} other riders": len(others) >= a.riders,
        "browser rode": float(b.get("distance_m") or 0) > 20,
        "server applied the browser's inputs (last_input_seq)": (b.get("acked_seq") or 0) > 20,
        "server rode the browser rider at its power": 200.0 in summary["server"]["browser_power_w"],
        "server got WebTransport datagrams": (srv.get("web_datagrams_in") or 0) > 20,
        "server saw the browser join": a.name in (srv.get("joined") or []),
        "every bot saw the browser rider": bool(bot_riders) and all(
            a.name in r.get("others_seen", []) for r in bot_riders),
        "screenshot": summary.get("screenshot") is not None,
        **({"browser saw the desktop rider": a.desktop_name in others,
            "server saw the desktop join": a.desktop_name in (srv.get("joined") or []),
            "desktop screenshot": os.path.exists(base + "-desktop.jpg")} if a.desktop else {}),
        "no browser errors": not summary.get("errors") and "error" not in summary,
    }
    # The network profile's thresholds (spec 6.2.1 N12) on what the
    # browser and the desktop app measured.
    if a.net_profile:
        clients = []
        if b.get("net"):
            with open(base + "-browser-net.json", "w") as f:
                json.dump(b["net"], f, indent=2)
            clients.append(f"browser={base}-browser-net.json")
        if a.desktop:
            dnet = desktop_net(base + "-desktop.log")
            summary["desktop_net"] = dnet
            if dnet:
                with open(base + "-desktop-net.json", "w") as f:
                    json.dump(dnet, f, indent=2)
                clients.append(f"desktop={base}-desktop-net.json")
        r = subprocess.run([os.path.join(a.bin, "ocw-bot"), "net-verdict", "--profile", a.net_profile,
                            *clients], capture_output=True, text=True)
        lines.append("\n--- net-verdict ---\n" + r.stdout + r.stderr)
        verdict = next((json.loads(l.split(" ", 1)[1]) for l in r.stdout.splitlines()
                        if l.startswith("OCW-NET-VERDICT ")), None)
        summary["net_verdict"] = verdict
        summary["relays"] = {k: json.load(open(os.path.join(work, k + ".json")))
                             for k in ("relay-quic", "relay-wt")
                             if os.path.exists(os.path.join(work, k + ".json"))}
        checks[f"the {a.net_profile} profile's thresholds (ocw-bot net-verdict)"] = bool(
            verdict and verdict.get("pass"))
        if a.desktop:
            checks["the desktop measured its network numbers"] = bool(summary.get("desktop_net"))
    # The camera clients' frame-time records (spec 11.4.2 S8): reported,
    # never a failed check (frame-rate numbers warn only, 11.4.2 Q3).
    if a.desktop:
        perf = os.path.join(base + "-desktop-perf", "perf.json")
        summary["desktop_frames"] = frame_record(json.load(open(perf))) if os.path.exists(perf) else None
    summary["checks"] = checks
    summary["ok"] = all(checks.values())
    for pr in procs:
        lines.append(f"\n--- {pr.label}: {' '.join(pr.cmd)} ---")
        lines.extend(l for _, l in pr.lines)
    log.write("\n".join(lines) + "\n")
    log.write("\n--- summary ---\n" + json.dumps(summary, indent=2) + "\n")
    log.close()
    with open(base + ".json", "w") as f:
        json.dump(summary, f, indent=2)
    shutil.rmtree(work, ignore_errors=True)
    print(json.dumps({k: summary.get(k) for k in (
        "ok", "checks", "joined_s", "browser_last", "server", "timing", "reader", "worker", "motion",
        "frames_per_s", "errors", "error")}, indent=2))
    print(f"log: {base}.log  screenshot: {summary.get('screenshot')}")
    sys.exit(0 if summary["ok"] else 1)


if __name__ == "__main__":
    main()
