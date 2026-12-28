"""Read-only live monitoring and recording contracts, with real loopback sockets."""

from argparse import Namespace
import base64
from contextlib import ExitStack
from http.client import HTTPConnection, HTTPSConnection
import io
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import ssl
import subprocess
import sys
import tempfile
import time
import unittest
import zipfile
import zlib

from ocw_monitor import BOUNDARY, Feed, Monitor, access
from ocw_report import atomic


class Monitoring(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.stack = ExitStack()
        self.addCleanup(self.stack.close)
        self.root = Path(tmp.name)
        self.desktop = self.root / "desktop"
        (self.desktop / "frames").mkdir(parents=True)
        self.args = Namespace(port=0, bind="127.0.0.1", logs=False, open_lan=False,
                              cert=None, key=None, token_file=None)
        self.meta = dict(schema=1, roles=["desktop"], start_us=1000000, video_fps=20, video_size=960)
        self.manifest()
        self.event(0, "start", pid=42)
        (self.desktop / "app.log").write_text("1000000 Text from the private log\n")
        (self.root / "report.html").write_text("untrusted html")

    def manifest(self):
        atomic(self.root / "manifest.json", json.dumps(self.meta))

    def event(self, ms, kind, **data):
        with (self.desktop / "events.jsonl").open("a") as out:
            print(json.dumps(dict(at_us=1000000 + ms * 1000, kind=kind, data=data)), file=out)

    def image(self, i, jpg=None):
        jpg = jpg or b"\xff\xd8" + str(i).encode("ascii") + b"\xff\xd9"
        name = f"frames/{i*50000}-{i}.jpg"
        (self.desktop / name).write_bytes(jpg)
        self.event(i * 50, "image", file=name, frame=i, latency_us=2500, bytes=len(jpg), encode_write_us=470)
        return jpg

    def finish(self):
        self.event(500, "end", reason="detached", dropped=0)
        self.meta.update(end_us=1550000)
        self.manifest()

    def start(self):
        self.service = self.stack.enter_context(Monitor(self.args))
        self.service.start(self.root)
        self.port = self.service.server_address[1]

    def request(self, path, *, headers=None, method="GET", tls=None):
        if tls:
            c = HTTPSConnection("127.0.0.1", self.port, context=tls, timeout=5)
        else:
            c = HTTPConnection("127.0.0.1", self.port, timeout=5)
        self.stack.callback(c.close)
        c.request(method, path, headers=headers or {})
        return self.stack.enter_context(c.getresponse())

    def test_follow_and_finish(self):
        self.start()
        self.assertEqual(self.request("/replay.zip").status, 409)
        events = self.request("/events")
        self.assertEqual(events.headers.get_content_type(), "text/event-stream")

        def update():
            self.assertTrue((line := events.readline()).startswith(b"data: "))
            self.assertEqual(events.readline(), b"\n")
            return json.loads(line[6:])

        first = update()
        self.assertTrue(first["remote"] and first["live"])
        self.assertEqual(first["logs"], [])
        video = self.request("/video.mjpg")
        self.assertEqual(video.headers.get_content_type(), "multipart/x-mixed-replace")
        for i in [1, 2]:
            jpg = self.image(i)
            self.assertEqual(video.readline(), b"--" + BOUNDARY + b"\r\n")
            self.assertEqual(video.readline(), b"Content-Type: image/jpeg\r\n")
            self.assertEqual(video.readline(), f"Content-Length: {len(jpg)}\r\n".encode())
            self.assertEqual(video.readline(), f"X-OCW-Time-Ms: {50*i}\r\n".encode())
            self.assertEqual(video.readline(), f"X-OCW-Frame: {i}\r\n".encode())
            self.assertEqual(video.readline(), b"\r\n")
            self.assertEqual(video.read(len(jpg) + 2), jpg + b"\r\n")
        self.finish()
        self.assertEqual(video.read(), b"--" + BOUNDARY + b"--\r\n")
        while (final := update())["live"]:
            pass
        self.assertEqual(events.read(), b"")
        self.assertFalse(final["summary"]["incomplete"])
        self.assertEqual(final["summary"]["video_bytes"], 2 * len(jpg))
        self.assertEqual(final["summary"]["metrics"]["desktop.encode_ms"]["max"], .47)
        self.assertEqual(final["rows"][0][1]["desktop"]["video_frames"], 2)
        self.assertEqual(len(final["images"]), 2)
        self.assertEqual(self.request("/desktop/" + final["images"][1][1]).read(), jpg)
        self.assertEqual(json.loads(self.request("/snapshot.json").read()), final)
        self.assertEqual((self.root / "report.html").read_text(), "untrusted html")
        self.assertFalse((self.root / "summary.json").exists())

    def test_slow_consumer_skips_frames_without_dropping_recorded_ones(self):
        self.image(1)
        feed = Feed(self.root, False)
        fast, slow = feed.updates(True), feed.updates(True)
        self.assertIs(next(fast), next(slow))
        for i in range(2, 15):
            self.image(i)
            feed.poll()
            current = next(fast)
        self.assertIs(next(slow), current)
        self.assertIn(b"X-OCW-Frame: 14\r\n", current)
        self.assertLessEqual(len(feed.report.payload(True)["images"]), 3)
        self.assertEqual(len(feed.report.payload()["images"]), 14)
        feed.stop()
        self.assertIsNone(next(fast, None))

    def test_browser_can_read_compressed_events_before_the_recording_finishes(self):
        self.start()
        stream = self.request("/events", headers={"Accept-Encoding": "deflate, gzip"})
        self.assertEqual(stream.getheader("Content-Encoding"), "gzip")
        decoder = zlib.decompressobj(16 + zlib.MAX_WBITS)
        first = b""
        while b"\n\n" not in first:
            chunk = stream.read1(8192)
            self.assertTrue(chunk)
            first += decoder.decompress(chunk)
        self.assertTrue(json.loads(first.splitlines()[0][6:])["live"])
        self.finish()
        final = decoder.decompress(stream.read()) + decoder.flush()
        self.assertTrue(decoder.eof)
        self.assertFalse(json.loads(final.splitlines()[-2][6:])["live"])
        for path, coding in [("/events", "gzip;q=0"), ("/video.mjpg", "gzip")]:
            response = self.request(path, headers={"Accept-Encoding": coding})
            self.assertIsNone(response.getheader("Content-Encoding"))

    def test_saved_session_uses_trusted_template_and_indexed_frames_only(self):
        self.image(1)
        self.image(2)
        self.finish()
        self.start()
        report = self.request("/")
        self.assertEqual(report.headers.get("Cache-Control"), "no-store")
        self.assertIn("frame-ancestors 'none'", report.headers["Content-Security-Policy"])
        self.assertIn(b'"remote":true', report.read())
        text = self.request("/report.html").read()
        self.assertNotIn(b"untrusted html", text)
        self.assertNotIn(b"private log", text)
        self.assertNotIn(b"private log", self.request("/events").read())
        self.assertEqual(self.request("/video.mjpg").read().count(b"Content-Type: image/jpeg"), 2)
        (self.desktop / "frames/123-9.jpg").write_bytes(b"\xff\xd8private\xff\xd9")
        for path in ("/desktop/frames/123-9.jpg", "/desktop/events.jsonl", "/desktop/app.log", "/manifest.json",
                     "/desktop/../manifest.json", "/desktop/frames/%2e%2e/app.log", "/?token=bogus", "/logs"):
            self.assertEqual(self.request(path).status, 404, path)
        self.assertEqual(self.request("/", headers={"Host": "example.org"}).status, 403)
        self.assertEqual(self.request("/", method="POST").status, 501)
        for path in ("/", "/video.mjpg", "/events", "/snapshot.json", "/desktop/frames/50000-1.jpg"):
            head = self.request(path, method="HEAD")
            self.assertEqual((head.status, head.read()), (200, b""))

    def test_download_contains_only_the_shared_view_and_indexed_frames(self):
        frame = self.image(1)
        self.finish()
        (self.desktop / "frames/123-9.jpg").write_bytes(b"\xff\xd8private\xff\xd9")
        self.start()
        response = self.request("/replay.zip")
        self.assertEqual(response.headers.get_content_type(), "application/zip")
        with zipfile.ZipFile(io.BytesIO(response.read())) as archive:
            path = "desktop/frames/50000-1.jpg"
            self.assertEqual(set(archive.namelist()), {"report.html", "timeline.json", path})
            self.assertEqual(archive.read(path), frame)
            page = archive.read("report.html")
            self.assertNotIn(b"untrusted html", page)
            self.assertNotIn(b"private log", page)
            data = archive.read("timeline.json")
            self.assertIn(data, page)
            self.assertFalse(json.loads(data)["live"])
            self.assertNotIn("remote", json.loads(data))
            self.assertEqual(json.loads(data)["images"][0][2], 1)

    def test_mobile_dashboard_and_download_in_chromium(self):
        from web_browser import MUTE_FLAGS, find, mute_browser
        try:
            from playwright.sync_api import sync_playwright
            chrome = shutil.which(find(warn=False))
            if not chrome:
                raise ImportError("No Chromium")
        except ImportError:
            if os.environ.get("OCW_NEED_PLAYWRIGHT") == "1":
                raise
            self.skipTest("Needs Playwright and Chromium")
        self.start()
        errors, visits = [], []
        with sync_playwright() as pw:
            browser = mute_browser(pw.chromium.launch(executable_path=chrome, args=MUTE_FLAGS))
            tab = browser.new_page(viewport={"width": 390, "height": 844})
            tab.set_default_timeout(12000)
            tab.on("pageerror", lambda e: errors.append(str(e)))
            tab.on("request", lambda r: visits.append(r.url))
            url = f"http://127.0.0.1:{self.port}/"
            tab.goto(url, wait_until="domcontentloaded")
            jpg = base64.b64decode(tab.evaluate("""() => {
                const c = document.createElement('canvas');
                c.width = 32; c.height = 18;
                return c.toDataURL('image/jpeg').split(',')[1];
            }"""))
            self.event(10, "frame", dt_ms=18, previous_stage_ms={"draw submission (with pipeline compiles)": 12},
                       shadow_filter="Balanced", shadow_map_px=2048, light_directions=148)
            self.image(1, jpg)
            tab.wait_for_function("() => $('image').getAttribute('src') === 'video.mjpg'")
            # A single frame should be visible before the next arrives.
            tab.wait_for_function("() => live && $('image').getAttribute('src')?.startsWith('desktop/')"
                                  " && $('image').naturalWidth === 32")
            self.image(2, jpg)
            tab.wait_for_function("() => $('image').getAttribute('src') === 'video.mjpg'")
            tab.locator("#filter").fill("keep me")
            tab.locator("#group").select_option("Frame stages")
            tab.locator("#follow").click()
            tab.wait_for_function("() => $('image').getAttribute('src').startsWith('desktop/')")
            self.image(7, jpg)
            tab.wait_for_function("() => newest.summary.elapsed_ms >= 350 && cursor < 350")
            tab.locator("#follow").click()
            tab.wait_for_function("() => cursor >= 350")
            self.finish()
            tab.wait_for_function("() => !live && !$('download').hidden")
            self.assertEqual(tab.locator("#filter").input_value(), "keep me")
            self.assertEqual(tab.locator("#group").input_value(), "Frame stages")
            tab.locator("#group").select_option("Lighting")
            self.assertIn("Shadow setting Balanced", tab.locator("#second").inner_text())
            lighting = tab.locator("#metrics").inner_text()
            self.assertIn("Directions evaluated", lighting)
            self.assertIn("2,048", lighting)
            self.assertIn("148", lighting)
            self.assertTrue(tab.evaluate("() => document.documentElement.scrollWidth <= innerWidth"))
            self.assertEqual(visits.count(url), 1)
            with tab.expect_download() as download:
                tab.locator("#download").click()
            with zipfile.ZipFile(download.value.path()) as archive:
                archive.extractall(self.root / "offline")
            visits.clear()
            base = (self.root / "offline").as_uri() + "/"
            tab.goto(base + "report.html#t=0.1")
            tab.wait_for_function("() => !remote && cursor === 100 && $('image').naturalWidth === 32")
            tab.locator("#group").select_option("Lighting")
            self.assertIn("Shadow setting Balanced", tab.locator("#second").inner_text())
            self.assertEqual(tab.locator("#metrics").inner_text(), lighting)
            self.assertTrue(all(u.startswith(base) for u in visits))
            self.assertEqual(errors, [])
            browser.close()

    @unittest.skipUnless(os.name == "posix", "POSIX symlinks")
    def test_linked_or_invalid_jpegs_never_served(self):
        self.image(1)
        self.finish()
        self.start()
        p = self.desktop / "frames/50000-1.jpg"
        url = "/desktop/frames/" + p.name
        self.assertEqual(self.request(url).status, 200)
        p.write_bytes(b"not an image")
        self.assertEqual(self.request(url).status, 404)
        other = self.root / "other.jpg"
        other.write_bytes(b"\xff\xd8other\xff\xd9")
        p.unlink()
        p.symlink_to(other)
        self.assertEqual(self.request(url).status, 404)
        self.assertNotIn(b"other", self.request("/video.mjpg").read())

    def test_stalled_tail_has_partial_replay(self):
        feed = Feed(self.root, False)
        feed.last = time.monotonic() - 13
        feed.poll()
        self.assertFalse(feed.live)
        self.assertTrue(json.loads(feed.data)["summary"]["incomplete"])

    def test_schedule_marks_and_world_transfers_are_distinct(self):
        self.event(10, "frame", dt_ms=44.0, previous_stage_ms={"render extract": 22.0},
                   gpu_pass_ms={"scene": 16.0}, stream_jobs=3, stream_job_ms={"tile": 4.0},
                   stream_ms=4.0, stream_over_budget=True)
        self.event(30, "world_http", status=206, range=True, elapsed_us=7000, headers_us=3500, bytes=1024, ok=True)
        self.event(31, "world_http", range=False, elapsed_us=8000, headers_us=None, bytes=None, ok=False)
        self.event(40, "world_update", elapsed_us=21000, receive_us=700, plan_us=2300,
                   publish_us=16000, published=True)
        self.event(50, "world_stream", resident_bytes=3 << 20, tiles_loaded=4, frames_missing_tile=0,
                   roads={"blocks": 4, "road_bytes": 4 << 20},
                   transfer={"tile_bytes": 1 << 19, "cache_bytes": 2 << 20, "requests": 1})
        self.finish()
        payload = json.loads(Feed(self.root, False).data)
        desktop = payload["rows"][0][1]["desktop"]
        for key, value in (("stage_render extract_ms", 22), ("gpu_scene_ms", 16),
                           ("stream_jobs", 3), ("job_tile_ms", 4), ("stream_over_budget", 1),
                           ("tiles_loaded", 4), ("frames_missing_tile", 0), ("tile_mib", 3),
                           ("world_tile_mib", .5), ("world_cache_mib", 2), ("world_requests", 1),
                           ("http_reads", 2), ("http_ranges", 1), ("http_errors", 1), ("http_kib", 1),
                           ("http_ms", 8), ("http_headers_ms", 3.5), ("http_body_ms", 3.5),
                           ("world_blocks", 4), ("world_road_mib", 4), ("world_update_ms", 21),
                           ("world_receive_ms", .7), ("world_plan_ms", 2.3),
                           ("world_publish_ms", 16), ("world_published", 1)):
            self.assertEqual(desktop[key], value)
        self.assertNotIn("world_prefetch_mib", desktop)

    def test_focus_tiles_are_independent_of_the_parked_rider(self):
        update = dict(elapsed_us=10, receive_us=2, plan_us=3, publish_us=4, published=False)
        self.event(10, "world_update", **update)  # Previous recording format.
        self.event(20, "world_update", camera_focus=True, focus_tile_drawn=True, **update)
        self.event(30, "world_update", camera_focus=True, focus_tile_drawn=None, **update)
        self.event(40, "world_update", camera_focus=False, focus_tile_drawn=False, **update)
        self.event(50, "world_stream", resident_bytes=0, frames_missing_tile=35)
        self.finish()
        row = json.loads(Feed(self.root, False).data)["rows"][0][1]["desktop"]
        self.assertEqual(row["frames_missing_tile"], 35)
        self.assertEqual(row["world_camera_frames"], 2)
        self.assertEqual(row["world_focus_checks"], 2)
        self.assertEqual(row["world_focus_misses"], 1)

    def test_server_parts_are_nested_in_the_main_room(self):
        self.meta["roles"].append("server")
        server = self.root / "server"
        server.mkdir()
        tick = dict(work_us=6300, total_us=7300, before_sim_us=300, main_sim_us=5500,
                    feed_tiles_us=3400, session_step_us=2000, rooms=2, riders=3,
                    late_us=0, budget_us=20000)
        change = dict(elapsed_us=3150, active=9, resident=25, loaded=5, dropped=3, late=1,
                      failed=0, phase_us={"decode tiles": 450, "street lamps": 2300})
        events = [dict(kind=kind, at_us=1001000, data=data) for kind, data in
                  [("start", {"pid": 43}), ("tile_change", change), ("tick", tick),
                   ("end", {"reason": "detached"})]]
        (server / "events.jsonl").write_text("".join(json.dumps(e) + "\n" for e in events))
        self.finish()
        row = json.loads(Feed(self.root, False).data)["rows"][0][1]["server"]
        self.assertEqual(row["total_ms"], 7.3)
        self.assertEqual(row["main_sim_ms"], 5.5)
        self.assertEqual(row["feed_tiles_ms"], 3.4)
        self.assertEqual(row["session_step_ms"], 2)
        self.assertEqual(row["tile_change_ms"], 3.15)
        self.assertEqual(row["tile_change_late"], 1)
        self.assertEqual(row["tile_phase_street lamps_ms"], 2.3)

    def test_logs_require_opt_in_and_no_video_without_request(self):
        del self.meta["video_fps"], self.meta["video_size"]
        self.args.logs = True
        self.finish()
        self.start()
        self.assertIn(b"private log", self.request("/snapshot.json").read())
        self.assertEqual(self.request("/video.mjpg").status, 404)

    def test_remote_requires_auth_and_tls_or_explicit_private_demo(self):
        for address in ("192.168.9.4", "0.0.0.0", "203.0.113.4", "::", "fd01::4"):
            self.args.bind = address
            with self.assertRaisesRegex(ValueError, "Remote"):
                access(self.args)
        self.args.open_lan = True
        for address in ("127.0.0.1", "0.0.0.0", "203.0.113.4", "::", "169.254.5.1"):
            self.args.bind = address
            with self.assertRaisesRegex(ValueError, "--open-lan"):
                access(self.args)
        for address in ("192.168.9.4", "fd01::4", "10.0.0.1", "172.20.1.1"):
            self.args.bind = address
            self.assertEqual(str(access(self.args)[0]), address)

    def test_password_file(self):
        token = self.root / "viewer"
        self.args.token_file = token
        token.write_text("too short")
        token.chmod(0o600)
        with self.assertRaisesRegex(ValueError, "16 printable"):
            access(self.args)
        if os.name == "posix":
            token.chmod(0o644)
            with self.assertRaisesRegex(ValueError, "private"):
                access(self.args)

    @unittest.skipUnless(shutil.which("openssl"), "requires openssl for temporary TLS fixtures")
    def test_https_password_protects_every_route(self):
        secret = secrets.token_hex(16)
        token = self.root / "viewer"
        token.write_text(secret + "\n")
        token.chmod(0o600)
        self.args.token_file = token
        self.args.cert, self.args.key = self.root / "cert.pem", self.root / "key.pem"
        subprocess.run(["openssl", "req", "-x509", "-nodes", "-newkey", "rsa:2048", "-days", "1",
                        "-subj", "/CN=localhost", "-addext", "subjectAltName=IP:127.0.0.1",
                        "-keyout", self.args.key, "-out", self.args.cert], check=True, stderr=subprocess.PIPE)
        context = ssl.create_default_context(cafile=str(self.args.cert))
        self.image(1)
        self.finish()
        self.start()
        basic = "Basic " + base64.b64encode(("ocw:" + secret).encode()).decode()
        for path in ("/", "/video.mjpg", "/snapshot.json", "/events", "/replay.zip", "/desktop/frames/50000-1.jpg"):
            denied = self.request(path, tls=context)
            self.assertEqual(denied.status, 401)
            self.assertIn("Basic", denied.headers["WWW-Authenticate"])
            ok = self.request(path, headers={"Authorization": basic}, tls=context)
            self.assertEqual(ok.status, 200)
            self.assertNotIn(secret.encode(), ok.read())
        self.assertEqual(self.request("/", headers={"Authorization": basic+"!"}, tls=context).status, 401)

    @unittest.skipUnless(os.name == "posix", "interrupts the recorder")
    def test_a_crashed_app_leaves_its_replay_at_the_same_address(self):
        root = self.root / "traces"
        root.mkdir(mode=0o700)
        endpoint = root / "desktop-42-13.json"
        endpoint.write_text(json.dumps(dict(schema=1, role="desktop", pid=42, started_us=13,
                                            max_video_fps=0)))
        endpoint.chmod(0o600)
        out = (self.root / "monitor.log").open("w+")
        self.stack.callback(out.close)
        tool = subprocess.Popen([sys.executable, "-u", Path(__file__).with_name("ocw_profile.py"),
                                 "monitor", root, "--port", "0"], stdout=out, stderr=out)
        self.stack.callback(tool.wait)
        self.stack.callback(tool.kill)

        def until(read):
            deadline = time.monotonic() + 30
            while not (found := read()):
                self.assertLess(time.monotonic(), deadline, Path(out.name).read_text())
                self.assertIsNone(tool.poll(), Path(out.name).read_text())
                time.sleep(.05)
            return found

        lease = until(lambda: next(root.glob("*.attach"), None))
        request = until(lambda: lease.read_bytes().endswith(b"}") and json.loads(lease.read_bytes()))
        desktop = root / request["session"] / "desktop"
        desktop.mkdir()
        at = time.time_ns() // 1000
        (desktop / "events.jsonl").write_text("".join(
            json.dumps(dict(at_us=at, kind=kind, data=data)) + "\n"
            for kind, data in (("start", {"pid": 42}), ("frame", {"dt_ms": 17}))))
        self.port = int(until(lambda: re.search(r"Monitor at http://127\.0\.0\.1:(\d+)/",
                                                Path(out.name).read_text()))[1])
        until(lambda: "Attached to" in Path(out.name).read_text())
        # The app is gone: no end event, no heartbeat any more.
        os.utime(endpoint, (time.time() - 60,) * 2)

        def replay():
            data = json.loads(self.request("/snapshot.json").read())
            return None if data["live"] else data

        until(lambda: "Lost an app" in Path(out.name).read_text())
        data = until(replay)
        self.assertTrue(data["summary"]["incomplete"])
        self.assertTrue(data["rows"])
        self.assertEqual(self.request("/replay.zip").status, 200)
        tool.send_signal(signal.SIGINT)
        self.assertEqual(tool.wait(timeout=20), 1)

    def test_bad_options(self):
        command = [sys.executable, Path(__file__).with_name("ocw_profile.py"), "monitor", self.root]
        for options in (["--frame-ms", "500", "--video-fps", "12"], ["--video-size", "640"],
                        ["--video-fps", "31"], ["--video-fps", "2", "--video-size", "100"]):
            result = subprocess.run([*command, *options], capture_output=True)
            self.assertEqual(result.returncode, 2)
        self.assertFalse(list(self.root.glob("*.attach")))


if __name__ == "__main__":
    unittest.main()
