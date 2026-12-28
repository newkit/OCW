"""Exercise the actual WebGL 2 ride with an injected Web Bluetooth API.

Playwright WebKit supplies the browser, web-ble-fake.js the simulated
peripherals. This does not qualify a Safari extension or physical trainer.
"""

import argparse
import importlib.util
from pathlib import Path
import subprocess
import sys
import threading

from web_browser import mute_browser


HERE = Path(__file__).resolve().parent
DEVICES = "JSON.parse(window.ocw.devices() || '{}')"
FAKE = "window.__ocwFakeBle"


def ride(page, root, out):
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.add_init_script(path=HERE / "web-ble-fake.js")
    page.set_default_timeout(30000)

    def wait(predicate, timeout=30000):
        page.wait_for_function(
            f"() => window.ocwDevicesPanel && ((d, f) => {predicate})({DEVICES}, {FAKE})",
            timeout=timeout)

    def open_panel():
        if page.locator("#ocw-devices").is_hidden():
            page.tap("#ocw-devices-show")

    def pair(kind):
        open_panel()
        page.tap(f'button[data-kind="{kind}"]')

    def approve():
        open_panel()
        page.tap('button[data-control][data-allow="true"]:enabled')

    def stop():
        open_panel()
        page.tap('button[data-control][data-allow="false"]:enabled')
        wait("d.devices.some(t => t.control && !t.control.allowed)")

    def restart(fragment):
        page.goto(root + "?auth=off&route=hills&power=120&bots=0#" + fragment)
        wait("d.virtual !== undefined && document.getElementById('ocw-status').hidden && window.ocwFrames > 10", timeout=120000)
        assert page.evaluate("window.ocwGpu.api") == "webgl2"

    def shot(name):
        page.screenshot(path=out / f"web-ble-webkit-{name}.png")

    restart("latebt")
    wait("d.bluetooth === 'Missing' && d.virtual")
    open_panel()
    assert page.locator("#ocw-bt-safari a").is_visible()
    assert page.locator("#ocw-bt-safari a").get_attribute("rel") == "noopener noreferrer"
    assert page.locator("button[data-kind]:enabled").count() == 0
    shot("setup")
    page.tap("#ocw-bt-virtual")
    page.evaluate(f"{FAKE}.install({{}})")
    open_panel()
    assert page.locator("button[data-kind]:enabled").count() == 0
    page.evaluate("""Object.defineProperty(Navigator.prototype, 'bluetooth', {
        configurable: true, get() { throw new DOMException('Denied', 'SecurityError'); }
    })""")
    page.tap("#ocw-bt-retry")
    assert page.locator("button[data-kind]:enabled").count() == 0
    page.evaluate(f"{FAKE}.available = false; {FAKE}.install()")
    wait("d.bluetooth === 'NoAdapter'")
    assert page.locator("button[data-kind]:enabled").count() == 3
    assert page.locator("#ocw-bt-setup").is_hidden()
    print("PASS  Missing, partial, throwing, late API and advisory adapter checks", flush=True)

    page.evaluate("""() => {
        window.chooser = navigator.bluetooth.requestDevice;
        navigator.bluetooth.requestDevice = () => { throw new DOMException('Private detail', 'SecurityError'); };
    }""")
    pair("trainer")
    wait("document.getElementById('ocw-devices-msg').textContent.includes('denied') && d.virtual")
    assert "Private detail" not in page.locator("#ocw-devices-msg").text_content()
    page.evaluate("() => { navigator.bluetooth.requestDevice = window.chooser; }")
    page.evaluate(f"{FAKE}.cancel = true")
    pair("power")
    wait("document.getElementById('ocw-devices-msg').textContent.includes('cancelled') && d.virtual")
    page.evaluate(f"{FAKE}.cancel = false; {FAKE}.reject = 'NotAllowedError'")
    pair("trainer")
    wait("document.getElementById('ocw-devices-msg').textContent.includes('denied') && d.virtual")
    page.evaluate(f"{FAKE}.reject = null; delete navigator.bluetooth.getAvailability")
    pair("hr")
    wait("d.devices.some(s => s.heart_rate_bpm === 142) && d.virtual")
    # A strap alone folds the panel after two seconds. Let it finish,
    # then reopen it so the timer cannot land in the middle of a tap.
    wait("document.getElementById('ocw-devices').hidden")
    # A permission list requested on foreground return can predate the
    # rider's next choice. Keep its snapshot until the trainer is live.
    open_panel()
    page.evaluate("""() => {
        const bt = navigator.bluetooth, f = window.__ocwFakeBle;
        const list = bt.getDevices;
        bt.getDevices = () => {
            bt.getDevices = list;
            const snapshot = list.call(bt);
            return new Promise(resolve => { f.finishList = () => resolve(snapshot); });
        };
        window.ocw.refreshBluetooth(false);
        window.ocw.refreshBluetooth(true);
    }""")
    wait("!!f.finishList")
    pair("trainer")
    wait("d.devices.length === 2 && d.rider_power_w === 321 && d.devices.some(t => t.cadence_rpm === 88)")
    page.evaluate(f"{FAKE}.finishList()")
    page.evaluate(f"{FAKE}.hr = 147; {FAKE}.power = 137; {FAKE}.cadence = 76")
    wait("d.devices.some(s => s.heart_rate_bpm === 147) && d.devices.some(t => t.power_w === 137 && t.cadence_rpm === 76)")
    assert page.evaluate(f"{FAKE}.connects") == {"trainer": 1, "hr": 1}
    print("PASS  A delayed permission list cannot undo a newer selection", flush=True)
    assert page.evaluate(f"{FAKE}.activation") == [True] * 4
    assert page.evaluate(f"{FAKE}.writes.length") == 0
    page.locator('button[data-control][data-allow="true"]:enabled').wait_for()
    page.wait_for_function("() => document.getElementById('ocw-devices-list').textContent.includes('76 rpm')")
    shot("readings")
    print("PASS  Direct gestures, cancellation, site denial and live power, cadence and HR", flush=True)

    page.evaluate(f"{FAKE}.refuse = true")
    approve()
    wait("d.devices.some(t => t.control?.refused && !t.control.allowed)")
    assert page.evaluate(f"{FAKE}.writes.map(w => w.bytes[0])") == [0]
    wait("d.rider_power_w === 137")
    page.evaluate(f"{FAKE}.refuse = false")
    approve()
    wait("f.indications.some(([op, result]) => op === 17 && result === 1)")
    assert page.evaluate(f"{FAKE}.writes.slice(1,4).map(w => w.bytes[0])") == [0, 7, 17]
    page.evaluate("window.ocw.console('erg.target 100')")
    wait("d.rider_power_w === 100 && f.indications.some(([op, result]) => op === 5 && result === 1)")
    page.wait_for_function("() => document.getElementById('ocw-devices-list').textContent.includes('100 W')")
    shot("control")
    print("PASS  Refusal leaves readings live, approved SIM and ERG receive indications", flush=True)

    # Another controller can take over while power stays live. Check both
    # a denied target and an unsolicited FTMS Control Permission Lost.
    page.evaluate(f"{FAKE}.denyNextTarget = true; window.ocw.console('erg.target 101')")
    wait("f.indications.some(([op, result]) => op === 5 && result === 5)")
    wait("d.devices.some(t => t.control?.refused && t.control.ready && !t.control.allowed)")
    page.wait_for_timeout(1200)
    assert page.evaluate(f"{FAKE}.indications.at(-1)") == [5, 5]
    approve()
    wait("d.rider_power_w === 101 && f.indications.at(-1)[1] === 1")
    n = page.evaluate(f"{FAKE}.writes.length")
    page.evaluate(f"{FAKE}.loseControl(); window.ocw.console('erg.target 102')")
    wait("d.devices.some(t => t.control?.refused && t.control.ready && !t.control.allowed)")
    page.wait_for_timeout(1200)
    assert page.evaluate(f"{FAKE}.writes.length") == n
    assert page.evaluate(f"{FAKE}.connects.trainer") == 1
    approve()
    wait("d.rider_power_w === 102")
    print("PASS  A denied target or lost permission requires a fresh tap without reconnecting", flush=True)

    page.evaluate(f"{FAKE}.drop('trainer', 300)")
    n = page.evaluate(f"{FAKE}.writes.length")
    wait("f.connects.trainer === 2 && d.devices.some(t => t.control?.ready && !t.control.allowed)")
    page.wait_for_timeout(1500)
    assert page.evaluate(f"{FAKE}.writes.length") == n
    assert page.evaluate(f"Object.values({FAKE}.listeners).every(n => n === 1)")
    page.evaluate("window.ocw.console('trainer.mode sim')")
    approve()
    wait(f"f.writes.length > {n} + 2")
    # A non-persisted pagehide destroys the winit event loop. Simulate a
    # tab switch as in test-web-ios.py, keeping the same ride alive.
    page.evaluate("""() => {
        Object.defineProperty(document, 'hidden', {get: () => window.__hidden, configurable: true});
        Object.defineProperty(document, 'visibilityState', {get: () => window.__hidden ? 'hidden' : 'visible', configurable: true});
        window.setHidden = h => { window.__hidden = h; document.dispatchEvent(new Event('visibilitychange')); };
        window.setHidden(true);
    }""")
    n = page.evaluate(f"{FAKE}.writes.length")
    page.evaluate(f"{FAKE}.silent = true; window.setHidden(false)")
    wait("d.devices.some(t => t.control && !t.control.ready && t.power_w === null)")
    page.evaluate(f"{FAKE}.silent = false")
    wait("d.devices.some(t => t.control?.ready && !t.control.allowed)")
    assert page.evaluate(f"{FAKE}.writes.length") == n
    print("PASS  Drop and foreground return clear consent, no duplicate listeners or replay", flush=True)

    # A success indication can be queued before the write completes. Neither
    # a rider stop nor a subsequent trainer revocation may let it start SIM.
    for withdrawal in ("rider", "trainer"):
        page.evaluate("""() => {
            const f = window.__ocwFakeBle;
            f.holdWrite = new Promise(resolve => { f.finishWrite = resolve; });
        }""")
        approve()
        wait(f"f.writes.length === {n + 1} && f.indications.length === f.writes.length")
        assert page.evaluate(f"{FAKE}.writes.at(-1).bytes[0]") == 0
        if withdrawal == "rider":
            stop()
        else:
            page.evaluate(f"{FAKE}.loseControl()")
            wait("d.devices.some(t => t.control?.refused && !t.control.allowed)")
        page.evaluate(f"{FAKE}.power = 143; {FAKE}.finishWrite(); delete {FAKE}.holdWrite")
        wait("d.devices.some(t => t.control?.ready && !t.control.allowed && t.power_w === 143)")
        n += 1
        assert page.evaluate(f"{FAKE}.writes.length") == n
    approve()
    wait(f"f.writes.length > {n} + 2")
    assert page.evaluate(f"{FAKE}.writes.slice({n}, {n + 3}).map(w => w.bytes[0])") == [0, 7, 17]
    print("PASS  Stop or permission loss during a pending FTMS write cancels follow-up commands", flush=True)

    stop()
    n = page.evaluate(f"{FAKE}.writes.length")
    page.wait_for_timeout(1300)
    assert page.evaluate(f"{FAKE}.writes.length") == n
    approve()
    wait(f"f.writes.length > {n} + 2")
    page.evaluate(f"{FAKE}.silent = true")
    wait("d.devices.some(t => t.control && !t.control.allowed && !t.control.ready && t.power_w === null)")
    n = page.evaluate(f"{FAKE}.writes.length")
    page.evaluate(f"{FAKE}.silent = false")
    wait("d.devices.some(t => t.control?.ready && !t.control.allowed)")
    assert page.evaluate(f"{FAKE}.writes.length") == n
    print("PASS  Stop control and stale power both require new approval", flush=True)

    approve()
    wait(f"f.writes.length > {n} + 2")
    page.evaluate("""() => {
        window.setHidden(true);
        sessionStorage.setItem('ocwFakeBlePermitted', '["hr"]');
        window.setHidden(false);
    }""")
    n = page.evaluate(f"{FAKE}.writes.length")
    wait("d.virtual && d.devices.length === 1 && d.devices[0].heart_rate_bpm === 147")
    assert page.evaluate(f"{FAKE}.connects.hr") == 1
    assert page.evaluate(f"{FAKE}.writes.length") == n
    pair("trainer")
    wait("d.devices.some(t => t.control?.ready && !t.control.allowed)")
    assert page.evaluate(f"{FAKE}.writes.length") == n
    assert page.evaluate(f"Object.values({FAKE}.listeners).every(n => n === 1)")
    print("PASS  Revocation on return drops only the affected device, then one tap restores it", flush=True)

    # Keep the origin and use a real reload, not a fragment-only navigation.
    page.evaluate("history.replaceState(null, '', location.pathname + location.search)")
    page.reload()
    wait("d.devices?.length === 2 && d.devices.every(s => s.state === 'connected') && d.rider_power_w === 321",
         timeout=120000)
    assert page.evaluate(f"[{FAKE}.requests.length, {FAKE}.writes.length]") == [0, 0]
    page.evaluate("""() => {
        localStorage.setItem('ocw.hr', 'fake-hr-0001\\t0\\n');
        sessionStorage.setItem('ocwFakeBlePermitted', '["hr"]');
    }""")
    page.reload()
    wait("d.virtual && d.hr_reconnect === false && window.ocwFrames > 10", timeout=120000)
    assert page.evaluate(f"{FAKE}.connects") == {"trainer": 0, "hr": 0}
    assert page.evaluate(f"{FAKE}.requests.length") == 0
    page.evaluate("""() => {
        sessionStorage.removeItem('ocwFakeBlePermitted');
        window.ocw.refreshBluetooth(false);
        window.ocw.refreshBluetooth(true);
    }""")
    page.wait_for_timeout(500)
    assert page.evaluate(f"{FAKE}.connects") == {"trainer": 0, "hr": 0}
    print("PASS  The strap reconnect setting and the current list of grants are respected", flush=True)
    page.evaluate(f"{FAKE}.install(null)")
    wait("d.bluetooth === 'Missing' && d.virtual && !d.devices.length")
    page.evaluate(f"{FAKE}.install(); delete navigator.bluetooth.getDevices")
    wait("d.bluetooth === 'Available' && d.virtual")
    assert page.evaluate(f"{FAKE}.requests.length") == 0
    pair("trainer")
    wait("d.rider_power_w === 321")
    assert page.evaluate(f"[{FAKE}.requests.length, {FAKE}.writes.length]") == [1, 0]
    page.evaluate("""() => {
        navigator.bluetooth.getDevices = async () => { throw new DOMException('Denied', 'SecurityError'); };
        window.ocw.refreshBluetooth(false);
        window.ocw.refreshBluetooth(true);
    }""")
    # Let the panel render the disconnection, then a new connection.
    # A power meter auto-collapses the panel just like a strap.
    wait("d.virtual && !d.devices.length && JSON.parse(window.ocwDevicesPanel()).connected === 0")
    pair("power")
    wait("d.rider_power_w === 321 && d.devices[0].as === 'power'")
    wait("document.getElementById('ocw-devices').hidden")
    assert page.evaluate(f"{DEVICES}.devices[0].control") is None
    assert page.evaluate(f"{FAKE}.writes.length") == 0
    print("PASS  Reload, removal, missing getDevices and manual recovery", flush=True)
    connections = page.evaluate(f"{FAKE}.connects.trainer")
    pair("trainer")
    wait("d.devices[0].as === 'trainer' && d.devices[0].control?.ready")
    approve()
    wait("f.indications.some(([op, result]) => op === 17 && result === 1)")
    pair("power")
    wait("d.devices[0].as === 'power' && !d.devices[0].control")
    n = page.evaluate(f"{FAKE}.writes.length")
    pair("trainer")
    wait("d.devices[0].as === 'trainer' && d.devices[0].control?.ready && !d.devices[0].control.allowed")
    assert page.evaluate(f"{FAKE}.connects.trainer") == connections
    assert page.evaluate(f"Object.values({FAKE}.listeners).every(n => n === 1)")
    assert page.evaluate(f"{FAKE}.writes.length") == n
    print("PASS  Selecting the trainer as a power meter revokes control without duplicating GATT", flush=True)

    # Two trainers with the same advertised name. Match the approval to
    # the live row and check actual writes to each peripheral separately.
    approve()
    wait(f"f.writes.length > {n} + 2")
    page.evaluate(f"{FAKE}.chooseSecond = true")
    pair("trainer")
    wait("d.devices.length === 2 && d.devices.every(t => t.control?.ready && !t.control.allowed)")
    open_panel()
    rows = page.locator("#ocw-devices-list .sample")
    # The panel refreshes on its own timer, after the device snapshot.
    page.wait_for_function("""() =>
        document.querySelectorAll('#ocw-trainer-access button:enabled').length === 2 &&
        document.getElementById('ocw-devices-list').textContent.includes('156 W')""")
    assert "#1 OCW Fake FTMS" in rows.nth(0).inner_text() and "321 W" in rows.nth(0).inner_text()
    assert "#2 OCW Fake FTMS" in rows.nth(1).inner_text() and "156 W" in rows.nth(1).inner_text()
    n = page.evaluate(f"{FAKE}.writesOf('trainer').length")
    assert page.evaluate(f"{FAKE}.writesOf('second').length") == 0
    shot("two-trainers")
    allow_second = page.get_by_role("button", name="Allow trainer control for #2 OCW Fake FTMS")
    assert allow_second.inner_text() == "Allow trainer control for #2"
    allow_second.tap()
    wait("f.writesOf('second').length >= 3")
    page.evaluate("window.ocw.console('erg.target 136')")
    wait("d.devices[1].power_w === 136 && d.devices[1].control.allowed && !d.devices[0].control.allowed")
    assert page.evaluate(f"{FAKE}.writesOf('trainer').length") == n
    assert page.evaluate(f"{FAKE}.writesOf('second').slice(0, 3).map(w => w.bytes[0])") == [0, 7, 17]
    page.get_by_role("button", name="Stop trainer control for #2 OCW Fake FTMS").tap()
    wait("d.devices.every(t => !t.control.allowed)")
    page.evaluate(f"{FAKE}.drop('trainer', 60000)")
    wait("d.devices[0].state === 'reconnecting'")
    page.wait_for_function("() => document.querySelectorAll('#ocw-trainer-access button').length === 1")
    assert allow_second.is_visible()
    assert not errors, errors
    print("PASS  Same-name trainer readings and control buttons identify the same device", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=Path("test-output/web"))
    parser.add_argument("--dir", default="target/web")
    args = parser.parse_args()
    spec = importlib.util.spec_from_file_location("test_web_webkit", HERE / "test-web-webkit.py")
    wk = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(wk)
    if not wk.in_venv():
        python = Path(wk.VENV) / "bin/python"
        if not python.is_file():
            sys.exit("Install Playwright with make deps-webkit first")
        sys.exit(subprocess.call([str(python), __file__, *sys.argv[1:]]))
    from playwright.sync_api import sync_playwright

    args.out.mkdir(parents=True, exist_ok=True)
    ws = wk.web_serve()
    missing = ws.missing_build(args.dir, ["ocw-gpu.js", "ocw_web_webgl2_bg.wasm"])
    if missing:
        sys.exit(missing)
    httpd = ws.server(args.dir, stats={})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{httpd.server_address[1]}/"
    try:
        with sync_playwright() as pw:
            browser = mute_browser(pw.webkit.launch())
            print("WebKit", browser.version, flush=True)
            page = browser.new_page(**pw.devices["iPhone 15"])
            page.on("pageerror", lambda e: print("Page error", str(e)[:300], flush=True))
            page.on("console", lambda m: print(m.type, m.text[:300], flush=True)
                    if m.type == "error" else None)
            page.route("**/*", lambda route: route.continue_() if route.request.url.startswith(root)
                       else route.abort())
            try:
                ride(page, root, args.out)
            except Exception:
                page.screenshot(path=args.out / "web-ble-webkit-failure.png")
                raise
            finally:
                browser.close()
    finally:
        httpd.shutdown()


if __name__ == "__main__":
    main()
