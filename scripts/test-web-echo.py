#!/usr/bin/env python3
"""The echo test page in the browser (spec 7.1.14; 11.4).

    scripts/test-web-echo.py [--out test-output/web-echo] [--dir target/web]
                             [--chromium chromium] [--software] [--views desktop,phone]

Headless Chromium (WebGPU) with a fake microphone – Chromium's
`--use-fake-device-for-media-stream --use-fake-ui-for-media-stream` playing a
test file (`--use-file-for-fake-audio-capture`: speech-like bursts with
pauses and one clipped burst every 8 s) – rides the Hills on the page's own
server, a desktop window (1280x720) and an iPhone 15 in portrait (393x852,
touch), and opens Settings → … → Echo test (`menu echo-test`):

- the microphone opens only now (no getUserMedia before the page opens),
  its rate and name show; the level moves into the green range and back
  (`window.ocw.echoTest()`: the RMS bar in dBFS, the peak hold, the
  waveform's peak), the speaking lamp opens and closes, the clip lamp
  lights on the clipped burst;
- the voice threshold moves with `set voice.gate_db` (the row's ← / →);
- *Record and play back*: 5 s recorded, then played back – the playback's
  meter and waveform move;
- *Test via server* on the page's local server: "no voice server", the
  local test still works; with the simulated Echo bot
  (`voice.echo-test-fake speech --echo 300`) the round trip is measured
  near 300 ms;
- the page and its meters lie inside the window (phone: scaled to its
  width), clear of the touch buttons; closing the page closes the
  microphone (the track ends).

  OUT/web-echo-<time>-<view>-<step>.jpg      the pictures
  OUT/web-echo-<time>.json / .log            the checks, the console

Exits 0 when every check holds.
"""

import argparse
import datetime
import importlib.util
import json
import math
import os
import shutil
import struct
import sys
import tempfile
import threading
import time
import wave

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import web_browser  # noqa: E402  (scripts/web_browser.py: the pinned browser)

HERE = os.path.dirname(os.path.abspath(__file__))

LOOKS = {
    "desktop": "character --body c --age 30s --hair-colour #4E342E",
    "phone": "character --body a --age 40s --hair-colour #C62828",
}


def test_web():
    spec = importlib.util.spec_from_file_location("test_web", os.path.join(HERE, "test-web.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def write_mic(path, rate=48000, seconds=8.0):
    """Speech-like bursts (syllables of a gliding voice, words with pauses)
    around -16 dBFS, and one clipped burst at 6.2 s."""
    with wave.open(path, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        frames = bytearray()
        for i in range(int(seconds * rate)):
            t = i / rate
            word = t % 2.0
            on = word < 1.3 and (t % 0.26) < 0.18
            env = math.sin(math.pi * (t % 0.26) / 0.18) if on else 0.0
            pitch = 150 + 50 * math.sin(t * 1.3)
            x = env * (0.7 * math.sin(2 * math.pi * pitch * t) + 0.3 * math.sin(4 * math.pi * pitch * t))
            amp = 0.4
            if 6.2 <= t < 6.45:
                amp, x = 1.0, math.copysign(1.0, math.sin(2 * math.pi * 300 * t))
            frames += struct.pack("<h", max(-32767, min(32767, int(32767 * amp * x))))
        w.writeframes(bytes(frames))


def overlap(a, b):
    return (min(a[0] + a[2], b[0] + b[2]) - max(a[0], b[0]) > 1
            and min(a[1] + a[3], b[1] + b[3]) - max(a[1], b[1]) > 1)


def run_view(tw, web_ui_test, a, base, httpd, mic, label, size, phone, summary, log):
    w, h = size
    opts = ["bots=0", "power=200"] + (["touch=on"] if phone else [])
    url = f"http://127.0.0.1:{httpd.server_address[1]}/?" + "&".join(opts)
    profile = tempfile.mkdtemp(prefix="ocw-chromium-")
    flags = tw.chromium_flags(profile, w, h, "webgpu", a.software) + [
        "--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream",
        f"--use-file-for-fake-audio-capture={mic}",
        "--autoplay-policy=no-user-gesture-required",
        "--disable-background-timer-throttling", "--disable-renderer-backgrounding",
    ]
    proc, cdp = tw.start_browser(a.chromium, flags, log)
    lines = []
    out = {"url": url, "samples": {}}
    summary[label] = out
    try:
        targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
        page = next(t for t in targets if t["type"] == "page")
        cdp.session = cdp.call("Target.attachToTarget",
                               {"targetId": page["targetId"], "flatten": True},
                               session=False)["sessionId"]
        for m in ("Runtime.enable", "Log.enable", "Page.enable"):
            cdp.call(m)
        cdp.call("Emulation.setDeviceMetricsOverride",
                 {"width": w, "height": h, "deviceScaleFactor": 1, "mobile": phone})
        if phone:
            cdp.call("Emulation.setTouchEmulationEnabled", {"enabled": True, "maxTouchPoints": 5})
        # Count getUserMedia calls: none before the page opens.
        cdp.call("Page.addScriptToEvaluateOnNewDocument", {"source": """
            (() => { const md = navigator.mediaDevices; if (!md) return;
              const orig = md.getUserMedia.bind(md); window.__ocwGum = 0; window.__ocwTracks = [];
              md.getUserMedia = (c) => { window.__ocwGum++; return orig(c).then((s) => {
                for (const t of s.getTracks()) window.__ocwTracks.push(t); return s; }); };
            })();"""})
        cdp.call("Page.navigate", {"url": url})
        ui = web_ui_test.UiTest(cdp, f"{base}-{label}", lines, a.out)
        end = time.time() + 120
        while time.time() < end and not any("ticks" in l and "local server running" in l for l in lines):
            ui.pump(0.3)

        def check(name, ok, detail=None):
            ui.check(f"{label}: {name}", ok, detail)

        def state():
            try:
                return json.loads(cdp.eval("window.ocw.echoTest ? window.ocw.echoTest() : '{}'") or "{}")
            except Exception:  # noqa: BLE001
                return {}

        def wait(pred, timeout=8.0):
            end = time.time() + timeout
            got = state()
            while time.time() < end and not pred(got):
                ui.pump(0.2)
                got = state()
            return got

        def sample(seconds):
            """The meter over `seconds`: every state, ~10 per second."""
            got = []
            end = time.time() + seconds
            while time.time() < end:
                ui.pump(0.1)
                got.append(state())
            return got

        for line in ("weather.transition instant", "weather clear", "time 2026-06-21 11:00", LOOKS[label]):
            ui.console(line)
        ui.pump(2.0)
        gum = cdp.eval("window.__ocwGum")
        check("no microphone asked for before the page opens", gum in (0, None), gum)
        ui.console("menu echo-test")
        menu = ui.wait_menu(lambda m: m.get("open") and m.get("title") == "Echo test", timeout=5.0)
        check("Shift+E's page opens (menu echo-test)", menu.get("title") == "Echo test", menu.get("title"))
        got = wait(lambda s: s.get("open") and s.get("rate", 0) > 0 and s.get("seconds", 0) > 1.0, 12.0)
        check("the microphone opens with the page: its rate and name",
              got.get("rate", 0) >= 8000 and bool(got.get("input")) and not got.get("error"),
              {k: got.get(k) for k in ("rate", "input", "error", "hint")})
        check("the browser asked for the microphone once", cdp.eval("window.__ocwGum") == 1,
              cdp.eval("window.__ocwGum"))
        live = sample(8.5)
        lv = [s.get("level_db", -100) for s in live if s]
        rms = [s.get("rms_db", -100) for s in live if s]
        waves = [s.get("wave_peak", 0) for s in live if s]
        speaking = [bool(s.get("speaking")) for s in live if s]
        out["samples"]["live"] = {"level": [min(lv), max(lv)], "rms": [min(rms), max(rms)],
                                  "wave_peak": max(waves), "speaking": [any(speaking), not all(speaking)],
                                  "clip": any(s.get("clip") for s in live)}
        check("speaking moves the bar into the green range (-30 to -6 dBFS)",
              any(-30 <= x <= -6 for x in lv), out["samples"]["live"]["level"])
        check("and back down in the pauses (the RMS moves by 20 dB or more)",
              max(rms) - min(rms) >= 20, out["samples"]["live"]["rms"])
        check("the waveform moves", max(waves) > 0.1, max(waves))
        check("the peak-hold marker sits at or above the bar",
              all(s.get("hold_db", -100) >= s.get("level_db", -100) - 0.5 for s in live if s))
        check("the speaking lamp opens and closes", any(speaking) and not all(speaking), speaking[:20])
        check("the clip lamp lights on the clipped burst", any(s.get("clip") for s in live))
        ui.shot("live")
        menu = ui.menu()
        boxes = [r for r in (menu.get("rows") or []) if r] + ([menu["scope"]] if menu.get("scope") else [])
        check("the meters show on the page", bool(menu.get("scope")), menu.get("scope"))
        check("rows and meters inside the window",
              all(b[0] >= -1 and b[1] >= -1 and b[0] + b[2] <= w + 1 and b[1] + b[3] <= h + 1 for b in boxes),
              boxes)
        try:
            hud = json.loads(cdp.eval("window.ocw.hudLayout ? window.ocw.hudLayout() : '{}'") or "{}")
        except Exception:  # noqa: BLE001
            hud = {}
        clear = [b for b in (hud.get("buttons") or []) if menu.get("scope") and overlap(menu["scope"], b)]
        check("the meters keep clear of the touch buttons", not clear, {"buttons": hud.get("buttons"), "scope": menu.get("scope")})
        if hud.get("voice_panel") and menu.get("scope"):
            check("the meters keep clear of the voice panel", not overlap(hud["voice_panel"], menu["scope"]))
        # The threshold: the row's ← / → set it.
        ui.console("set voice.gate_db -20")
        got = wait(lambda s: s.get("gate_db") == -20, 4.0)
        check("the voice threshold moves (set voice.gate_db -20)", got.get("gate_db") == -20, got.get("gate_db"))
        ui.pump(1.0)
        ui.shot("threshold")
        ui.console("set voice.gate_db -45")
        # Record and play back.
        ui.console("voice.echo-test record")
        got = wait(lambda s: s.get("mode") == "Recording", 3.0)
        check("Record: recording", got.get("mode") == "Recording", got.get("mode"))
        ui.pump(2.5)
        ui.shot("recording")
        got = wait(lambda s: s.get("mode") == "Playing", 6.0)
        check("after 5 s: playing back", got.get("mode") == "Playing", got.get("mode"))
        play = sample(2.5)
        out["samples"]["playback"] = {"out_hold": max(s.get("out_hold_db", -100) for s in play),
                                      "out_wave": max(s.get("out_wave_peak", 0) for s in play)}
        check("the playback's meter and waveform move",
              out["samples"]["playback"]["out_hold"] > -30 and out["samples"]["playback"]["out_wave"] > 0.05,
              out["samples"]["playback"])
        ui.shot("playback")
        got = wait(lambda s: s.get("mode") == "Live", 5.0)
        check("then back to the live meter", got.get("mode") == "Live", got.get("mode"))
        # The server test on the page's own server: says why not.
        ui.console("voice.echo-test server")
        menu = ui.wait_menu(lambda m: any("no voice server" in t for t in m.get("text", [])), 4.0)
        check("Test via server without a voice server says so",
              any("no voice server" in t for t in menu.get("text", [])), menu.get("text"))
        check("the local meter still runs", wait(lambda s: s.get("level_db", -100) > -60, 3.0).get("level_db", -100) > -60)
        ui.shot("no-server")
        ui.console("voice.echo-test stop")
        # A simulated Echo bot: the round trip.
        ui.console("voice.echo-test-fake speech --echo 300")
        ui.pump(1.0)
        ui.console("voice.echo-test server")
        got = wait(lambda s: s.get("round_trip_ms") is not None, 10.0)
        rt = got.get("round_trip_ms")
        out["samples"]["round_trip_ms"] = rt
        check("the simulated Echo bot's round trip is measured near 300 ms",
              rt is not None and abs(rt - 300) <= 30, rt)
        ui.pump(1.0)
        ui.shot("echo-bot")
        ui.console("voice.echo-test stop")
        ui.console("voice.echo-test-fake off")
        # Closing the page closes the microphone.
        ui.console("menu close")
        ui.pump(1.5)
        ended = cdp.eval("window.__ocwTracks.length > 0 && window.__ocwTracks.every((t) => t.readyState === 'ended')")
        check("closing the page closes the microphone (its tracks ended)", ended is True, ended)
        got = state()
        check("and the page's state is off", got.get("open") is False, got.get("open"))
        out["checks"] = ui.checks
        out["shots"] = ui.shots
    except Exception as e:  # noqa: BLE001
        out["error"] = repr(e)
    finally:
        try:
            cdp.send("Browser.close", session=False)
            proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            proc.kill()
        shutil.rmtree(profile, ignore_errors=True)
    log.write(f"\n--- console ({label}) ---\n" + "\n".join(lines) + "\n")
    return "error" not in out and bool(out.get("checks")) and all(c["ok"] for c in out["checks"])


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web-echo")
    p.add_argument("--chromium", default=None)
    p.add_argument("--software", action="store_true")
    p.add_argument("--views", default="desktop,phone")
    a = p.parse_args()
    a.chromium = a.chromium or web_browser.find()
    tw = test_web()
    missing = tw.web_serve().missing_build(a.dir, ["ocw_web_bg.wasm"])
    if missing:
        sys.exit(missing)
    import web_ui_test

    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(a.out, "web-echo-" + stamp)
    mic = base + ".mic.wav"
    write_mic(mic)
    httpd = tw.web_serve().server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    log = open(base + ".log", "w")
    summary = {"browser": web_browser.describe(a.chromium)}
    ok = True
    views = {"desktop": ((1280, 720), False), "phone": ((393, 852), True)}
    try:
        for label in a.views.split(","):
            size, phone = views[label]
            ok = run_view(tw, web_ui_test, a, base, httpd, mic, label, size, phone, summary, log) and ok
    finally:
        httpd.shutdown()
    summary["ok"] = ok
    log.write("\n--- summary ---\n" + json.dumps(summary, indent=2, ensure_ascii=False) + "\n")
    log.close()
    with open(base + ".json", "w") as f:
        json.dump(summary, f, indent=2, ensure_ascii=False)
    print(json.dumps(summary, indent=2, ensure_ascii=False))
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
