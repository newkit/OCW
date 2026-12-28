"""Recording and offline playback contracts. Run with python3 scripts/test_ocw_profile.py."""

from argparse import Namespace
import json
import os
from pathlib import Path
import struct
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

from ocw_gpu import Counters, descriptors
from ocw_process import LogTail, Process, desktop_log
from ocw_profile import Lease, discover, private, record, select
from ocw_report import Report, combine, pacing
from ocw_stacks import read_profile, reports, summarize, symbols


class CpuSamples(unittest.TestCase):
    # Three samples in a recursive helper and one in a driver it called.
    # The binary's first executable segment begins at file offset 0x3000.
    sample = (struct.pack("<5Q", 0, 3, 0, 2500, 0)
              + struct.pack("<5Q", 3, 3, 0x402a, 0x402b, 0x4010)
              + struct.pack("<4Q", 1, 2, 0x8010, 0x4020)
              + struct.pack("<3Q", 0, 1, 0)
              + b"4000-5000 r-xp 00003000 00:01 1 /private/test/ocw-desktop\n"
              + b"8000-9000 r-xp 00000000 00:02 2 /sys/lib/driver.so\n")

    @patch("ocw_stacks.subprocess.check_output")
    def test_pie_file_offsets_recursive_calls_and_maps(self, tool):
        tool.side_effect = [
            "  LOAD 0x3000 0x103000 0x103000 0xfff 0xfff R E 0x1000\n",
            "00103010 0010 t run\n00103020 0010 T <Grid>::show\n"]
        with tempfile.TemporaryDirectory() as root:
            profile = Path(root) / "run.prof"
            profile.write_bytes(self.sample)
            binary = Path(root) / "ocw-desktop"
            result, = reports(binary, [profile], ["::show", "::show", "run"], 5)
        for call in tool.call_args_list:
            self.assertEqual(call.args[0][-1], str(binary.absolute()))
        self.assertEqual(result["samples"], 4)
        self.assertEqual(result["leaf"][0], {"name": "<Grid>::show", "samples": 3, "percent": 75})
        self.assertEqual(result["leaf"][1]["name"], "[driver.so]")
        self.assertEqual(result["matches"]["::show"], {"samples": 4, "percent": 100})
        self.assertEqual(result["matches"]["run"]["samples"], 3)
        self.assertEqual(result["inclusive"][0]["samples"], 4)
        self.assertNotIn("/private", json.dumps(result))

    def test_short_profile_empty_data_and_wrong_target(self):
        for data in (b"", b"bad" * 20, self.sample[:40], self.sample[:59],
                     self.sample[:40] + struct.pack("<3Q", 0, 1, 0),
                     self.sample[:40] + struct.pack("<QQ", 1, 2**62)):
            with self.assertRaises(ValueError):
                read_profile(data)
        with self.assertRaisesRegex(ValueError, "No executable mapping"):
            summarize(self.sample, "ocw-server", None, [], 5)
        with self.assertRaisesRegex(ValueError, "top"):
            reports(Path("ocw-desktop"), [], [], 0)

    @patch("ocw_stacks.subprocess.check_output", return_value="")
    def test_stripped_binary(self, _tool):
        with self.assertRaisesRegex(ValueError, "unstripped"):
            symbols(Path("ocw-server"))


class GraphicsCounters(unittest.TestCase):
    def test_driver_clients_duplicates_and_memory_alias(self):
        def info(busy, client=1):
            return (f"drm-driver: amdgpu\ndrm-client-id: {client}\ndrm-pdev: 0000:01:00.0\n"
                    f"drm-engine-gfx: {busy} ns\ndrm-memory-vram: 2 MiB\ndrm-resident-vram: 2048 KiB\n"
                    "drm-resident-gtt: 1024\ndrm-resident-unknown: 42 wrong_unit\n")

        c = Counters()
        a = c.sample([info(1), info(1), info(11, 2)], 100)
        self.assertEqual(a["busy_pct"], {})
        self.assertEqual(a["resident_bytes"], {"amdgpu 1 vram": 4 << 20, "amdgpu 1 gtt": 2048})
        b = c.sample([info(61), info(61), info(31, 2)], 200)
        self.assertEqual(b["busy_pct"], {"amdgpu 1 gfx": 80})
        self.assertNotIn("0000:01", str(b))
        # A jump backwards is a gap. Resume from the last good observation.
        self.assertFalse(c.sample([info(11)], 300)["busy_pct"])
        self.assertEqual(c.sample([info(81)], 400)["busy_pct"]["amdgpu 1 gfx"], 10)
        self.assertFalse(c.sample([], 500)["busy_pct"])
        self.assertFalse(c.sample([info(1)], 600)["busy_pct"])

    def test_engine_capacity_cycles_and_unavailable_data(self):
        def info(n, total):
            return ("drm-driver: xe\ndrm-client-id: 7\ndrm-engine-capacity-copy: 2\n"
                    f"drm-cycles-copy: {n}\ndrm-total-cycles-copy: {total}\n"
                    "drm-cycles-no-total: 50\ndrm-engine-invalid: 33 ms\n")

        c = Counters()
        c.sample([info(100, 1000)], 2)
        a = c.sample([info(115, 1030), "drm-engine-gfx: 10 ns"], 500)
        self.assertEqual(a, {"busy_pct": {"xe 1 copy": 25}, "resident_bytes": {}})
        self.assertFalse(c.sample(["drm-driver: x\ndrm-engine-gfx: 23 ns"], 501)["busy_pct"])

    @unittest.skipUnless(os.name == "posix", "POSIX symlinks")
    def test_only_graphics_descriptors_are_sampled(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)
            (p / "fd").mkdir()
            (p / "fdinfo").mkdir()
            for fd, name in enumerate(["/dev/dri/renderD129", "/dev/dri/card0", "/tmp/file", "/dev/dri/card1"]):
                (p / "fd" / str(fd)).symlink_to(name)
                if fd != 3:
                    (p / "fdinfo" / str(fd)).write_text(str(fd))
            self.assertEqual(sorted(descriptors(p)), ["0", "1"])


class Recording(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.args = Namespace(root=self.root, desktop=None, server=None, frame_ms=0, logs=False,
                              limit_mib=1, desktop_log=[], server_log=[], duration=.15)

    def descriptor(self, role="desktop", pid=42, started=13):
        path = self.root / f"{role}-{pid}-{started}.json"
        path.write_text(json.dumps(dict(schema=1, pid=pid, role=role, started_us=started)))
        return path

    def test_expired_endpoint_and_multiple_apps(self):
        old = self.descriptor(pid=1)
        os.utime(old, (10, 10))
        self.assertFalse(list(discover(self.root)))
        self.descriptor()
        self.descriptor(pid=43)
        self.descriptor(role="server", pid=2)
        with self.assertRaisesRegex(ValueError, "Multiple desktop"):
            select(self.args)
        self.args.desktop = 43
        self.assertEqual(list(select(self.args)), ["desktop"])
        self.args.server_log = [self.root / "game.log"]
        with self.assertRaisesRegex(ValueError, "requires"):
            select(self.args)

    def test_exclusive_lease_and_recovery(self):
        path = self.descriptor()
        lease = Lease(path, "a"*24, 13, self.args)
        self.assertTrue(lease.renew())
        with self.assertRaisesRegex(ValueError, "already has"):
            Lease(path, "b"*24, 13, self.args)
        os.utime(lease.path, (10, 10))
        new = Lease(path, "c"*24, 13, self.args)
        lease.close()
        self.assertTrue(new.renew())
        new.close()
        self.assertFalse(lease.path.exists())

    def test_video_lease_requires_capable_desktop_and_never_asks_server(self):
        self.args.video_fps, self.args.video_size = 12, 640
        server = self.descriptor(role="server", pid=17)
        with self.assertRaisesRegex(ValueError, "Video requires"):
            select(self.args)
        desktop = self.descriptor()
        with self.assertRaisesRegex(ValueError, "Update ocw-desktop"):
            select(self.args)
        desktop.write_text(json.dumps({**json.loads(desktop.read_text()), "max_video_fps": 30}))
        self.assertEqual(set(select(self.args)), {"desktop", "server"})
        for path in (desktop, server):
            lease = Lease(path, "a"*24, 13, self.args)
            settings = json.loads(lease.path.read_text())
            lease.close()
            self.assertEqual(settings.get("video_fps"), 12 if path == desktop else None)
            self.assertEqual(settings.get("video_size"), 640 if path == desktop else None)

    def test_bad_lease_is_not_renewed_or_removed(self):
        path = self.descriptor()
        lease = Lease(path, "a"*24, 13, self.args)
        lease.path.write_text("{")
        self.assertFalse(lease.renew())
        lease.close()
        self.assertTrue(lease.path.exists())

    @unittest.skipUnless(os.name == "posix", "Unix directory modes")
    def test_refuse_shared_directory(self):
        path = self.root / "shared"
        path.mkdir()
        path.chmod(0o755)
        with self.assertRaisesRegex(ValueError, "private"):
            private(path)

    @unittest.skipUnless(Path("/proc/self/stat").is_file(), "Linux process counters")
    def test_other_program_is_not_an_ocw_process(self):
        with self.assertRaises(ValueError):
            Process("server", os.getpid())

    @unittest.skipUnless(Path("/proc/self/fd").is_dir(), "Linux file descriptors")
    def test_follow_only_the_desktop_log_open_for_writing(self):
        first = self.root / "ocw-desktop-20261227-000000.log"
        second = self.root / "ocw-desktop-20261227-000000_0002.log"
        out = self.root / "desktop-0.log"

        def active():
            return desktop_log(Path("/proc/self/fd").iterdir())

        first.write_text("before\n")
        with first.open(), (self.root / "other.log").open("w"):
            self.assertIsNone(active())
        with first.open("a") as log:
            self.assertEqual(active(), first)
            tail = LogTail(first, out, 2048, next_log=active)
            self.addCleanup(tail.close)
            tail.poll()
            log.write("last\n")
        with second.open("w") as log:
            log.write("new\n")
            log.flush()
            self.assertEqual(active(), second)
            tail.poll(final=True)
        self.assertIsNone(active())
        self.assertEqual([s.split(" ", 1)[1] for s in out.read_text().splitlines()],
                         ["before", "last", "new"])

    def test_power_actions_follow_the_rider_in_flight(self):
        report = Report(self.session("desktop"))
        press = dict(control="throttle", up=True, down=False, map_us=8)
        report.accept("desktop", 1, "action", press)
        report.accept("desktop", 2, "action", dict(press, flight=True))
        lines = [entry["line"] for entry in report.inspect(2)["logs"]]
        self.assertEqual(lines, ["throttle increase", "throttle increase (rider in flight)"])

    def test_tail_rotation_and_redaction(self):
        source, out = self.root / "source", self.root / "out"
        source.write_text("first\nauthorization: sample-value\n")
        tail = LogTail(source, out, 2048)
        self.addCleanup(tail.close)
        tail.poll()
        source.rename(self.root / "old")
        source.write_text("second\n")
        tail.poll()
        text = out.read_text()
        self.assertNotIn("sample-value", text)
        self.assertIn("first", text)
        self.assertIn("second", text)

    def test_partial_log_lines_are_filtered_as_a_unit(self):
        source, out = self.root / "source", self.root / "out"
        source.write_text("autho")
        tail = LogTail(source, out, 2048)
        self.addCleanup(tail.close)
        tail.poll()
        self.assertEqual(out.read_text(), "")
        with source.open("a") as f:
            f.write("rization: sample-value\nfinal line")
        tail.poll(final=True)
        self.assertNotIn("sample-value", out.read_text())
        self.assertIn("final line", out.read_text())

    def test_blank_imported_line_does_not_mark_a_recording_as_damaged(self):
        folder = self.session("server")
        source = self.root / "source"
        source.write_text("first\n\nthird\n")
        tail = LogTail(source, folder / "server-0.log", 2048)
        self.addCleanup(tail.close)
        tail.poll()
        self.emit(folder / "server", 1, "end", {"reason": "exit"})
        report = Report(folder)
        report.poll()
        self.assertEqual(report.counts["server"]["logs"], 3)
        self.assertFalse(report.summary()["incomplete"])

    def test_joint_attach_to_live_producers(self):
        def simulate(role, path):
            until = time.monotonic() + 8
            while not path.exists() and time.monotonic() < until:
                time.sleep(.02)
            request = json.loads(path.read_bytes())
            folder = self.root / request["session"] / role
            folder.mkdir()
            self.emit(folder, 0, "start", {})
            while path.exists() and time.monotonic() < until:
                time.sleep(.02)
            self.emit(folder, 1, "end", {"reason": "detached"})

        tasks = [threading.Thread(target=simulate, args=(role, self.descriptor(role).with_suffix(".attach")))
                 for role in ("desktop", "server")]
        for task in tasks:
            task.start()
        record(self.args)
        for task in tasks:
            task.join()
        self.assertEqual(list(self.root.glob("*.attach")), [])
        summary, = self.root.glob("*/summary.json")
        data = json.loads(summary.read_bytes())
        self.assertEqual(data["ends"], dict(desktop="detached", server="detached"))
        self.assertFalse(data["incomplete"])

    def session(self, role, start=0):
        folder = self.root / role
        (folder / role).mkdir(parents=True)
        (folder / "manifest.json").write_text(json.dumps(dict(schema=1, roles=[role], start_us=start)))
        self.emit(folder / role, start, "start", {})
        return folder

    @staticmethod
    def emit(directory, at_us, kind, data):
        with (directory / "events.jsonl").open("a") as out:
            print(json.dumps(dict(at_us=at_us, kind=kind, data=data)), file=out)

    def test_light_steps_are_counted_once_and_uploads_sum_within_each_second(self):
        report = Report(self.session("desktop"))
        report.accept("desktop", 20, "frame", dict(main_ms=6, light_step_ms=9, light_show_ms=3,
                      light_blended=40, light_directions=100, light_changed=82,
                      shadow_map_px=2048, shadow_cascades=3, shadow_distance_m=180,
                      light_bytes=2048, shadow_filter="Gaussian", image_bytes=4096))
        report.accept("desktop", 50, "frame", dict(main_ms=3, light_step_ms=None,
                      light_bytes=1024, shadow_filter="Balanced"))
        report.accept("desktop", 1020, "frame", dict(light_bytes=0, shadow_filter="invalid"))
        report.accept("desktop", 1500, "frame", dict(dt_ms=10))  # Earlier recorder.
        metrics = report.summary()["metrics"]
        self.assertEqual(metrics["desktop.main_ms"]["max"], 6)
        self.assertEqual(metrics["desktop.light_step_ms"]["n"], 1)
        self.assertEqual(metrics["desktop.light_show_ms"]["mean"], 3)
        self.assertEqual(metrics["desktop.light_blended"]["mean"], 40)
        self.assertEqual(metrics["desktop.light_directions"]["mean"], 100)
        self.assertEqual(metrics["desktop.light_changed"]["mean"], 82)
        self.assertEqual(metrics["desktop.shadow_map_px"]["max"], 2048)
        self.assertEqual(metrics["desktop.shadow_cascades"]["max"], 3)
        self.assertEqual(metrics["desktop.shadow_distance_m"]["max"], 180)
        self.assertEqual(metrics["desktop.image_kib"]["max"], 4)
        self.assertEqual(metrics["desktop.light_kib"]["max"], 2)
        rows = report.payload()["rows"]
        self.assertEqual(rows[0][1]["desktop"]["light_upload_kib"], 3)
        self.assertEqual(rows[0][1]["desktop"]["shadow_filter"], "Balanced")
        self.assertEqual(rows[1][1]["desktop"]["light_upload_kib"], 0)
        self.assertNotIn("shadow_filter", rows[1][1]["desktop"])

    def test_pacing_pairs_by_frame_without_guessing_across_dropped_events(self):
        folder = self.session("desktop", start=1000000)

        def emit(t, kind, **data):
            self.emit(folder / "desktop", 1000000 + t, kind, data)

        emit(0, "frame", dt_ms=1000)
        emit(1000000, "world_update", frame=2, published=True, publish_us=11000,
             receive_us=0, plan_us=0, elapsed_us=11000,
             publication=dict(build_us=5000, queue_us=9000, worker_us=21000, ground_us=1000, details_us=2000,
                              swap_us=3000, tiles=22))
        emit(1000001, "frame", frame=2, dt_ms=30, main_ms=19, light_bytes=1024)
        emit(1010000, "frame", frame=3, dt_ms=10, main_ms=4, light_bytes=0)
        emit(2000000, "world_update", frame=4, published=True, publish_us=12000,
             receive_us=0, plan_us=0, elapsed_us=12000)
        emit(2000001, "frame", frame=5, dt_ms=40, main_ms=6, light_bytes=1024)
        emit(3000000, "frame", frame=6, dt_ms=500)
        emit(3100000, "end", reason="exit", dropped=1)
        result = pacing(folder, 1, 3)
        self.assertEqual(result["mean_fps"], 37.5)
        self.assertEqual(result["over_25_ms"], 2)
        self.assertEqual(result["over_30fps_budget"], 1)
        self.assertEqual(result["publications"], 2)
        self.assertEqual(result["matched_publications"], 1)
        self.assertEqual(result["over_25_ms_with_publication"], 1)
        self.assertEqual(result["dropped_in_recording"], 1)
        self.assertEqual(result["metrics"]["publish_interval_ms"]["p50"], 1000)
        self.assertEqual(result["metrics"]["published_main_ms"]["max"], 19)
        self.assertEqual(result["metrics"]["publish_details_ms"]["max"], 2)
        self.assertEqual(result["metrics"]["publish_worker_ms"]["max"], 21)
        self.assertEqual(result["metrics"]["publish_queue_ms"]["max"], 9)
        self.assertEqual(result["metrics"]["publish_ms"]["max"], 12)
        self.assertEqual(result["metrics"]["dt_ms"]["p99"], 40)
        report = Report(folder)
        report.poll()
        self.assertEqual(report.invalid, 0)
        self.assertEqual(report.summary()["metrics"]["desktop.world_view_tiles"]["max"], 22)
        self.assertEqual(report.summary()["metrics"]["desktop.world_swap_ms"]["mean"], 3)
        self.assertEqual(report.summary()["metrics"]["desktop.world_worker_ms"]["mean"], 21)

    def test_pacing_accepts_perf_log_by_column_name_and_rejects_empty_windows(self):
        path = self.root / "frames.json"
        path.write_text(json.dumps(dict(
            frame_columns=["dt_ms", "t_s", "index", "image_mb"],
            frames=[[100, 19, 40, 4], [10, 20, 41, 0.1], [30, 21, 42, 0.3], [300, 22, 43, 4]],
            gpu=dict(columns=["total", "frame", "shadow", "opaque"],
                     frames=[[6, 42, 1, 4], [20, 40, 5, 12]]))))
        result = pacing(path, 20, 22)
        self.assertEqual(result["mean_fps"], 50)
        self.assertEqual(result["metrics"]["gpu_span_ms"]["mean"], 6)
        self.assertEqual(result["metrics"]["gpu_shadow_ms"]["max_at_ms"], 21000)
        self.assertEqual(result["metrics"]["gpu_opaque_ms"]["mean"], 4)
        self.assertEqual(result["image_mib_per_s"], 10)
        self.assertIsNone(result["publications"])
        self.assertIsNone(result["light_mib_per_s"])
        for start, end in [(22, 22), (23, None), (0, float("nan")), (-1, 0)]:
            with self.assertRaises(ValueError):
                pacing(path, start, end)

    def test_partial_event_then_repair(self):
        folder = self.session("desktop")
        path = folder / "desktop/events.jsonl"
        report = Report(folder)
        line = json.dumps(dict(at_us=123000, kind="frame", data=dict(dt_ms=45, gpu_ms=None)))
        with path.open("a") as out:
            out.write(line[:-3])
        report.poll()
        self.assertEqual(report.summary()["invalid_lines"], 1)
        with path.open("a") as out:
            out.write(line[-3:] + "\n")
        report.poll()
        report.poll()
        self.assertEqual(report.summary()["invalid_lines"], 0)
        self.assertEqual(report.counts["desktop"]["frame"], 1)
        self.assertNotIn("desktop.gpu_ms", report.stats)
        self.assertEqual(report.summary()["metrics"]["desktop.frame_ms"]["max_at_ms"], 123)

    def test_report_recovers_bad_lines_and_escapes_text(self):
        folder = self.session("desktop")
        attack = "</script><script>window.untrusted=true</script>"
        (folder / "desktop/app.log").write_text("1000 " + attack + "\n")
        self.emit(folder / "desktop", 100, "image", {"file": "../escape"})
        self.emit(folder / "desktop", 200, "end", {"reason": []})
        self.emit(folder / "desktop", 10, "frame", {"dt_ms": 10})
        self.emit(folder / "desktop", 11000, "frame", {"dt_ms": 42})
        report = Report(folder)
        report.poll()
        report.save()
        self.assertEqual(report.invalid, 2)
        self.assertTrue(report.summary()["incomplete"])
        self.assertEqual(report.summary()["metrics"]["desktop.frame_ms"]["p95"], 42)
        html = (folder / "report.html").read_text()
        self.assertNotIn(attack, html)
        self.assertNotIn("../escape", html)
        self.assertIn("window.untrusted", html)

    def test_missing_picture_is_flagged_even_with_a_clean_exit(self):
        folder = self.session("desktop")
        self.emit(folder / "desktop", 100, "image",
                  {"file": "frames/100-9.jpg", "frame": 9, "latency_us": 4})
        self.emit(folder / "desktop", 300, "end", {"reason": "exit"})
        report = Report(folder)
        report.poll()
        self.assertTrue(report.summary()["incomplete"])
        self.assertEqual(report.counts["desktop"]["missing_images"], 1)
        self.assertIsNone(report.inspect()["image"])

    def test_merge_aligns_logs_metrics_and_frames_without_altering_inputs(self):
        desktop, server = self.session("desktop"), self.session("server", 1_000_000)
        manifest = desktop / "manifest.json"
        manifest.write_text(json.dumps({**json.loads(manifest.read_text()), "gpu_counters": True}))
        gpu = dict(at_us=100, kind="gpu_process", data={"busy_pct": {"amdgpu 1 gfx": 75},
                                                       "resident_bytes": {"amdgpu 1 vram": 2 << 20}})
        (desktop / "desktop-gpu.jsonl").write_text(json.dumps(gpu) + "\n")
        frames = desktop / "desktop/frames"
        frames.mkdir()
        (frames / "100-9.jpg").write_bytes(b"test")
        self.emit(desktop / "desktop", 100, "image",
                  {"file": "frames/100-9.jpg", "frame": 9, "latency_us": 4})
        self.emit(server / "server", 1_000_100, "tick", dict(
            work_us=15000, late_us=7000, budget_us=20000, rooms=1, riders=3))
        (server / "server/app.log").write_text("1000100 server message\n")
        source = (server / "server/events.jsonl").read_bytes()
        output = self.root / "combined"
        combine(desktop, server, output, -1000)
        report = Report(output)
        report.poll()
        self.assertEqual(report.logs[0][0], 0)
        self.assertEqual(report.images, [[0, "frames/100-9.jpg", 9, "window"]])
        self.assertEqual(report.inspect()["image"]["frame"], 9)
        with self.assertRaises(ValueError):
            Report(output, inspect_at_ms=99_000).inspect()
        self.assertEqual(report.buckets[0]["server"]["overruns"], 1)
        self.assertEqual(report.buckets[0]["desktop"]["gpu_busy_amdgpu 1 gfx"], 75)
        self.assertEqual(report.buckets[0]["desktop"]["gpu_resident_amdgpu 1 vram"], 2)
        self.assertEqual(report.inspect()["samples"]["desktop"]["gpu_process"]["data"], gpu["data"])
        self.assertEqual((output / "server/events.jsonl").read_bytes(), source)
        self.assertEqual((server / "server/events.jsonl").read_bytes(), source)
        with self.assertRaises(FileExistsError):
            combine(desktop, server, output, 0)

    def test_inspect_keeps_latest_past_sample_during_a_stall(self):
        folder = self.session("desktop")
        self.emit(folder / "desktop", 100_000, "frame", {"frame": 42, "dt_ms": 8})
        self.emit(folder / "desktop", 500_000, "process", {"rss_bytes": 1 << 20})
        self.emit(folder / "desktop", 90_000, "frame", {"frame": 41, "dt_ms": 7})
        self.emit(folder / "desktop", 2_500_000, "frame", {"frame": 43, "dt_ms": 2400})
        report = Report(folder, inspect_at_ms=2_000)
        report.poll()
        cursor = report.inspect()
        self.assertEqual(cursor["samples"]["desktop"]["frame"]["data"]["frame"], 42)
        self.assertEqual(cursor["samples"]["desktop"]["frame"]["age_ms"], 1_900)
        self.assertEqual(cursor["samples"]["desktop"]["process"]["age_ms"], 1_500)

    def test_log_cursor_in_a_long_recording_uses_time_order(self):
        folder = self.session("desktop")
        (folder / "desktop/app.log").write_text("3500000 desktop line\n9000000 later\n")
        (folder / "desktop-0.log").write_text("".join(f"{n*1000} earlier\n" for n in range(5000)))
        report = Report(folder, inspect_at_ms=3501)
        report.poll()
        self.assertNotIn("logs", report.inspect())
        self.assertEqual(report.inspect(1)["logs"][0]["at_ms"], 3501)
        self.assertIn("desktop line", [line["line"] for line in report.inspect(3)["logs"]])
        latest = Report(folder)
        latest.poll()
        self.assertEqual(len(latest.logs), 4000)
        self.assertEqual(latest.inspect(1)["logs"][0]["line"], "later")

    def test_network_rates_skip_resets_and_peer_changes(self):
        folder = self.session("server")
        for i, (peers, rx) in enumerate([(1, 0), (1, 1024), (2, 4096), (2, 10)]):
            self.emit(folder / "server", i * 1_000_000, "network",
                      {"traffic": {"peers": peers, "rx_bytes": rx}})
        report = Report(folder)
        report.poll()
        self.assertEqual(report.stats["server.rx_kib_s"].n, 1)
        self.assertEqual(report.buckets[1]["server"]["rx_kib_s"], 1)

    def test_deadlines_include_after_broadcast_cost_but_skip_fast_mode(self):
        folder = self.session("server")
        for i in range(2):
            self.emit(folder / "server", i * 1_000_000, "tick", dict(
                work_us=15000, main_sim_us=10000, total_us=19000, late_us=2000,
                budget_us=20000, rooms=1, riders=3, fast=bool(i)))
        report = Report(folder)
        report.poll()
        self.assertEqual(report.counts["server"]["overruns"], 1)
        self.assertEqual(report.buckets[0]["server"]["after_broadcast_ms"], 4)
        self.assertNotIn("overruns", report.buckets[1]["server"])


if __name__ == "__main__":
    unittest.main()
