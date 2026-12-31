#!/usr/bin/env python3
"""Tests of the browser app's scripts (no network, no build, no browser):
scripts/web-serve.py, scripts/web_browser.py, scripts/test-web-readme.py,
scripts/shot_check.py and the screenshot guard of test-web.py.

    python3 scripts/test_web_scripts.py
"""
import contextlib
import hashlib
import importlib.util
import io
import json
import os
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time
import unittest
import zipfile
from pathlib import Path
from unittest.mock import Mock, call

sys.dont_write_bytecode = True  # no __pycache__ in scripts/
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import web_browser as wb  # noqa: E402
import web_phone as phone  # noqa: E402
import web_ui_test as ui  # noqa: E402
import shot_check as sc  # noqa: E402


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, HERE / file)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


ws = load("web_serve", "web-serve.py")
rd = load("test_web_readme", "test-web-readme.py")
site = load("web_preview_site", "web-preview-site.py")
pwi = load("preview_worlds_index", "preview_worlds_index.py")
rim = load("test_web_room_image", "test-web-room-image.py")
tw = load("test_web", "test-web.py")
wf = load("wasm_features", "wasm_features.py")
KEY = "ab" * 32


class GpsLine(unittest.TestCase):
    def test_altitude_follows_display_units(self):
        prefix = "47.13642° N  9.52793° E  "
        self.assertTrue(ui.gps_line_matches(prefix + "41 m", "metric"))
        self.assertTrue(ui.gps_line_matches(prefix + "136 ft", "imperial"))
        self.assertFalse(ui.gps_line_matches(prefix + "41 m", "imperial"))
        self.assertFalse(ui.gps_line_matches(prefix + "136 ft", "metric"))
        self.assertFalse(ui.gps_line_matches(prefix + "136 ft", None))
        self.assertFalse(ui.gps_line_matches(prefix + "ft", "imperial"))
        self.assertFalse(ui.gps_line_matches("136 ft", "imperial"))


class PhoneMaps(unittest.TestCase):
    def test_camera_waits_for_an_evicted_road_without_retrying_on_pixels(self):
        look = load("test_web_look", "test-web-look.py")
        page, capture = Mock(), Mock()
        # draw_frames reads the frame number once on each attempt. Lose the
        # road before the first capture and during the second.
        page.evaluate.side_effect = [10, False, 50, True, False, 90, True, True]
        capture.side_effect = ["evicted", "stable"]
        self.assertEqual(look.ride_picture(page, capture, 10), "stable")
        self.assertEqual(capture.call_count, 2)
        page.evaluate.side_effect = [10, False, 50, False, 90, False]
        with self.assertRaisesRegex(RuntimeError, "road texture"):
            look.ride_picture(page, capture, 10)

    def test_phone_teardown_waits_for_reads_after_the_last_page(self):
        context = Mock()
        context.pages = [context.ride, context.tab]
        phone.close_phone_context(context)
        self.assertEqual(context.mock_calls, [
            call.ride.close(), call.tab.close(), call.unroute_all(behavior="wait"), call.close(),
        ])

    def test_phone_teardown_closes_context_and_propagates_errors(self):
        context = Mock()
        context.pages = []
        context.unroute_all.side_effect = RuntimeError("read failed")
        with self.assertRaisesRegex(RuntimeError, "read failed"):
            phone.close_phone_context(context)
        context.close.assert_called_once_with()

    def test_motion_readings_do_not_match_perf_timestamps(self):
        readings = {180.349, -73.198, 9.88}
        self.assertFalse(phone.reading_in("+ 180.371 P memory: wasm 263 MB", readings))
        self.assertTrue(phone.reading_in("?angle=180.3492069", readings))
        self.assertTrue(phone.reading_in("[-73.19799,20]", readings))
        self.assertTrue(phone.reading_in("heading=9.88", readings))

    def test_only_local_or_static_test_files(self):
        page = "http://127.0.0.1:8080/"
        self.assertEqual(phone.map_site(None, page), page.rstrip("/"))
        for site in ("http://localhost:8000", phone.TEST_SITE):
            self.assertEqual(phone.map_site(site + "/", page), site)
        for site in ("https://files.invalid", "http://name@localhost", "http://localhost.invalid",
                     phone.TEST_SITE + ".invalid", "http://localhost/?example=1"):
            with self.assertRaises(ValueError):
                phone.map_site(site, page)

    def test_map_proxy_sends_only_paths_and_ranges_to_the_fixture(self):
        context, request = Mock(), Mock()
        page = "http://127.0.0.1:8080/"
        phone.route_maps(context, page, phone.TEST_SITE)
        handle = context.route.call_args.args[1]
        request.request.method = "GET"
        request.request.headers = {"range": "bytes=0-15", "cookie": "private"}
        request.request.url = "https://ocw-files.newk.it/worlds/earth/root.json?private=1"
        response = context.request.get.return_value
        response.status, response.headers = 206, {}
        handle(request)
        context.request.get.assert_called_once_with(
            phone.TEST_SITE + "/worlds/earth/root.json", headers={"range": "bytes=0-15"}, max_redirects=0)
        self.assertIs(request.fulfill.call_args.kwargs["response"], response)
        response.status = 302
        handle(request)
        request.abort.assert_called_once()
        context.request.get.reset_mock()
        request.request.url = "https://example.invalid/anything"
        handle(request)
        self.assertEqual(request.abort.call_count, 2)
        context.request.get.assert_not_called()


class ShaderImports(unittest.TestCase):
    """The page log of 2026-12-16: a shader import that does not resolve
    fails the browser test."""

    def test_the_lines_of_the_report_fail(self):
        for line in (
            "WARN /x/bevy_shader-0.20.1/src/shader_cache.rs:296 Shader "
            "`embedded://ocw_render/far.wesl` has an unresolved import:",
            "error: module not found: `bevy_pbr::render::mesh_bindings` "
            "(no shader registered for this module path)",
            "error: module not found: bevy_pbr::render::mesh_bindings "
            "(no shader registered for this module path)",
        ):
            self.assertIsNotNone(tw.shader_import_error(line), line)

    def test_other_lines_pass(self):
        for line in (
            "INFO crates/ocw-render/src/switches.rs:665 pipeline 18 waits for a "
            "shader or import: alpha_blend_mesh_pipeline",
            "INFO shader library in after 40 frames: the 3D views draw",
            "world load: module loaded",
        ):
            self.assertIsNone(tw.shader_import_error(line), line)


class WasmLimit(unittest.TestCase):
    """spec §14 Phase 8 T8: a world ride fails above the wasm memory limit."""

    def test_world_rides_have_a_default_limit(self):
        from types import SimpleNamespace as NS
        self.assertEqual(tw.wasm_limit(NS(max_wasm_mb=None), True), tw.WORLD_WASM_LIMIT_MB)
        self.assertEqual(tw.wasm_limit(NS(max_wasm_mb=None), False), 0.0)
        self.assertEqual(tw.wasm_limit(NS(max_wasm_mb=800), False), 800.0)
        self.assertEqual(tw.wasm_limit(NS(max_wasm_mb=0), True), 0.0)
        # The preview test's ride arguments have no such option.
        self.assertEqual(tw.wasm_limit(NS(), True), tw.WORLD_WASM_LIMIT_MB)

    def test_the_regression_fails(self):
        # The Liechtenstein ride of v3.49 (2 705 MB) fails, a fixed one not.
        self.assertIn("2705 MB", tw.wasm_error(2705.0, 1500.0))
        self.assertIsNone(tw.wasm_error(320.0, 1500.0))
        self.assertIsNone(tw.wasm_error(None, 1500.0))
        self.assertIsNone(tw.wasm_error(2705.0, 0.0))

    def test_the_status_line_gives_heap_and_gpu(self):
        # spec §14 Phase 10 B2: the memory per resident tile.
        s = tw.streaming_line(
            "world streaming: 49 of 2265 tiles resident (3.1 MB, peak 4.2 MB), 52 loaded, "
            "3 dropped, 0 pending; tiles from network 14.2 MB, from cache 0 B, wasm memory 1377.0 MB, "
            "heap 612 MB (peak 840 MB), gpu meshes 120 MB in 2345 (buffers 160 MB), textures 300 MB in 410")
        self.assertEqual((s["resident"], s["tiles"], s["dropped"]), (49, 2265, 3))
        self.assertEqual(s["wasm_mb"], 1377.0)
        self.assertEqual((s["heap_mb"], s["heap_peak_mb"]), (612.0, 840.0))
        self.assertEqual((s["gpu_meshes_mb"], s["meshes"], s["gpu_buffers_mb"], s["gpu_textures_mb"]),
                         (120.0, 2345, 160.0, 300.0))
        # An older app's line (no heap, no GPU) and other lines.
        old = tw.streaming_line("world streaming: 9 of 510 tiles resident (1.0 MB, peak 1.2 MB), "
                                "9 loaded, 0 dropped, 0 pending; wasm memory 430.0 MB")
        self.assertEqual(old["wasm_mb"], 430.0)
        self.assertNotIn("heap_mb", old)
        self.assertIsNone(tw.streaming_line("world ready"))


class WebServe(unittest.TestCase):
    def test_missing_dir(self):
        with tempfile.TemporaryDirectory() as d:
            msg = ws.missing_build(os.path.join(d, "web"))
            self.assertIn("does not exist", msg)
            self.assertIn("make web-remote MACHINE=", msg)
            self.assertIn("make web ", msg)

    def test_empty_dir_and_modules(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertIn("has no index.html", ws.missing_build(d))
            Path(d, "index.html").write_text("<html>")
            self.assertIsNone(ws.missing_build(d))
            self.assertIn("ocw_web_bg.wasm", ws.missing_build(d, ["ocw_web_bg.wasm"]))

    def test_main_exits_with_the_message(self):
        with tempfile.TemporaryDirectory() as d:
            p = subprocess.run([sys.executable, str(HERE / "web-serve.py"), "--dir",
                                os.path.join(d, "web"), "--port", "0"],
                               capture_output=True, text=True, timeout=30)
            self.assertEqual(p.returncode, 2)
            self.assertIn("make web-remote", p.stderr)
            self.assertNotIn("serving", p.stdout)

    def test_loopback(self):
        for b in ("127.0.0.1", "127.0.1.1", "::1", "localhost"):
            self.assertTrue(ws.is_loopback(b), b)
        for b in ("0.0.0.0", "192.168.1.5", "::", "example"):
            self.assertFalse(ws.is_loopback(b), b)

    def test_lan_addresses(self):
        ip = ("1: lo    inet 127.0.0.1/8 scope host lo\n"
              "2: enp3s0    inet 192.168.1.5/24 brd 192.168.1.255 scope global enp3s0\n"
              "3: wlan0    inet 10.0.0.2/24 scope global wlan0\n"
              "4: docker0    inet 172.17.0.1/16 scope global docker0\n"
              "5: br-1a2b    inet 172.18.0.1/16 scope global br-1a2b\n")
        self.assertEqual(ws.lan_addresses("0.0.0.0", ip, primary="10.0.0.2"), ["10.0.0.2", "192.168.1.5"])
        # Without `ip`: hostname -I.
        self.assertEqual(ws.lan_addresses("0.0.0.0", "", "192.168.1.5 fe80::1 127.0.1.1 192.168.1.5\n",
                                          primary=None), ["192.168.1.5"])
        self.assertEqual(ws.lan_addresses("10.1.2.3", ""), ["10.1.2.3"])

    def test_lan_warning(self):
        w = ws.lan_warning("0.0.0.0", 8080, ["192.168.1.5"])
        for want in ("not a secure context", "WebGL 2", "Web Bluetooth", "WebTransport",
                     "trust", "ssh -N -L 8080:127.0.0.1:8080", "http://192.168.1.5:8080/?route=hills"):
            self.assertIn(want, w)
        self.assertIn("no LAN address", ws.lan_warning("0.0.0.0", 8080, []))


def make_zip(path, members):
    """members: (name, data, mode) – mode with stat.S_IFLNK for a symlink."""
    with zipfile.ZipFile(path, "w") as z:
        for name, data, mode in members:
            info = zipfile.ZipInfo(name)
            info.external_attr = mode << 16
            z.writestr(info, data)


class WebBrowser(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = Path(self.tmp.name)
        self.old_env = os.environ.pop("OCW_BROWSER", None)

    def tearDown(self):
        if self.old_env is not None:
            os.environ["OCW_BROWSER"] = self.old_env
        self.tmp.cleanup()

    def pin(self, archive, sha=None):
        sha = sha or hashlib.sha256(archive.read_bytes()).hexdigest()
        p = {"name": "chromium", "version": "1.2.3",
             "platforms": {"linux-x64": {"url": archive.as_uri(), "sha256": sha,
                                         "exe": "chrome-linux/chrome"}}}
        return wb.pin_for(p, "linux-x64"), p

    def test_pins_file(self):
        p = wb.pins()
        self.assertEqual(p["name"], "chromium")
        for key in ("linux-x64", "mac-arm64", "win-x64"):
            pin = wb.pin_for(p, key)
            self.assertRegex(pin["sha256"], r"^[0-9a-f]{64}$")
            self.assertTrue(pin["url"].startswith("https://"))
            self.assertIn(str(pin["revision"]), pin["url"])

    def test_platform_key(self):
        self.assertEqual(wb.platform_key("Linux", "x86_64"), "linux-x64")
        self.assertEqual(wb.platform_key("Darwin", "arm64"), "mac-arm64")
        self.assertEqual(wb.platform_key("Windows", "AMD64"), "win-x64")
        self.assertIsNone(wb.platform_key("SunOS", "sparc"))

    def test_fetch_checks_and_unpacks(self):
        z = self.d / "src" / "b.zip"
        z.parent.mkdir()
        make_zip(z, [("chrome-linux/chrome", "#!/bin/sh\necho Chromium 1.2.3\n", stat.S_IFREG | 0o755),
                     ("chrome-linux/lib.so", "x", stat.S_IFREG | 0o644),
                     ("chrome-linux/link", "lib.so", stat.S_IFLNK | 0o777)])
        pin, _ = self.pin(z)
        root = self.d / "cache"
        with contextlib.redirect_stderr(io.StringIO()):
            exe = wb.fetch(pin, str(root), progress=False)
        self.assertEqual(exe, str(root / "chromium-1.2.3" / "chrome-linux" / "chrome"))
        self.assertTrue(os.access(exe, os.X_OK))
        self.assertTrue(os.path.islink(root / "chromium-1.2.3" / "chrome-linux" / "link"))
        self.assertEqual(wb.installed(pin, str(root)), exe)
        self.assertEqual(json.loads((root / "chromium-1.2.3" / wb.MARKER).read_text())["sha256"],
                         pin["sha256"])
        # A second fetch finds it; a new checksum is a new install.
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(wb.fetch(pin, str(root)), exe)
        self.assertIsNone(wb.installed(dict(pin, sha256="0" * 64), str(root)))

    def test_fetch_rejects_a_wrong_checksum(self):
        z = self.d / "b.zip"
        make_zip(z, [("chrome-linux/chrome", "x", stat.S_IFREG | 0o755)])
        pin, _ = self.pin(z, sha="0" * 64)
        root = self.d / "cache"
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaisesRegex(ValueError, "SHA-256"):
            wb.fetch(pin, str(root), progress=False)
        self.assertFalse((root / "chromium-1.2.3").exists())
        self.assertEqual([p.name for p in root.iterdir()], [])  # no work directory left

    def test_unzip_rejects_escapes(self):
        for members in ([("../evil", "x", stat.S_IFREG | 0o644)],
                        [("/abs", "x", stat.S_IFREG | 0o644)],
                        [("a/link", "../../etc", stat.S_IFLNK | 0o777)]):
            z = self.d / "e.zip"
            make_zip(z, members)
            out = self.d / "out"
            out.mkdir(exist_ok=True)
            with self.assertRaisesRegex(ValueError, "unsafe"):
                wb.unzip(z, out)

    def test_find_order(self):
        z = self.d / "b.zip"
        make_zip(z, [("chrome-linux/chrome", "x", stat.S_IFREG | 0o755)])
        pin, pins = self.pin(z)
        root = str(self.d / "cache")
        which = {"chromium": "/usr/bin/chromium"}.get
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            # Nothing installed: the system's, with a warning.
            self.assertEqual(wb.find(p=pins, key="linux-x64", root=root, which=which), "/usr/bin/chromium")
            self.assertIn("make deps-browser", err.getvalue())
            # Nothing at all: the plain name.
            self.assertEqual(wb.find(p=pins, key="linux-x64", root=root, which=lambda n: None), "chromium")
            wb.fetch(pin, root, progress=False)
        exe = wb.installed(pin, root)
        self.assertEqual(wb.find(p=pins, key="linux-x64", root=root, which=which), exe)
        os.environ["OCW_BROWSER"] = "/opt/my/chrome"
        self.assertEqual(wb.find(p=pins, key="linux-x64", root=root, which=lambda n: None), "/opt/my/chrome")


class MultiplayerLeavesNothing(unittest.TestCase):
    """Regression (2026-12-24): 44 `ocw-bot relay` processes were left on a
    build machine, two per run with a network profile. Fake programs stand in
    for the server, the relay, the bots and the browser; they write their PIDs."""

    def setUp(self):
        self.d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.d, ignore_errors=True)
        for sub in ("bin", "web", "pids", "out"):
            (self.d / sub).mkdir()
        for f in ("index.html", "ocw_web_bg.wasm"):
            (self.d / "web" / f).write_text("x")
        self.tool("bin/ocw-server", """
info = sys.argv[sys.argv.index("--web-info-file") + 1]
wt = sys.argv[sys.argv.index("--webtransport") + 1]
json.dump({"url": "https://" + wt, "query": "", "cert_hash": "", "not_after_unix_s": 0}, open(info, "w"))
print("listening (WebTransport)", flush=True)
time.sleep(60)""")
        self.tool("bin/ocw-bot", """
print("ocw-bot relay: profile x", flush=True)
time.sleep(60 if sys.argv[1] == "relay" else 0.1)  # bots and the verdict end by themselves""")
        self.addCleanup(self.kill_left)

    def tool(self, name, body):
        p = self.d / name
        p.write_text(f"#!{sys.executable}\nimport json, os, sys, time\n"
                     f"open({str(self.d / 'pids')!r} + '/%s-%d' % (sys.argv[1].strip('-'), os.getpid()), 'w')\n{body}\n")
        p.chmod(0o755)

    def pids(self):
        return {p.name: int(p.name.rsplit("-", 1)[1]) for p in (self.d / "pids").iterdir()}

    def alive(self):
        out = []
        for name, pid in self.pids().items():
            r = subprocess.run(["ps", "-o", "stat=", "-p", str(pid)], capture_output=True, text=True)
            if r.stdout.strip() and not r.stdout.strip().startswith("Z"):
                out.append(name)
        return out

    def kill_left(self):
        for name in self.alive():
            os.kill(self.pids()[name], signal.SIGKILL)

    def start(self, script, *extra):
        return subprocess.Popen([sys.executable, str(HERE / script), "--out", str(self.d / "out"), "--seconds", "1", *extra],
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                env={**os.environ, "TMPDIR": str(self.d), "OCW_BROWSER": str(self.d / "chromium")})

    def args(self):
        return ["--bin", str(self.d / "bin"), "--dir", str(self.d / "web"), "--chromium", str(self.d / "chromium"),
                "--net-profile", "drop-5s"]

    def wait_for_relays(self):
        for _ in range(200):
            if sum(n.startswith("relay") for n in self.pids()) == 2:
                return
            time.sleep(0.05)
        self.fail("the relays did not start: %s" % self.pids())

    def test_the_relays_end_with_a_run(self):
        # The browser cannot start: the run fails, its `finally` cleans up.
        p = self.start("test-web-multiplayer.py", *self.args())
        self.assertEqual(p.wait(timeout=60), 1)
        self.assertEqual(sum(n.startswith("relay") for n in self.pids()), 2)
        self.assertEqual(self.alive(), [])

    def test_a_term_ends_them_too(self):
        self.tool("chromium", "time.sleep(0 if '--version' in sys.argv else 60)")  # hangs like a loading browser
        p = self.start("test-web-multiplayer.py", *self.args())
        self.wait_for_relays()
        time.sleep(0.5)
        p.send_signal(signal.SIGTERM)
        p.wait(timeout=60)
        self.assertEqual([n for n in self.alive() if n.startswith(("relay", "server", "listen"))], [])

    def test_the_relay_has_a_time_limit_and_the_outer_script_passes_the_term_on(self):
        self.assertIn('"--seconds", str(RELAY_MAX_S + a.seconds)', (HERE / "test-web-multiplayer.py").read_text())
        np = load("test_net_profiles", "test-net-profiles.py")
        mark = self.d / "ended"
        child = f"import signal,sys,time\nsignal.signal(15, lambda *_: sys.exit(open({str(mark)!r}, 'w').write('x')))\n" \
                f"open({str(mark) + '.up'!r}, 'w')\ntime.sleep(60)"

        def interrupt(*_):
            raise SystemExit(143)
        old = signal.signal(signal.SIGALRM, interrupt)
        self.addCleanup(signal.signal, signal.SIGALRM, old)
        signal.alarm(2)
        with self.assertRaises(SystemExit):
            np.run_to_end([sys.executable, "-c", child])
        self.assertTrue(mark.exists())


class NoSound(unittest.TestCase):
    """Test runs never play on a real speaker (spec 11.4)."""

    def test_mute_browser_puts_the_mute_into_every_page(self):
        class Target:
            def __init__(self):
                self.scripts = []

            def add_init_script(self, s):
                self.scripts.append(s)

        class Browser:
            def new_context(self, **kw):
                return Target()

            def new_page(self, **kw):
                return Target()

        b = wb.mute_browser(Browser())
        self.assertEqual(b.new_context(viewport=None).scripts, [wb.MUTE_JS])
        self.assertEqual(b.new_page().scripts, [wb.MUTE_JS])
        self.assertIn("createGain", wb.MUTE_JS)
        self.assertIn("g.gain.value = 0", wb.MUTE_JS)

    def test_mute_browser_works_with_the_async_api(self):
        import asyncio

        class Target:
            def __init__(self):
                self.scripts = []

            async def add_init_script(self, s):
                self.scripts.append(s)

        class Browser:
            async def new_context(self, **kw):
                return Target()

            async def new_page(self, **kw):
                return Target()

        async def go():
            b = wb.mute_browser(Browser())
            return (await b.new_context()).scripts, (await b.new_page()).scripts

        self.assertEqual(asyncio.run(go()), ([wb.MUTE_JS], [wb.MUTE_JS]))

    def test_a_picture_of_the_loading_page_asks_without_an_error(self):
        # test-web-light and test-web-first-screen take pictures while the
        # wasm loads: window.ocw is there, its functions throw.
        node = shutil.which("node") or shutil.which("nodejs")
        if not node:
            self.skipTest("no node")

        def ask(ocw):
            js = "globalThis.window = {ocw: %s}; console.log(JSON.stringify(eval(%s)))" % (
                ocw, json.dumps(wb.PICTURE_LIGHT_JS))
            return json.loads(subprocess.run([node, "-e", js], capture_output=True, text=True, check=True).stdout)
        self.assertEqual(ask("undefined"), "")
        self.assertEqual(ask("{}"), "")
        self.assertEqual(ask("{pictureLight() { let wasm; return wasm.__wbindgen_free(); }}"), "")
        self.assertEqual(ask("{pictureLight: () => 'x'}"), "x")

    def test_pictures_wait_for_the_rides_light(self):
        import contextlib
        import io
        now = [0.0]
        answers = ['', '{"ready": false, "line": "filling"}', '{"ready": false, "line": "filling"}',
                   '{"ready": true}']

        def sleep(s):
            now[0] += s
        kw = {"sleep": sleep, "clock": lambda: now[0]}
        # A page without it, and an answer that is no JSON: at once.
        self.assertTrue(wb.wait_light(lambda js: answers[0], **kw))
        self.assertEqual(now[0], 0.0)
        left = answers[1:]
        self.assertTrue(wb.wait_light(lambda js: left.pop(0), **kw))
        self.assertEqual((left, now[0]), ([], 0.5))
        said = io.StringIO()
        with contextlib.redirect_stderr(said):
            self.assertFalse(wb.wait_light(lambda js: answers[1], limit_s=5, **kw))
        self.assertIn("picture without the light grid: not there after 5 s (filling)", said.getvalue())
        self.assertAlmostEqual(now[0], 5.5)

        class Page:
            log = []

            def screenshot(self, path):
                self.log.append(path)

            def evaluate(self, js):
                self.log.append("asked")
                return answers[3]

        class Context:
            def new_page(self):
                return Page()
        wb.lit_pictures(Context()).new_page().screenshot("a.png")
        self.assertEqual(Page.log, ["asked", "a.png"])

    def test_start_browser_always_mutes_chromium(self):
        flags = tw.chromium_flags("/p", 640, 480)
        self.assertIn("--mute-audio", flags)
        self.assertIn("--use-fake-device-for-media-stream", flags)
        seen = {}

        class Proc:
            pass

        def popen(cmd, **kw):
            seen["cmd"] = cmd
            return Proc()
        orig = tw.subprocess.Popen
        tw.subprocess.Popen = popen
        try:
            _, cdp = tw.start_browser("chromium", ["--headless=new"], None)
            os.close(cdp.w)
            os.close(cdp.r)
        finally:
            tw.subprocess.Popen = orig
        self.assertIn("--mute-audio", seen["cmd"])
        self.assertIn("--use-fake-device-for-media-stream", seen["cmd"])


class ReadmeWalkthrough(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.sec = rd.section((HERE.parent / "README.md").read_text())

    def test_steps_follow_the_readme(self):
        steps = rd.make_steps(self.sec)
        for cmd in ("make deps-web", "make web", "make web-worlds", "make web-serve"):
            self.assertIn(cmd, steps)
        self.assertLess(steps.index("make deps-web"), steps.index("make web"))
        self.assertLess(steps.index("make web"), steps.index("make web-worlds"))
        self.assertFalse([c for c in steps if c.startswith("make web-remote")])

    def test_urls_of_the_readme(self):
        us = rd.urls(self.sec)
        readme = [u["readme"] for u in us]
        self.assertIn("http://127.0.0.1:8080/?route=hills", readme)
        self.assertIn("http://127.0.0.1:8080/?route=hills&gpu=webgl2&quality=low", readme)
        self.assertTrue(any("trust-root=<" in u for u in readme), readme)
        self.assertTrue(all(u.get("skip") for u in us if "server=" in u["readme"]))
        self.assertTrue(any(not u.get("skip") for u in us))
        self.assertEqual(len(readme), len(set(readme)))
        self.assertFalse([u for u in readme if "$" in u], readme)
        self.assertIsNotNone(rd.oneliner(self.sec))

    def test_concrete(self):
        u = rd.concrete("http://127.0.0.1:8080/?world=x&trust-root=<the key of target/web-keys/root.hex>",
                        KEY, 9001)
        self.assertEqual(u, f"http://127.0.0.1:9001/?world=x&trust-root={KEY}")
        u = rd.concrete("http://localhost:8080/?world=x&trust-root=" + "3f" * 32 + "&a=1", KEY, 9001)
        self.assertEqual(u, f"http://localhost:9001/?world=x&trust-root={KEY}&a=1")

    def test_expects_and_slug(self):
        self.assertEqual(rd.expects("http://h/?route=hills&gpu=webgl2"), {"world": False, "gpu": "webgl2"})
        self.assertEqual(rd.expects(f"http://h/?world=x&trust-root={KEY}"), {"world": True, "gpu": "webgpu"})
        self.assertEqual(rd.slug(f"http://h/?world=x&free=1&trust-root={KEY}"), "world-x-free-1-key")
        self.assertEqual(rd.slug("http://h/"), "root")

    def test_errors(self):
        ev = [{"method": "Network.responseReceived",
               "params": {"type": "Document", "response": {"status": 200, "url": "http://h/"}}},
              {"method": "Network.responseReceived",
               "params": {"type": "Other", "response": {"status": 404, "url": "http://h/x.js"}}},
              {"method": "Network.loadingFailed", "params": {"canceled": True, "requestId": "1"}}]
        self.assertEqual(rd.document_status(ev), 200)
        self.assertEqual(rd.http_errors(ev), [(404, "http://h/x.js")])
        self.assertEqual(rd.http_errors(ev, 2), [])
        log = '127.0.0.1 - - [x] "GET / HTTP/1.1" 200 -\n127.0.0.1 - - [x] "GET /y HTTP/1.1" 404 -\n'
        self.assertEqual(len(rd.server_errors(log)), 1)


class PreviewRideSizes(unittest.TestCase):
    """The start page tells the download size and load time of each ride."""

    def test_load_time(self):
        self.assertEqual(site.load_time(1e5), "under 1 s")
        self.assertEqual(site.load_time(100e6), "about 16 s")  # 800 Mbit at 50 Mbit/s
        self.assertEqual(site.load_time(500e6), "about 80 s")
        self.assertEqual(site.load_time(600e6), "about 2 min")

    def test_every_ride_has_a_size(self):
        found = [{"id": "europe/spain/tenerife", "name": "Tenerife", "bytes": 500_000_000,
                  "routes": [{"name": "Puerto - Teide", "km": 42.04, "slug": "puerto-teide"}]}]
        rides = site.start_rides(found, app=15_000_000)
        self.assertEqual(len(rides), len(site.TEST_RIDES) + 2)
        for r in rides:
            self.assertIn("MB", r["size"])
        self.assertIn("no world data", rides[0]["size"])
        self.assertEqual(rides[2]["size"], "Download: 15 MB app + up to 500 MB world, streamed while you ride"
                         " (all of it: about 82 s at 50 Mbit/s); cached for the next visit.")
        self.assertEqual(rides[2]["text"], "42.0 km on real roads.")
        self.assertNotIn("size", site.TEST_RIDES[0])  # the constant stays untouched

    def test_app_bytes(self):
        with tempfile.TemporaryDirectory() as d:
            Path(d, "ocw_web_bg.wasm").write_bytes(os.urandom(4000))
            Path(d, "ocw_web.js").write_bytes(b"x" * 100)
            n = site.app_bytes(d)
            self.assertGreater(n, 4000)  # random bytes do not compress
            self.assertEqual(site.app_bytes(os.path.join(d, "none")), 0)


class WasmSimd(unittest.TestCase):
    """Q10 (a): both builds use WebAssembly SIMD; the preview's site refuses
    a build without it."""

    @staticmethod
    def module(feats, custom_first=True):
        def leb(n):
            out = bytearray()
            while True:
                b = n & 0x7F
                n >>= 7
                out.append(b | (0x80 if n else 0))
                if not n:
                    return bytes(out)
        body = leb(len(feats)) + b"".join(p.encode() + leb(len(f)) + f.encode() for p, f in feats)
        name = b"target_features"
        custom = b"\0" + leb(len(name) + 1 + len(body)) + leb(len(name)) + name + body
        types = b"\x01\x04\x01\x60\x00\x00"
        return b"\0asm\x01\0\0\0" + (custom + types if custom_first else types + custom)

    def test_features_of_the_linker_section(self):
        m = self.module([("+", "simd128"), ("+", "bulk-memory"), ("-", "atomics")])
        self.assertEqual(wf.features(m), {"simd128", "bulk-memory"})
        self.assertEqual(wf.features(self.module([("+", "mutable-globals")], custom_first=False)), {"mutable-globals"})
        self.assertIsNone(wf.features(b"\0asm\x01\0\0\0\x01\x04\x01\x60\x00\x00"))
        with self.assertRaises(ValueError):
            wf.features(b"not wasm")

    def test_require_exits_without_simd(self):
        with tempfile.TemporaryDirectory() as d:
            ok, old = Path(d, "ok.wasm"), Path(d, "old.wasm")
            ok.write_bytes(self.module([("+", "simd128")]))
            old.write_bytes(self.module([("+", "sign-ext")]))
            run = lambda p: subprocess.run([sys.executable, "-I", str(HERE / "wasm_features.py"), str(p),
                                            "--require", "simd128"], capture_output=True, text=True)
            self.assertEqual(run(ok).returncode, 0)
            r = run(old)
            self.assertEqual(r.returncode, 1)
            self.assertIn("without simd128", r.stderr)

    def test_the_preview_site_needs_the_simd_builds(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertFalse(site.built_with_simd(d))
            Path(d, "sizes.txt").write_text("profile: web-preview-release\n")
            self.assertFalse(site.built_with_simd(d))
            Path(d, "sizes.txt").write_text("profile: x\nwasm features: +simd128 (Q10 (a))\n")
            self.assertTrue(site.built_with_simd(d))


class SafariAndSmallSimdFunctions(unittest.TestCase):
    """scripts/wasm_simd_calls.py: the dressing room in Safari lost the
    rider's limbs and the floor (spec 14 Phase 10, 10G *Safari and small
    SIMD functions*). The engine itself: scripts/test-workshop-webkit.py."""

    CALL, SIMD_ADD = b"\x10", b"\x20\x00\xfd\x11\xfd\x1b\x00"  # i32x4.splat, extract_lane 0

    def module(self, bodies, table=()):
        """A module of functions (i32) -> i32 after one imported function,
        `table` in a table."""
        w = load("wasm_simd_calls", "wasm_simd_calls.py")

        def section(sid, *items, count=None):
            b = w.to_leb(len(items) if count is None else count) + b"".join(items)
            return bytes([sid]) + w.to_leb(len(b)) + b
        funcs = [b"\x00" + b + b"\x0b" for b in bodies]
        return w, b"\0asm\x01\0\0\0" + section(1, b"\x60\x01\x7f\x01\x7f") \
            + section(2, b"\x01m\x01f\x00\x00") + section(3, *[b"\x00"] * len(bodies)) \
            + section(4, b"\x70\x00\x08") + section(7, b"\x01f\x00\x01") \
            + (section(9, b"\x00\x41\x00\x0b" + w.to_leb(len(table)) + bytes(table)) if table else b"") \
            + section(10, *[w.to_leb(len(f)) + f for f in funcs])

    def sizes(self, w, data):
        for sid, _, i, _ in w.sections(data):
            if sid == w.CODE:
                n, i = w.leb(data, i)
                out = []
                for _ in range(n):
                    size, i = w.leb(data, i)
                    out.append(size)
                    i += size
                return out
        return None

    def test_a_small_simd_function_called_from_one_without_grows_past_the_limit(self):
        w, m = self.module([
            b"\x20\x00\x10\x02",             # 1: no SIMD, calls 2
            self.SIMD_ADD,                    # 2: small SIMD
            self.SIMD_ADD + b"\x10\x04",      # 3: SIMD, calls 4; nobody calls 3
            self.SIMD_ADD,                    # 4: small SIMD, only from 3
            self.SIMD_ADD,                    # 5: small SIMD, in the table
            b"\x01" * 600 + self.SIMD_ADD,    # 6: too big anyway
        ], table=(5, 6))
        before = self.sizes(w, m)
        new, small, count = w.padded(m)
        after = self.sizes(w, new)
        self.assertEqual((small, count), (2, 6))
        self.assertEqual([k + 1 for k in range(6) if after[k] != before[k]], [2, 5])
        self.assertTrue(all(after[k] > w.INLINE_MAX for k in (1, 4)))
        # Nothing left to do, and a second run changes nothing.
        self.assertEqual(w.padded(new), (new, 0, 6))
        # The code runs as before: `return` right after what it did.
        body = b"\x00" + self.SIMD_ADD
        self.assertIn(body + b"\x0f\x01\x01", new)

    def test_a_byte_that_only_looks_like_simd_is_none(self):
        # i32.const 125 (0xfd 0x00 as a number), f32.const, br_table.
        w, m = self.module([b"\x41\xfd\x00", b"\x43\xfd\xfd\xfd\xfd\x1a\x20\x00",
                            b"\x02\x40\x20\x00\x0e\x01\x00\x00\x0b\x20\x00"], table=(1, 2, 3))
        self.assertEqual(w.padded(m), (m, 0, 3))

    def test_what_it_cannot_read_stops_the_build(self):
        # An atomic instruction, a reserved SIMD opcode, a future one.
        for op in (b"\xfe\x10\x02\x00", b"\xfd\x9a\x01", b"\xfd\x80\x04"):
            with self.subTest(op=op):
                w, m = self.module([op])
                with self.assertRaises(w.Unknown):
                    w.padded(m)

    def test_typed_references_are_not_scanned_as_instructions(self):
        w = load("wasm_simd_calls", "wasm_simd_calls.py")
        # ref null func in a local group, select or block has two bytes.
        # Its second byte (0x70) would look like an i32.rem_u instruction.
        for body in (b"\x01\x01\x63\x70\x0b", b"\x00\x1c\x01\x64\x70\x0b",
                     b"\x00\x02\x63\x70\x0b\x0b"):
            with self.subTest(body=body), self.assertRaises(w.Unknown):
                w.scan(body)
        with self.assertRaises(w.Unknown):
            w.imported_functions(b"\x01\x00\x00\x03\x63\x70\x00")
        with self.assertRaises(w.Unknown):
            w.table_functions(b"\x01\x05\x63\x70\x00")

    def test_exact_limit_and_the_result_of_a_call_in_a_wasm_engine(self):
        body = self.SIMD_ADD + b"\x01" * (500 - len(self.SIMD_ADD) - 2)
        w, m = self.module([b"\x20\x00\x10\x02", body, body + b"\x01"], table=(3,))
        new, small, _ = w.padded(m)
        self.assertEqual((small, self.sizes(w, new)), (1, [6, w.PADDED, 501]))
        node = shutil.which("node") or shutil.which("nodejs")
        if not node:
            self.skipTest("no Node.js here")
        js = """for (const hex of process.argv.slice(1)) {
          const mod = new WebAssembly.Module(Buffer.from(hex, "hex"));
          const { f } = new WebAssembly.Instance(mod, {m: {f: x => x}}).exports;
          for (const x of [0, -27, 2147483647]) if (f(x) !== x) throw Error(String(x));
        }"""
        subprocess.run([node, "-e", js, m.hex(), new.hex()], check=True)

    def test_a_partial_module_cannot_pass_the_site_check(self):
        w, m = self.module([b"\x20\x00"])
        # Incomplete header, wrong version, missing code, broken body,
        # interrupted custom section (its length is 2 but only 1 remains).
        # A final 0x0b can also be the value in i32.const 11.
        for partial in (m[:4], m[:4] + b"\x02\0\0\0", m[:-8], m[:-1] + b"\x01",
                        m[:-3] + b"\x01\x41\x0b", m + b"\0\x02\0"):
            with self.subTest(partial=partial), self.assertRaises(ValueError):
                w.padded(partial)

    def test_the_check_and_the_padding_on_a_file(self):
        with tempfile.TemporaryDirectory() as d:
            f = Path(d, "m.wasm")
            _, m = self.module([b"\x20\x00\x10\x02", self.SIMD_ADD])
            f.write_bytes(m)
            run = lambda *a: subprocess.run([sys.executable, "-I", str(HERE / "wasm_simd_calls.py"), str(f), *a],
                                            capture_output=True, text=True)
            self.assertEqual(run("--check").returncode, 1)
            self.assertEqual(f.read_bytes(), m)
            self.assertIn("1 of 2 functions padded", run().stdout)
            self.assertEqual(run("--check").returncode, 0)

    def test_the_site_refuses_a_module_without_the_tails(self):
        with tempfile.TemporaryDirectory() as d:
            w, m = self.module([b"\x20\x00\x10\x02", self.SIMD_ADD])
            Path(d, "ocw_web_bg.wasm").write_bytes(w.padded(m)[0])
            # What the build says about itself does not count.
            Path(d, "sizes.txt").write_text("wasm features: +simd128\nsmall SIMD functions: padded\n")
            site.check_modules(d, "make web-preview")
            for bad, why in ((m, "1 of 2 functions"), (b"half a download", "not a WebAssembly module")):
                Path(d, "ocw_web_webgl2_bg.wasm").write_bytes(bad)
                with self.assertRaises(SystemExit) as e:
                    site.check_modules(d, "make web-preview")
                self.assertIn("not padded for Safari (ocw_web_webgl2_bg.wasm", str(e.exception))
                self.assertIn(why, str(e.exception))

    def test_each_page_checks_the_modules_it_serves(self):
        with tempfile.TemporaryDirectory() as d:
            w, m = self.module([b"\x20\x00\x10\x02", self.SIMD_ADD])
            Path(d, "sizes.txt").write_text("wasm features: +simd128\n")
            for name in ("ocw_web", "ocw_web_webgl2", "ocw_workshop"):
                Path(d, name + "_bg.wasm").write_bytes(w.padded(m)[0])
            Path(d, "ocw_web_webxr_bg.wasm").write_bytes(m)
            Path(d, "ocw_workshop_webgl2_bg.wasm").write_bytes(m)
            site.check_modules(d, "make web-preview")
            with self.assertRaisesRegex(SystemExit, "ocw_web_webxr_bg.wasm"):
                site.xr_site(d, [], d)
            with self.assertRaisesRegex(SystemExit, "ocw_workshop_webgl2_bg.wasm"):
                site.workshop_site(d, d)

    def test_the_vr_box_can_still_use_a_local_debug_build(self):
        test = load("test_web_vr_box", "test-web-vr-box.py")
        with tempfile.TemporaryDirectory() as root:
            w, m = self.module([b"\x20\x00\x10\x02", self.SIMD_ADD])
            build, out = Path(root, "debug"), Path(root, "sites")
            build.mkdir()
            name = "ocw_web_webxr_bg.wasm"
            (build / name).write_bytes(m)
            (build / "ocw_web_webxr.js").write_text("")
            (build / "sizes.txt").write_text("profile: dev\nwasm features: +simd128\n")
            test.make_sites(build, out)
            self.assertEqual((build / name).read_bytes(), m)
            self.assertEqual((out / "dev" / name).read_bytes(), m)
            self.assertEqual((out / "xr" / "xr" / name).read_bytes(), w.padded(m)[0])

    def test_phone_mirror_samples_the_floor_above_the_panel(self):
        t = load("test_workshop_webkit", "test-workshop-webkit.py")
        # A bright control panel must not mask a missing floor, nor a
        # dark panel fail a lit room. Rows 15 through 18 show the floor.
        lit = [70] * (30 * 19) + [20] * (30 * 31)
        dark = [70] * (30 * 15) + [20] * (30 * 4) + [70] * (30 * 31)
        phone = t.scene_grid(lit, False)
        missing = t.scene_grid(dark, False)
        self.assertEqual(t.scene_grid(lit, True), lit)
        self.assertGreater(t.floor(phone), t.FLOOR)
        self.assertLess(t.floor(missing), t.FLOOR)
        self.assertLess(100, t.DRAWS_MIN[False])
        self.assertLessEqual(t.DRAWS_MIN[False], 118)
        watch = t.Watcher(phone, 118)
        for _ in range(t.LOST_LOOKS - 1):
            self.assertFalse(watch.look(missing, 118))
        self.assertTrue(watch.look(missing, 118))

    def test_the_watch_of_the_dressing_room(self):
        t = load("test_workshop_webkit", "test-workshop-webkit.py")
        lit = [30] * 1200 + [70] * 300
        half = [30] * 1000 + [90] * 200 + [25] * 300
        self.assertGreater(t.floor(lit), t.FLOOR)
        self.assertLess(t.floor(half), t.FLOOR)
        w = t.Watcher(lit, 225)
        # A breath, one odd frame: nothing. The floor gone for good: lost.
        self.assertFalse(any(w.look(lit[:1440] + [100] * 60, 224) for _ in range(20)))
        self.assertFalse(w.look(half, 225) or w.look(lit, 225))
        self.assertEqual([w.look(half, 225) for _ in range(4)], [False, False, False, True])
        # In a desktop window only the mirror's part changes: the draws tell.
        w = t.Watcher(lit, 225)
        self.assertEqual([w.look(lit, 121) for _ in range(4)], [False, False, False, True])

    def test_a_frozen_picture_does_not_pass_for_a_whole_rider(self):
        t = load("test_workshop_webkit", "test-workshop-webkit.py")
        lit = [70] * 1500
        w = t.Watcher(lit, 225)
        self.assertFalse(w.enough())
        for _ in range(t.LOST_LOOKS):
            w.look(lit, 225)
        self.assertTrue(w.enough())
        # A healthy page can still schedule callbacks after the renderer
        # stalls. Those callbacks must not count as fresh pictures.
        node = shutil.which("node") or shutil.which("nodejs")
        if not node:
            self.skipTest("no Node.js here")
        mock = """let time = 500;
          Object.defineProperty(globalThis, "performance", {value: {now: () => time}});
          const window = {requestAnimationFrame: f => f(time)};
          class WebGL2RenderingContext {
            drawArrays() {} bindFramebuffer() {} getParameter() { return null; }
            readPixels(x, y, w, h, format, type, pixels) { pixels.fill(70); }
          }
          const gl = new WebGL2RenderingContext();
          gl.drawingBufferHeight = gl.drawingBufferWidth = 1;
        """
        run = """window.requestAnimationFrame(() => gl.drawArrays());
          const w = window.ocwWatch;
          if (!w.grid || w.draws !== 1) throw Error("missing the app's frame");
          const first = w.at;
          for (let i = 0; i < 120; i++) { time += 500; window.requestAnimationFrame(() => {}); }
          if (w.at !== first) throw Error("counted callbacks without draws");
        """
        subprocess.run([node, "-e", mock + t.WATCH + run], check=True)


class MeasureWebStart(unittest.TestCase):
    """scripts/measure-web-start.py (spec 14I *The start on a standalone
    headset*): the numbers it reads from the page's log."""

    def test_the_summary_of_a_start(self):
        mw = load("measure_web_start", "measure-web-start.py")
        lines = [
            (2.9, "ocw-web: module started in 2601 ms"),
            (9.4, "INFO switches.rs:680 pipeline 5 ok in 500 ms: ground, 25 more queued"),
            (33.3, "INFO grid zone 32N: 143 blocks, 8199 tiles"),
            (33.5, "INFO world load: 49 first tiles asked for"),
            (66.4, "INFO world load: first tiles here (49 tiles)"),
            (66.6, "INFO rider joined rider = #6"),
            (66.9, "INFO joined the local server rider = #6"),
            (92.9, "INFO start cover off after 66.58 s (settled)"),
            (95.0, "INFO switches.rs:680 pipeline 6 ok in 250 ms: road, 0 more queued"),
            (96.0, "WARN allocator.rs:434 Mesh 823 contains no vertices."),
        ]
        s = mw.summary(lines, [[66.0, 4.4], [2.9, 6.2], [70.0, 0.3], [93.0, 0.2], [99.0, 0.5]])
        self.assertEqual(s["times"], {"module": 2.9, "blocks": 33.3, "tiles_asked": 33.5,
                                      "tiles_here": 66.4, "joined": 66.9, "cover_off": 92.9})
        self.assertEqual((s["longest_gap_s"], s["gaps_over_1s"]), (6.2, 2))
        self.assertEqual(s["ride_gaps"], [[99.0, 0.5], [93.0, 0.2]])
        self.assertEqual((s["pipelines"], s["pipelines_s"], s["pipelines_after_cover"]), (2, 0.8, 1))
        self.assertEqual(s["empty_meshes"], 1)

    def test_its_marks_are_the_apps_own_lines(self):
        mw = load("measure_web_start", "measure-web-start.py")
        said = "".join(p.read_text(encoding="utf-8") for d in ("apps/web", "crates/ocw-ui/src")
                       for p in (Path(HERE).parent / d).rglob("*") if p.suffix in (".rs", ".js", ".html"))
        for mark in mw.MARKS.values():
            self.assertIn(mark, said)


class PreviewBuildId(unittest.TestCase):
    """The page log's "page build:" line needs config.json's build: the
    Makefile passes a build id (fix-site-build-id)."""

    def test_makefile_passes_the_build_id(self):
        mk = (HERE.parent / "Makefile").read_text()
        self.assertIn('--build-id "$(PREVIEW_BUILD_ID)"', mk)
        self.assertRegex(mk, r"PREVIEW_BUILD_ID \?= .*OCW_BUILD_ID.*build-id\.sh.*unknown")

    def test_make_computes_a_nonempty_id(self):
        for env, want in ((None, "unknown"), ("abc1234", "abc1234")):
            e = {k: v for k, v in os.environ.items() if k != "OCW_BUILD_ID"}
            if env:
                e["OCW_BUILD_ID"] = env
            out = subprocess.run(["make", "-s", "-f", "-", "-f", str(HERE.parent / "Makefile"), "show"],
                                 input='show:\n\t@echo "$(PREVIEW_BUILD_ID)"\n', capture_output=True,
                                 text=True, env=e, cwd=HERE.parent).stdout.split()
            self.assertTrue(out and out[0], out)
            if env:
                self.assertEqual(out[0], want)

    def test_page_config_carries_it(self):
        site = load("web_preview_site", "web-preview-site.py")
        cfg = site.page_config({}, None, "abc1234 2026-12-16", [])
        self.assertEqual(cfg["build"], "abc1234 2026-12-16")


class PreviewVersionFooter(unittest.TestCase):
    """Every page the site script generates shows the version and commit
    (a footer, the commit linking to GitHub); site.txt and version.json say
    them too."""

    def test_release_info_takes_version_and_commit(self):
        sha = "0123456789abcdef0123456789abcdef01234567"
        info = site.release_info(sha, "1.2.3")
        self.assertEqual((info["version"], info["commit"], info["commit_full"]), ("1.2.3", sha[:8], sha))
        self.assertEqual(info["url"], f"https://github.com/newkit/OCW/commit/{sha}")
        # The workspace version by default; the short build id without a checkout sha.
        cargo = (HERE.parent / "Cargo.toml").read_text()
        self.assertIn(f'version = "{site.release_info(sha)["version"]}"', cargo)
        self.assertEqual(site.release_info("abc1234-dirty", "1.0.0")["commit"], "abc1234-dirty")

    def test_footer_text(self):
        sha = "0123456789abcdef0123456789abcdef01234567"
        f = site.footer_html(site.release_info(sha, "1.2.3"))
        self.assertIn("Open Cycling World 1.2.3 (commit ", f)
        self.assertIn(f'<a href="https://github.com/newkit/OCW/commit/{sha}">01234567</a>', f)

    def test_every_generated_page_has_it(self):
        sha = "0123456789abcdef0123456789abcdef01234567"
        x = PreviewXrSite()
        with tempfile.TemporaryDirectory() as root:
            x.build(os.path.join(root, "web"), ["index.html", "ocw_web.js", "ocw_web_bg.wasm",
                                                "ocw_web_webgl2.js", "ocw_web_webgl2_bg.wasm"])
            x.build(os.path.join(root, "xr"), ["index.html", "ocw_web_webxr.js", "ocw_web_webxr_bg.wasm"])
            x.build(os.path.join(root, "ws"), ["index.html", "ocw_workshop.js", "ocw_workshop_bg.wasm"])
            x.release(os.path.join(root, "rel"))
            out, _ = x.run_site(root, "--xr-build", os.path.join(root, "xr"),
                                "--workshop-build", os.path.join(root, "ws"),
                                "--commit", sha, "--version", "9.8.7")
            for page in ("credits.html", "xr/credits.html", "workshop/credits.html"):
                t = Path(out, page).read_text()
                self.assertIn("Open Cycling World 9.8.7 (commit ", t, page)
                self.assertIn(f"https://github.com/newkit/OCW/commit/{sha}", t, page)
            txt = Path(out, "site.txt").read_text().splitlines()
            self.assertEqual(txt[:2], ["version 9.8.7", f"commit {sha}"])
            self.assertIn("total", txt[-1])
            v = json.loads(Path(out, "version.json").read_text())
            self.assertEqual((v["version"], v["commit_full"]), ("9.8.7", sha))
            cfg = json.loads(Path(out, "config.json").read_text())
            self.assertEqual(cfg["version"], "9.8.7")


class PreviewXrSite(unittest.TestCase):
    """14I Q6 (a): the WebXR build is published under xr/ next to the normal
    preview, which stays byte for byte as it was."""

    def build(self, d, names):
        os.makedirs(d)
        for n in names:
            # A module of one custom section: 3 kB of noise (0xb9 0x17: its size).
            Path(d, n).write_bytes(b"\0asm\x01\0\0\0\x00\xb9\x17\x00" + os.urandom(3000)
                                   if n.endswith(".wasm") else n.encode())
        # Q10 (a): the builds say they use SIMD (build-web.sh's sizes.txt).
        Path(d, "sizes.txt").write_text("wasm features: +simd128\n")
        # The preview site needs the voice SDK next to the page (build-web.sh
        # --preview fetches it); a stand-in keeps these XR cases about XR.
        if d.endswith("web"):
            Path(d, "livekit-client.umd.js").write_text("// stand-in\n")

    def release(self, d):
        os.makedirs(d)
        pkg, man = b"OCWPKG02" + os.urandom(100), json.dumps({"signed": {"name": "Liechtenstein"}}).encode()
        Path(d, "li.ocwpkg").write_bytes(pkg)
        Path(d, "li.manifest.json").write_bytes(man)
        Path(d, "preview-worlds.json").write_text(json.dumps({"worlds": [{
            "id": "liechtenstein", "name": "Liechtenstein", "version": 4, "bytes": len(pkg),
            "routes": [{"name": "Vaduz loop", "km": 20.0, "slug": "vaduz-loop"}],
            "files": {"worlds/liechtenstein/4/liechtenstein.ocwpkg": "li.ocwpkg",
                      "worlds/liechtenstein/4/manifest.json": "li.manifest.json"},
            "sha256": {"li.ocwpkg": hashlib.sha256(pkg).hexdigest(),
                       "li.manifest.json": hashlib.sha256(man).hexdigest()}}]}))

    def run_site(self, root, *extra):
        out = os.path.join(root, "site" + str(len(extra)))
        r = subprocess.run([sys.executable, "-I", str(HERE / "web-preview-site.py"),
                            "--build", os.path.join(root, "web"), "--worlds", os.path.join(root, "rel"),
                            "--out", out, "--build-id", "abc123", *extra],
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        return out, r.stdout

    def files(self, out):
        return {str(p.relative_to(out)): p.read_bytes() for p in Path(out).rglob("*") if p.is_file()}

    def test_an_xr_build_without_simd_is_refused(self):
        with tempfile.TemporaryDirectory() as root:
            self.build(os.path.join(root, "web"), ["index.html", "ocw_web.js", "ocw_web_bg.wasm",
                                                   "ocw_web_webgl2.js", "ocw_web_webgl2_bg.wasm"])
            self.build(os.path.join(root, "xr"), ["index.html", "ocw_web_webxr.js", "ocw_web_webxr_bg.wasm"])
            self.release(os.path.join(root, "rel"))
            Path(root, "xr", "sizes.txt").write_text("profile: web-preview-release\n")
            r = subprocess.run([sys.executable, "-I", str(HERE / "web-preview-site.py"),
                                "--build", os.path.join(root, "web"), "--worlds", os.path.join(root, "rel"),
                                "--out", os.path.join(root, "site"), "--xr-build", os.path.join(root, "xr")],
                               capture_output=True, text=True)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("not built with WebAssembly SIMD", r.stderr)

    def test_xr_next_to_the_unchanged_preview(self):
        with tempfile.TemporaryDirectory() as root:
            self.build(os.path.join(root, "web"), ["index.html", "ocw_web.js", "ocw_web_bg.wasm",
                                                   "ocw_web_webgl2.js", "ocw_web_webgl2_bg.wasm", "ocw-xr.js"])
            self.build(os.path.join(root, "xr"), ["index.html", "ocw_web_webxr.js", "ocw_web_webxr_bg.wasm",
                                                  "ocw-xr.js", "ocw-gpu.js", "config.json"])
            self.release(os.path.join(root, "rel"))
            plain, _ = self.run_site(root)
            with_xr, said = self.run_site(root, "--xr-build", os.path.join(root, "xr"))
            self.assertIn("WebXR at xr/", said)
            a, b = self.files(plain), self.files(with_xr)
            # The normal preview: the same files with the same bytes (site.txt
            # lists the xr/ files too, config.json names the VR page).
            for k, v in a.items():
                if k not in ("site.txt", "config.json"):
                    self.assertEqual(b[k], v, k)
            plain_config, main_config = json.loads(a["config.json"]), json.loads(b["config.json"])
            self.assertNotIn("vr", plain_config, "no VR version, no VR box")
            self.assertEqual(main_config.pop("vr"), "xr/")
            self.assertEqual(main_config, plain_config)
            xr = {k for k in b if k.startswith("xr/")}
            self.assertEqual(set(b) - set(a), xr)
            self.assertIn("xr/ocw_web_webxr_bg.wasm", xr)
            self.assertIn("xr/ocw-xr.js", xr)
            self.assertNotIn("xr/ocw_web_bg.wasm", xr)
            self.assertFalse(any(k.startswith("xr/worlds") for k in xr), "the worlds are shared")
            config = json.loads(b["xr/config.json"])
            # The page takes the WebXR build by this ending, with or
            # without xr=1 (index.html's xrSite).
            self.assertTrue(config["build"].endswith("WebXR"), config["build"])
            self.assertEqual(config["worlds"], "../worlds/")
            self.assertEqual(config["channel"], "preview")
            # The start page's VR box opens every ride there: the same
            # server and voice, the site's SDK, the way back.
            for k in ("server", "voice", "signin"):
                self.assertEqual(config[k], main_config[k], k)
            self.assertEqual(config["home"], "../")
            self.assertEqual(config["voice_sdk"], "../livekit-client.umd.js")
            self.assertIn("livekit-client.umd.js", b)
            self.assertNotIn("vr", config)
            self.assertTrue(config["start"])
            self.assertTrue(all(r["query"].endswith("&xr=1") for r in config["start"]))
            self.assertIn("world=liechtenstein&route=vaduz-loop&xr=1", [r["query"] for r in config["start"]])
            self.assertIn(b"../credits.html", b["xr/credits.html"])
            self.assertIn("xr/ocw_web_webxr_bg.wasm", b["site.txt"].decode())
            # The /xr/ page's worlds resolve to the site's (as the browser
            # does it).
            from urllib.parse import urljoin
            self.assertEqual(urljoin("https://newkit.github.io/OCW/xr/", config["worlds"]),
                             "https://newkit.github.io/OCW/worlds/")

    def test_no_xr_module_is_skipped(self):
        with tempfile.TemporaryDirectory() as root:
            self.build(os.path.join(root, "web"), ["index.html", "ocw_web_bg.wasm", "ocw_web_webgl2_bg.wasm"])
            self.build(os.path.join(root, "xr"), ["index.html"])
            self.release(os.path.join(root, "rel"))
            out, said = self.run_site(root, "--xr-build", os.path.join(root, "xr"))
            self.assertIn("no /xr/", said)
            self.assertNotIn("vr", json.loads(Path(out, "config.json").read_text()))
            self.assertFalse(os.path.exists(os.path.join(out, "xr")))

    def test_the_size_limit_counts_xr(self):
        with tempfile.TemporaryDirectory() as root:
            self.build(os.path.join(root, "web"), ["index.html", "ocw_web_bg.wasm", "ocw_web_webgl2_bg.wasm"])
            self.build(os.path.join(root, "xr"), ["index.html", "ocw_web_webxr_bg.wasm"])
            self.release(os.path.join(root, "rel"))
            r = subprocess.run([sys.executable, "-I", str(HERE / "web-preview-site.py"),
                                "--build", os.path.join(root, "web"), "--worlds", os.path.join(root, "rel"),
                                "--out", os.path.join(root, "o"), "--max-mb", "0.0105",
                                "--xr-build", os.path.join(root, "xr")], capture_output=True, text=True)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("GitHub Pages: 1 GB", r.stderr)

    def test_pages_leaves_the_textures_out_and_our_site_may_be_larger(self):
        with tempfile.TemporaryDirectory() as root:
            web, xr = os.path.join(root, "web"), os.path.join(root, "xr")
            self.build(web, ["index.html", "ocw_web_bg.wasm", "ocw_web_webgl2_bg.wasm"])
            self.build(xr, ["index.html", "ocw_web_webxr_bg.wasm"])
            os.makedirs(os.path.join(web, "materials"))
            Path(web, "materials", "index.json").write_text(json.dumps({"files": [{"file": "road.bin"}]}))
            for f in ("CREDITS.md", "road.bin"):
                Path(web, "materials", f).write_text("x")
            self.release(os.path.join(root, "rel"))
            with_set, _ = self.run_site(root, "--xr-build", xr)
            without, _ = self.run_site(root, "--xr-build", xr, "--no-materials")
            self.assertIn("materials/road.bin", self.files(with_set))
            for page in ("", "xr/"):
                key = json.loads(Path(with_set, page, "config.json").read_text())["materials"]
                self.assertEqual(key, "../materials/" if page else "materials/")
                self.assertNotIn("materials", json.loads(Path(without, page, "config.json").read_text()))
            self.assertFalse([f for f in self.files(without) if f.startswith("materials/")])
        repo = HERE.parent
        pages = (repo / ".github/workflows/web-preview.yml").read_text()
        self.assertIn("scripts/web-preview-site.py --no-materials --crates", pages)
        self.assertNotIn("--max-mb", pages)
        make = (repo / "Makefile").read_text()
        self.assertIn("--max-mb $(PREVIEW_MAX_MB)", make)
        self.assertRegex(make, r"(?m)^PREVIEW_MAX_MB \?= 1[1-9]\d\d$")


class VrSiteWithTheServer(unittest.TestCase):
    """The VR page rides on the public server like the normal page (its VR
    box sends Ride together there); without a server neither does."""

    def test_the_vr_page_names_the_same_server(self):
        x = PreviewXrSite()
        with tempfile.TemporaryDirectory() as root:
            build = os.path.join(root, "xr")
            x.build(build, ["index.html", "ocw_web_webxr.js", "ocw_web_webxr_bg.wasm"])
            for server, want in (({"id": "w"}, site.PUBLIC_SERVER["join"]), (None, "")):
                out = os.path.join(root, "site" + str(bool(server)))
                self.assertGreater(site.xr_site(build, [], out, "abc 2026-12-26", None, server), 0)
                cfg = json.loads(Path(out, "xr", "config.json").read_text())
                self.assertEqual(cfg["server"], want)
                self.assertEqual(cfg["voice"], site.PUBLIC_SERVER["voice"] if server else "")


class PreviewWorldsIndex(unittest.TestCase):
    """The preview's release index finds worlds whose ids have several levels
    (europe/spain/tenerife; regression of 2026-11-15) as well as one level."""

    def world(self, out, wid, version, pkg):
        vdir = Path(out, "worlds", *wid.split("/"), str(version))
        vdir.mkdir(parents=True)
        Path(vdir.parent, "latest").write_text(f"{version}\n")
        Path(vdir, pkg).write_bytes(wid.encode() * 10)
        Path(vdir, "manifest.json").write_text(json.dumps(
            {"signed": {"name": wid.split("/")[-1].title(), "files": [{"path": pkg}]}}))

    def test_nested_and_flat_ids(self):
        with tempfile.TemporaryDirectory() as out:
            self.world(out, "liechtenstein", 4, "liechtenstein.ocwpkg")
            self.world(out, "europe/spain/tenerife", 8, "tenerife.ocwpkg")
            Path(out, "routes.jsonl").write_text(
                json.dumps({"package": "tenerife.ocwpkg", "name": "Puerto de la Cruz - Teide", "km": 42.0}) + "\n")
            self.assertEqual(pwi.world_ids(os.path.join(out, "worlds")),
                             ["europe/spain/tenerife", "liechtenstein"])
            index = pwi.build(out, "web-preview-worlds")
            ten = index["worlds"][0]
            self.assertEqual((ten["id"], ten["version"]), ("europe/spain/tenerife", 8))
            self.assertEqual(ten["files"]["worlds/europe/spain/tenerife/8/tenerife.ocwpkg"],
                             "europe-spain-tenerife-8.ocwpkg")
            self.assertEqual(ten["routes"], [{"name": "Puerto de la Cruz - Teide",
                                              "slug": "puerto-de-la-cruz-teide", "km": 42.0}])
            for asset in ten["files"].values():
                self.assertTrue(Path(out, "release", asset).is_file())
            sums = Path(out, "release", "SHA256SUMS").read_text().splitlines()
            self.assertEqual(len(sums), 6)
            # A second run (the same out dir) replaces the release files.
            pwi.build(out, "web-preview-worlds")


class PublicServerDefault(unittest.TestCase):
    """The public server is the deploy server (spec 11.6 Q1 (b)): the live
    page's config.json names its join info with the HTTPS (port 443) and its
    voice, its world is the preview's Tenerife, and test-remote-web.py rides
    there by default."""

    TENERIFE = {"id": "europe/spain/tenerife", "name": "Tenerife", "version": 18, "bytes": 10,
                "routes": [{"name": "Puerto de la Cruz - Teide", "slug": "puerto-de-la-cruz-teide",
                            "km": 42.0}]}

    def test_the_live_page_rides_on_the_deploy_server(self):
        self.assertEqual(site.PUBLIC_SERVER["join"], "https://ocw.newk.it/join.json")
        self.assertEqual(site.PUBLIC_SERVER["voice"], "wss://ocw.newk.it")
        self.assertEqual(site.PUBLIC_SERVER["world"], "europe/spain/tenerife")
        liechtenstein = dict(self.TENERIFE, id="liechtenstein", name="Liechtenstein")
        found = [liechtenstein, self.TENERIFE]
        server = site.public_server(found)
        self.assertIs(server, self.TENERIFE)
        rides = site.start_rides(found, 0, server)
        self.assertEqual(rides[0]["title"], "Ride together: Tenerife (public server)")
        self.assertEqual(rides[0]["query"], "together=1")
        config = site.page_config(found, server, "abc", rides)
        self.assertEqual(config["server"], "https://ocw.newk.it/join.json")
        self.assertEqual(config["voice"], "wss://ocw.newk.it")
        # The brand font from the public server (spec 3.2.7 *Brand font*):
        # a URL there, never a file of the site.
        self.assertEqual(config["brand_font"], "https://ocw.newk.it/fonts/gobold-uplow.otf")
        self.assertIn("fonts/Oswald-Bold.ttf", site.BUILD_FILES)
        self.assertFalse([f for f in site.BUILD_FILES + site.XR_FILES if "gobold" in f.lower()])
        # Sign-in at the accounts service (9.2 H3), with or without the
        # server's world.
        self.assertEqual(site.PUBLIC_SERVER["signin"], "https://ocw.newk.it/id")
        self.assertEqual(config["signin"], "https://ocw.newk.it/id")
        self.assertEqual(site.page_config(found, None, "abc", rides)["signin"],
                         "https://ocw.newk.it/id")
        # Without the server's world among the preview's: no riding together.
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertIsNone(site.public_server([liechtenstein]))

    def test_test_remote_web_defaults_to_the_public_server(self):
        trw = load("test_remote_web", "test-remote-web.py")
        self.assertEqual(trw.PUBLIC_SERVER["world"], "europe/spain/tenerife")
        self.assertTrue(trw.together_config_ok({"server": "https://ocw.newk.it/join.json"}))
        self.assertTrue(trw.together_config_ok({"channel": "dev"}), "no server key: the built-in default")
        self.assertFalse(trw.together_config_ok({"server": ""}))
        self.assertFalse(trw.together_config_ok({"server": "https://203.0.113.9:47801"}))
        # The page's built-in fallback is the same URL.
        page = Path(HERE, "..", "apps", "web", "web", "index.html").read_text()
        self.assertIn('const OCW_PUBLIC_JOIN_INFO = "https://ocw.newk.it/join.json";', page)


# ------------------------------------------------ garbled screenshots (11.4.4)

FIX = HERE / "fixtures" / "shot-check"
# Crops of real pictures: the browser test's "calendar select" of
# 2026-12-03 03:46 on leela (the 3D view a mosaic), the app's own capture
# of the same run, and a good "calendar select" of 2026-11-29.
GARBLED = FIX / "garbled-calendar-select.jpg"
GOOD = (FIX / "good-app-capture.jpg", FIX / "good-calendar-select.jpg")


def can_decode():
    return sc.decode_gray(GOOD[0].read_bytes()) is not None


def pair_swizzled(w, h, seed=7):
    """Grey bytes like the AMD mosaic: nested 8, 4 and 2 px blocks (the
    swizzle's Z order) down to 2 × 2 pixel pairs, each level less
    different from its neighbours than the one above."""
    import random
    rnd = random.Random(seed)
    lv8, lv4 = {}, {}
    px = bytearray(w * h)
    for by in range(0, h, 2):
        for bx in range(0, w, 2):
            b8 = lv8.setdefault((by // 8, bx // 8), rnd.randrange(40, 216))
            b4 = lv4.setdefault((by // 4, bx // 4), rnd.randrange(-24, 25))
            v = max(0, min(255, b8 + b4 + rnd.randrange(-12, 13)))
            for y in (by, by + 1):
                px[y * w + bx] = px[y * w + bx + 1] = v
    return bytes(px)


def magnified(w, h, k=2):
    """Grey bytes of a picture magnified k× without smoothing (the
    close-up crops of the scene tests): pairs, but no nesting."""
    small = rendered(w // k, h // k)
    px = bytearray(w * h)
    for y in range(h):
        for x in range(w):
            px[y * w + x] = small[(y // k) * (w // k) + x // k]
    return bytes(px)


def rendered(w, h):
    """Grey bytes like a render: a gradient, diagonal 1 px lines (spokes),
    a checkerboard dither patch and blocky text-like strokes."""
    px = bytearray(w * h)
    for y in range(h):
        for x in range(w):
            v = (x * 255 // w + y * 64 // h) % 256
            if (x + 2 * y) % 37 == 0:
                v = 20
            if 40 <= x < 120 and 40 <= y < 100 and (x + y) % 2:
                v = 230
            if 150 <= x < 400 and 150 <= y < 200 and x % 9 in (2, 3) and y % 13 < 9:
                v = 250
            px[y * w + x] = v
    return bytes(px)


class ShotCheck(unittest.TestCase):
    """scripts/shot_check.py finds the garbled 3D view (spec 11.4.4)."""

    def test_the_swizzle_signature_is_garbled(self):
        r = sc.score_gray(512, 256, pair_swizzled(512, 256))
        self.assertEqual(r["verdict"], "garbled", r)
        self.assertLess(r["odd_even"], sc.ODD_EVEN)

    def test_renders_with_lines_dither_and_text_are_fine(self):
        r = sc.score_gray(512, 256, rendered(512, 256))
        self.assertEqual(r["verdict"], "ok", r)
        flat = bytes(512 * 256)
        self.assertEqual(sc.score_gray(512, 256, flat)["verdict"], "ok")

    def test_icons_are_not_judged(self):
        # The 16 px pixel-art icons (artwork/logos) have pairs and a grid.
        r = sc.score_gray(16, 16, pair_swizzled(16, 16))
        self.assertEqual((r["verdict"], r["reason"]), ("ok", "smaller than 64 px"))

    def test_magnified_close_ups_are_fine(self):
        # The wheel-contact and helmet close-ups (2026-11-13 / 15) are 2×
        # crops: pixel pairs, but no nested blocks.
        r = sc.score_gray(512, 256, magnified(512, 256, 2))
        self.assertEqual(r["verdict"], "ok", r)

    def test_a_partly_covered_3d_view_is_garbled(self):
        # The mosaic in two regions, the rest a render (the HTML panels).
        w, h = 1024, 256
        good, bad = rendered(w, h), pair_swizzled(w, h)
        px = bytearray(good)
        for y in range(h):
            px[y * w:y * w + 512] = bad[y * w:y * w + 512]
        r = sc.score_gray(w, h, bytes(px))
        self.assertEqual(r["verdict"], "garbled", r)
        self.assertGreaterEqual(r["scrambled"], sc.GARBLED_REGIONS)

    def test_sizes_from_the_headers(self):
        self.assertEqual(sc.image_size(GARBLED.read_bytes()), (512, 384))
        png = b"\x89PNG\r\n\x1a\n" + b"\0\0\0\rIHDR" + (1280).to_bytes(4, "big") + (720).to_bytes(4, "big")
        self.assertEqual(sc.image_size(png), (1280, 720))
        self.assertIsNone(sc.image_size(b"not a picture"))

    def test_the_users_example_and_good_pictures(self):
        if not can_decode():
            self.skipTest("neither Pillow nor ffmpeg here")
        self.assertEqual(sc.check_file(str(GARBLED))["verdict"], "garbled")
        for p in GOOD:
            self.assertEqual(sc.check_file(str(p))["verdict"], "ok", p)

    def test_undecodable_is_unknown(self):
        self.assertEqual(sc.check_bytes(b"not a picture")["verdict"], "unknown")
        # A decoder of last resort (the page's) is used.
        got = sc.check_bytes(b"x", extra=(lambda d: (512, 256, pair_swizzled(512, 256)),))
        self.assertEqual(got["verdict"], "garbled")

    def test_the_cli_lists_garbled_pictures(self):
        if not can_decode():
            self.skipTest("neither Pillow nor ffmpeg here")
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(sc.main([str(FIX)]), 1)
        self.assertIn("garbled-calendar-select.jpg", out.getvalue())
        self.assertNotIn("good-", out.getvalue())


class ScreenshotGuard(unittest.TestCase):
    """The guard around every browser test screenshot (spec 11.4.4)."""

    def check(self, data):
        return {"verdict": data.decode(), "odd_even": 0.4, "boundary_x": 3, "boundary_y": 3,
                "scrambled": 9, "regions": 9}

    def test_a_good_capture_is_kept(self):
        data, info = sc.guarded_shot(lambda: b"ok", (lambda: b"ok",), check=self.check)
        self.assertEqual((data, info["source"]), (b"ok", "capture"))
        self.assertNotIn("garbled_attempts", info)

    def test_garbled_is_retaken_then_the_fallback(self):
        shots = iter([b"garbled", b"garbled"])
        data, info = sc.guarded_shot(lambda: next(shots), (lambda: None, lambda: b"ok"), check=self.check)
        self.assertEqual((data, info["verdict"], info["source"]), (b"ok", "ok", "fallback 2"))
        self.assertEqual([a["source"] for a in info["garbled_attempts"]],
                         ["capture", "retake 1", "fallback 1"])
        # A retake that comes out fine is used.
        shots = iter([b"garbled", b"ok"])
        data, info = sc.guarded_shot(lambda: next(shots), (), check=self.check)
        self.assertEqual(info["source"], "retake 1")

    def test_garbled_everywhere_stays_garbled(self):
        def broken():
            raise RuntimeError("no app")
        data, info = sc.guarded_shot(lambda: b"garbled", (broken,), check=self.check)
        self.assertEqual((data, info["verdict"]), (b"garbled", "garbled"))
        self.assertEqual(info["garbled_attempts"][-1]["verdict"], "error")


class FakeCdp(tw.Cdp):
    """test-web.py's Cdp without a browser: the page's screenshot is the
    leela mosaic, the app's own capture a good picture (or nothing)."""

    def __init__(self, shot, app):
        super().__init__(None, -1, -1)
        self.shot, self.app, self.calls = shot, app, []

    def call(self, method, params=None, session=True, timeout=30):
        self.calls.append(method)
        assert method == "Page.captureScreenshot", method
        import base64
        return {"data": base64.b64encode(self.shot).decode()}

    def eval(self, expression, await_promise=False):
        import base64
        if expression == sc.APP_CAPTURE_JS:
            self.calls.append("app capture")
            return base64.b64encode(self.app).decode() if self.app else None
        return None


class GuardedBrowserShots(unittest.TestCase):
    """Regression (2026-12-05): the browser suite on leela stored 39
    mosaics as its screenshots. Through test-web.py's Cdp.screenshot – the
    call every browser test makes – a garbled capture never lands as a
    picture: the app's own capture replaces it, or the shot fails."""

    def setUp(self):
        if not can_decode():
            self.skipTest("neither Pillow nor ffmpeg here")
        self.dir = tempfile.TemporaryDirectory()
        self.path = os.path.join(self.dir.name, "web-calendar-select.jpg")

    def tearDown(self):
        self.dir.cleanup()

    def test_the_mosaic_is_replaced_by_the_apps_capture(self):
        cdp = FakeCdp(GARBLED.read_bytes(), GOOD[0].read_bytes())
        self.assertEqual(cdp.screenshot(self.path), self.path)
        self.assertEqual(Path(self.path).read_bytes(), GOOD[0].read_bytes())
        self.assertEqual(cdp.calls, ["Page.captureScreenshot", "Page.captureScreenshot", "app capture"])
        self.assertEqual(cdp.shot_checks[0]["source"], "fallback 1")
        self.assertEqual(cdp.garbled, [])

    def test_a_mosaic_without_fallback_fails_and_is_not_stored(self):
        cdp = FakeCdp(GARBLED.read_bytes(), None)
        with self.assertRaises(sc.GarbledScreenshot):
            cdp.screenshot(self.path)
        self.assertFalse(os.path.exists(self.path))
        self.assertTrue(os.path.exists(self.path + ".garbled"))
        # Not strict (test-web.py): listed, the run fails at its end.
        cdp = FakeCdp(GARBLED.read_bytes(), None)
        cdp.strict = False
        cdp.screenshot(self.path)
        self.assertEqual(cdp.garbled, [self.path])
        self.assertFalse(os.path.exists(self.path))

    def test_a_clip_has_no_app_fallback(self):
        cdp = FakeCdp(GARBLED.read_bytes(), GOOD[0].read_bytes())
        cdp.strict = False
        cdp.screenshot(self.path, {"format": "jpeg", "clip": {"x": 0, "y": 0, "width": 8, "height": 8}})
        self.assertNotIn("app capture", cdp.calls)
        self.assertEqual(cdp.garbled, [self.path])

    def test_the_fallback_can_be_forced_for_a_run(self):
        cdp = FakeCdp(GOOD[1].read_bytes(), GOOD[0].read_bytes())
        old = os.environ.get("OCW_SHOT_CHECK")
        os.environ["OCW_SHOT_CHECK"] = "force-fallback"
        try:
            cdp.screenshot(self.path)
        finally:
            if old is None:
                del os.environ["OCW_SHOT_CHECK"]
            else:
                os.environ["OCW_SHOT_CHECK"] = old
        self.assertEqual(Path(self.path).read_bytes(), GOOD[0].read_bytes())
        self.assertEqual(cdp.shot_checks[0]["source"], "fallback 1")

    def test_a_good_page_shot_is_kept_as_is(self):
        cdp = FakeCdp(GOOD[1].read_bytes(), None)
        cdp.screenshot(self.path)
        self.assertEqual(Path(self.path).read_bytes(), GOOD[1].read_bytes())
        self.assertEqual((cdp.calls, cdp.shot_checks), (["Page.captureScreenshot"], []))


class OneGpuBrowser(unittest.TestCase):
    """The browser sees one Vulkan GPU on Linux (spec 11.4.4)."""

    def test_linux_gets_the_default_gpu_only(self):
        env = wb.browser_env({"PATH": "/bin"}, system="Linux")
        self.assertEqual(env["MESA_VK_DEVICE_SELECT_FORCE_DEFAULT_DEVICE"], "1")
        self.assertEqual(env["PATH"], "/bin")
        self.assertEqual(wb.gpu_env_note(env), {"MESA_VK_DEVICE_SELECT_FORCE_DEFAULT_DEVICE": "1"})

    def test_a_chosen_gpu_and_other_systems_are_left_alone(self):
        for base in ({"DRI_PRIME": "1"}, {"MESA_VK_DEVICE_SELECT": "1002:7480"}, {"OCW_BROWSER_ALL_GPUS": "1"}):
            self.assertNotIn("MESA_VK_DEVICE_SELECT_FORCE_DEFAULT_DEVICE", wb.browser_env(base, system="Linux"))
        for system in ("Windows", "Darwin"):
            self.assertEqual(wb.browser_env({}, system=system), {})

    def test_every_test_browser_is_muted(self):
        # Test runs never play sound on a real speaker (2026-12-05: a
        # test's sound reached a room speaker): every headless Chromium
        # the scripts start has --mute-audio.
        self.assertIn("--mute-audio", tw.chromium_flags("/p", 1, 1))
        self.assertIn("--mute-audio", tw.chromium_flags("/p", 1, 1, gpu="webgl2"))
        for f in sorted(HERE.glob("test-*.py")):
            text = f.read_text()
            if "--headless=new" in text:
                self.assertIn('"--mute-audio"', text, f.name)

    def test_every_browser_start_uses_it(self):
        # Every script that starts Chromium itself passes the environment.
        for f in sorted(HERE.glob("test-web*.py")):
            text = f.read_text()
            for m in __import__("re").finditer(r"subprocess\.Popen\(\[[^\]]*chrom", text):
                call = text[m.start():text.index("\n\n", m.start())]
                self.assertIn("env=web_browser.browser_env()", call, f.name)


ROOM_WAIT_JS = HERE.parent / "apps/web/web/ocw-room-wait.js"
ROOM_WAIT_CASES = HERE.parent / "crates/ocw-client/src/room_wait_cases.json"
# Runs the page's copy of ocw_client::room_wait on the shared cases (as the
# Rust test does) and prints [{server_now, card, poll_ms}].
ROOM_WAIT_NODE = r"""
const W = require(process.argv[1]);
const file = JSON.parse(require("fs").readFileSync(process.argv[2], "utf8"));
const out = file.cases.map((c) => {
  const i = c.in;
  const reply = i.error !== undefined ? W.networkError(i.error) : W.fromHttp(i.status, i.body, i.room);
  const offset = reply.kind === "room" ? W.clockOffset(reply.answer.now, i.sent, i.received) : 0;
  const now = i.client_now + offset;
  return {server_now: now, card: W.card(reply, now, () => i.tz_min), poll_ms: W.pollDelay(reply, now, i.jitter)};
});
console.log(JSON.stringify(out));
"""


class RoomWaitPage(unittest.TestCase):
    """The page's waiting card (apps/web/web/ocw-room-wait.js) follows the
    rules of ocw_client::room_wait: the same cases give the same cards and
    poll delays (the Rust test checks its side; spec 6.2 *Waiting for a
    ride's room*)."""

    def test_the_page_matches_the_shared_cases(self):
        node = shutil.which("node") or shutil.which("nodejs")
        if not node:
            self.skipTest("no Node.js here")
        cases = json.loads(ROOM_WAIT_CASES.read_text())["cases"]
        r = subprocess.run([node, "-e", ROOM_WAIT_NODE, str(ROOM_WAIT_JS), str(ROOM_WAIT_CASES)],
                           capture_output=True, text=True, timeout=60)
        self.assertEqual(r.returncode, 0, r.stderr)
        got = json.loads(r.stdout)
        self.assertEqual(len(got), len(cases))
        for case, out in zip(cases, got):
            self.assertIsNotNone(case["out"], f"{case['name']}: not blessed (OCW_BLESS_ROOM_WAIT=1)")
            self.assertEqual(out, case["out"], case["name"])

    def test_the_cases_cover_every_phase(self):
        cases = json.loads(ROOM_WAIT_CASES.read_text())["cases"]
        phases = {c["out"]["card"]["phase"] for c in cases if c["out"]}
        self.assertEqual(phases, {"far", "live", "joining", "ended", "cancelled", "failed", "unknown", "unreachable"})

    def test_the_page_loads_it_and_never_says_unreachable_for_a_404(self):
        page = (HERE.parent / "apps/web/web/index.html").read_text()
        self.assertIn('<script src="ocw-room-wait.js"', page)
        self.assertNotIn("is not open on the server (any more)`);", page)
        for f in ("build-web.sh", "web-remote.sh", "web-preview-site.py"):
            self.assertIn("ocw-room-wait.js", (HERE / f).read_text(), f)


OLD_MAPS_NODE = r"""
const M = require(process.argv[1]);
const [q, earth] = [new URLSearchParams(process.argv[2]), JSON.parse(process.argv[3])];
const asked = [];
const get = async (u) => {
  asked.push(u);
  if (typeof earth === "number") throw Object.assign(new Error("HTTP " + earth), {status: earth});
  if (!earth) throw new Error("offline");
  return earth;
};
M.open(q, "https://ride.invalid/ride/", get).then((r) =>
  console.log(JSON.stringify({gone: !!r.gone, unreachable: !!r.unreachable, globe: r.globe || "",
    query: r.query ? r.query.toString() : "", asked})));
"""


class OldMaps(unittest.TestCase):
    """Links to the published per-region grids of before (spec 4.7.5 *The
    earth is the only published map*, apps/web/web/ocw-old-maps.js)."""

    JS = HERE.parent / "apps/web/web/ocw-old-maps.js"
    GRID = "world=https%3A%2F%2Ffiles.invalid%2Fworlds%2Fgrid%2Fv1%2Froot.json%2332N"
    EARTH = {"signed": {"regions": [
        {"name": "black-forest-north", "version": "bf-north-20261220"},
        {"name": "hills", "version": "hills-main-20261221", "routes": [
            {"name": "Fictional Cañada (F-1)", "slug": "fictional-canada-f-1", "start": [48.8, 8.3], "end": [48.9, 8.4]},
            {"name": "Fictional - Arcalís", "slug": "fictional-arcalis", "start": [42.5, 1.5], "end": [42.6, 1.4]}]}]}}
    AT = "https%3A%2F%2Ffiles.invalid%2Fworlds%2Fearth%2Froot.json%23"

    def setUp(self):
        self.node = shutil.which("node") or shutil.which("nodejs")
        if not self.node:
            self.skipTest("no Node.js here")

    def run_node(self, code, *args):
        r = subprocess.run([self.node, "-e", code, str(self.JS), *args], capture_output=True, text=True, timeout=60)
        self.assertEqual(r.returncode, 0, r.stderr)
        return json.loads(r.stdout)

    def open(self, query, earth=EARTH):
        return self.run_node(OLD_MAPS_NODE, query, json.dumps(earth))

    def grid(self, version, q):
        return f"world=https%3A%2F%2Ffiles.invalid%2Fworlds%2Fgrid%2F{version}%2Froot.json%2332N{q}"

    def test_an_old_link_opens_its_place_on_the_earth(self):
        got = self.open(self.GRID + "&free=1&at=47.141,9.521&name=Ada")
        self.assertEqual(got["query"], f"world={self.AT}47.141000%2C9.521000&free=1&name=Ada")
        self.assertEqual(got["asked"], [], "the link says where")
        # A route by its name, in any case, and by its slug, as the site's
        # start list and the app write it: the app gets the name.
        for route in ("Fictional%20Ca%C3%B1ada%20(F-1)", "fictional%20ca%C3%B1ada%20(f-1)", "fictional-canada-f-1"):
            got = self.open(self.GRID + "&route=" + route)
            self.assertEqual(got["query"], f"world={self.AT}48.800000%2C8.300000&route=Fictional+Ca%C3%B1ada+%28F-1%29")
            self.assertEqual(got["asked"], ["https://files.invalid/worlds/earth/root.json"])

    def test_every_link_of_a_start_list_opens(self):
        # The queries of the public ride page's start list (2026-12-27):
        # a region's free ride without a start, its routes by slug.
        for version, q, at in (
                ("hills-main-20261221", "&free=1", "48.800000%2C8.300000"),
                ("hills-older", "&free=1", "48.800000%2C8.300000"),
                ("hills-main-20261221", "&route=fictional-arcalis", "42.500000%2C1.500000"),
                # A region without a listed route: its featured place.
                ("bf-north-20261220", "&free=1", "48.760600%2C8.239800")):
            got = self.open(self.grid(version, q))
            self.assertTrue(got["query"].startswith(f"world={self.AT}{at}&"), (version, q, got))
        rust = (HERE.parent / "crates/ocw-client/src/menu/places.rs").read_text()
        self.assertIn('Place::new("Baden-Baden", "Black Forest north", 48.7606, 8.2398)', rust)

    def test_a_place_nobody_knows_is_said(self):
        # The old zone's own metres, no start in a region the earth has not,
        # a route it has not: never another place, and a way to the globe.
        for q in ("&free=1&near=1380,300", "", "&route=Nobody", "&at=95,9"):
            got = self.open(self.GRID + q)
            self.assertTrue(got["gone"], q)
            self.assertTrue(got["globe"].startswith(f"?world={self.AT}48.760600%2C8.239800"), got)
            self.assertIn("free=1", got["globe"])
            self.assertNotIn("route=", got["globe"])
        # A site without an earth: gone, no globe here.
        got = self.open(self.GRID + "&free=1", 404)
        self.assertEqual((got["gone"], got["globe"]), (True, ""))

    def test_no_answer_is_not_a_map_that_is_gone(self):
        for earth in (None, 503):
            got = self.open(self.GRID + "&route=fictional-arcalis", earth)
            self.assertEqual((got["gone"], got["unreachable"], got["query"]), (False, True, ""))

    def test_only_published_grids(self):
        code = "const M = require(process.argv[1]); console.log(JSON.stringify(JSON.parse(process.argv[2]).map(M.isPublishedGrid)))"
        urls = {"https://files.invalid/worlds/grid/v1/root.json#32N": True,
                "https://files.invalid/worlds/grid/latest": True,
                "https://files.invalid/worlds/earth/root.json#48.8,8.3": False,
                "https://files.invalid/worlds/pkg/a/1/manifest.json": False,
                "http://127.0.0.1:8080/worlds/grid/v1/root.json": False,
                "https://localhost:8443/worlds/grid/v1/root.json": False}
        self.assertEqual(self.run_node(code, json.dumps(list(urls))), list(urls.values()))

    def test_the_page_uses_it_and_guesses_no_grid(self):
        page = (HERE.parent / "apps/web/web/index.html").read_text()
        self.assertIn('<script src="ocw-old-maps.js"', page)
        self.assertNotIn('"/worlds/grid/"', page)
        for f in ("build-web.sh", "web-remote.sh", "web-preview-site.py"):
            self.assertIn("ocw-old-maps.js", (HERE / f).read_text(), f)
            self.assertIn("ocw-here.js", (HERE / f).read_text(), f)
            self.assertIn("ocw-look.js", (HERE / f).read_text(), f)


class RoomImage(unittest.TestCase):
    """scripts/test-web-room-image.py's pure parts (spec 11.4)."""

    def test_it_can_be_run_directly(self):
        self.assertTrue(os.access(HERE / "test-web-room-image.py", os.X_OK))
        mk = (HERE.parent / "Makefile").read_text()
        self.assertIn("python3 scripts/test-web-room-image.py --url", mk)

    def test_room_links(self):
        self.assertEqual(rim.room_query("main", "chromium-webgpu", ""), "together=1&name=Ada%20Rider&gpu=webgpu")
        self.assertEqual(rim.room_query("tenerife", "chromium-webgl2", ""),
                         "together=1&room=tenerife&name=Ada%20Rider&gpu=webgl2")
        q = rim.room_query("earth:42.5063/1.5218", "webkit", "")
        self.assertTrue(q.startswith("world=/worlds/earth/root.json%2342.5063,1.5218&free=1"), q)
        self.assertIn("gpu=webgl2&quality=low&memory=saver", q)

    def test_rooms_come_from_the_start_list(self):
        cfg = {"start": [{"query": "together=1"}, {"query": "route=hills"},
                         {"query": "together=1&room=bf-north-new"}, {"query": "together=1&room=tenerife"},
                         {"query": "together=1&room=tenerife"}]}
        self.assertEqual(rim.rooms_of_start_list(cfg), ["main", "bf-north-new", "tenerife"])
        self.assertEqual(rim.rooms_of_start_list({}), [])
        self.assertIn("tenerife", rim.FALLBACK_ROOMS)

    def test_each_run_rides_under_its_own_name(self):
        self.assertIn("name=Ada%20Rider%20417", rim.room_query("tenerife", "chromium-webgpu", "", rim.rider_name(417)))

    def test_blank(self):
        self.assertTrue(rim.is_blank({"mode_share": 0.995, "std": 14.2}))
        self.assertTrue(rim.is_blank({"mode_share": 0.5, "std": 3.0}))
        self.assertFalse(rim.is_blank({"mode_share": 0.45, "std": 52.2}))

    def test_no_webtransport_words_match_the_apps_log(self):
        line = "game server: connection lost: cannot connect: Can't find variable: WebTransport - reconnecting"
        self.assertTrue(any(w in line for w in rim.NO_WEBTRANSPORT))


if __name__ == "__main__":
    unittest.main()
