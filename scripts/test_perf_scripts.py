#!/usr/bin/env python3
"""Tests of the frame-rate scripts (spec 11.4.2 S6 – S9; no build, no app,
no GPU): scripts/perf_baseline.py (the median of runs, the rules'
majority, the regression bands, the baseline files, the index line).

    python3 scripts/test_perf_scripts.py
"""
import json
import os
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True  # no __pycache__ in scripts/
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import perf_baseline as pb  # noqa: E402


def run(p50=16.6, p99=20.0, low1=50.0, hpm=0.5, ratio=None, fails=(), busy=False, gpu="real"):
    checks = [
        {"name": "median frame time", "value": p50, "limit": 17.5, "unit": "ms", "pass": "median" not in fails},
        {"name": "hitches a minute", "value": hpm, "limit": 2.0, "unit": "/min", "pass": "hitches" not in fails},
    ]
    return {
        "schema": 1,
        "meta": {"app": "desktop", "preset": "high", "window": "1280x720", "gpu": gpu, "busy": busy},
        "summary": {"p50_ms": p50, "p99_ms": p99, "low1_fps": low1, "hitches_per_min": hpm,
                    "p99_over_p50": ratio if ratio is not None else p99 / p50, "counted_s": 60.0},
        "checks": checks,
        "verdict": "FAIL" if fails else "PASS",
    }


class Baselines(unittest.TestCase):
    def test_the_median_of_three_runs_counts(self):
        s = pb.median_summary([run(p50=16.0), run(p50=30.0), run(p50=17.0)])
        self.assertEqual(s["p50_ms"], 17.0)

    def test_a_rule_fails_in_the_majority_only(self):
        one = pb.evaluate([run(), run(fails=("median",)), run()])
        self.assertEqual(one["status"], "PASS")
        two = pb.evaluate([run(fails=("median",)), run(fails=("median",)), run()])
        self.assertEqual(two["status"], "FAIL")
        rule = next(r for r in two["rules"] if r["name"] == "median frame time")
        self.assertEqual(rule["failed_runs"], 2)
        self.assertFalse(rule["pass"])

    def test_regressions_by_the_bands_in_two_of_three(self):
        base = pb.make_baseline([run(), run(), run()], "marge", "valley", "first baseline", date="2026-12-03")
        self.assertEqual(pb.evaluate([run(), run(), run()], base)["status"], "PASS")
        # p50 +20 % in two runs: a regression; in one only: not.
        slow = pb.evaluate([run(p50=20.0), run(p50=20.0), run()], base)
        self.assertEqual(slow["status"], "REGRESSION")
        self.assertEqual(slow["regressions"][0]["measure"], "p50_ms")
        self.assertEqual(slow["regressions"][0]["runs"], "2 of 3")
        self.assertEqual(pb.evaluate([run(p50=20.0), run(), run()], base)["status"], "PASS")
        # 1 % low −20 %, hitches +2.5 a minute.
        low = pb.evaluate([run(low1=40.0)] * 3, base)
        self.assertEqual([g["measure"] for g in low["regressions"]], ["low1_fps"])
        hitchy = pb.evaluate([run(hpm=3.0)] * 3, base)
        self.assertEqual([g["measure"] for g in hitchy["regressions"]], ["hitches_per_min"])
        # Within the bands: +10 %, −10 %, +1.5.
        ok = pb.evaluate([run(p50=18.2, p99=21.9, low1=45.5, hpm=2.0)] * 3, base)
        self.assertEqual(ok["status"], "PASS", ok["regressions"])

    def test_software_baselines_compare_the_ratio(self):
        base = pb.make_baseline([run(p50=250, p99=300, gpu="software")] * 3, "marge", "hills", "lavapipe", date="2026-12-03")
        # Same median, a much wider tail: the ratio grows 50 %.
        res = pb.evaluate([run(p50=250, p99=450, gpu="software")] * 3, base)
        self.assertIn("p99_over_p50", [g["measure"] for g in res["regressions"]])

    def test_a_busy_machine_is_not_measured(self):
        res = pb.evaluate([run(busy=True), run(busy=True)])
        self.assertEqual(res["status"], "NOT MEASURED")
        # One quiet run of three is still a result.
        self.assertEqual(pb.evaluate([run(busy=True), run(), run(busy=True)])["measured"], 1)

    def test_names_lines_and_files(self):
        self.assertEqual(pb.baseline_name("marge", "desktop", "high", "valley road", "1280x720"),
                         "marge-desktop-high-valley-road-1280x720.json")
        runs = [run(), run(), run()]
        res = pb.evaluate(runs)
        line = pb.index_line("marge", "valley", runs, res)
        self.assertIn("p50 16.6 ms", line)
        self.assertTrue(line.endswith("**PASS**"), line)
        text = pb.report_text("marge", "valley", runs, res, None)
        self.assertIn("no baseline yet", text)
        with tempfile.TemporaryDirectory() as d:
            paths = []
            for i, r in enumerate(runs):
                p = os.path.join(d, f"r{i}.json")
                with open(p, "w") as f:
                    json.dump(r, f)
                paths.append(p)
            out = os.path.join(d, "b", "base.json")
            self.assertEqual(pb.main(["write", "--out", out, "--reason", "first", "--machine", "marge", "--scene", "valley"] + paths), 0)
            b = pb.load(out)
            self.assertEqual((b["runs"], b["meta"]["machine"], b["reason"]), (3, "marge", "first"))
            # Warn only, unless strict.
            slow = os.path.join(d, "slow.json")
            with open(slow, "w") as f:
                json.dump(run(p50=30.0, fails=("median",)), f)
            self.assertEqual(pb.main(["check", "--baseline", out, slow]), 0)
            self.assertEqual(pb.main(["check", "--baseline", out, "--strict", slow]), 1)

    def test_the_render_counters_are_medianed_over_the_runs(self):
        def counted(tris, draws):
            r = run()
            r["summary"]["render"] = {
                "tris_main": {"p50": tris, "p95": tris * 1.2, "max": tris * 2, "frames": 100},
                "tris_shadow": {"p50": tris / 2, "p95": tris / 2, "max": tris, "frames": 100},
                "draws_main": {"p50": draws, "p95": draws, "max": draws + 10, "frames": 100},
                "draws_shadow": {"p50": draws / 2, "p95": draws / 2, "max": draws, "frames": 100},
            }
            return r
        runs = [counted(1.0e6, 500), counted(3.0e6, 900), counted(2.0e6, 700)]
        res = pb.evaluate(runs)
        self.assertEqual(res["render"]["tris_main"]["p50"], 2.0e6)
        self.assertEqual(res["render"]["tris_main"]["max"], 6.0e6)
        self.assertEqual(res["render"]["draws_main"]["p50"], 700)
        line = pb.index_line("marge", "forest-dense", runs, res)
        self.assertIn("2.00 M / 1.00 M triangles, 700 / 350 draws (main / shadow)", line)
        text = pb.report_text("marge", "forest-dense", runs, res, None)
        self.assertIn("render counters", text)
        self.assertIn("tris_main", text)
        # Runs of an older app have none: the line as before.
        res = pb.evaluate([run(), run()])
        self.assertEqual(res["render"], {})
        self.assertNotIn("triangles", pb.index_line("marge", "valley", [run()], res))
        self.assertEqual(pb.short_count(45600), "45.6 k")

    def test_the_gpu_times_are_medianed_or_say_why_there_are_none(self):
        """11.4.2 *GPU pass times*: a run without them never reads as 0 ms."""
        def timed(shadow, opaque):
            st = lambda v: {"p50": v, "p95": v * 1.1, "max": v * 2, "frames": 900}  # noqa: E731
            r = run()
            r["meta"].update({"gpu": "real", "capped": False})
            r["summary"]["gpu_times"] = {
                "status": "measured", "frames": 900, "total": st(shadow + opaque + 1),
                "groups": {"shadow": st(shadow), "opaque": st(opaque)},
                "passes": {"main_opaque_pass_3d": {"mean": opaque, "max": 9.0, "frames": 900}},
                "untimed": ["atmosphere_luts"]}
            return r
        runs = [timed(1.0, 4.0), timed(3.0, 5.0), timed(2.0, 9.0)]
        for r in runs:
            r["summary"]["mean_fps"] = 80.0
        res = pb.evaluate(runs)
        self.assertEqual(res["gpu_times"]["frame_ms"], 12.5)
        self.assertEqual(res["gpu_times"]["groups"]["shadow"]["p50"], 2.0)
        line = pb.index_line("leela", "town", runs, res)
        self.assertIn("GPU 9.00 ms (shadow 2.00, opaque 5.00)", line)
        self.assertIn("uncapped", line)
        text = pb.report_text("leela", "town", runs, res)
        self.assertIn("main_opaque_pass_3d 5.00", text)
        self.assertIn("not timed on this platform: atmosphere_luts", text)
        none = run()
        none["summary"]["gpu_times"] = {"status": "not available", "why": "no timestamp queries", "frames": 0}
        res = pb.evaluate([none])
        text = pb.report_text("marge", "hills", [none], res)
        self.assertIn("GPU pass times not available (no timestamp queries)", text)
        self.assertNotIn("0.00 ms (", text)
        # Runs of an older app: nothing about the GPU's times.
        res = pb.evaluate([run()])
        self.assertEqual(res["gpu_times"], {})
        self.assertNotIn("GPU pass", pb.report_text("marge", "hills", [run()], res))

    def test_the_uploads_are_shown_per_second(self):
        r = run()
        r["summary"].update({"counted_s": 40.0, "uploads": {
            "frames": 12, "mesh_mb": 80.0, "texture_mb": 20.0, "max_mb": 11.0, "max_new_entities": 420}})
        res = pb.evaluate([r])
        self.assertEqual(res["uploads"]["mesh_mb_s"], 2.0)
        self.assertIn("meshes 2.00 MB/s, textures 0.50 MB/s, largest frame 11.0 MB", pb.report_text("leela", "town", [r], res))
        self.assertEqual(pb.evaluate([run()])["uploads"], {})

    def test_runs_beside_other_work_show_numbers_but_no_verdict(self):
        busy = run(p50=50.0, fails=("median",))
        busy["meta"]["busy"] = True
        self.assertEqual(pb.evaluate([busy])["status"], "NOT MEASURED")
        res = pb.evaluate([busy], beside_work=True)
        self.assertEqual((res["status"], res["rules"], res["summary"]["p50_ms"]), ("BESIDE OTHER WORK", [], 50.0))
        self.assertIn("BESIDE OTHER WORK", pb.index_line("leela", "town", [busy], res))
        self.assertEqual(pb.evaluate([busy, run()], beside_work=True)["measured"], 1)

    def test_a_busy_runs_chart_has_no_verdict(self):
        perf = {"summary": run()["summary"], "verdict": "FAIL", "meta": {"busy": True}}
        self.assertIn("beside other work", pb.title_line("t", perf))
        self.assertNotIn("FAIL", pb.title_line("t", perf))
        perf["meta"]["busy"] = False
        self.assertIn("FAIL", pb.title_line("t", perf))

    def test_uncapped_runs_have_baselines_of_their_own(self):
        a = ("leela", "desktop", "high", "town", "2560x1440")
        self.assertEqual(pb.baseline_name(*a), "leela-desktop-high-town-2560x1440.json")
        self.assertEqual(pb.baseline_name(*a, uncapped=True), "leela-desktop-high-town-2560x1440-uncapped.json")

    def test_the_chart_draws_without_matplotlib(self):
        try:
            import PIL  # noqa: F401
        except ImportError:
            self.skipTest("no Pillow")
        frames = {"frame_columns": ["index", "t_s", "dt_ms"], "frames": [[i, i / 60, 16.6 if i % 97 else 45.0] for i in range(1, 600)],
                  "markers": [[97, "tile", 5.0, 0, False, ""], [194, "snapshot", 0, 1, False, ""]]}
        with tempfile.TemporaryDirectory() as d:
            f = os.path.join(d, "frames.json")
            with open(f, "w") as fh:
                json.dump(frames, fh)
            out = pb.chart_pil(f, os.path.join(d, "c.png"), "a test", 60.0, run())
            self.assertGreater(os.path.getsize(out), 2000)
            self.assertEqual(set(pb.chart_data(f)[2]), {"tile"})


class BrowserWorld(unittest.TestCase):
    def setUp(self):
        import importlib.util
        here = os.path.dirname(os.path.abspath(__file__))
        spec = importlib.util.spec_from_file_location("browser_perf", os.path.join(here, "test-web-perf.py"))
        self.perf = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.perf)

    def ride(self, heaps, query="world=earth%2Froot.json%2348%2C8"):
        """The page can record frames while the map is missing."""
        from unittest.mock import Mock, patch

        def evaluate(js):
            if "startCover" in js:
                return '{"covered":false}'
            if "heap" in js:
                return next(samples)
            if "frames" in js:
                return json.dumps(run())
            if "__raf" in js:
                return "[]"
            if "performance.now" in js:
                return 1.0
            self.fail(js)

        samples = iter(heaps)
        page = Mock()
        page.eval.side_effect = evaluate
        with patch.object(self.perf, "time") as clock:
            clock.time.side_effect = range(0, 1000, 20)
            url = "http://localhost/?" + query
            result = self.perf.one_run(lambda _: page, url, Mock(seconds=2), "", 60)
        page.close.assert_called_once()
        return result

    def test_world_needs_a_drawn_tile(self):
        for sample in ['{"tiles_meshed":0}', '{}', 'null', 'broken', '{"tiles_meshed":true}']:
            result, reason = self.ride([sample] * 6)
            self.assertIsNone(result, sample)
            self.assertIn("map", reason)

    def test_waits_for_the_map_and_checks_it_again_before_saving(self):
        ready = '{"tiles_meshed":7}'
        result, reason = self.ride(['{}', ready, ready])
        self.assertIsNone(reason)
        self.assertEqual(result["rec"]["meta"]["tiles_meshed"], 7)
        result, reason = self.ride([ready, '{"tiles_meshed":0}'])
        self.assertIsNone(result)
        self.assertIn("map", reason)

    def test_builtin_hills_need_no_map(self):
        result, reason = self.ride([], "route=hills&bots=4")
        self.assertIsNone(reason)
        self.assertTrue(result["rec"]["summary"])

    def cli(self, out, replies, *args):
        from unittest.mock import Mock, patch
        perf = self.perf
        tools = Mock()
        tools.others_running.return_value = None
        files = tools.web_serve.return_value
        files.missing_build.return_value = None
        files.server.return_value.server_address = ("127.0.0.1", 1)
        with patch.object(perf, "load", return_value=tools), patch.object(perf, "one_run", side_effect=replies):
            return perf.main(["--builds", "webgl2", "--runs", "1", "--no-wait", "--out", out,
                              "--query", "world=earth", "--baselines", out, *args])

    def test_incomplete_map_runs_fail_without_strict_or_a_new_baseline(self):
        ride = ({"rec": run(), "raf": [], "start": 1.0}, None)
        lost = (None, "map missing")
        for args, replies in [(["--no-pictures"], [lost]), (["--only-pictures"], [lost]),
                              (["--runs", "2", "--no-pictures"], [ride, lost]), ([], [ride, lost])]:
            with self.subTest(args=args), tempfile.TemporaryDirectory() as d:
                self.assertEqual(self.cli(d, replies, "--write-baseline", "test", *args), 1)
                # Retain useful per-run evidence. No aggregate or baseline.
                self.assertFalse(any(f.endswith(".json") for f in os.listdir(d)))
                with open(os.path.join(d, "index.md")) as f:
                    self.assertIn("INCOMPLETE MAP RUN", f.read())

    def test_short_run_with_no_page_times_after_warmup_keeps_the_app_record(self):
        ride = ({"rec": run(), "raf": [], "start": 1.0}, None)
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(self.cli(d, [ride], "--no-pictures"), 0)
            with open(os.path.join(d, "web-chromium-webgl2-hills.json")) as f:
                self.assertEqual(json.load(f)["page_raf"], {})


class Scenes(unittest.TestCase):
    def setUp(self):
        import importlib.util
        here = os.path.dirname(os.path.abspath(__file__))
        spec = importlib.util.spec_from_file_location("test_perf", os.path.join(here, "test-perf.py"))
        self.tp = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.tp)
        self.scenes = self.tp.scenes(os.path.join(here, "perf-scenes.toml"))

    def test_every_scene_has_its_own_seeded_look(self):
        import tomllib
        looks = {s["name"]: self.tp.scene_riders(s["name"]) for s in self.scenes}
        self.assertEqual(looks["hills"], self.tp.scene_riders("hills"))
        self.assertEqual(len(set(looks.values())), len(looks))
        for text in looks.values():
            doc = tomllib.loads(text)
            self.assertEqual(doc["active"], "Ada Rider")
            self.assertIn(doc["rider"][0]["bike"], {"road", "road-aero", "road-climbing", "gravel"})

    def test_a_run_has_its_own_empty_folders(self):
        """Regression (2026-12-22): the app got no activities folder of its
        own, so its ride photos landed in the account's ~/Activities/OCW."""
        import types
        with tempfile.TemporaryDirectory() as d:
            app = os.path.join(d, "app.sh")
            with open(app, "w") as f:
                f.write("#!/bin/sh\n"
                        'for v in "$OCW_CONFIG_DIR" "$OCW_DATA_DIR" "$OCW_ACTIVITIES_DIR"; do\n'
                        '  echo "$v|$([ -d "$v" ] && ls "$v" | tr "\\n" " ")"\ndone\n')
            os.chmod(app, 0o755)
            # xvfb-run stands in as a script that runs the app.
            xvfb = os.path.join(d, "xvfb-run")
            with open(xvfb, "w") as f:
                f.write("#!/bin/sh\nshift 3\nexec \"$@\"\n")
            os.chmod(xvfb, 0o755)
            log = os.path.join(d, "log")
            a = types.SimpleNamespace(gpu_kind="software", size="64x64", app=app)
            old = dict(os.environ)
            try:
                os.environ["PATH"] = d + os.pathsep + old["PATH"]
                os.environ["OCW_ACTIVITIES_DIR"] = os.path.join(d, "the-accounts-own")
                self.assertEqual(self.tp.run_app(a, [], log, 30, riders="x"), 0)
            finally:
                os.environ.clear()
                os.environ.update(old)
            with open(log) as f:
                rows = [line.rstrip("\n").split("|") for line in f]
        self.assertEqual([r[1].strip() for r in rows], ["riders.toml", "", ""])
        self.assertEqual(len({r[0] for r in rows}), 3)
        for path, _ in rows:
            self.assertIn("ocw-perf-", path)
            self.assertFalse(os.path.exists(path), "removed after the run")

    def test_the_close_plant_level_can_be_forced(self):
        import types
        self.assertEqual(self.tp.result_name("hills"), "hills")
        self.assertEqual(self.tp.result_name("hills", "off"), "hills-close-off")
        scene = next(s for s in self.scenes if s["name"] == "hills")
        a = types.SimpleNamespace(uncapped=False, size="1280x720", gpu_kind="real", target_fps=60, preset="high", close="auto",
                                  no_gpu_times=False)
        self.assertFalse(any("plants.close" in x for x in self.tp.app_args(scene, "/data", a, "/out/r1", 60)))
        a.close = "off"
        args = self.tp.app_args(scene, "/data", a, "/out/r1", 60)
        # At the start, and again once the settings' start values are applied.
        self.assertEqual(args[args.index("plants.close off") - 1], "--cmd")
        self.assertIn("2=plants.close off", args)

    def test_the_gpu_times_can_be_left_out(self):
        import types
        scene = next(s for s in self.scenes if s["name"] == "hills")
        a = types.SimpleNamespace(uncapped=True, size="2560x1440", gpu_kind="real", target_fps=60, preset="high",
                                  no_gpu_times=False)
        args = self.tp.app_args(scene, "/data", a, "/out/r1", 60)
        self.assertNotIn("--gpu-times", args)
        self.assertNotIn("--max-fps", args)
        a.no_gpu_times = True
        args = self.tp.app_args(scene, "/data", a, "/out/r1", 60)
        self.assertEqual(args[args.index("--gpu-times") + 1], "off")

    def test_the_soak_events_scale_with_the_length(self):
        soak = next(s for s in self.scenes if s["name"] == "soak")
        full = self.tp.soak_events(soak, 1800.0)
        short = self.tp.soak_events(soak, 360.0)
        self.assertEqual(len(full), len(short))
        self.assertEqual(full[0][0], 240.0)
        self.assertAlmostEqual(short[0][0], 48.0)
        self.assertTrue(all(0 < t < 1800 for t, _ in full))

    def test_a_busy_machine_is_waited_for_ten_minutes_then_run_beside(self):
        """`wait_quiet` (2026-12-23: runs held a build slot for hours): at
        most `--max-wait` (default 10 minutes), then the run goes ahead,
        marked as taken beside other work; a quiet machine at once."""
        tp = self.tp
        self.assertEqual(tp.MAX_WAIT_S, 600.0)
        now = [0.0]
        slept = []
        def sleep(s):
            slept.append(s)
            now[0] += s
        saved = (tp.others_running, tp.busy_cores)
        try:
            tp.others_running, tp.busy_cores = (lambda: "cargo"), (lambda: 0.0)
            lines = []
            self.assertFalse(tp.wait_quiet(1.0, tp.MAX_WAIT_S, log=lines.append, sleep=sleep, clock=lambda: now[0]))
            self.assertAlmostEqual(now[0], 600.0)
            self.assertTrue(all(s <= 30.0 for s in slept))
            self.assertIn("taken beside other work", lines[-1])
            tp.others_running = lambda: None
            now[0], slept[:] = 0.0, []
            self.assertTrue(tp.wait_quiet(1.0, tp.MAX_WAIT_S, log=lines.append, sleep=sleep, clock=lambda: now[0]))
            self.assertEqual(slept, [])
        finally:
            tp.others_running, tp.busy_cores = saved


if __name__ == "__main__":
    unittest.main()
