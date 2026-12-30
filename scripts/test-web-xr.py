#!/usr/bin/env python3
"""The browser app in VR, in an emulated headset (spec §14 Phase 14, 14I W1; §11.4).

    scripts/test-web-xr.py [--out test-output/web-xr] [--dir target/web]
                           [--chromium chromium] [--size 1280x720]

Needs the WebXR build (`make web-xr`: target/web/ocw_web_webxr.js). That
build trusts developer keys only: it refuses the published maps ("unknown
root key"). For a published (streamed) map use the preview build, which
trusts the web preview's key:

    make web-preview-xr
    scripts/test-web-xr.py --dir target/web-preview-xr \\
        --query 'world=https://ocw-files.newk.it/worlds/earth/root.json%2347.141,9.521&free=1&bots=0'

(`make test-web-xr XR_STREAMED=1`; it needs the internet). Headless
Chromium has no headset, so the page gets the **Immersive Web Emulation
Runtime** (iwer 2.7.0, MIT, Meta – the runtime inside the Immersive Web
Emulator extension 2.x; `scripts/fetch-iwer.sh`) injected before it loads,
with its Oculus Quest 1 profile in stereo. The extension itself is not used:
its controls are a DevTools panel, which a headless browser has not; the
runtime is driven from here instead (`window.ocwXrDevice`: the headset's
position, orientation and visibility). The emulator's device frames run on
the display's clock (the real requestAnimationFrame), as a headset's
compositor does – never on the page's, which the app takes over during the
session.

On the test route (no bots, 150 W, noon, clear) it checks:

  1. the page offers Enter VR (isSessionSupported) – `-flat.jpg` – and the
     sensor bridge's pairing panel (14I Q7 (b)): a code typed and Pair
     pressed starts the bridge (`-pair.jpg`; no desktop app runs here, so
     it stays connecting);
  2. a click on it starts the session: two eye cameras side by side with
     the views' projections and poses, the app stepped from the XR frames,
     the canvas copied into a framebuffer of our own standing in for the
     headset's opaque framebuffer (`xrcopy=msaa`: multisampled, RGB and
     larger than the canvas, as a headset's may be; `--copy fbo` the plain
     RGBA one of before) – the copy DRAWS into it, the picture read back
     from it is not black, and the page's self-check saw a lit picture
     without GL errors (the black headset of 2026-12-09) – `-xr-view.jpg` (the emulated
     view: both eyes), `-xr-left.jpg`, `-xr-right.jpg`, `-xr-copy.png` (the
     copy read back);
  3. head tracking: the headset turned 40° left and tilted 25° down – the
     eyes follow (the app's eye poses) and the picture changes –
     `-xr-turned.jpg`, `-xr-down.jpg`; a short sweep as `-xr-sweep.mp4`
     (ffmpeg) with its frames;
  4. the frame timing in the emulator (a sanity number only: the headset's
     comes in W4); the beacon queued its report for the desktop;
  4b. the reference space (14I Q8 (a)): `local-floor`; the eyes as high
     above the road as the emulated head above the floor (seated 1.45 m,
     then 1.70 m out of the saddle – `-xr-standing.jpg`), across the ground
     at the rider's eye point; the saddle and eye heights of the profile;
  4c. W2 / W3 (14I): no flat HUD over the eyes (the default UI camera draws
     into a picture), the bike computer on the bars in both eyes with the
     controllers in view – the head tilted down at the bars, the Touch
     controllers held in front: `-xr-computer-left.jpg` / `-right.jpg`;
     the Quest 1's user agent runs the `quest1` level (and `low` again
     after); the right stick forward rides faster; the left stick's press
     opens the menu as a panel in the world (`-xr-menu-left.jpg`), B closes
     it; a left-eye picture for the beacon (`-xr-beacon-shot.jpg`, ≤ 16 KB)
     queued over the bridge;
  5. visible-blurred and back; exit: the flat view again, the window's
     frames run on – `-after.jpg`;
  5b. the old straight blit (`xrdraw=blit`) into the headset-like
     framebuffer is refused by WebGL – the black headset with the ride's
     sound – and the page no longer leaves it silent: the session ends by
     itself with the reason, on the page (`-blit-stopped.jpg`) and in the
     log;
  6. without the emulator the page says why there is no VR and shows no
     button – `-unsupported.jpg`;
  7. a copy of the VR preview site (config.json's build "… WebXR", only the
     WebXR module) opened without xr=1 loads the WebXR build and offers VR.
  8. (in between) the VR profile (14I *Profiling*): its report lines and
     the session's summary in the console, and its switches (plants hidden,
     half render scale) while a session runs –
     `-quest3-half-no-plants.jpg`.

`--sweep` runs only the profile's A/B sweep instead, in the emulated
Quest 3 (`--flat`: in the flat WebGL 2 page), and writes the profile's
lines to OUT/profile-<time>-vr.txt / -flat.txt (`--query` picks the scene).

After 4c also the log on a panel in the headset (`-xr-log.jpg`,
`-xr-log-left.jpg`, `-xr-log-scrolled-left.jpg`): the right stick's click
held opens and closes it, the left stick scrolls.

Before all of these, the headset's side of the picture (scripts/
web_xr_headset.js; `--only headset` runs just this): real targets that exist
only inside the XR frame, read by the test itself at the end of each frame –
`-headset-<case>.png` is what the headset got:

  a. an opaque framebuffer as the WebXR spec has it: the ride arrives;
  b. the Quest 3 of 2026-12-09 – the opaque framebuffer without a colour
     attachment (0x8CD7, draws 0x506), no projection layers: nothing can
     arrive, and the page says so (never "ok") and ends the session with
     the reason;
  c. the same with projection layers: the ride arrives through them;
  d. the same, starting on the opaque framebuffer (`xrlayer=webgl`): the
     page switches to the projection layer by itself;
  e. a broken projection layer: back to the opaque framebuffer;
  f. the GPU pack state as the app's own readback (the ride photo of a
     streamed ride) leaves it: the page still reads its picture.

After them the start of a session (scripts/web_xr_start.js; `--only start`
runs just this; the Quest 3 of 2026-12-26, where a question left open kept
the first frame from ever being asked for; 14I *A start that hung*):

  a. `rate-never`: updateTargetFrameRate() never settles – frames come all
     the same;
  b. `rate-refused`: it is refused – a line in the log, the ride goes on;
  c. `no-frames`: the headset delivers none – the session ends naming the
     last step and its visibility, the flat ride goes on, and a second
     press of Enter VR (the headset well again) rides, without a reload –
     `-start-no-frames.jpg`, `-start-again.jpg`;
  d. `hidden`: granted behind a system dialog for longer than the limit –
     not ended, said in the log, and the ride comes when it is visible.

Then Enter VR over the flat ride (14I *Enter VR at junctions*;
`--only enter` runs just this, with --query also on the earth map): a rider
standing at a junction (without one there `dev.junction 3`) and one riding
for --seconds, in a desktop window, a headset's flat browser windows and a
phone held either way. The built-in routes have no junctions, so the ride
shows and clears a choice once. A ride on a map keeps its own choices.
The button and the bridge's are there at every look,
whole, pressable all over themselves, and touch neither the choice nor the
numbers, the navi or the elevation profile; a press while the arrows show
starts the session – `-enter-<window>-standing.jpg`, `-enter-riding.jpg`.

Each state is waited for as the page reports it (app started, offered, the
world drawn, entered, the verdict), with generous limits; a state that
never comes is named on stderr and in the summary ("never").

OUT/web-xr-<time>.json / .log: the summary, the console. Exits 0 when all
of it holds. Uncaught page errors fail both full and single-case runs.
"""

import argparse
import base64
import datetime
import importlib.util
import json
import math
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import web_browser  # noqa: E402  (scripts/web_browser.py: the pinned browser)

HERE = os.path.dirname(os.path.abspath(__file__))
RENDER_ERRORS = ("Caught rendering error", "Quitting the application", "panicked at")
# A world the build's trust roots do not cover (ocw-world `VerifyError`).
REFUSED = "unknown root key"
REFUSED_HELP = ("the build in {dir} refuses this world (unknown root key). `make web-xr` trusts developer keys"
                " only; the published maps are signed with the web preview's key. Use the preview build:"
                " `make web-preview-xr`, then --dir target/web-preview-xr (or `make test-web-xr XR_STREAMED=1`).")
# The longest each state is waited for (s). They are limits, not pauses: a
# wait ends as soon as the page reports the state.
STARTED_S, OFFERED_S, DRAWN_S, ENTERED_S, VERDICT_S, ENDED_S = 240, 60, 300, 120, 120, 60


def test_web():
    """scripts/test-web.py as a module (Cdp, the server, console lines)."""
    spec = importlib.util.spec_from_file_location("test_web", os.path.join(HERE, "test-web.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def emulator_script(iwer_path, eye_height, profile="oculusQuest1"):
    """The init script: the display's clock for the emulator, iwer with the
    `profile` (Quest 1; `metaQuest3` for the standalone level) in stereo,
    the headset at `eye_height` m."""
    src = open(iwer_path, encoding="utf-8").read()
    for a, b in (("globalThis.requestAnimationFrame(", "globalThis.ocwDisplayRaf("),
                 ("globalThis.cancelAnimationFrame(", "globalThis.ocwDisplayCaf(")):
        if src.count(a) != 1:
            sys.exit(f"iwer: expected one {a} (another version? see scripts/fetch-iwer.sh)")
        src = src.replace(a, b)
    return (
        "window.ocwDisplayRaf = window.requestAnimationFrame.bind(window);\n"
        "window.ocwDisplayCaf = window.cancelAnimationFrame.bind(window);\n"
        + src + "\n"
        f"window.ocwXrDevice = new IWER.XRDevice(IWER.{profile}, {{stereoEnabled: true}});\n"
        "window.ocwXrDevice.installRuntime({forceInstall: true});\n"
        f"window.ocwXrDevice.position.set(0, {eye_height}, 0);\n"
        # iwer takes XRView.requestViewportScale but ignores it in
        # getViewport; a headset applies it (the profile's render scale).
        "{ const ask = XRView.prototype.requestViewportScale, vp = XRWebGLLayer.prototype.getViewport;\n"
        "  XRView.prototype.requestViewportScale = function (s) { this.ocwScale = s; return ask.call(this, s); };\n"
        "  XRWebGLLayer.prototype.getViewport = function (view) { const r = vp.call(this, view), s = view.ocwScale || 1;\n"
        "    return s === 1 ? r : {x: r.x, y: r.y, width: Math.floor(r.width * s), height: Math.floor(r.height * s)}; }; }\n"
    )


# The headset's side (see the top): case → (opaque, layers, query).
HEADSETS = {
    "opaque": ("ok", False, ""),
    "quest3-no-layers": ("noattach", False, ""),
    "quest3-layers": ("noattach", "ok", ""),
    "quest3-switch": ("noattach", "ok", "&xrlayer=webgl"),
    "broken-layers": ("ok", "broken", ""),
    "after-a-readback": ("ok", False, ""),
}


def headset_ride(run, a, name, first, lines):
    """One ride into the fake headset, each state waited for as the page
    reports it: (why a state never came or None, the seconds to each)."""
    t0, t = time.time(), {}
    world = "world=" in a.query
    offered = lambda: run.page_xr().get("state") == "offered"  # noqa: E731

    def drawn():
        # Enter VR is open (`prepared_s`), the eyes' view is warm, and it is
        # the world asked for.
        return run.page_xr().get("prepared_s") is not None and run.xr().get("warm_ready") \
            and (not world or any("world load: session started" in s for s in lines[first:]))

    def judged():
        page = run.page_xr()
        health = page.get("health") or {}
        status = any("ocw-xr: status {" in s for s in lines[first:])
        return bool(health.get("judged")) and health.get("picture") == "ok" and status

    steps = [("app", "the app started", lambda: run.ticking, STARTED_S),
             ("offered", "offered (Enter VR on the page)", offered, OFFERED_S)]
    for key, what, cond, limit in steps:
        why = run.reach(what, cond, limit)
        if why:
            return why, t
        t[key] = round(time.time() - t0, 1)
    for line in ("weather.transition instant", "weather clear", "time 2026-06-21 12:00", "time pause"):
        run.js(f"window.ocw.console({json.dumps(line)})")
    why = run.reach("the world drawn (the headset view prepared)", drawn, DRAWN_S)
    if why:
        return why, t
    t["drawn"] = round(time.time() - t0, 1)
    run.click("ocw-xr-enter")
    if name == "quest3-no-layers":
        # Nothing can arrive: the page ends the session itself.
        steps = [("ended", "ended by the page", lambda: run.page_xr().get("state") == "ended", VERDICT_S)]
    else:
        steps = [("entered", "entered (frames from the headset)",
                  lambda: (run.page_xr().get("frames") or 0) > 30, ENTERED_S),
                 ("verdict", "a lit picture in the headset (the page's verdict and a status line)",
                  judged, VERDICT_S)]
    for key, what, cond, limit in steps:
        why = run.reach(what, cond, limit)
        if why:
            return why, t
        t[key] = round(time.time() - t0, 1)
    if name != "quest3-no-layers":
        run.js("window.ocwHeadset.picture()")
        why = run.reach("the headset's picture read", lambda: run.js("window.ocwHeadset.png"), 30)
        if why:
            return why, t
    return None, t


def headset_cases(run, cdp, root, a, iwer, base, s, checks, lines):
    """The headset's side of the picture (see the top)."""
    fake = open(os.path.join(HERE, "web_xr_headset.js"), encoding="utf-8").read()
    s["headset"] = {}
    for name, (opaque, layers, extra) in HEADSETS.items():
        cfg = "window.ocwFakeHeadset = " + json.dumps(
            {"opaque": opaque, "layers": layers, "pack": name == "after-a-readback"}) + ";\n"
        script = cdp.call("Page.addScriptToEvaluateOnNewDocument",
                          {"source": emulator_script(iwer, a.eye_height, "metaQuest3") + cfg + fake})["identifier"]
        run.ticking = False
        first = len(lines)
        cdp.call("Page.navigate", {"url": f"{root}?xr=1&{a.query}{extra}"})
        never, t = headset_ride(run, a, name, first, lines)
        page = run.page_xr()
        got = run.json("({frames: ocwHeadset.frames, got: ocwHeadset.got, lit: ocwHeadset.lit,"
                       " way: ocwHeadset.way})") or {}
        png = run.js("window.ocwHeadset.png") or ""
        r = {"headset_got": got, "state": page.get("state"), "output": page.get("output"),
             "tried": page.get("tried"), "failed": page.get("failed"), "health": page.get("health"),
             "seconds": t, "never": never, "memory": run.memory(),
             "log": [t for t in lines[first:] if "ocw-xr:" in t][:40]}
        s["headset"][name] = r
        if never:
            s.setdefault("never", []).append(f"headset {name}: {never}")
            print(f"headset {name}: {never}", file=sys.stderr)
        if png.startswith("data:image/png;base64,"):
            path = f"{base}-headset-{name}.png"
            with open(path, "wb") as f:
                f.write(base64.b64decode(png.split(",", 1)[1]))
            s["shots"]["headset_" + name] = path
        s["shots"]["page_" + name] = run.shot(f"{base}-page-{name}.jpg")
        if run.page_xr().get("state") == "running":
            run.click("ocw-xr-enter")
        run.until(lambda: run.page_xr().get("state") == "ended", ENDED_S)
        cdp.call("Page.removeScriptToEvaluateOnNewDocument", {"identifier": script})
        health = r["health"] or {}
        arrived = not never and (got.get("lit") or 0) > 0.2 and r["state"] == "running" and not r["failed"] \
            and health.get("picture") == "ok"
        status = any("ocw-xr: status {" in t for t in r["log"])
        if name == "quest3-no-layers":
            # Nothing can arrive: never reported as fine, ended with why.
            checks["headset_quest3_failure_is_reported"] = (got.get("got") or 0) == 0 and r["state"] == "ended" \
                and "0x8cd7" in (r["failed"] or "") and health.get("picture") == "not delivered" and status \
                and any('"draw":"0x506","drawStatus":"0x8cd7"' in t for t in r["log"]) \
                and not never \
                and not any("the headset's picture: ok" in t for t in r["log"])
        else:
            checks["headset_gets_the_ride_" + name.replace("-", "_")] = arrived and status
        if name == "after-a-readback":
            checks["self_check_reads_after_the_apps_readback"] = health.get("picture") == "ok" \
                and (health.get("lit") or 0) > 0.2 and not never \
                and not any("not read back" in t for t in r["log"])
        if name == "quest3-switch":
            checks["headset_switches_to_the_projection_layer"] = r["tried"] == ["webgl", "projection"] \
                and got.get("way") == "projection"
        if name == "broken-layers":
            checks["headset_falls_back_to_the_opaque_framebuffer"] = r["tried"] == ["projection", "webgl"] \
                and got.get("way") == "webgl"


# The start of a session (see the top): case → what the headset does.
STARTS = {
    "rate-never": {"rate": "never"},
    "rate-refused": {"rate": "refused"},
    "no-frames": {"rate": "never", "frames": False},
    "hidden": {"rate": "never", "hidden": True},
}
# The page's limit for the first frame is 6 s of visible session time.
HIDDEN_S = 9.0


def start_cases(run, cdp, root, a, iwer, base, s, checks, lines):
    """The start of a session in a headset that leaves questions open."""
    fake = open(os.path.join(HERE, "web_xr_start.js"), encoding="utf-8").read()
    s["start"] = {}
    for name, cfg in STARTS.items():
        script = cdp.call("Page.addScriptToEvaluateOnNewDocument",
                          {"source": emulator_script(iwer, a.eye_height, "metaQuest3")
                           + f"window.ocwFakeStart = {json.dumps(cfg)};\n" + fake})["identifier"]
        run.ticking = False
        first = len(lines)
        # (Nothing here looks at the picture: no waiting for the warm-up.)
        cdp.call("Page.navigate", {"url": f"{root}?xr=1&xrwarm=0&xrcopy={a.copy}&{a.query}"})
        r = s["start"][name] = {"never": None}
        riding = lambda: run.page_xr().get("state") == "running" and (run.page_xr().get("frames") or 0) > 10  # noqa: E731
        flat = lambda: run.js("window.ocwFrames") or 0  # noqa: E731
        log = lambda: [t for t in lines[first:] if "ocw-xr:" in t]  # noqa: E731

        def reach(what, cond, limit, r=r, name=name):
            why = r["never"] or run.reach(what, cond, limit)
            if why and not r["never"]:
                r["never"] = why
                s.setdefault("never", []).append(f"start {name}: {why}")
                print(f"start {name}: {why}", file=sys.stderr)
            return not why

        reach("the app started", lambda: run.ticking, STARTED_S)
        reach("offered (Enter VR on the page)", lambda: run.page_xr().get("state") == "offered", OFFERED_S)
        run.click("ocw-xr-enter")
        key = "start_" + name.replace("-", "_")
        if name in ("rate-never", "rate-refused"):
            ok = reach("frames from the headset", riding, ENTERED_S)
            # Past the limit that ended the Quest 3's session.
            run.wait(8.0)
            r["page"] = run.page_xr()
            ok = ok and riding() and run.js("window.ocwStart.rateAsked") == 72
            steps = [x["step"] for x in r["page"].get("steps") or []]
            checks[key + "_still_rides"] = ok and steps[:4] == [
                "session asked", "session granted", steps[2] if len(steps) > 2 else "", "first frame asked"] \
                and "first frame" in steps
            if name == "rate-refused":
                checks[key + "_is_logged"] = any("not today" in t and "the ride goes on" in t for t in log())
        elif name == "no-frames":
            ok = reach("the session ended by the page", lambda: run.page_xr().get("state") == "ended", 30)
            r["page"] = page = run.page_xr()
            r["note"] = run.js("document.getElementById('ocw-xr-note').textContent") or ""
            failed = page.get("failed") or ""
            checks[key + "_names_the_step"] = ok and "no frame from the headset in 6 s" in failed \
                and "last step: " in failed and "the session is visible" in failed and failed in r["note"]
            f0 = flat()
            run.wait(3.0)
            r["flat_frames_in_3s"] = flat() - f0
            checks[key + "_the_flat_ride_goes_on"] = ok and r["flat_frames_in_3s"] > 3
            s["shots"]["start_no_frames"] = run.shot(f"{base}-start-no-frames.jpg")
            run.js("window.ocwStart.frames(true)")
            run.click("ocw-xr-enter")
            again = ok and run.until(riding, 60)
            run.wait(2.0)
            r["again"] = run.page_xr()
            s["shots"]["start_again"] = run.shot(f"{base}-start-again.jpg")
            checks[key + "_enter_vr_works_again"] = bool(again) and not r["again"].get("failed")
        else:
            ok = reach("the session asked for a frame", lambda: "first frame asked" in (run.page_xr().get("step") or "")
                       or "reference space" in (run.page_xr().get("step") or ""), 60)
            run.wait(HIDDEN_S)
            r["hidden"] = page = run.page_xr()
            checks[key + "_is_not_ended"] = ok and page.get("state") == "running" and not page.get("failed") \
                and page.get("frames") == 0 and any("the session is hidden" in t and "limit waits" in t for t in log())
            run.js("window.ocwStart.show()")
            checks[key + "_then_rides"] = bool(ok and run.until(riding, 60))
            r["page"] = run.page_xr()
        r["log"] = log()[:60]
        if run.page_xr().get("state") == "running":
            run.js("window.ocwXr.exit()")
        run.until(lambda: run.page_xr().get("state") == "ended", ENDED_S)
        cdp.call("Page.removeScriptToEvaluateOnNewDocument", {"identifier": script})


def quat(yaw_deg, pitch_deg):
    """The head turned by yaw (left positive, about +Y), then pitched (up
    positive, about the turned +X): [x, y, z, w]."""
    y, p = math.radians(yaw_deg) / 2, math.radians(pitch_deg) / 2
    qy = (0.0, math.sin(y), 0.0, math.cos(y))
    qx = (math.sin(p), 0.0, 0.0, math.cos(p))
    ax, ay, az, aw = qy
    bx, by, bz, bw = qx
    return (aw * bx + ax * bw + ay * bz - az * by, aw * by - ax * bz + ay * bw + az * bx,
            aw * bz + ax * by - ay * bx + az * bw, aw * bw - ax * bx - ay * by - az * bz)


def pairing_code(ip, slot, secret):
    """A sensor-bridge pairing code (`ocw_bridge::code::PairingCode::compact`:
    the address form, the address, the port slot, the 30-bit secret in
    Crockford base32, a SHA-256 check symbol)."""
    import hashlib
    alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"
    a, b, c, d = (int(x) for x in ip.split("."))
    if (a, b) == (192, 168):
        form, addr, n = 0, (c << 8) | d, 16
    elif a == 10:
        form, addr, n = 1, (b << 16) | (c << 8) | d, 24
    elif a == 172 and 16 <= b <= 31:
        form, addr, n = 2, ((b - 16) << 16) | (c << 8) | d, 20
    else:
        form, addr, n = 3, (a << 24) | (b << 16) | (c << 8) | d, 32
    bits = []
    for value, k in ((form, 2), (addr, n), (slot, 2), (secret, 30)):
        bits += [(value >> i) & 1 for i in range(k - 1, -1, -1)]
    symbols = []
    for i in range(0, len(bits), 5):
        chunk = bits[i:i + 5] + [0] * (5 - len(bits[i:i + 5]))
        symbols.append(int("".join(map(str, chunk)), 2))
    symbols.append(hashlib.sha256(b"ocw-bridge-code" + bytes(symbols)).digest()[0] >> 3)
    s = "".join(alphabet[v] for v in symbols)
    return "-".join(s[i:i + 4] for i in range(0, len(s), 4))


def write_png(path, w, h, rgba_bottom_up):
    """An RGBA PNG from OpenGL's rows (bottom-up); no PIL needed."""
    stride = w * 4
    rows = [rgba_bottom_up[i * stride:(i + 1) * stride] for i in range(h)][::-1]
    raw = b"".join(b"\0" + r for r in rows)

    def chunk(kind, data):
        c = struct.pack(">I", len(data)) + kind + data
        return c + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(png)
    return path


# The windows Enter VR is looked at in: CSS size, a finger's.
WINDOWS = {"desktop": (1280, 800, False), "quest": (1280, 720, True), "quest-wide": (1600, 720, True),
           "quest-narrow": (680, 800, True), "phone": (390, 844, True), "phone-turned": (844, 390, True)}


def enter_cases(run, cdp, url, a, iwer, base, w, h, s, checks):
    """Enter VR over the flat ride, standing at a junction and riding."""
    spec = importlib.util.spec_from_file_location("web_junction", os.path.join(HERE, "test_web_junction.py"))
    wj = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(wj)
    look = lambda: run.json(f"({wj.ENTER})()") or {"bad": ["no answer"]}  # noqa: E731
    script = cdp.call("Page.addScriptToEvaluateOnNewDocument",
                      {"source": emulator_script(iwer, a.eye_height, "metaQuest3")})["identifier"]

    def window(width, height, touch):
        cdp.call("Emulation.setDeviceMetricsOverride",
                 {"width": width, "height": height, "deviceScaleFactor": 1, "mobile": False})
        cdp.call("Emulation.setTouchEmulationEnabled", {"enabled": touch, "maxTouchPoints": 5 if touch else 1})

    def ride(power, touch=False):
        run.ticking = False
        cdp.call("Page.navigate", {"url": f"{url}&power={power}&xrwarm=0&touch={'on' if touch else 'auto'}"})
        if not run.until(lambda: run.ticking, STARTED_S):
            raise RuntimeError("the VR page never started the ride")
        for line in ("weather.transition instant", "weather clear", "time 2026-06-21 12:00", "time pause"):
            run.js(f"window.ocw.console({json.dumps(line)})")
        ready = run.until(lambda: run.page_xr().get("state") == "offered"
                          and run.js("document.getElementById('ocw-status').hidden")
                          and (run.json("JSON.parse(window.ocw.hudLayout() || '{}')") or {}).get("top_panel"), DRAWN_S)
        if not ready:
            raise RuntimeError("the VR page never offered the headset over the ride")
        run.wait(14.0)

    out = s["enter"] = {"standing": {}}
    for name, (width, height, touch) in WINDOWS.items():
        window(width, height, touch)
        ride(0, touch)
        if not look().get("junction"):
            run.js("window.ocw.console('dev.junction 3')")
            out["made_up_junction"] = True
        run.until(lambda: look().get("junction"), 30)
        # At every look for some seconds, not only at the last one.
        looks = []
        for _ in range(12):
            run.wait(0.5)
            looks.append(look())
        out["standing"][name] = looks[-1]
        bad = sorted({b for x in looks for b in x["bad"]})
        out["standing"][name]["bad"] = bad
        checks[f"enter_vr_standing_at_a_junction_{name}"] = not bad and all(
            x.get("junction") and not x.get("preparing") and "pair" in x for x in looks)
        s["shots"][f"enter_{name}"] = run.shot(f"{base}-enter-{name}-standing.jpg")
        run.click("ocw-xr-pair-show")
        run.wait(1.0)
        panel = look()
        checks[f"enter_vr_beside_the_open_panel_{name}"] = (
            not panel["bad"] and "panel" in panel and "pair" in panel and panel.get("junction", False))
        out["standing"][name]["with_panel"] = panel
        s["shots"][f"enter_{name}_panel"] = run.shot(f"{base}-enter-{name}-panel.jpg")
    # The press at the junction starts the session.
    window(w, h, False)
    ride(0)
    if not look().get("junction"):
        run.js("window.ocw.console('dev.junction 3')")
        run.until(lambda: look().get("junction"), 30)
    pressed_at = look()
    run.click("ocw-xr-enter")
    started = run.until(lambda: (run.page_xr().get("frames") or 0) > 10, ENTERED_S)
    out["pressed"] = {"at": pressed_at, "page": run.page_xr().get("state")}
    checks["enter_vr_pressed_at_a_junction_starts_the_session"] = (
        not pressed_at["bad"] and not pressed_at.get("preparing") and bool(pressed_at.get("junction")) and bool(started))
    s["shots"]["enter_session"] = run.shot(f"{base}-enter-session.jpg")
    # (The emulator lays the canvas over the whole page during a session: no
    # press reaches the page's button.)
    run.js("window.ocwXr.exit()")
    ended = run.until(lambda: run.page_xr().get("state") == "ended", ENDED_S)
    run.wait(2.5)
    back = out["after_the_session"] = look()
    checks["enter_vr_there_after_the_session_and_the_panel_closed"] = (
        bool(ended) and not back["bad"] and "pair" in back and "panel" not in back)
    # Riding: how much of the time it is there, and how often it moves.
    ride(200)
    distance = "JSON.parse(window.ocw.devices() || '{}').distance_m"
    first = run.js(distance)
    test_route = "world=" not in a.query
    choices = []
    end, n, bad, places, arrows = time.time() + a.seconds, 0, {}, [], 0
    while time.time() < end:
        x = look()
        n += 1
        shown = bool(x.get("junction"))
        arrows += shown
        if not choices or choices[-1] != shown:
            choices.append(shown)
        # Sample the approach, the arrows and the ride beyond in one
        # uninterrupted run. Keep observing while the layout changes.
        if test_route and n == 4:
            run.js("window.ocw.console('dev.junction 3')")
        elif test_route and shown and arrows == 8:
            run.js("window.ocw.console('dev.junction off')")
        if "pair" not in x:
            x["bad"].append("no trainer button")
        if x.get("preparing"):
            x["bad"].append("Enter VR is disabled")
        for b in x["bad"]:
            bad[b] = bad.get(b, 0) + 1
        if x.get("enter") and (not places or places[-1] != x["enter"][:2]):
            places.append(x["enter"][:2])
        run.wait(0.25)
    last = run.js(distance)
    out["riding"] = {"looks": n, "with_the_arrows": arrows, "choices": choices, "bad": bad,
                     "places": places, "distance_m": [first, last]}
    if test_route:
        checks["enter_vr_choice_comes_and_goes_riding"] = choices == [False, True, False] and arrows >= 8
    checks["enter_vr_the_ride_moves"] = first is not None and last is not None and last > first
    checks["enter_vr_there_all_the_time_riding"] = n > 20 and not bad
    checks["enter_vr_stays_in_its_place_riding"] = 1 <= len(places) <= 2
    s["shots"]["enter_riding"] = run.shot(f"{base}-enter-riding.jpg")
    cdp.call("Page.removeScriptToEvaluateOnNewDocument", {"identifier": script})


def picture_stats(rgba, w, h):
    """Mean brightness of each half (left / right eye) and how many
    distinct colours there are (a frame of one colour has none to show)."""
    halves = [0.0, 0.0]
    counts = [0, 0]
    colours = set()
    for y in range(0, h, 2):
        for x in range(0, w, 2):
            i = (y * w + x) * 4
            r, g, b = rgba[i], rgba[i + 1], rgba[i + 2]
            k = 0 if x < w // 2 else 1
            halves[k] += (r + g + b) / 3
            counts[k] += 1
            colours.add((r >> 4, g >> 4, b >> 4))
    return {"mean": [round(halves[i] / max(1, counts[i]), 1) for i in (0, 1)], "colours": len(colours)}


def difference(a, b):
    """Mean absolute difference (0 … 255) of two equal-sized pictures."""
    if not a or not b or len(a) != len(b):
        return None
    step = 16
    s = sum(abs(a[i] - b[i]) for i in range(0, len(a), step))
    return round(s / (len(a) / step), 2)


class Refused(Exception):
    """The build does not trust the world's key."""


class Run:
    def __init__(self, tw, cdp, lines, build_dir):
        self.tw, self.cdp, self.lines, self.build_dir = tw, cdp, lines, build_dir
        self.seen = 0
        self.t0 = time.time()
        self.errors = []
        self.ticking = False

    def drain(self):
        for e in self.cdp.events[self.seen:]:
            now = time.time() - self.t0
            if e["method"] == "Runtime.consoleAPICalled":
                text = self.tw.console_text(e)
                self.lines.append(f"{now:7.2f} s  {text}")
                if "local server running" in text:
                    self.ticking = True
                if REFUSED in text:
                    self.seen = len(self.cdp.events)
                    raise Refused(REFUSED_HELP.format(dir=self.build_dir) + " The app: " + text[:300])
                if any(k in text for k in RENDER_ERRORS):
                    self.errors.append(text[:400])
            elif e["method"] == "Runtime.exceptionThrown":
                d = e["params"]["exceptionDetails"]
                text = d.get("exception", {}).get("description") or d.get("text", "")
                self.lines.append(f"{now:7.2f} s  EXCEPTION {text}")
                if "Using exceptions for control flow" not in text:
                    self.errors.append(text[:400])
        self.seen = len(self.cdp.events)

    def wait(self, seconds):
        end = time.time() + seconds
        while time.time() < end:
            self.cdp.pump(0.05)
            self.drain()

    def until(self, what, timeout):
        end = time.time() + timeout
        while time.time() < end:
            v = what()
            if v:
                return v
            self.wait(0.2)
        return None

    def reach(self, what, cond, timeout):
        """Waits for the state `cond` sees: None, or why it never came. A
        session that ended for a reason of its own ends the wait at once."""
        end = time.time() + timeout
        while True:
            if cond():
                return None
            # Wait for the local server's startup log. An earlier JS
            # read can block on compilation or see the previous page.
            page = self.page_xr() if self.ticking else {}
            if page.get("state") == "ended" and page.get("failed"):
                # The session can end between the two reads. In the
                # no-frame and broken-framebuffer cases that is the goal.
                if cond():
                    return None
                why = f"the session ended first ({page['failed']})"
                break
            if time.time() >= end:
                why = f"not within {timeout} s"
                break
            self.wait(0.2)
        x = self.xr() if self.ticking else {}
        return (f"never {what}: {why}; page state {page.get('state')!r}, prepared_s {page.get('prepared_s')},"
                f" frames {page.get('frames')}, picture {(page.get('health') or {}).get('picture')!r},"
                f" app {x.get('state')!r}, warm_ready {x.get('warm_ready')},"
                f" tiles in flight {x.get('tiles_in_flight')}, pipelines pending {x.get('pipelines_pending')}")

    def memory(self):
        """The page's memory (bytes → MB): the app's heap and wasm memory,
        what it put on the GPU, the JavaScript heap."""
        m = self.json("(() => { const h = window.ocw && window.ocw.heap ? JSON.parse(window.ocw.heap()) : {};"
                      " return {live: h.live, peak: h.peak, wasm: h.wasm, gpu_meshes: h.gpu_meshes,"
                      " gpu_buffers: h.gpu_buffers, gpu_textures: h.gpu_textures,"
                      " js_heap: performance.memory ? performance.memory.usedJSHeapSize : null}; })()") or {}
        return {k + "_mb": round(v / 1e6, 1) for k, v in m.items() if isinstance(v, (int, float))}

    def js(self, expr):
        return self.cdp.eval(expr)

    def json(self, expr):
        v = self.js(f"JSON.stringify({expr})")
        return json.loads(v) if v else None

    def xr(self):
        return self.json("window.ocw && window.ocw.xr ? JSON.parse(window.ocw.xr() || 'null') : null") or {}

    def page_xr(self):
        return self.json("window.ocwXr ? window.ocwXr.state() : null") or {}

    def head(self, yaw=0.0, pitch=0.0, height=None):
        x, y, z, w = quat(yaw, pitch)
        js = f"window.ocwXrDevice.quaternion.set({x}, {y}, {z}, {w});"
        if height is not None:
            js += f"window.ocwXrDevice.position.set(0, {height}, 0);"
        self.js(js)

    def click(self, element_id):
        if element_id == "ocw-xr-enter":
            # Enter VR waits for the app's warm-up (spec 14I *The headset
            # level*: "Preparing the headset view …").
            self.until(lambda: self.js("(() => { const b = document.getElementById('ocw-xr-enter');"
                                       " return !!b && !b.disabled; })()"), 240)
        r = self.json(f"(() => {{ const b = document.getElementById('{element_id}');"
                      " if (!b || b.hidden) return null; const r = b.getBoundingClientRect();"
                      " return [r.x + r.width / 2, r.y + r.height / 2]; })()")
        if not r:
            return False
        for kind in ("mousePressed", "mouseReleased"):
            self.cdp.call("Input.dispatchMouseEvent",
                          {"type": kind, "x": r[0], "y": r[1], "button": "left", "clickCount": 1})
        return True

    def click_selector(self, selector):
        r = self.json(f"(() => {{ const b = document.querySelector({json.dumps(selector)});"
                      " if (!b) return null; const r = b.getBoundingClientRect();"
                      " return [r.x + r.width / 2, r.y + r.height / 2]; })()")
        if not r:
            return False
        for kind in ("mousePressed", "mouseReleased"):
            self.cdp.call("Input.dispatchMouseEvent",
                          {"type": kind, "x": r[0], "y": r[1], "button": "left", "clickCount": 1})
        return True

    def readback(self, width=480):
        r = self.json(f"window.ocwXr.readback({width})")
        if not r:
            return None, 0, 0
        return base64.b64decode(r["rgba"]), r["w"], r["h"]

    def shot(self, path, clip=None):
        params = {"format": "jpeg", "quality": 90}
        if clip:
            params["clip"] = dict(clip, scale=1)
        # Guarded against the garbled 3D view (scripts/shot_check.py).
        return self.cdp.screenshot(path, params)


class Done(Exception):
    """`--only`: the rest is left out."""


def sweep(run, cdp, a, url, iwer, base):
    """The profile's A/B sweep in the emulated Quest 3, or flat; its lines
    into a text file."""
    if not a.flat:
        cdp.call("Page.addScriptToEvaluateOnNewDocument",
                 {"source": emulator_script(iwer, a.eye_height, "metaQuest3")})
    cdp.call("Page.navigate", {"url": url})
    run.until(lambda: run.ticking or any("world load: " in t for t in run.lines), 180)
    for line in ("weather.transition instant", "weather clear", "time 2026-06-21 12:00", "time pause"):
        run.js(f"window.ocw.console({json.dumps(line)})")
    if not a.flat:
        run.until(lambda: run.page_xr().get("state") == "offered", 60)
        run.wait(10.0)
        run.click("ocw-xr-enter")
    done = run.until(lambda: any("prof sweep (9 of 9" in t for t in run.lines), 600)
    run.wait(12.0)
    run.shot(base + ("-sweep-flat.jpg" if a.flat else "-sweep-vr.jpg"))
    if not a.flat:
        run.click("ocw-xr-enter")
        run.wait(5.0)
    name = os.path.join(os.path.dirname(base), os.path.basename(base).replace("web-xr-", "profile-")) \
        + ("-flat.txt" if a.flat else "-vr.txt")
    with open(name, "w") as f:
        f.write(url.split("?", 1)[1] + "\n")
        f.writelines(t + "\n" for t in run.lines if "prof" in t or "ocw-xr: device" in t)
    print(name)
    for e in run.errors:
        print("ERROR", e)
    return bool(done) and not run.errors


def measure(run, cdp, a, url, iwer, base, w, h):
    """One VR ride in the emulated Quest 3 for a before / after comparison
    (`--measure LABEL`): the flat view's warm-up, Enter VR, `--seconds` in
    the session with the profile's reports (draw calls and triangles per
    pass, pipelines compiled), the left eye's picture; the profile's lines
    and the numbers into OUT/measure-<LABEL>.txt / .json."""
    cdp.call("Page.addScriptToEvaluateOnNewDocument",
             {"source": emulator_script(iwer, a.eye_height, "metaQuest3")})
    cdp.call("Page.navigate", {"url": url})
    run.until(lambda: run.ticking or any("world load: " in t for t in run.lines), 240)
    # The render distance pinned at each level's own (the dynamic mode
    # follows the build machine's frame rate, which is not the headset's).
    for line in ("weather.transition instant", "weather clear", "time 2026-06-21 12:00", "time pause",
                 "view preset auto off"):
        run.js(f"window.ocw.console({json.dumps(line)})")
    run.until(lambda: run.page_xr().get("state") == "offered", 120)
    run.wait(a.warm)
    run.until(lambda: run.page_xr().get("prepared_s") is not None, 300)
    prepared = run.page_xr().get("prepared_s")
    flat = run.xr()
    t_enter = time.time() - run.t0
    run.click("ocw-xr-enter")
    run.until(lambda: run.page_xr().get("frames", 0) > 5, 120)
    run.wait(8.0)
    early = {"view": run.shot(base + f"-{a.measure}-view.jpg"),
             "left": run.shot(base + f"-{a.measure}-left.jpg", {"x": 0, "y": 0, "width": w // 2, "height": h})}
    run.wait(max(0.0, a.seconds - 8.0))
    x = run.xr()
    m = {"label": a.measure, "url": url, "entered_s": round(t_enter, 1), "prepared_s": prepared,
         "flat_warm": {k: flat.get(k) for k in ("warm_ready", "warm_frames", "pipelines_compiled",
                                                 "pipelines_pending", "tiles_in_flight")},
         "flat_level": (flat.get("quality") or {}).get("level"),
         "level": (x.get("quality") or {}).get("level"),
         "pipelines": {k: x.get(k) for k in ("warm_frames", "pipelines_compiled", "compiled_in_session")},
         "timing": {k: x.get(k) for k in ("fps", "gap_ms_p50", "gap_ms_p95", "work_ms_p50", "work_ms_p95",
                                           "frames")},
         "shots": early}
    if run.page_xr().get("state") == "running":
        run.click("ocw-xr-enter")
    run.wait(4.0)
    name = os.path.join(os.path.dirname(base), f"measure-{a.measure}")
    with open(name + ".txt", "w") as f:
        f.write(url.split("?", 1)[1] + "\n")
        f.writelines(t + "\n" for t in run.lines
                     if "prof" in t or "ocw-xr: device" in t or "xr: quality" in t or "headset view" in t)
    m["errors"] = run.errors
    with open(name + ".json", "w") as f:
        json.dump(m, f, indent=2)
    print(json.dumps(m, indent=2))
    return not run.errors


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web",
                   help="the build served (default target/web, `make web-xr`: developer keys only; the published maps"
                        " need target/web-preview-xr, `make web-preview-xr`)")
    p.add_argument("--out", default="test-output/web-xr")
    p.add_argument("--chromium", default=None,
                   help="the browser (default: OCW_BROWSER, else the pinned Chromium of `make deps-browser`,"
                        " else the system's chromium; scripts/web_browser.py)")
    p.add_argument("--size", default="1280x720")
    p.add_argument("--eye-height", type=float, default=1.45,
                   help="the emulated head above the floor (m; a rider on the saddle)")
    p.add_argument("--query", default="bots=0&power=150&start=1.2")
    p.add_argument("--copy", default="msaa", choices=("msaa", "fbo"),
                   help="the stand-in for the headset's framebuffer (msaa: multisampled RGB, larger than the canvas)")
    p.add_argument("--only", default=None, choices=("headset", "start", "enter"),
                   help="only the headset's side of the picture (headset), the start of a session (start) or"
                        " Enter VR over the flat ride (enter)")
    p.add_argument("--sweep", action="store_true",
                   help="only the VR profile's sweep (14I *Profiling*): its lines into OUT/profile-*.txt")
    p.add_argument("--flat", action="store_true",
                   help="with --sweep: the flat WebGL 2 page instead of the emulated headset")
    p.add_argument("--measure", default=None, metavar="LABEL",
                   help="only one measured VR ride in the emulated Quest 3 (before / after numbers):"
                        " OUT/measure-LABEL.txt / .json and the left eye's picture")
    p.add_argument("--seconds", type=float, default=45.0, help="with --measure: seconds in VR; with the Enter VR"
                   " cases: seconds of the ride")
    p.add_argument("--warm", type=float, default=15.0, help="with --measure: seconds in the flat view first")
    p.add_argument("--bridge-code", default=None,
                   help="a pairing code typed into the page's panel (default: one for 192.168.0.250, where"
                        " no desktop app answers)")
    a = p.parse_args()
    a.chromium = a.chromium or web_browser.find()
    a.bridge_code = a.bridge_code or pairing_code("192.168.0.250", 0, 0x2A5F1C3)
    tw = test_web()
    missing = tw.web_serve().missing_build(a.dir, ["ocw_web_webxr_bg.wasm", "ocw-xr.js"])
    if missing:
        sys.exit(missing + "\n  (the WebXR build: make web-xr)")
    iwer = subprocess.run([os.path.join(HERE, "fetch-iwer.sh")], check=True,
                          capture_output=True, text=True).stdout.strip().splitlines()[-1]

    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(a.out, "web-xr-" + stamp)
    httpd = tw.web_serve().server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    url = f"{root}?xr=1&xrcopy={a.copy}&{a.query}"
    if a.sweep:
        url = f"{root}?{'gpu=webgl2' if a.flat else 'xr=1&xrcopy=' + a.copy}&vrprofile=sweep&{a.query}"
    w, h = (int(v) for v in a.size.split("x"))
    profile = tempfile.mkdtemp(prefix="ocw-chromium-")
    # WebGL 2 through ANGLE on Vulkan (the GPU); no WebGPU needed.
    flags = tw.chromium_flags(profile, w, h, gpu="webgl2")
    if a.sweep or a.measure:
        # No vsync: frame times below 16.7 ms tell the steps apart.
        flags += ["--disable-gpu-vsync", "--disable-frame-rate-limit"]
        # A world signed by the dev server's root (`make web-worlds`).
        root_hex = os.path.join("target", "web-keys", "root.hex")
        if "world=" in a.query and os.path.isfile(root_hex):
            url += "&trust-root=" + open(root_hex).read().strip()
    log = open(base + ".log", "w")
    proc, cdp = tw.start_browser(a.chromium, flags, log)
    lines = []
    headsets = "metaQuest3" if a.only else "oculusQuest1 and metaQuest3"
    s = {"url": url, "ok": False, "browser": web_browser.describe(a.chromium), "checks": {}, "memory": None,
         "emulator": f"iwer 2.7.0 (Immersive Web Emulation Runtime), {headsets}, stereo", "shots": {}}
    checks = s["checks"]
    run = Run(tw, cdp, lines, a.dir)
    try:
        targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
        page = next(t for t in targets if t["type"] == "page")
        cdp.session = cdp.call("Target.attachToTarget", {"targetId": page["targetId"], "flatten": True},
                               session=False)["sessionId"]
        for m in ("Runtime.enable", "Log.enable", "Page.enable"):
            cdp.call(m)
        cdp.call("Emulation.setDeviceMetricsOverride",
                 {"width": w, "height": h, "deviceScaleFactor": 1, "mobile": False})
        if a.sweep:
            ok = sweep(run, cdp, a, url, iwer, base)
            sys.exit(0 if ok else 1)
        if a.measure:
            sys.exit(0 if measure(run, cdp, a, url, iwer, base, w, h) else 1)
        if a.only in (None, "headset"):
            headset_cases(run, cdp, root, a, iwer, base, s, checks, lines)
        if a.only in (None, "start"):
            start_cases(run, cdp, root, a, iwer, base, s, checks, lines)
        if a.only in (None, "enter"):
            enter_cases(run, cdp, url, a, iwer, base, w, h, s, checks)
            cdp.call("Emulation.setTouchEmulationEnabled", {"enabled": False})
            cdp.call("Emulation.setDeviceMetricsOverride",
                     {"width": w, "height": h, "deviceScaleFactor": 1, "mobile": False})
        if a.only:
            run.drain()
            raise Done()
        script = cdp.call("Page.addScriptToEvaluateOnNewDocument",
                          {"source": emulator_script(iwer, a.eye_height)})["identifier"]
        run.ticking = False
        cdp.call("Page.navigate", {"url": url})
        run.until(lambda: run.ticking, 120)
        checks["ticking"] = run.ticking
        for line in ("weather.transition instant", "weather clear", "time 2026-06-21 12:00", "time pause"):
            run.js(f"window.ocw.console({json.dumps(line)})")
        offered = run.until(lambda: run.page_xr().get("state") == "offered", 30)
        checks["offered"] = bool(offered) and run.xr().get("state") == "offered"
        run.wait(4.0)
        s["shots"]["flat"] = run.shot(base + "-flat.jpg")

        # 1b. The sensor bridge's panel before Enter VR (14I Q7 (b)): closed
        # until its button is pressed; type the desktop's code, press Pair
        # (real input events).
        closed = run.js("document.getElementById('ocw-xr-pair').hidden")
        run.click("ocw-xr-pair-show")
        run.wait(0.5)
        panel = closed and run.js("(() => { const p = document.getElementById('ocw-xr-pair'); return !!p && !p.hidden; })()")
        run.js("document.getElementById('ocw-xr-code').focus()")
        cdp.call("Input.insertText", {"text": a.bridge_code})
        run.click_selector("#ocw-xr-pair button[type=submit]")
        paired = run.until(lambda: (run.json("JSON.parse(window.ocw.devices() || 'null')") or {})
                           .get("bridge", {}).get("code"), 15)
        run.wait(1.5)
        line = run.js("document.getElementById('ocw-xr-pair-state').textContent")
        s["bridge"] = {"panel": panel, "code": paired, "line": line,
                       "devices": (run.json("JSON.parse(window.ocw.devices() || 'null')") or {}).get("bridge")}
        s["shots"]["pair"] = run.shot(base + "-pair.jpg")
        run.click("ocw-xr-pair-hide")
        want = a.bridge_code.replace("-", "").upper()
        checks["bridge_pairing_on_the_page"] = bool(panel) and bool(paired) \
            and paired.replace("-", "") == want and want[:4] in (line or "").replace("-", "")

        # 2. Enter VR by a click (the user gesture).
        clicked = run.click("ocw-xr-enter")
        running = run.until(lambda: run.xr().get("in_headset") and run.xr().get("placed", 0) > 10, 30)
        x = run.xr()
        s["entered"] = {"clicked": clicked, "app": x, "page": run.page_xr()}
        eyes = x.get("eyes") or []
        side_by_side = (len(eyes) == 2 and eyes[0]["viewport"][0] == 0
                        and eyes[1]["viewport"][0] == eyes[0]["viewport"][2])
        ipd = math.dist(eyes[0]["pos"], eyes[1]["pos"]) if len(eyes) == 2 else None
        s["ipd_m"] = ipd
        checks["running"] = bool(running) and x.get("state") == "running"
        checks["two_eyes_side_by_side"] = side_by_side
        checks["eyes_an_ipd_apart"] = ipd is not None and abs(ipd - 0.063) < 0.005
        checks["copy_into_framebuffer"] = run.page_xr().get("copy") == a.copy and run.page_xr().get("copies", 0) > 10
        run.wait(3.0)
        s["shots"]["view"] = run.shot(base + "-xr-view.jpg")
        s["shots"]["left"] = run.shot(base + "-xr-left.jpg", {"x": 0, "y": 0, "width": w // 2, "height": h})
        s["shots"]["right"] = run.shot(base + "-xr-right.jpg", {"x": w // 2, "y": 0, "width": w - w // 2, "height": h})
        ahead, rw, rh = run.readback()
        if ahead:
            s["shots"]["copy"] = write_png(base + "-xr-copy.png", rw, rh, ahead)
            s["copy_picture"] = picture_stats(ahead, rw, rh)
        checks["copy_has_a_picture"] = bool(ahead) and s.get("copy_picture", {}).get("colours", 0) > 20
        # The page's own check of the headset's picture (the black headset
        # of 2026-12-09): lit, no GL error in the copy, not stopped.
        page = run.page_xr()
        health = page.get("health") or {}
        s["health"] = {"health": health, "failed": page.get("failed"), "draw": page.get("draw"),
                       "error": page.get("error")}
        checks["self_check_sees_a_picture"] = health.get("picture") == "ok" and (health.get("lit") or 0) > 0.2 \
            and health.get("glErrors") == 0 and not page.get("failed") and page.get("draw") == "draw"

        # 3. Head tracking.
        yaw0 = (eyes[0]["yaw_deg"] if eyes else None)
        run.head(yaw=40.0)
        run.wait(1.5)
        turned = run.xr().get("eyes") or []
        s["shots"]["turned"] = run.shot(base + "-xr-turned.jpg")
        left_pic, _, _ = run.readback()
        run.head(yaw=0.0, pitch=-25.0)
        run.wait(1.5)
        down = run.xr().get("eyes") or []
        s["shots"]["down"] = run.shot(base + "-xr-down.jpg")
        down_pic, _, _ = run.readback()
        dyaw = None
        if yaw0 is not None and turned:
            dyaw = (turned[0]["yaw_deg"] - yaw0 + 180) % 360 - 180
        s["head"] = {"yaw0_deg": yaw0, "turned_yaw_change_deg": dyaw,
                     "down_pitch_deg": down[0]["pitch_deg"] if down else None,
                     "picture_change_turned": difference(ahead, left_pic),
                     "picture_change_down": difference(ahead, down_pic)}
        checks["eyes_follow_the_turn"] = dyaw is not None and abs(dyaw - 40.0) < 3.0
        checks["eyes_follow_the_tilt"] = bool(down) and abs(down[0]["pitch_deg"] + 25.0) < 3.0
        checks["picture_changes"] = (s["head"]["picture_change_turned"] or 0) > 3 \
            and (s["head"]["picture_change_down"] or 0) > 3
        # The sweep: left to right and back, as a short video.
        frames_dir = base + "-xr-sweep"
        os.makedirs(frames_dir, exist_ok=True)
        n = 48
        for i in range(n):
            run.head(yaw=50.0 * math.sin(2 * math.pi * i / n), pitch=-8.0 * math.sin(4 * math.pi * i / n))
            run.wait(0.08)
            run.shot(os.path.join(frames_dir, f"{i:03d}.jpg"))
        run.head()
        ffmpeg = shutil.which("ffmpeg")
        if ffmpeg:
            mp4 = base + "-xr-sweep.mp4"
            r = subprocess.run([ffmpeg, "-y", "-loglevel", "error", "-framerate", "12",
                                "-i", os.path.join(frames_dir, "%03d.jpg"), "-c:v", "libx264",
                                "-pix_fmt", "yuv420p", "-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2", mp4])
            if r.returncode == 0:
                s["shots"]["sweep"] = mp4

        # 4. The timing in the emulator (sanity only).
        run.wait(6.0)
        x = run.xr()
        s["timing"] = {k: x.get(k) for k in ("fps", "gap_ms_p50", "gap_ms_p95", "work_ms_p50", "work_ms_p95",
                                             "longest_gap_ms", "late", "frames", "framebuffer")}
        s["timing"]["page"] = run.page_xr()
        s["memory"] = run.memory()
        checks["frames_counted"] = (x.get("frames") or 0) > 100 and x.get("fps") is not None
        # The warm-up eye (the Quest 3 of 2026-12-09 compiled ~25 pipelines
        # at Enter VR): it drew before the session; what the session still
        # compiled is recorded (the menu panel and the controllers are new).
        s["pipelines"] = {k: x.get(k) for k in ("warm_frames", "pipelines_compiled", "compiled_in_session")}
        checks["warm_up_eye_drew_before_the_session"] = (x.get("warm_frames") or 0) >= 1
        checks["few_pipelines_compiled_in_the_session"] = (x.get("compiled_in_session") is not None
                                                           and x["compiled_in_session"] <= 12)
        beacon = run.page_xr().get("beacon") or {}
        s["beacon"] = beacon
        checks["beacon_queued"] = beacon.get("sent", 0) >= 1 and not beacon.get("error")

        # 4b. The reference space and the eye height (14I Q8 (a)).
        seated = run.xr()
        run.head(height=1.70)
        run.wait(1.5)
        standing = run.xr()
        s["shots"]["standing"] = run.shot(base + "-xr-standing.jpg")
        s["shots"]["standing_left"] = run.shot(base + "-xr-standing-left.jpg",
                                               {"x": 0, "y": 0, "width": w // 2, "height": h})
        run.head(height=a.eye_height)
        run.wait(1.0)
        keys = ("space", "saddle_m", "eye_seated_m", "eye_standing_m", "head_m", "eye_above_road_m",
                "eye_from_point_m")
        s["floor"] = {"seated": {k: seated.get(k) for k in keys}, "standing": {k: standing.get(k) for k in keys}}
        near = lambda v, want, tol: v is not None and abs(v - want) < tol  # noqa: E731
        checks["local_floor"] = seated.get("space") == "local-floor"
        checks["eye_height_is_the_real_head"] = near(seated.get("eye_above_road_m"), a.eye_height, 0.02) \
            and near(standing.get("eye_above_road_m"), 1.70, 0.02)
        checks["eyes_at_the_rider_eye_point"] = near(seated.get("eye_from_point_m"), 0.0, 0.02) \
            and near(standing.get("eye_from_point_m"), 0.0, 0.02)
        checks["profile_heights"] = (seated.get("saddle_m") or 0) > 0.6 \
            and (seated.get("eye_seated_m") or 0) > (seated.get("saddle_m") or 9) \
            and (seated.get("eye_standing_m") or 0) > (seated.get("eye_seated_m") or 9)

        # 4c. W2 / W3: the bike computer, no flat HUD, the controllers, the
        # quest1 level, the menu panel, the beacon's picture.
        x = run.xr()
        s["w2"] = {k: x.get(k) for k in ("flat_ui", "menu_panel", "computer", "computer_screen",
                                         "controllers_shown", "pads", "quality", "headset")}
        s["w2"]["page_level"] = run.page_xr().get("level")
        checks["no_flat_hud_in_xr"] = x.get("flat_ui") is False and x.get("menu_panel") is False
        checks["quest1_level_in_the_session"] = (x.get("quality") or {}).get("level") == "quest1" \
            and x.get("headset") == "quest1" and (run.page_xr().get("level") or {}).get("level") == "quest1"
        comp = x.get("computer") or {}
        screen = x.get("computer_screen") or {}
        eye_mid = [sum(e["pos"][i] for e in x.get("eyes", [])) / max(1, len(x.get("eyes", []))) for i in range(3)]
        # The unit's root is the local bike's sway (the unit on its bar).
        s["w2"]["computer_root_from_eyes_m"] = math.dist(comp.get("pos", [0, 0, 0]), eye_mid) if comp else None
        checks["bike_computer_on_the_bars"] = bool(comp.get("visible")) and screen.get("shown") is True \
            and 0.5 < (s["w2"]["computer_root_from_eyes_m"] or 0) < 2.5 and comp["pos"][1] < eye_mid[1] - 0.3 \
            and str(screen.get("link", "")).startswith("Bridge") and "fps" in str(screen.get("frame", ""))
        # The controllers in front of the rider, the head looking down at
        # the bars (the computer and both controllers in the eyes).
        run.js("const d = window.ocwXrDevice;"
               "d.controllers.left.position.set(-0.24, 1.02, -0.42);"
               "d.controllers.right.position.set(0.24, 1.02, -0.42);")
        run.head(pitch=-48.0)
        run.wait(2.5)
        x = run.xr()
        checks["controllers_drawn"] = (x.get("controllers_shown") or 0) == 4 and len(x.get("pads") or []) == 2
        s["shots"]["computer_view"] = run.shot(base + "-xr-computer.jpg")
        s["shots"]["computer_left"] = run.shot(base + "-xr-computer-left.jpg",
                                               {"x": 0, "y": 0, "width": w // 2, "height": h})
        s["shots"]["computer_right"] = run.shot(base + "-xr-computer-right.jpg",
                                                {"x": w // 2, "y": 0, "width": w - w // 2, "height": h})
        # The beacon's left-eye picture (W3), taken at the next frame.
        run.js("window.ocwXr.shot()")
        run.wait(1.5)
        last = run.json("window.ocwXr.lastShot()") or {}
        if last.get("jpeg_base64"):
            path = base + "-xr-beacon-shot.jpg"
            with open(path, "wb") as f:
                f.write(base64.b64decode(last["jpeg_base64"]))
            s["shots"]["beacon_shot"] = path
        shots = run.page_xr().get("shots") or {}
        s["w2"]["beacon_shot"] = {k: last.get(k) for k in ("w", "h", "quality", "bytes")} | {"page": shots}
        checks["beacon_left_eye_picture"] = bool(last.get("jpeg_base64")) and 0 < (last.get("bytes") or 0) <= 12000 \
            and shots.get("sent", 0) >= 1 and not shots.get("error")
        run.head()
        # The right stick forward: faster (the gamepad's "faster").
        dev = lambda: run.json("JSON.parse(window.ocw.devices() || 'null')") or {}  # noqa: E731
        p0 = dev().get("rider_power_w")
        run.js("window.ocwXrDevice.controllers.right.updateAxes('thumbstick', 0, -1)")
        run.wait(3.0)
        p1 = dev().get("rider_power_w")
        run.js("window.ocwXrDevice.controllers.right.updateAxes('thumbstick', 0, 0)")
        run.wait(0.5)
        s["w2"]["stick_power_w"] = [p0, p1]
        checks["right_stick_rides_faster"] = p0 is not None and p1 is not None and p1 > p0 + 5
        # The left stick's press: the menu, as a panel in the world; B
        # closes it.
        run.js("window.ocwXrDevice.controllers.left.updateButtonValue('thumbstick', 1)")
        run.wait(0.4)
        run.js("window.ocwXrDevice.controllers.left.updateButtonValue('thumbstick', 0)")
        opened = run.until(lambda: run.xr().get("menu_panel"), 5)
        run.wait(1.0)
        s["shots"]["menu_left"] = run.shot(base + "-xr-menu-left.jpg", {"x": 0, "y": 0, "width": w // 2, "height": h})
        menu_flat = run.xr().get("flat_ui")
        run.js("window.ocwXrDevice.controllers.right.updateButtonValue('b-button', 1)")
        run.wait(0.4)
        run.js("window.ocwXrDevice.controllers.right.updateButtonValue('b-button', 0)")
        closed = run.until(lambda: run.xr().get("menu_panel") is False, 5)
        s["w2"]["menu"] = {"opened": bool(opened), "closed": bool(closed), "flat_ui": menu_flat}
        checks["menu_on_the_left_stick_as_a_panel"] = bool(opened) and bool(closed) and menu_flat is False

        # 4d. The log on a panel in the headset (14I *The log in VR*): the
        # right stick's click held opens it, with a made-up warning and
        # error among its lines; the left stick scrolls; held again it
        # closes. A short click does not open it.
        panel_log = lambda: run.xr().get("log") or {}  # noqa: E731

        def stick_click(seconds):
            run.js("window.ocwXrDevice.controllers.right.updateButtonValue('thumbstick', 1)")
            run.wait(seconds)
            run.js("window.ocwXrDevice.controllers.right.updateButtonValue('thumbstick', 0)")
            run.wait(0.4)

        stick_click(0.15)
        short = panel_log()
        stick_click(1.5)
        opened = run.until(lambda: panel_log().get("shown"), 5)
        # Written with the panel open: the status and profile lines would
        # push older ones out of its newest rows. A profile report (every
        # 10 s, more than the panel's rows) can still land right after
        # them: then they are written again.
        for _ in range(3):
            run.js("console.warn('ocw-xr test: a made-up warning for the log panel')")
            run.js("console.error('ocw-xr test: a made-up error for the log panel')")
            run.wait(1.5)
            shown = panel_log()
            newest = "\n".join(shown.get("rows") or [])
            if "a made-up error" in newest and "a made-up warning" in newest:
                break
        s["shots"]["log_view"] = run.shot(base + "-xr-log.jpg")
        s["shots"]["log_left"] = run.shot(base + "-xr-log-left.jpg", {"x": 0, "y": 0, "width": w // 2, "height": h})
        run.js("window.ocwXrDevice.controllers.left.updateAxes('thumbstick', 0, -1)")
        run.wait(0.8)
        run.js("window.ocwXrDevice.controllers.left.updateAxes('thumbstick', 0, 0)")
        run.wait(1.0)
        scrolled = panel_log()
        s["shots"]["log_scrolled_left"] = run.shot(base + "-xr-log-scrolled-left.jpg",
                                                   {"x": 0, "y": 0, "width": w // 2, "height": h})
        stick_click(1.5)
        closed = run.until(lambda: panel_log().get("shown") is False, 5)
        asked = panel_log().get("asked")
        run.wait(1.5)
        s["log_panel"] = {"after_short_click": short.get("open"), "opened": bool(opened), "shown": shown,
                          "scrolled_back": scrolled.get("back"), "closed": bool(closed),
                          "asked_while_closed": (panel_log().get("asked") or 0) - (asked or 0)}
        rows = "\n".join(shown.get("rows") or [])
        checks["log_panel_not_on_a_short_click"] = short.get("open") is False
        checks["log_panel_opens_on_a_held_right_stick"] = bool(opened) and "a made-up error" in rows \
            and "a made-up warning" in rows and shown.get("errors", 0) >= 1 and shown.get("warnings", 0) >= 1
        checks["log_panel_scrolls_with_the_left_stick"] = (scrolled.get("back") or 0) > 3
        checks["log_panel_closes_and_then_costs_nothing"] = bool(closed) \
            and s["log_panel"]["asked_while_closed"] == 0

        # 5. Visibility and exit.
        run.js("window.ocwXrDevice.updateVisibilityState('visible-blurred')")
        blurred = run.until(lambda: run.xr().get("state") == "visible-blurred", 10)
        run.js("window.ocwXrDevice.updateVisibilityState('visible')")
        back = run.until(lambda: run.xr().get("state") == "running", 10)
        checks["blurred_and_back"] = bool(blurred) and bool(back)
        run.js("window.ocwXr.exit()")
        ended = run.until(lambda: run.xr().get("state") == "ended", 10)
        run.wait(2.0)
        f0 = run.js("window.ocwFrames")
        run.wait(2.0)
        f1 = run.js("window.ocwFrames")
        s["after"] = {"frames_in_2s": (f1 or 0) - (f0 or 0), "page": run.page_xr(),
                      "button": run.js("document.getElementById('ocw-xr-enter').textContent")}
        s["shots"]["after"] = run.shot(base + "-after.jpg")
        checks["exit_back_to_flat"] = bool(ended) and s["after"]["frames_in_2s"] > 10 \
            and s["after"]["button"] == "Enter VR" \
            and run.js("document.getElementById('ocw-xr-pair').hidden") and any("the flat view again" in t for t in lines)
        # The flat view's level again (W3).
        s["after"]["quality"] = [t for t in lines if "xr: quality" in t]
        checks["flat_level_after_the_session"] = any("xr: quality low" in t and "flat view" in t for t in lines)

        # 5a. The profile (14I *Profiling*): on by default in this build,
        # the session's reports in the page's console and the summary at
        # its end.
        prof = [t[t.index("prof"):] for t in lines if "prof " in t]
        s["profile"] = {"lines": [p for p in prof if p.startswith("prof ")][-16:],
                        "page": run.json("window.ocwProfile ? window.ocwProfile.state() : null")}
        has = lambda what: any(what in p for p in prof)  # noqa: E731
        checks["profile_reports_in_vr"] = has("prof VR: ") and has("prof cpu ms/frame: ") \
            and has("prof visible: ") and has("prof pipelines compiled: ") and has("prof setup: ")
        checks["profile_counts_draws_per_pass"] = any(
            "prof gl per frame: " in p and "scene " in p and " 0 draw calls" not in p for p in prof)
        checks["profile_says_gpu_time_or_why_not"] = has("prof gpu ms/frame: ") or has("prof gpu: ")
        checks["profile_summary_at_the_end"] = has("prof ===== VR session summary") \
            and has("prof VR session: ") and has("prof ===== end of the summary")

        # 5b. The old straight blit into the headset-like framebuffer:
        # refused by WebGL, so nothing reaches the headset – the session
        # ends by itself with the reason instead of staying black.
        if a.copy == "msaa":
            run.ticking = False
            cdp.call("Page.navigate", {"url": url + "&xrdraw=blit"})
            run.until(lambda: run.ticking, 120)
            run.until(lambda: run.page_xr().get("state") == "offered", 30)
            run.wait(2.0)
            run.click("ocw-xr-enter")
            started = run.until(lambda: run.page_xr().get("frames", 0) > 5, 30)
            stopped = run.until(lambda: run.page_xr().get("state") == "ended", 30)
            run.wait(1.5)
            page = run.page_xr()
            note = run.js("(() => { const n = document.getElementById('ocw-xr-note');"
                          " return n && !n.hidden ? n.textContent : ''; })()") or ""
            s["blit"] = {"started": bool(started), "stopped": bool(stopped), "failed": page.get("failed"),
                         "health": page.get("health"), "note": note,
                         "log_offered": run.js("!!document.getElementById('ocw-log-offer')"),
                         "app": run.xr().get("state")}
            s["shots"]["blit_stopped"] = run.shot(base + "-blit-stopped.jpg")
            checks["old_blit_is_refused_and_says_so"] = bool(started) and bool(stopped) \
                and "could not be copied" in (page.get("failed") or "") \
                and (page.get("health") or {}).get("glErrors", 0) >= 3 \
                and note.startswith("VR stopped") and run.xr().get("state") == "ended" \
                and any("ocw-xr: VR stopped" in t for t in lines)

        # 5c. GL errors in the copy while the picture is lit (the Quest 3 of
        # 2026-12-09 was stopped with its picture 98 % lit): logged with
        # their step, the session goes on.
        if a.copy == "msaa":
            run.ticking = False
            cdp.call("Page.navigate", {"url": url + "&xrfault=draw"})
            run.until(lambda: run.ticking, 120)
            run.until(lambda: run.page_xr().get("state") == "offered", 30)
            run.wait(2.0)
            run.click("ocw-xr-enter")
            run.until(lambda: run.page_xr().get("frames", 0) > 5, 30)
            run.wait(12.0)
            page = run.page_xr()
            health = page.get("health") or {}
            s["lit_errors"] = {"state": page.get("state"), "failed": page.get("failed"), "health": health,
                               "frames": page.get("frames"), "inside_presents": page.get("insidePresents")}
            s["shots"]["lit_errors"] = run.shot(base + "-lit-errors.jpg")
            checks["gl_errors_in_a_lit_picture_do_not_stop_vr"] = page.get("state") == "running" \
                and not page.get("failed") and health.get("glErrors", 0) >= 3 and health.get("picture") == "ok" \
                and any("GL error 0x506 in the copy" in t and '"draw":"0x506"' in t for t in lines)
            if run.page_xr().get("state") == "running":
                run.click("ocw-xr-enter")
            run.until(lambda: run.page_xr().get("state") == "ended", 30)

        # 5d. A Quest 3 (the standalone level; the Quest 3 of 2026-12-09 ran
        # at about 5 fps on Low): the level, its layer (0.6, foveation,
        # 72 Hz asked for where the emulator offers rates), no far plants
        # on the GPU, the canvas the layer's size, and the frame times –
        # the emulator's, on a build machine's software GPU: a sanity
        # check only, never the headset's numbers.
        cdp.call("Page.removeScriptToEvaluateOnNewDocument", {"identifier": script})
        script = cdp.call("Page.addScriptToEvaluateOnNewDocument",
                          {"source": emulator_script(iwer, a.eye_height, "metaQuest3")})["identifier"]
        run.ticking = False
        cdp.call("Page.navigate", {"url": url})
        run.until(lambda: run.ticking, 120)
        run.until(lambda: run.page_xr().get("state") == "offered", 30)
        run.wait(8.0)
        kinds = lambda: {k["kind"]: {"mb": round((k["vertex_bytes"] + k["index_bytes"]) / 1e6, 1),  # noqa: E731
                                     "vertices": k["vertices"]}
                         for k in (run.json("JSON.parse(window.ocw.heap())") or {}).get("gpu_kinds", [])}
        flat_kinds = kinds()
        flat = run.xr()
        run.click("ocw-xr-enter")
        run.until(lambda: run.page_xr().get("frames", 0) > 30, 60)
        run.wait(8.0)
        x = run.xr()
        page = run.page_xr()
        q3 = {"level": (x.get("quality") or {}).get("level"), "headset": x.get("headset"),
              "page_level": page.get("level"), "device": page.get("device"),
              "framebuffer": x.get("framebuffer"), "canvas": run.json(
                  "(() => { const c = document.getElementById('ocw-canvas');"
                  " return [c.width, c.height]; })()"),
              "flat_level": (flat.get("quality") or {}).get("level"),
              "health": page.get("health"), "inside_presents": page.get("insidePresents"),
              "outside_presents": page.get("outsidePresents"),
              "kinds_flat": flat_kinds, "kinds_xr": kinds(),
              "pipelines": {k: x.get(k) for k in ("warm_frames", "pipelines_compiled", "compiled_in_session")},
              "timing": {k: x.get(k) for k in ("fps", "gap_ms_p50", "gap_ms_p95", "work_ms_p50", "work_ms_p95",
                                                "frames")}}
        s["quest3"] = q3
        s["shots"]["quest3"] = run.shot(base + "-quest3.jpg")
        s["shots"]["quest3_left"] = run.shot(base + "-quest3-left.jpg",
                                             {"x": 0, "y": 0, "width": w // 2, "height": h})
        lvl = q3["page_level"] or {}
        checks["quest3_headset_level"] = q3["level"] == "headset" and q3["headset"] == "standalone" \
            and lvl.get("level") == "headset" and abs((lvl.get("scale") or 0) - 0.6) < 1e-6 \
            and lvl.get("frame_rate") == 72
        checks["quest3_no_far_plants_on_the_gpu"] = "plants far" not in q3["kinds_xr"]
        checks["quest3_canvas_is_the_layer"] = bool(q3["framebuffer"]) and q3["canvas"] == [
            round(v) for v in q3["framebuffer"]]
        health = page.get("health") or {}
        checks["quest3_picture_ok"] = health.get("picture") == "ok" and health.get("glErrors") == 0 \
            and not page.get("failed")
        # The profile's switches while the session runs: plants hidden, the
        # views at half scale (XRView.requestViewportScale), and back.
        width = lambda: ((run.xr().get("eyes") or [{}])[0].get("viewport") or [0, 0, 0, 0])[2]  # noqa: E731
        full = width()
        run.js("window.ocw.console('vrprofile hide plants'); window.ocw.console('vrprofile scale 0.5')")
        halved = run.until(lambda: 0 < width() < 0.6 * full, 20)
        run.wait(3.0)
        s["shots"]["quest3_half_no_plants"] = run.shot(base + "-quest3-half-no-plants.jpg")
        half = width()
        run.js("window.ocw.console('vrprofile show plants'); window.ocw.console('vrprofile scale 1')")
        restored = run.until(lambda: width() == full, 20)
        s["switches"] = {"eye_width": full, "eye_width_at_half": half,
                         "restored": bool(restored)}
        checks["profile_switches_parts_off_and_on"] = bool(halved) and bool(restored) \
            and any("prof: switched off: plants, render scale 0.5" in t for t in lines)
        if run.page_xr().get("state") == "running":
            run.click("ocw-xr-enter")
        run.until(lambda: run.page_xr().get("state") == "ended", 30)

        # 6. Without the emulator.
        cdp.call("Page.removeScriptToEvaluateOnNewDocument", {"identifier": script})
        run.ticking = False
        cdp.call("Page.navigate", {"url": url})
        run.until(lambda: run.ticking, 120)
        unsupported = run.until(lambda: run.page_xr().get("state") == "unsupported", 30)
        run.wait(2.0)
        note = run.js("(() => { const n = document.getElementById('ocw-xr-note'); return n && !n.hidden ? n.textContent : ''; })()")
        button_hidden = run.js("(() => { const b = document.getElementById('ocw-xr-enter'); return !b || b.hidden; })()")
        s["unsupported"] = {"note": note, "button_hidden": button_hidden, "app": run.xr().get("state")}
        s["shots"]["unsupported"] = run.shot(base + "-unsupported.jpg")
        checks["unsupported_says_why"] = bool(unsupported) and bool(note) and bool(button_hidden) \
            and run.xr().get("state") == "unsupported"
        # 7. The VR preview site opened without xr=1 (its config.json's
        # build says WebXR, and it has no other module): the WebXR build.
        site = tempfile.mkdtemp(prefix="ocw-xr-site-")
        for name in os.listdir(a.dir):
            if name != "config.json" and (not name.startswith("ocw_web") or name.startswith("ocw_web_webxr")):
                os.symlink(os.path.abspath(os.path.join(a.dir, name)), os.path.join(site, name))
        with open(os.path.join(site, "config.json"), "w") as f:
            json.dump({"build": "test · WebXR"}, f)
        vr_site = tw.web_serve().server(site, stats={})
        threading.Thread(target=vr_site.serve_forever, daemon=True).start()
        try:
            plain = f"http://127.0.0.1:{vr_site.server_address[1]}/?{a.query}"
            cdp.call("Page.addScriptToEvaluateOnNewDocument", {"source": emulator_script(iwer, a.eye_height)})
            run.ticking = False
            cdp.call("Page.navigate", {"url": plain})
            run.until(lambda: run.ticking, 120)
            offered = run.until(lambda: run.page_xr().get("state") == "offered", 30)
            run.wait(2.0)
            chosen = run.json("window.ocwGpu") or {}
            s["vr_site_without_xr"] = {"url": plain, "gpu": chosen, "offered": bool(offered)}
            s["shots"]["vr_site_without_xr"] = run.shot(base + "-vr-site-without-xr.jpg")
            checks["vr_site_loads_the_webxr_build_without_xr_1"] = chosen.get("xr") is True and bool(offered)
        finally:
            vr_site.shutdown()
            shutil.rmtree(site, ignore_errors=True)
        run.drain()
    except Done:
        pass
    except Exception as e:  # noqa: BLE001 – reported in the summary
        s["error"] = repr(e)
    finally:
        try:
            cdp.send("Browser.close", session=False)
            proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            proc.kill()
        httpd.shutdown()
        shutil.rmtree(profile, ignore_errors=True)
    # A page exception fails a single case (--only) just as it fails a
    # complete ride, even when every button was where it belonged.
    checks["no_errors"] = not run.errors
    s["errors"] = run.errors
    s["ok"] = "error" not in s and all(checks.values())
    log.write("\n--- console ---\n" + "\n".join(lines) + "\n")
    log.write("\n--- summary ---\n" + json.dumps(s, indent=2) + "\n")
    log.close()
    with open(base + ".json", "w") as f:
        json.dump(s, f, indent=2)
    print(json.dumps({k: s.get(k) for k in ("ok", "checks", "enter", "timing", "memory", "head", "ipd_m", "shots", "never",
                                           "error", "errors")}, indent=2))
    for name, r in (s.get("headset") or {}).items():
        print(f"headset {name}: seconds {r['seconds']}, memory {r['memory']}")
    sys.exit(0 if s["ok"] else 1)


if __name__ == "__main__":
    main()
