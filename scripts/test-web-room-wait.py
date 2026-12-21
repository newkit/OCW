#!/usr/bin/env python3
"""The browser's waiting card for a hosted ride's room (spec 6.2 *Waiting for
a ride's room*, R2 – R5; spec 11.4).

    scripts/test-web-room-wait.py [--page apps/web/web] [--out test-output/web]
                                  [--gpu webgpu|webgl2|both] [--only a,b] [--before]

Headless Chromium (the pinned browser, muted) opens a join link
(`?together=1&room=ride-7`) of the page in PAGE – only the page and its
scripts, no app module: the card comes before the module – with a
config.json whose public server is a made-up host (`join.ocw.test`). Its
join info is answered by this script through the DevTools protocol
(Fetch.requestPaused), so nothing leaves the machine:

  far        planned, the room opens tomorrow: the date, Add to calendar,
             the ride's page; no poll after the first
  live       planned, opens in 12:34: the countdown, "Start … · in 27:34",
             "3 riders waiting"; polls carry &wait=TOKEN
  opens      planned, opens in 6 s on a server clock 3 h ahead of the
             browser's: the countdown follows the server's clock, the last
             minute polls every 1.5 – 2.5 s, the first 200 joins (the
             server and certificate in the address, the module loading)
  ended / cancelled / failed / unknown   each its own card, never "cannot be
             reached"
  legacy     an old server's plain 404 "no such room": the old words, no
             wrong headline
  unreachable  the fetch fails: "cannot be reached" (the only case)

--before takes the pictures only (no checks): today's page on the same
links, for the before / after comparison.

  OUT/room-wait-<time>-<gpu>-<case>.jpg   a picture per case
  OUT/room-wait-<time>.json / .log        the checks, the console

Exits 0 when every check passed.
"""

import argparse
import base64
import datetime
import importlib.util
import json
import os
import shutil
import sys
import tempfile
import threading
import time
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
FAKE = "https://join.ocw.test"
ROOM = "ride-7"
MIN = 60_000


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


tw = load("test_web", "test-web.py")
ws = load("web_serve", "web-serve.py")


def now_ms():
    return int(time.time() * 1000)


RIDE = {"title": "Feldberg evening ride", "world": "Black Forest north", "route": "Feldberg loop",
        "km": 42.0, "climb_m": 850, "kind": "group",
        "calendar": FAKE + "/rides/ride-7.ics", "page": "/rides/ride-7"}


class Fake:
    """The join info of one case: (status, content type, body) per poll."""

    def __init__(self, case, skew_ms=0):
        self.case, self.skew = case, skew_ms
        self.start = now_ms() + skew_ms
        self.polls = []  # (client ms, url)

    def server_now(self):
        return now_ms() + self.skew

    def answer(self, url):
        self.polls.append((now_ms(), url))
        t, s = self.server_now(), self.start
        c = self.case
        room = lambda state, **kw: (404, "application/json", json.dumps(  # noqa: E731
            {"room": ROOM, "state": state, "now": t, **kw}))
        if c == "far":
            day = 86_400_000
            # Tomorrow, 18:00 – 18:15 local (Europe/Zurich, UTC+1 in winter).
            opens = (s // day + 1) * day + 16 * 3_600_000 + 45 * MIN
            return room("planned", opens_at=opens, starts_at=opens + 15 * MIN, waiting=0, **RIDE)
        if c == "live":
            opens = s + 12 * MIN + 36_000
            return room("planned", opens_at=opens, starts_at=opens + 15 * MIN, waiting=3, **RIDE)
        if c == "opens":
            opens = s + 6_000
            if t < opens:
                return room("planned", opens_at=opens, starts_at=opens + 15 * MIN, waiting=5, **RIDE)
            return (200, "application/json", json.dumps({
                "webtransport": "https://join.ocw.test:47801", "cert_hashes": ["ab" * 32],
                "route": "hills", "rooms": []}))
        if c == "ended":
            return room("ended", opens_at=s - 70 * MIN, starts_at=s - 55 * MIN, ended_at=s - 5 * MIN,
                        results=FAKE + "/rides/ride-7/results", **{k: v for k, v in RIDE.items() if k not in ("calendar",)})
        if c == "cancelled":
            return room("cancelled", reason="Storm warning for the Feldberg – the organiser called it off.",
                        page="/rides/ride-7", title=RIDE["title"], world=RIDE["world"], route=RIDE["route"])
        if c == "failed":
            return room("failed", reason="the world could not be loaded on the server", title=RIDE["title"],
                        world=RIDE["world"], route=RIDE["route"], page="/rides/ride-7")
        if c == "unknown":
            return room("unknown")
        if c == "legacy":
            return (404, "text/plain", "no such room\n")
        if c == "unreachable":
            return None
        raise ValueError(c)


def serve_page(page):
    """The page and its scripts in a scratch folder with a config.json that
    names the made-up public server."""
    d = tempfile.mkdtemp(prefix="ocw-room-wait-")
    for f in os.listdir(page):
        src = os.path.join(page, f)
        if os.path.isfile(src):
            shutil.copy(src, d)
    with open(os.path.join(d, "config.json"), "w") as f:
        json.dump({"channel": "dev", "server": FAKE + "/join.json", "voice": ""}, f)
    httpd = ws.server(d, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    return d, httpd, f"http://127.0.0.1:{httpd.server_address[1]}/"


class Browser:
    def __init__(self, chromium, gpu, size=(1280, 720)):
        self.profile = tempfile.mkdtemp(prefix="ocw-chromium-")
        flags = tw.chromium_flags(self.profile, size[0], size[1], gpu)
        self.log = open(os.path.join(self.profile, "chromium.log"), "w")
        self.proc, self.cdp = tw.start_browser(chromium, flags, self.log)
        targets = self.cdp.call("Target.getTargets", session=False)["targetInfos"]
        page = next(t for t in targets if t["type"] == "page")
        self.cdp.session = self.cdp.call("Target.attachToTarget", {"targetId": page["targetId"], "flatten": True},
                                         session=False)["sessionId"]
        for m in ("Runtime.enable", "Page.enable"):
            self.cdp.call(m)
        self.cdp.call("Emulation.setDeviceMetricsOverride",
                      {"width": size[0], "height": size[1], "deviceScaleFactor": 1, "mobile": False})
        # Local times as a rider in the Black Forest sees them.
        self.cdp.call("Emulation.setTimezoneOverride", {"timezoneId": "Europe/Zurich"})
        self.cdp.call("Fetch.enable", {"patterns": [{"urlPattern": FAKE + "*", "requestStage": "Request"}]})
        self.seen = 0
        self.fake = None

    def serve(self, seconds, until=None):
        """Answers the made-up server's requests for `seconds` (or until
        `until()` is true)."""
        end = time.time() + seconds
        while time.time() < end:
            self.cdp.pump(0.1)
            while self.seen < len(self.cdp.events):
                e = self.cdp.events[self.seen]
                self.seen += 1
                if e["method"] == "Fetch.requestPaused":
                    self.answer(e["params"])
            if until and until():
                return True
        return False

    def answer(self, p):
        url = p["request"]["url"]
        rid = p["requestId"]
        cors = [{"name": "Access-Control-Allow-Origin", "value": "*"}, {"name": "Cache-Control", "value": "no-store"}]
        if urllib.parse.urlsplit(url).path != "/join.json":
            self.cdp.send("Fetch.fulfillRequest", {"requestId": rid, "responseCode": 404, "responseHeaders": cors,
                                                   "body": base64.b64encode(b"not here").decode()})
            return
        a = self.fake.answer(url) if self.fake else None
        if a is None:
            self.cdp.send("Fetch.failRequest", {"requestId": rid, "errorReason": "ConnectionRefused"})
            return
        status, ctype, body = a
        self.cdp.send("Fetch.fulfillRequest", {
            "requestId": rid, "responseCode": status,
            "responseHeaders": cors + [{"name": "Content-Type", "value": ctype}],
            "body": base64.b64encode(body.encode()).decode()})

    def card(self):
        return self.cdp.eval("""(() => { const s = document.getElementById('ocw-status');
          const t = (c) => { const e = s.querySelector('.ocw-wait-' + c); return e && !e.hidden ? e.textContent : ''; };
          return {cls: s.className, owner: s.dataset.owner || '', text: s.innerText, head: t('head'), big: t('big'), small: t('small'),
            count: t('count'), note: t('note'), about: t('about'),
            links: [...s.querySelectorAll('a')].map((a) => [a.textContent, a.getAttribute('href')]),
            state: window.ocwRoomWaitState || null, search: location.search}; })()""") or {}

    def close(self):
        try:
            self.cdp.send("Browser.close", session=False)
            self.proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            self.proc.kill()
        shutil.rmtree(self.profile, ignore_errors=True)


CASES = ("far", "live", "opens", "ended", "cancelled", "failed", "unknown", "legacy", "unreachable")


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--page", default="apps/web/web", help="the page's folder (index.html and its scripts)")
    p.add_argument("--out", default="test-output/web")
    p.add_argument("--chromium", default=None)
    p.add_argument("--gpu", choices=("webgpu", "webgl2", "both"), default="both")
    p.add_argument("--only", default="")
    p.add_argument("--before", action="store_true", help="pictures only (today's page), no checks")
    a = p.parse_args()
    chromium = a.chromium or tw.web_browser.find()
    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    tag = "before" if a.before else "room-wait"
    base = os.path.join(a.out, f"{tag}-{stamp}")
    only = [c for c in (a.only.split(",") if a.only else CASES) if c]
    scratch, httpd, url = serve_page(a.page)
    checks, lines, shots = [], [], []

    def check(name, ok, detail):
        if a.before:
            return
        checks.append({"check": name, "ok": bool(ok), "detail": detail})
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {detail}", flush=True)

    link = url + "?together=1&room=" + ROOM + "&name=Bea%20Climber"
    try:
        for gpu in (("webgpu", "webgl2") if a.gpu == "both" else (a.gpu,)):
            b = Browser(chromium, gpu)
            try:
                for case in only:
                    b.fake = Fake(case, skew_ms=3 * 3_600_000 if case == "opens" else 0)
                    mark = len(b.cdp.events)
                    b.cdp.call("Page.navigate", {"url": link})
                    name = f"{gpu}-{case}"
                    has_card = lambda: (b.card().get("head") or "") != ""  # noqa: E731
                    if a.before:
                        b.serve(6)
                    elif case == "opens":
                        b.serve(15, has_card)
                        b.serve(1.5)
                        first = b.card()
                        # A picture of the last seconds, then wait for the join.
                        shots.append(b.cdp.screenshot(f"{base}-{name}-countdown.jpg"))
                        joined = b.serve(25, lambda: "server=" in (b.card().get("search") or ""))
                        b.serve(1)
                    else:
                        b.serve(15, has_card)
                        b.serve(5 if case == "far" else 3)
                    c = b.card()
                    shots.append(b.cdp.screenshot(f"{base}-{name}.jpg"))
                    said = [tw.console_text(e) for e in b.cdp.events[mark:] if e["method"] == "Runtime.consoleAPICalled"]
                    lines.extend(f"[{name}] {t}" for t in said)
                    polls = b.fake.polls
                    lines.append(f"[{name}] card: {json.dumps(c, ensure_ascii=False)}")
                    lines.append(f"[{name}] polls: {[u for _, u in polls]}")
                    unreach = "cannot be reached" in (c.get("text") or "")
                    if case == "far":
                        check(name, c.get("big", "").startswith("Room opens tomorrow at 17:45") and c.get("small") == "Start 18:00"
                              and any(t == "Add to calendar" for t, _ in c.get("links", [])) and len(polls) == 1
                              and not unreach,
                              f"{c.get('big')!r} / {c.get('small')!r}, links {c.get('links')}, polls {len(polls)}")
                    elif case == "live":
                        big = c.get("big", "")
                        check(name, big.startswith("Room opens in 12:") and "· in 27:" in c.get("small", "")
                              and c.get("count") == "3 riders waiting" and polls and "&wait=" in polls[0][1]
                              and not unreach,
                              f"{big!r} / {c.get('small')!r} / {c.get('count')!r}, first poll {polls[0][1] if polls else None}")
                    elif case == "opens":
                        fbig = first.get("big", "")
                        gaps = [round((polls[i + 1][0] - polls[i][0]) / 1000, 2) for i in range(len(polls) - 1)]
                        fast = gaps[:-1] if len(gaps) > 1 else gaps
                        # Joined, the screen is the loading screen again – not a
                        # card the page keeps: the app hides it when the ride
                        # shows (the card stayed over every room's ride,
                        # 2026-12-20: sound, no picture).
                        # (No app module here: the page's own "Start failed"
                        # for the missing module may follow – not a card.)
                        handed = c.get("cls") != "room-wait" \
                            and (c.get("owner") != "page" or c.get("text", "").startswith("Start failed"))
                        check(name, joined and fbig.startswith("Room opens in 0:0") and "joining" in " ".join(said)
                              and all(1.3 <= g <= 2.9 for g in fast) and "cert-hash=" in c.get("search", "")
                              and handed,
                              f"countdown {fbig!r} on a server clock 3 h ahead, poll gaps {gaps} s, "
                              f"joined: {joined}, address {c.get('search')}, the screen after the join: "
                              f"class {c.get('cls')!r}, owner {c.get('owner')!r}")
                    elif case == "unreachable":
                        check(name, unreach and c.get("head", "").startswith("The public server cannot be reached"),
                              f"{c.get('head')!r} / {c.get('note')!r}")
                    else:
                        want = {"ended": "Feldberg evening ride ended at ", "cancelled": "Feldberg evening ride was cancelled",
                                "failed": "Feldberg evening ride did not open: the world could not be loaded",
                                "unknown": "There is no ride “ride-7”",
                                "legacy": "The ride “ride-7” is not open on the server (any more)."}[case]
                        extra = True
                        if case == "ended":
                            extra = any(t == "Results" for t, _ in c.get("links", []))
                        check(name, c.get("head", "").startswith(want) and not unreach and extra and len(polls) == 1,
                              f"{c.get('head')!r}, links {c.get('links')}, polls {len(polls)}")
            finally:
                b.close()
    finally:
        httpd.shutdown()
        shutil.rmtree(scratch, ignore_errors=True)
    with open(base + ".log", "w") as f:
        f.write("\n".join(lines) + "\n")
    with open(base + ".json", "w") as f:
        json.dump({"page": a.page, "before": a.before, "checks": checks, "shots": shots}, f, indent=2, ensure_ascii=False)
    for s in shots:
        print("picture:", s)
    bad = [c for c in checks if not c["ok"]]
    print(f"{len(checks) - len(bad)}/{len(checks)} checks passed" if not a.before else f"{len(shots)} pictures")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
