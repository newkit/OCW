#!/usr/bin/env python3
"""The workshop app in headless Chromium (spec 14 Phase 4, 4Q *Tests*;
spec 11.4): `make test-workshop-web` (after `make workshop-web`).

For each GPU build (WebGPU, then WebGL 2: `?gpu=…`) it opens the page
twice, muted and on loopback only:

- **signed out** (`auth=off`, a fresh browser profile): the page opens
  straight into the workshop with a made-up local rider; a second rider
  with another bike and look is added and chosen, the frame painted; the
  workshop, the garage wall, the dressing room and the jersey designer
  are photographed; the way through the tabs, the list, a page and *Room*
  goes by real clicks, on an upright phone and one on its side by real
  taps (4T); the small pictures, the rider and the bike are
  really drawn and no shader failed; a part and a kit item are bought and the jersey
  redesigned, a pair of cycling glasses bought – then the page is loaded
  again and must show the same rider, balance, parts, kit and jersey (the
  browser's storage);
- **signed in** at the fake accounts server (`crates/ocw-test-issuer`,
  started here with `cargo run -p ocw-test-issuer --example serve`;
  `auth=<issuer>`): `account signin google` goes through the issuer's
  redirect back to the page, which signs in as the made-up "Ada Rider";
  the wallet is the account's (its hearts), a purchase and a kit change
  reach the account (the issuer's `/test/accounts`: balance, garage,
  rider) and nothing of it lands in the page's local wallet.

Screenshots (one picture per file) and the summary go to OUT/ with
`index.md` rows; the riders and bikes differ between the shots.

Needs Playwright (`make deps-webkit` makes its venv) and the pinned
Chromium (scripts/web_browser.py). Exits 0 when every check passed.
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
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
VENV = os.path.join(os.path.expanduser("~"), ".cache", "ocw", "playwright-venv")
GPUS = ("webgpu", "webgl2")
# The looks per GPU build: made-up names, other bikes, bodies and colours
# (CLAUDE.md: vary the riders between shots).
LOOKS = {
    "webgpu": {
        "rider": "Cleo Sprinter", "bike": "tt", "kit": "chevrons", "body": "b", "face": "round",
        "paint": "#F9A825", "jersey": "#1565C0",
    },
    "webgl2": {
        "rider": "Dana Rouleur", "bike": "road", "kit": "sash", "body": "a", "face": "square",
        "paint": "#2E7D32", "jersey": "#AD1457",
    },
}

# A pair every signed-out rider can pay after the other purchases: part id
# and price (assets/parts.toml).
GLASSES = ("glasses.budget.entry", 40)
# The self-tinting lens for them.
LENS = ("lens.self-tinting.mid", 30)


def in_venv():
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
    """The fake accounts server on loopback; returns (process, issuer URL)."""
    env = dict(os.environ, OCW_AUDIO="off")
    p = subprocess.Popen(["cargo", "run", "-q", "-p", "ocw-test-issuer", "--example", "serve"],
                         cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log, text=True, env=env)
    line = p.stdout.readline().strip()
    if not line.startswith("http://127.0.0.1:"):
        p.kill()
        raise RuntimeError(f"the fake issuer did not start: {line!r}")
    return p, line


def account(issuer):
    """The fake issuer's one account (a fresh issuer per session), {} before
    the sign-in."""
    with urllib.request.urlopen(issuer + "/test/accounts", timeout=10) as r:
        found = json.loads(r.read())
    return found[0] if len(found) == 1 else {}


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web-workshop")
    p.add_argument("--out", default="test-output/workshop-web")
    p.add_argument("--gpus", default=",".join(GPUS))
    p.add_argument("--size", default="1280x800")
    p.add_argument("--no-signin", action="store_true", help="skip the signed-in session (no fake issuer)")
    p.add_argument("--python", default=None)
    a = p.parse_args()
    if not in_venv():
        py = a.python or os.path.join(VENV, "bin", "python")
        if not os.path.exists(py):
            print("test-workshop-web: no Playwright here – run `make deps-webkit` first", file=sys.stderr)
            sys.exit(2)
        sys.exit(subprocess.call([py, os.path.abspath(__file__), *sys.argv[1:]]))
    from playwright.sync_api import sync_playwright
    import shot_check  # noqa: E402  (scripts/shot_check.py)
    import workshop_scene_check as scene_check  # noqa: E402
    from web_browser import MUTE_FLAGS, mute_browser  # noqa: E402  (no sound: spec 11.4)

    ws = load("web_serve", "web-serve.py")
    missing = ws.missing_build(a.dir, ["ocw-gpu.js", "ocw_workshop_bg.wasm", "ocw_workshop_webgl2_bg.wasm"])
    if missing:
        sys.exit(missing)
    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(a.out, "workshop-web-" + stamp)
    httpd = ws.server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    w, h = (int(v) for v in a.size.split("x"))
    checks, lines, shots, rows = [], [], [], []
    summary = {"ok": False, "root": root}
    issuer_log = open(base + "-issuer.log", "w")

    def check(name, ok, detail=""):
        checks.append({"check": name, "ok": bool(ok), "detail": str(detail)[:700]})
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {str(detail)[:220]}", flush=True)

    def session(browser, gpu, label, query, ctx=None):
        own = ctx is None
        if own:
            ctx = browser.new_context(viewport={"width": w, "height": h})
        pg = ctx.new_page()
        errors = []
        pg.on("console", lambda m: lines.append(f"[{gpu} {label}] {m.type}: {m.text}"))
        pg.on("pageerror", lambda e: errors.append(str(e)))
        return ctx, pg, errors, own

    def state(pg):
        try:
            return json.loads(pg.evaluate("() => window.ocw && window.ocw.state ? window.ocw.state() : '{}'") or "{}")
        except Exception:  # noqa: BLE001  (navigating)
            return {}

    def wait(pg, pred, seconds=60):
        end = time.time() + seconds
        s = {}
        while time.time() < end:
            s = state(pg)
            try:
                if s and pred(s):
                    return s
            except (KeyError, TypeError):
                pass
            pg.wait_for_timeout(250)
        return s

    def console(pg, line, settle=600):
        pg.evaluate("(l) => window.ocw.console(l)", line)
        pg.wait_for_timeout(settle)
        return state(pg)

    def shot(pg, gpu, what, caption):
        f = f"{base}-{gpu}-{what}.jpg"
        # Never a garbled picture kept as if it were fine (spec 11.4.4).
        data, info = shot_check.guarded_shot(lambda: pg.screenshot(type="jpeg", quality=88), log=print)
        if data:
            with open(f, "wb") as out:
                out.write(data)
        if info["verdict"] in ("garbled", "none"):
            check(f"{gpu}: the picture {what} is clean", False, shot_check.describe(info))
        shots.append(f)
        rows.append((os.path.basename(f), f"{caption} ({'WebGPU' if gpu == 'webgpu' else 'WebGL 2'})"))

    def finished_pictures(s):
        pictures = s.get("pictures") or {}
        return (pictures.get("cached", 0) > 0 and pictures.get("rendering") == 0
                and pictures.get("queued") == 0 and bool(scene_check.cards(s.get("targets"))))

    def check_pictures(pg, label):
        s = wait(pg, finished_pictures, 120)
        if finished_pictures(s):
            # Wait out the 0.12 s fade, then measure the finished frame.
            pg.wait_for_timeout(250)
            s = state(pg)
            gray = shot_check.decode_gray(pg.screenshot(type="jpeg", quality=92))
        else:
            gray = None
        if not gray or not finished_pictures(s):
            empty = ["unfinished", s.get("pictures")]
        elif not scene_check.cards(s["targets"], gray[:2]):
            empty = ["no card in sight"]
        else:
            empty = scene_check.empty_cards(gray, s["targets"])
        check(label, not empty, empty)
        return s.get("pictures") or {}

    def drawn(pg, gpu, look):
        """The scene is really there: the small pictures, the rider and the
        bike (scripts/workshop_scene_check.py)."""
        def gray():
            g = shot_check.decode_gray(pg.screenshot(type="jpeg", quality=92))
            if not g:
                raise RuntimeError("no decoder for the pictures here (Pillow or ffmpeg)")
            return g
        # Beside the panel (its right edge at 643 of 720 px height).
        left = 660 * h / 720
        free = (left, 60, w - left - 20, h - 80)
        for page, lines_of in (("jersey", lambda c: f"kit.design --jersey {c} --pattern {look['kit']}"),
                               ("frame", lambda c: f"workshop.paint {c}")):
            console(pg, f"workshop.page {page}", 3000)
            console(pg, lines_of("#FFFFFF"), 2500)
            a_ = gray()
            console(pg, lines_of("#101010"), 2500)
            share = scene_check.changed(a_, gray(), free)
            what = "rider" if page == "jersey" else "bike"
            check(f"{gpu}: the {what} is drawn (another colour changes the picture)", share > 0.01,
                  f"{share:.2%} of the free part")
            console(pg, lines_of(look["jersey"] if page == "jersey" else look["paint"]), 2500)
            check_pictures(pg, f"{gpu}: every small picture of the page {page} shows something")
            shot(pg, gpu, f"page-{page}", f"The page {page} with the {what} beside it: {look['rider']}")

    def reopen(pg, label):
        """Use the app's own way back in. Closing is queued: a busy
        browser can read another command before it finishes. Closing the
        menu by hand also races its automatic return after 20 frames.
        """
        def menu(s):
            return s.get("menu") or {}

        console(pg, "workshop close", 0)
        s = wait(pg, lambda s: not s.get("open") and menu(s).get("open"), 15)
        if not menu(s).get("open") or (menu(s).get("items") or [])[:1] != ["Workshop"]:
            raise AssertionError(f"{label}: no Workshop item after closing: {menu(s)}")
        console(pg, "menu select", 0)

        def ready(s):
            return s.get("open") and not menu(s).get("open") and "tab:1" in (s.get("targets") or {})

        s = wait(pg, ready, 15)
        check(f"{label}: enter from the menu", bool(ready(s)), [s.get("view"), menu(s)])
        if not ready(s):
            raise AssertionError(f"{label}: the workshop did not reopen")

    def walk(pg, gpu, press, how):
        """The tabs, a row's page and back, *Room* and back, by real presses
        in the middle of what is on the screen (4T)."""
        def go(name, pred, what):
            t = (wait(pg, lambda s: name in (s.get("targets") or {}), 15).get("targets") or {}).get(name)
            if t:
                box = pg.locator("canvas").first.bounding_box()
                press(box["x"] + t[0] + t[2] / 2, box["y"] + t[1] + t[3] / 2)
            s = wait(pg, pred, 15)
            ok = bool(t) and bool(s) and bool(pred(s))
            check(f"{gpu} {how}: {what}", ok, f"{name} {t} → {s.get('view')} {(s.get('page') or {}).get('title')}")
            pg.wait_for_timeout(1200)
        title = lambda s: (s.get("page") or {}).get("title")
        tab = lambda s: (s.get("page") or {}).get("tab")
        go("tab:1", lambda s: tab(s) == "Clothes" and not title(s), "the tab Clothes")
        go("row:1", lambda s: bool(title(s)), "a row opens its page")
        go("back", lambda s: not title(s) and tab(s) == "Clothes", "Back is the list")
        go("tab:2", lambda s: tab(s) == "Rider", "the tab Rider")
        items = lambda s: (s.get("menu") or {}).get("items") or []
        go("row:0", lambda s: [i.split(":")[0] for i in items(s)[:3]] == ["Name", "Height", "Weight"], "the rider's own page")
        s = console(pg, "menu back", 1500)
        check(f"{gpu} {how}: Back from it is the tab Rider",
              not s["menu"]["open"] and tab(s) == "Rider" and not title(s), f"{s['menu']} {s.get('page')}")
        go("tab:0", lambda s: tab(s) == "Bike", "the tab Bike")
        go("room", lambda s: s.get("view") == "Overview", "Room")
        go("back", lambda s: tab(s) == "Bike" and not title(s), "Back from the room is the list")

    def choose_face(pg, gpu, how, look):
        """Preview one face, apply a different one and check it on return.
        A tap goes straight to the choice. Neither action spends hearts.
        """
        mouse = how == "mouse"
        box = pg.locator("canvas").first.bounding_box()
        console(pg, "workshop.page face", 800)
        before = wait(pg, lambda s: "choice:0:1" in s["targets"], 15)

        def centre(s, name):
            x, y, w, h = s["targets"][name]
            return box["x"] + x + w / 2, box["y"] + y + h / 2

        def page(s):
            return s.get("page") or {}

        def fitted(s):
            return dict(page(s).get("list") or []).get("Face")

        def preview(s):
            return page(s).get("preview") or ""

        title = f"{gpu} {how}: face"
        targets = before.get("targets") or {}
        if not {"choice:0:0", "choice:0:1"}.issubset(targets):
            check(f"{title} choices in view", False, list(targets))
            return
        if mouse:
            pg.mouse.move(*centre(before, "choice:0:1"))
            show = wait(pg, lambda s: "Fine" in preview(s), 10)
            check(f"{title} hover previews without applying or moving the grid",
                  "Fine" in preview(show) and "Click" in preview(show) and
                  show["rider"] == before["rider"] and show["wallet"] == before["wallet"] and
                  (show.get("targets") or {}).get("choice:0:0") == targets["choice:0:0"],
                  [preview(show), fitted(show)])
        press = pg.mouse.click if mouse else pg.touchscreen.tap
        press(*centre(before, "choice:0:0"))
        after = wait(pg, lambda s: fitted(s) == "Classic" and not preview(s), 15)
        check(f"{title} press fits the card under the pointer",
              fitted(before) == look["face"].title() and fitted(after) == "Classic" and
              after["rider"] != before["rider"] and after["wallet"] == before["wallet"] and
              not preview(after), [fitted(before), fitted(after), preview(after)])
        console(pg, "workshop.page hair", 700)
        console(pg, "workshop.page face", 800)
        back = wait(pg, lambda s: page(s).get("title") == "Face" and fitted(s) == "Classic", 10)
        check(f"{title} stays selected when returning",
              fitted(back) == "Classic" and not preview(back), [fitted(back), preview(back)])
        console(pg, f"character --face {look['face']}")
        console(pg, "workshop.page bike", 900)

    def twice(pg, gpu, how):
        """Double taps (about 200 ms) on rows: the page opens, and the second
        tap changes nothing on the rider."""
        box = pg.locator("canvas").first.bounding_box()
        tapped = 0
        for tab, rows_ in (("clothes", (1, 2, 4)), ("rider", (0, 1, 2))):
            for i in rows_:
                before = console(pg, f"workshop.page {tab}", 1500)
                targets = before.get("targets") or {}
                t, foot = targets.get(f"row:{i}"), targets.get("ride")
                if not t or (foot and t[1] + t[3] > foot[1]):
                    continue  # below the list's foot on a phone on its side
                tapped += 1
                x, y = box["x"] + t[0] + t[2] / 2, box["y"] + t[1] + t[3] / 2
                pg.touchscreen.tap(x, y)
                pg.wait_for_timeout(150)
                pg.touchscreen.tap(x, y)
                pg.wait_for_timeout(1500)
                s = state(pg)
                opened = bool((s.get("page") or {}).get("title")) or s["menu"]["open"]
                same = s["rider"] == before["rider"]
                check(f"{gpu} {how}: a double tap on {tab} row {i} opens its page and changes nothing",
                      opened and same, f"opened {opened}, unchanged {same}, {(s.get('page') or {}).get('title')}")
                if s["menu"]["open"]:
                    console(pg, "menu back", 800)
        check(f"{gpu} {how}: rows were double-tapped", tapped >= 4, tapped)

    def flip(pg, gpu):
        """Leave choices before their cameras have finished (4T stage 5).
        The last page still loads and a phone keeps its budget on either GPU."""
        # A time trial bike has only one cockpit, so there is no Handlebar
        # page. Still visit seven different pages before returning to Wheels.
        bike = LOOKS[gpu]["bike"]
        fourth = ("helmet", "Helmet & cap") if bike == "tt" else ("handlebar", "Handlebar")
        pages = (("hair", "Hair"), ("wheels", "Wheels & tyres"), ("glasses", "Glasses"), fourth,
                 ("saddle", "Saddle & pedals"), ("jersey", "Jersey"), ("gears", "Gears"), ("wheels", "Wheels & tyres"))
        visits, kept = [], []
        for page, _ in pages:
            pg.evaluate("""async page => {
                window.ocw.console("workshop.page " + page);
                for (let i = 0; i < 3; ++i) await new Promise(r => requestAnimationFrame(r));
            }""", page)
            s = state(pg)
            visits.append((s.get("page") or {}).get("title"))
            kept.append((s.get("pictures") or {}).get("cached", 0))
        check(f"{gpu} phone: seven choices visited quickly, back to wheels",
              visits == [title for _, title in pages], visits)
        rows = [name for name, _ in (s.get("page") or {}).get("list", [])]
        check(f"{gpu} phone: Handlebar is on the road bike's list only ({bike})",
              "Wheels & tyres" in rows and ("Handlebar" in rows) == (bike == "road"), rows)
        pictures = check_pictures(pg, f"{gpu} phone: all wheels and tyres drawn after paging")
        kept.append(pictures.get("cached", 0))
        check(f"{gpu} phone: up to 48 pictures", pictures.get("limit") == 48 and 0 < max(kept) <= 48,
              {"kept": kept, "limit": pictures.get("limit")})

    def phone(browser, gpu, pw_, ph_, name):
        """The same way on a phone's screen, by taps."""
        look = LOOKS[gpu]
        ctx = browser.new_context(viewport={"width": pw_, "height": ph_}, is_mobile=True, has_touch=True)
        pg = ctx.new_page()
        errors = []
        pg.on("console", lambda m: lines.append(f"[{gpu} {name}] {m.type}: {m.text}"))
        pg.on("pageerror", lambda e: errors.append(str(e)))
        pg.goto(f"{root}?gpu={gpu}&auth=off")
        wait(pg, lambda s: s.get("open") and s.get("view"))
        console(pg, f'riders.add "{look["rider"]}" --bike {look["bike"]} --kit {look["kit"]}')
        console(pg, f'riders.select "{look["rider"]}"', 1500)
        console(pg, f"character --body {look['body']} --face {look['face']}")
        console(pg, f"kit.design --jersey {look['jersey']} --pattern {look['kit']}")
        console(pg, f"workshop.paint {look['paint']}", 1500)
        reopen(pg, f"{gpu} {name}")
        walk(pg, gpu, lambda x, y: pg.touchscreen.tap(x, y), name)
        twice(pg, gpu, name)
        choose_face(pg, gpu, name, look)
        if pw_ < ph_:
            flip(pg, gpu)
        for line, what in (("workshop.page bike", "bike-list"), ("workshop.page clothes", "clothes-list"),
                           ("workshop.page rider", "rider-list"), ("workshop.page wheels", "wheels"),
                           ("workshop.page jersey", "jersey"), ("workshop room", "room")):
            console(pg, line, 4000)
            if what in ("jersey", "wheels"):
                check_pictures(pg, f"{gpu} {name}: finished pictures on {what}")
            shot(pg, gpu, f"{name}-{what}", f"{pw_}x{ph_}, {what}: {look['rider']}")
        check(f"{gpu} {name}: no page errors", not errors, errors[:5])
        ctx.close()

    def phones(browser, gpu):
        phone(browser, gpu, 390, 844, "phone")
        phone(browser, gpu, 844, 390, "phone-side")

    def signed_out(browser, gpu):
        look = LOOKS[gpu]
        ctx, pg, errors, _ = session(browser, gpu, "signed out", "")
        pg.goto(f"{root}?gpu={gpu}&auth=off")
        s = wait(pg, lambda s: s.get("open") and s.get("view"))
        check(f"{gpu}: opens straight into the workshop", s.get("open") and s.get("view") == "List(Bike)",
              {k: s.get(k) for k in ("view", "rider", "wallet")})
        first = (s.get("rider") or {}).get("name")
        check(f"{gpu}: a made-up local rider, the start hearts", first and s["wallet"]["balance"] == 1000
              and not s["wallet"]["account"], f"{first}: {s.get('wallet')}")
        # Another rider with another bike and look (riders apply at once here).
        console(pg, f'riders.add "{look["rider"]}" --bike {look["bike"]} --kit {look["kit"]}')
        console(pg, f'riders.select "{look["rider"]}"', 1500)
        s = wait(pg, lambda s: s["rider"]["name"] == look["rider"], 20)
        check(f"{gpu}: a second rider chosen at once", (s.get("rider") or {}).get("name") == look["rider"],
              s.get("riders"))
        console(pg, f"character --body {look['body']} --face {look['face']}")
        console(pg, f"workshop.paint {look['paint']}", 1500)
        reopen(pg, f"{gpu} mouse")
        walk(pg, gpu, lambda x, y: pg.mouse.click(x, y), "mouse")
        choose_face(pg, gpu, "mouse", look)
        shot(pg, gpu, "workshop", f"The workshop app opened into the workshop, the Bike list: {look['rider']}'s {look['bike']} bike on the stand, painted {look['paint']}")
        console(pg, "workshop station 2", 2500)
        shot(pg, gpu, "garage", f"The garage wall with {look['rider']}'s bikes")
        # A part and a kit item, and the jersey.
        s = state(pg)
        offers = s.get("offers") or {}
        bal0 = s["wallet"]["balance"]
        out = console(pg, f"workshop.buy {offers.get('part')}", 1200)
        out = console(pg, f"workshop.buy {offers.get('kit')}", 1200)
        console(pg, f"kit.design --jersey {look['jersey']} --pattern {look['kit']}", 1200)
        s = state(pg)
        bought = (offers.get("part") in (s["wallet"].get("parts") or [])
                  and offers.get("kit") in (s["wallet"].get("kit") or []))
        check(f"{gpu}: signed out, a part and a kit item bought", bought and s["wallet"]["balance"] < bal0,
              f"{offers} → {s['wallet']} log {out.get('log', [])[-4:]}")
        console(pg, "workshop.dress character", 3000)
        shot(pg, gpu, "dressing-room", f"The dressing room: {look['rider']} at the mirror, body {look['body']}, face {look['face']}")
        console(pg, "workshop.dress torso jersey-designs", 3000)
        shot(pg, gpu, "jersey-designer", f"The jersey designer: {look['kit']} in {look['jersey']}")
        drawn(pg, gpu, look)
        # The cycling glasses (4C): offered with their prices, bought for
        # hearts, worn from then on.
        console(pg, "workshop.dress face glasses", 3000)
        shot(pg, gpu, "glasses", f"The dressing room's glasses with their prices in hearts: {look['rider']}")
        console(pg, "workshop right", 700)
        console(pg, "workshop right", 700)
        console(pg, "workshop right", 1500)
        shot(pg, gpu, "glasses-more", "The dressing room's glasses, further along the row")
        before = state(pg)["wallet"]["balance"]
        s = console(pg, f"workshop.buy {GLASSES[0]}", 2500)
        check(f"{gpu}: signed out, cycling glasses cost hearts and are owned",
              GLASSES[0] in (s["wallet"].get("kit") or []) and s["wallet"]["balance"] == before - GLASSES[1],
              f"{before} → {s['wallet']} log {s.get('log', [])[-4:]}")
        shot(pg, gpu, "glasses-bought", f"The entry-level shield bought for {GLASSES[1]} hearts, marked as equipped (the retro shield still previewed): {look['rider']}")
        # The self-tinting lens (4C): its page with the price, bought if the
        # balance allows it, the lens clear and dark on the rider.
        console(pg, "workshop.dress face lens", 3000)
        console(pg, "workshop right", 1200)
        shot(pg, gpu, "lens", f"The dressing room's lens page: the self-tinting lens for {LENS[1]} hearts, half clear and half dark in its tile: {look['rider']}")
        before = state(pg)["wallet"]["balance"]
        s = console(pg, f"workshop.buy {LENS[0]}", 2500)
        owned = LENS[0] in (s["wallet"].get("kit") or [])
        paid = before - s["wallet"]["balance"]
        check(f"{gpu}: signed out, the self-tinting lens costs {LENS[1]} hearts",
              (owned and paid == LENS[1]) if before >= LENS[1] else (not owned and paid == 0),
              f"{before} → {s['wallet']} log {s.get('log', [])[-4:]}")
        shot(pg, gpu, "lens-2", "The same page some seconds later: the lens on the rider at another point of its way")
        # The page again: everything kept in the browser's storage.
        pg.reload()
        t = wait(pg, lambda t: t.get("open") and t.get("wallet"))
        same = ((t.get("rider") or {}).get("name") == look["rider"]
                and t["wallet"]["balance"] == s["wallet"]["balance"]
                and offers.get("part") in (t["wallet"].get("parts") or [])
                and offers.get("kit") in (t["wallet"].get("kit") or [])
                and (t.get("rider") or {}).get("jersey") == s["rider"].get("jersey"))
        check(f"{gpu}: signed out, kept over a reload", same, f"{t.get('rider', {}).get('name')} {t.get('wallet')}")
        # Go Ride! hangs on the room's exit door (the user, 2026-12-07), not
        # in the top left corner where the account page's back button is; a
        # real click on it opens the ride app (`../`) in this tab.
        t = state(pg).get("targets") or {}
        check(f"{gpu}: the list has Go Ride! too", "ride" in t, sorted(t))
        console(pg, "workshop room", 3000)
        g = wait(pg, lambda t: t.get("go_ride"), 20)
        at = g.get("go_ride")
        check(f"{gpu}: Go Ride! is on the door, not in the corner", bool(at) and (at[0] > 250 or at[1] > 150), at)
        if at:
            shot(pg, gpu, "go-ride-door", "The room's exit door with the Go Ride! sign on it (the account page's back button stays at the top left)")
            box = pg.locator("canvas").first.bounding_box()
            before = pg.url
            pg.mouse.click(box["x"] + at[0], box["y"] + at[1])
            pg.wait_for_timeout(3000)
            check(f"{gpu}: a click on the door opens the ride app", pg.url != before and "gpu=" not in pg.url,
                  f"{before} -> {pg.url}")
        check(f"{gpu}: signed out, no page errors", not errors, errors[:5])
        ctx.close()

    def signed_in(browser, gpu):
        # A fresh fake issuer per session: a new account each time.
        issuer, issuer_url = start_issuer(issuer_log)
        try:
            signed_in_at(browser, gpu, issuer_url)
            from_account(browser, gpu, issuer_url)
        finally:
            issuer.stdin.close()
            try:
                issuer.wait(10)
            except subprocess.TimeoutExpired:
                issuer.kill()

    def from_account(browser, gpu, issuer_url):
        """The account page's *Dressing room* button (spec 14 Phase 4 4Q, row 7.91):
        `?open=mirror&return=<account page>` signed in starts in the dressing room
        with the account's rider; Back goes to the return address."""
        look = LOOKS[gpu]
        back = issuer_url.rstrip("/") + "/id/account"
        ctx, pg, errors, _ = session(browser, gpu, "from the account", "")
        pg.goto(f"{root}?gpu={gpu}&auth={issuer_url}&open=mirror&return={back}")
        wait(pg, lambda s: s.get("open"))
        s0 = state(pg)
        check(f"{gpu}: return= accepted", (s0.get("return") or {}).get("back") == back, str(s0.get("return")))
        pg.evaluate("() => window.ocw.console('account signin google')")
        s = wait(pg, lambda s: s.get("signed_in") and s["wallet"]["account"] and not s.get("connecting") and s.get("open"), 90)
        check(f"{gpu}: from the account: signed in, in the dressing room",
              bool(s.get("signed_in")) and str(s.get("view")) != "None" and s.get("open"),
              f"{s.get('signed_in')} {s.get('view')} {s.get('return')}")
        console(pg, f"kit.design --jersey {look['jersey']} --pattern stripes", 1500)
        shot(pg, gpu, "from-account-mirror", f"Opened from the account page signed in (made-up {s.get('signed_in')}): the dressing room, Back returns to the account")
        for _ in range(6):
            if pg.url.startswith(issuer_url.rstrip("/")):
                break
            pg.keyboard.press("Escape")
            pg.wait_for_timeout(1500)
        check(f"{gpu}: Back goes to the return address", pg.url.startswith(back), pg.url)
        check(f"{gpu}: from the account, no page errors", not errors, errors[:5])
        ctx.close()

    def signed_in_at(browser, gpu, issuer_url):
        look = LOOKS[gpu]
        ctx, pg, errors, _ = session(browser, gpu, "signed in", "")
        pg.goto(f"{root}?gpu={gpu}&auth={issuer_url}")
        wait(pg, lambda s: s.get("open"))
        pg.evaluate("() => window.ocw.console('account signin google')")
        # The redirect to the issuer and back (the page loads again).
        s = wait(pg, lambda s: s.get("signed_in") and s["wallet"]["account"] and not s.get("connecting"), 90)
        check(f"{gpu}: signed in at the fake issuer", s.get("signed_in") == "Ada Rider" and s["wallet"]["account"],
              f"{s.get('signed_in')} {s.get('wallet')}")
        acc = account(issuer_url)
        check(f"{gpu}: the account's hearts", acc and s["wallet"]["balance"] == acc.get("hearts"),
              f"page {s['wallet']['balance']}, account {acc.get('hearts')}")
        offers = s.get("offers") or {}
        console(pg, f"workshop.buy {offers.get('part')}", 300)
        s2 = wait(pg, lambda t: offers.get("part") in (t["wallet"].get("parts") or []) and not t.get("connecting"), 30)
        console(pg, f"workshop.paint {look['paint']}", 1500)
        console(pg, "workshop.page bike", 2500)
        shot(pg, gpu, "signed-in-stand", f"Signed in as the made-up Ada Rider: the account's bike beside its list after a purchase")
        console(pg, f"kit.design --jersey {look['jersey']} --pattern stripes", 300)
        # The account's rider goes up after a short delay.
        end = time.time() + 30
        acc2 = {}
        while time.time() < end:
            acc2 = account(issuer_url)
            rider = acc2.get("rider") or {}
            if offers.get("part") in json.dumps(acc2.get("garage")) and look["jersey"].lower() in json.dumps(rider).lower():
                break
            pg.wait_for_timeout(500)
        check(f"{gpu}: signed in, the purchase reached the account",
              offers.get("part") in json.dumps(acc2.get("garage")) and acc2.get("hearts", 0) < acc.get("hearts", 0),
              f"hearts {acc.get('hearts')} → {acc2.get('hearts')}; page {s2.get('wallet')}")
        check(f"{gpu}: signed in, the jersey reached the account",
              look["jersey"].lower() in json.dumps(acc2.get("rider") or {}).lower(), str(acc2.get("rider"))[:300])
        local = pg.evaluate("() => localStorage.getItem('ocw-workshop') || ''")
        check(f"{gpu}: signed in, nothing booked in the page's local wallet",
              offers.get("part") not in local, f"{len(local)} bytes")
        console(pg, "workshop.dress character", 3000)
        shot(pg, gpu, "signed-in-mirror", "Signed in: the account's rider at the mirror with the new jersey")
        left_early(pg, gpu, issuer_url)
        # Two pages of the same origin refresh at once (spec 9.1 *One
        # refresh at a time*): the issuer revokes the whole sign-in when a
        # rotated refresh token comes back, so both must stay signed in.
        ok_in = lambda t: bool(t.get('signed_in') and (t.get('wallet') or {}).get('account'))
        _, pg2, errors2, _ = session(browser, gpu, "second tab", "", ctx)
        pg2.goto(f"{root}?gpu={gpu}&auth={issuer_url}")
        s_b = wait(pg2, lambda t: t.get("signed_in") and (t.get("wallet") or {}).get("account") and not t.get("connecting"), 60)
        check(f"{gpu}: a second page of the origin is signed in", bool(ok_in(s_b)), str(s_b.get("signed_in")))
        before = sum("account: refreshed" in l for l in lines)
        for page in (pg, pg2):
            page.evaluate("() => { window.__ocwRefresh = () => window.ocw.console('account refresh'); }")
        pg.evaluate("() => window.__ocwRefresh()")
        pg2.evaluate("() => window.__ocwRefresh()")
        end = time.time() + 30
        while time.time() < end and sum("account: refreshed" in l for l in lines) < before + 2:
            pg.wait_for_timeout(250)
        s_a2 = wait(pg, lambda t: t.get("signed_in") and (t.get("wallet") or {}).get("account"), 10)
        s_b2 = wait(pg2, lambda t: t.get("signed_in") and (t.get("wallet") or {}).get("account"), 10)
        check(f"{gpu}: both pages refreshed at once and stay signed in",
              ok_in(s_a2) and ok_in(s_b2)
              and sum("account: refreshed" in l for l in lines) >= before + 2
              and not any("reused" in l or "sign-in ended" in l for l in lines),
              f"{s_a2.get('signed_in')} / {s_b2.get('signed_in')}; refreshes {sum('account: refreshed' in l for l in lines) - before}")
        # A reload keeps the sign-in (the stored token is the current one).
        pg2.reload()
        s_b3 = wait(pg2, lambda t: t.get("signed_in") and (t.get("wallet") or {}).get("account") and not t.get("connecting"), 60)
        check(f"{gpu}: signed in after a reload", bool(ok_in(s_b3)), str(s_b3.get("signed_in")))
        check(f"{gpu}: signed in, no page errors in the second page", not errors2, errors2[:5])
        check(f"{gpu}: signed in, no page errors", not errors, errors[:5])
        ctx.close()

    def left_early(pg, gpu, issuer_url):
        """A pair of glasses bought by clicks; the account does it, but its
        answer never comes, and the page is left meanwhile. The request ends
        by itself (20 s, `ocw_account_api::once::ANSWER_S`), the same one goes
        out again, and the list says what was bought – paid once."""
        def click(name):
            t = (wait(pg, lambda s: name in (s.get("targets") or {}), 15).get("targets") or {}).get(name)
            if t:
                box = pg.locator("canvas").first.bounding_box()
                pg.mouse.click(box["x"] + t[0] + t[2] / 2, box["y"] + t[1] + t[3] / 2)
                pg.wait_for_timeout(800)
            return bool(t)
        above = lambda s: (s.get("page") or {}).get("above") or []
        keys, held = [], []

        def on(route):
            if route.request.method != "POST":
                return route.continue_()
            keys.append(route.request.headers.get("idempotency-key"))
            if len(keys) > 1:
                return route.continue_()
            route.fetch()  # (done by the account …)
            held.append(route)  # (… and never answered)

        path = lambda u: u.startswith(issuer_url) and u.endswith("/workshop/purchase")
        console(pg, f"workshop.page glasses --choose {GLASSES[0]}", 2500)
        had = account(issuer_url).get("hearts", 0)
        pg.route(path, on)
        start = time.time()
        pressed = [click("buy"), click("yes"), click("back")]
        s = wait(pg, lambda s: any("Waiting" in l for l in above(s)), 5)
        check(f"{gpu}: a page left before the answer says that it waits",
              all(pressed) and above(s) == ["Waiting for your account …"], f"{pressed} {s.get('page')}")
        shot(pg, gpu, "left-early", "Signed in: the glasses' page left before the account has answered; the list says that it waits")
        s = wait(pg, lambda s: any(l.startswith("Bought") for l in above(s)), 45)
        took = time.time() - start
        check(f"{gpu}: an answer that never comes is asked for again, then the list says what was bought",
              any(l.startswith("Bought") for l in above(s)) and 18 < took < 40, f"after {took:.0f} s: {above(s)}")
        shot(pg, gpu, "left-early-bought", "Signed in: the account has answered, the list says what was bought")
        now = account(issuer_url)
        check(f"{gpu}: paid once, by the same request twice",
              len(keys) == 2 and keys[0] and keys[0] == keys[1] and had - now.get("hearts", 0) == GLASSES[1]
              and s["wallet"]["balance"] == now.get("hearts"),
              f"{len(keys)} requests, {had} → {now.get('hearts')}, page {s['wallet']['balance']}")
        pg.unroute(path)

    web_browser = load("web_browser", "web_browser.py")
    exe = web_browser.find()
    try:
        with sync_playwright() as pw:
            for gpu in [g.strip() for g in a.gpus.split(",") if g.strip()]:
                if gpu == "webgpu":
                    args = ["--enable-unsafe-webgpu", "--enable-features=Vulkan,WebGPUService", "--use-angle=vulkan"]
                else:
                    args = ["--disable-features=WebGPU,WebGPUService", "--disable-blink-features=WebGPU",
                            "--enable-features=Vulkan", "--use-angle=vulkan"]
                args += ["--ignore-gpu-blocklist", "--no-proxy-server", "--password-store=basic",
                         "--use-fake-device-for-media-stream"]
                browser = mute_browser(pw.chromium.launch(executable_path=exe, args=[*args, *MUTE_FLAGS],
                                                          env=web_browser.browser_env()))
                summary.setdefault("browser", browser.version)
                for name, fn in (("signed out", signed_out), ("phones", phones), ("signed in", signed_in)):
                    if name == "signed in" and a.no_signin:
                        continue
                    try:
                        fn(browser, gpu)
                    except Exception as e:  # noqa: BLE001
                        check(f"{gpu} {name}: the run finished", False, repr(e))
                browser.close()
    finally:
        httpd.shutdown()
    failed_shaders = scene_check.shader_errors(lines)
    check("no shader failed", not failed_shaders, failed_shaders[:3])
    # (Unlit blocks in the picture on WebGL 2: crates/ocw-render/src/webgl.rs.)
    dropped = [l for l in lines if "lights dropped" in l]
    check("no light was dropped", not dropped, dropped[:3])
    summary["ok"] = bool(checks) and all(c["ok"] for c in checks)
    summary["checks"] = checks
    summary["screenshots"] = shots
    with open(base + ".log", "w") as f:
        f.write("\n".join(lines) + "\n\n--- summary ---\n" + json.dumps(summary, indent=2) + "\n")
    with open(base + ".json", "w") as f:
        json.dump(summary, f, indent=2)
    index = os.path.join(a.out, "index.md")
    new = not os.path.exists(index)
    with open(index, "a") as f:
        if new:
            f.write("# The workshop app in the browser (spec 14 Phase 4, 4Q)\n\n| Picture | What it shows |\n|---|---|\n")
        for pic, what in rows:
            f.write(f"| [{pic}]({pic}) | {what}; scripts/test-workshop-web.py, {stamp} |\n")
    failed = [c for c in checks if not c["ok"]]
    print(f"{len(checks) - len(failed)} of {len(checks)} checks passed; log: {base}.log")
    sys.exit(0 if summary["ok"] else 1)


if __name__ == "__main__":
    main()
