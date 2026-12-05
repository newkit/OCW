#!/usr/bin/env python3
"""World → Regions in the browser (spec 4.7.4 R-2; 11.4).

    scripts/test-web-regions.py [--out test-output/web-regions] [--dir target/web]
                                [--chromium chromium] [--size 1280x720]

One headless Chromium (WebGPU) rides the Hills test route with a varied
rider (`character …`), opens the Regions page by keys (Esc menu → World →
Download worlds), chooses Germany › Regierungsbezirk Freiburg by the dropdown rows'
arrows (`menu right` on the Country and Regierungsbezirk rows), opens the
district dropdown as a list, picks Landkreis Lörrach there and shows the
page with the district selected; then a click on the globe as the globe
(R-3) sends it (`region pick`) in the Atlantic ("Not built yet"). The
browser keeps no regions yet (R-4): Download is dimmed and the page says
why; `region download` is refused.

  OUT/web-regions-<time>-world.jpg      World (with the Download worlds row)
  OUT/web-regions-<time>-regions.jpg    Regions, nothing chosen
  OUT/web-regions-<time>-dropdown.jpg   the district dropdown open
  OUT/web-regions-<time>-district.jpg   Landkreis Lörrach selected
  OUT/web-regions-<time>-pick.jpg       the globe's bar: Not built yet
  OUT/web-regions-<time>-ready.jpg      the ready-made regions
  OUT/web-regions-<time>-phone.jpg      … at phone size (390 x 844)
  OUT/web-regions-<time>.json / .log    the menu rows, checks

Exits 0 when the pages show what they should.
"""

import argparse
import datetime
import importlib.util
import json
import os
import shutil
import sys
import tempfile
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import web_browser  # noqa: E402  (scripts/web_browser.py: the pinned browser)

HERE = os.path.dirname(os.path.abspath(__file__))


def test_web():
    """scripts/test-web.py as a module (Cdp, the server, console lines)."""
    spec = importlib.util.spec_from_file_location("test_web", os.path.join(HERE, "test-web.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--dir", default="target/web")
    p.add_argument("--out", default="test-output/web-regions")
    p.add_argument("--chromium", default=None)
    p.add_argument("--size", default="1280x720")
    a = p.parse_args()
    a.chromium = a.chromium or web_browser.find()
    tw = test_web()
    missing = tw.web_serve().missing_build(a.dir, ["ocw_web_bg.wasm"])
    if missing:
        sys.exit(missing)
    import web_ui_test

    os.makedirs(a.out, exist_ok=True)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    base = os.path.join(a.out, "web-regions-" + stamp)
    httpd = tw.web_serve().server(a.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{httpd.server_address[1]}/?bots=2&power=220"
    w, h = a.size.split("x")
    profile = tempfile.mkdtemp(prefix="ocw-chromium-")
    flags = tw.chromium_flags(profile, w, h, "webgpu", False)
    log = open(base + ".log", "w")
    proc, cdp = tw.start_browser(a.chromium, flags, log)
    lines = []
    summary = {"ok": False, "browser": web_browser.describe(a.chromium), "url": url}
    try:
        targets = cdp.call("Target.getTargets", session=False)["targetInfos"]
        page = next(t for t in targets if t["type"] == "page")
        cdp.session = cdp.call("Target.attachToTarget",
                               {"targetId": page["targetId"], "flatten": True},
                               session=False)["sessionId"]
        for m in ("Runtime.enable", "Log.enable", "Page.enable"):
            cdp.call(m)
        cdp.call("Emulation.setDeviceMetricsOverride",
                 {"width": int(w), "height": int(h), "deviceScaleFactor": 1, "mobile": False})
        cdp.call("Page.navigate", {"url": url})
        ui = web_ui_test.UiTest(cdp, base, lines, a.out)
        end = time.time() + 90
        while time.time() < end and not any("ticks" in l and "local server running" in l
                                            for l in lines):
            ui.pump(0.3)
        # Another look than the default rider (CLAUDE.md: vary the riders).
        for line in ("weather.transition instant", "weather clear", "time 2026-05-14 10:30",
                     "character --hair-colour #3E2723 --age 30s"):
            ui.console(line)
        ui.pump(3.0)

        def go(prefix):
            m = ui.wait_menu(lambda m: m.get("open") and any(
                i.startswith(prefix) for i in m.get("items", [])), timeout=5.0)
            its = m.get("items", [])
            at = next((i for i, x in enumerate(its) if x.startswith(prefix)), None)
            if at is None:
                return m
            for _ in range((at - m.get("focused", 0)) % len(its)):
                ui.console("menu down")
            ui.console("menu select")
            return m

        def focus(prefix):
            m = ui.wait_menu(lambda m: m.get("open") and any(
                i.startswith(prefix) for i in m.get("items", [])), timeout=5.0)
            its = m.get("items", [])
            at = next((i for i, x in enumerate(its) if x.startswith(prefix)), None)
            for _ in range(((at or 0) - m.get("focused", 0)) % max(len(its), 1)):
                ui.console("menu down")
            ui.pump(0.3)

        ui.console("menu open")
        go("World")
        world_page = ui.wait_menu(lambda m: m.get("open") and m.get("title") == "World", timeout=5.0)
        ui.shot("world")
        go("Download worlds")
        first = ui.wait_menu(lambda m: m.get("open") and m.get("title") == "Regions", timeout=5.0)
        ui.shot("regions")
        # Country → Germany by its arrows (All, Andorra, Germany, …).
        focus("Country")
        ui.console("menu right")
        ui.console("menu right")
        de = ui.wait_menu(lambda m: any(i.startswith("Regierungsbezirk") for i in m.get("items", [])),
                          timeout=5.0)
        focus("Regierungsbezirk")
        ui.console("menu right")
        rb = ui.wait_menu(lambda m: any(i.startswith("Landkreis / Stadtkreis")
                                        for i in m.get("items", [])), timeout=5.0)
        # The district dropdown as a list.
        go("Landkreis / Stadtkreis")
        dropdown = ui.wait_menu(lambda m: m.get("open") and m.get("title") == "Choose an area",
                                timeout=5.0)
        ui.shot("dropdown")
        # Landkreis Lörrach is on the list's second page (All and four
        # districts a page; Next).
        go("Next")
        ui.pump(0.5)
        go("Landkreis Lörrach")
        district = ui.wait_menu(lambda m: m.get("title") == "Regions" and any(
            i.startswith("Landkreis / Stadtkreis") and "Lörrach" in i
            for i in m.get("items", [])), timeout=5.0)
        ui.shot("district")
        # The globe's click in the Atlantic (R-3 sends it as `region pick`).
        ui.console("region pick 40 -30")
        ui.pump(0.8)
        # (The notice is on the globe's bar, not in the page's text.)
        picked = [str(x) for x in (ui.console_state().get("log") or [])]
        ui.shot("pick")
        ui.console("region download")
        ui.pump(0.5)
        log_lines = [str(x) for x in (ui.console_state().get("log") or [])]
        go("Ready-made")
        ready = ui.wait_menu(lambda m: m.get("title") == "Ready-made regions", timeout=5.0)
        ui.shot("ready")
        ui.console("menu back")
        ui.pump(0.5)
        cdp.call("Emulation.setDeviceMetricsOverride",
                 {"width": 390, "height": 844, "deviceScaleFactor": 2, "mobile": True})
        ui.pump(1.5)
        ui.shot("phone")
        cdp.call("Emulation.setDeviceMetricsOverride",
                 {"width": int(w), "height": int(h), "deviceScaleFactor": 1, "mobile": False})
        ui.close_menu()
        items = district.get("items", [])
        text = district.get("text", [])
        ui.check("World has the Download worlds row to Regions (spec 4.7.4 R-2)",
                 any(i.startswith("Download worlds") for i in world_page.get("items", [])),
                 world_page.get("items", []))
        ui.check("Regions starts with Ready-made and the Country dropdown at All",
                 [i.split(":")[0] for i in first.get("items", [])[:2]] == ["Ready-made", "Country"]
                 and any(i.startswith("Country") and "All" in i for i in first.get("items", [])),
                 first.get("items", []))
        ui.check("Germany shows the Regierungsbezirk dropdown (the Land folded)",
                 any(i.startswith("Regierungsbezirk") for i in de.get("items", [])), de.get("items", []))
        ui.check("a Regierungsbezirk shows the district dropdown",
                 any(i.startswith("Landkreis / Stadtkreis") for i in rb.get("items", [])),
                 rb.get("items", []))
        ui.check("the dropdown list starts with All",
                 (dropdown.get("items") or [""])[0].startswith("All"), dropdown.get("items", []))
        ui.check("Landkreis Lörrach selected, the path line and its share",
                 any("Germany › Baden-Württemberg › Freiburg › Lörrach" in t for t in text)
                 and any("% built" in t for t in text), text)
        ui.check("the browser keeps no regions yet: it says why",
                 any("Keep for offline" in t for t in text), text)
        ui.check("a click outside the built areas: Not built yet",
                 any("Not built yet" in l for l in picked[-3:]), picked[-3:])
        ui.check("region download is refused in the browser",
                 any("Keep for offline" in l for l in log_lines + lines), log_lines[-8:])
        ui.check("the four ready-made regions",
                 [i.split(":")[0] for i in ready.get("items", [])[:4]]
                 == ["Black Forest", "Tenerife", "Liechtenstein", "Andorra"], ready.get("items", []))
        summary.update({"regions": first.get("items", []), "district": items, "text": text,
                        "dropdown": dropdown.get("items", []), "ready": ready.get("items", []),
                        "console": log_lines[-12:], "checks": ui.checks, "shots": ui.shots})
        summary["ok"] = all(c["ok"] for c in ui.checks)
    except Exception as e:  # noqa: BLE001 – reported in the summary
        summary["error"] = repr(e)
    finally:
        try:
            cdp.send("Browser.close", session=False)
            proc.wait(timeout=10)
        except Exception:  # noqa: BLE001
            proc.kill()
        httpd.shutdown()
        shutil.rmtree(profile, ignore_errors=True)
    log.write("\n--- console ---\n" + "\n".join(lines) + "\n")
    log.write("\n--- summary ---\n" + json.dumps(summary, indent=2, ensure_ascii=False) + "\n")
    log.close()
    with open(base + ".json", "w") as f:
        json.dump(summary, f, indent=2, ensure_ascii=False)
    print(json.dumps(summary, indent=2, ensure_ascii=False))
    sys.exit(0 if summary["ok"] else 1)


if __name__ == "__main__":
    main()
