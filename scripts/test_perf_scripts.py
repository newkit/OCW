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

    def test_the_forest_scenes_ride_the_grid_summer_and_winter(self):
        by = {s["name"]: s for s in self.scenes}
        dense, winter = by["forest-dense"], by["forest-winter"]
        for s in (dense, winter):
            self.assertTrue(s["grid"].endswith("/grid"))
            self.assertEqual(s["grid_env"], "OCW_BF_FOREST_GRID")
            self.assertNotIn("package", s)
            # The defaults first (virtual trainer, no audio), then the scene.
            self.assertEqual(s["args"][0], "--virtual")
            self.assertIn("--no-audio", s["args"])
            i = s["args"].index("--start")
            self.assertEqual(s["args"][i + 1], "-11994,35157")
        self.assertEqual(dense["cmds"][-1], "weather clear")
        self.assertEqual(winter["cmds"][-2:], ["time 2026-01-20 12:00", "weather snow"])
        # The same start in both (only the season differs).
        self.assertEqual(dense["args"], winter["args"])

    def test_the_kiosk_may_be_let_through_but_is_named(self):
        # Only another user's app runs: allowed when asked, and marked.
        class Done:
            def __init__(self, rc):
                self.returncode = rc
        real = self.tp.subprocess.run
        self.tp.subprocess.run = lambda cmd, **_: Done(0 if cmd[-1] == "ocw-desktop" and "-u" not in cmd else 1)
        try:
            self.assertEqual(self.tp.others_running(), "ocw-desktop")
            self.assertIsNone(self.tp.others_running(True))
            self.assertTrue(self.tp.kiosk_running())
        finally:
            self.tp.subprocess.run = real
        runs = [run()]
        runs[0]["meta"]["kiosk"] = True
        self.assertIn("kiosk running", pb.index_line("marge", "forest-dense", runs, pb.evaluate(runs)))

    def test_a_build_beside_a_run_is_seen(self):
        looks = iter([False, True, True, False])
        w = self.tp.Watch(lambda: next(looks))
        self.assertEqual(w.share(), 0.0)
        for _ in range(4):
            w.look()
        self.assertEqual(w.share(), 0.5)
        self.assertGreater(w.share(), self.tp.DISTURBED_SHARE)

    def test_density_and_uncapped_runs(self):
        self.assertEqual(self.tp.result_name("forest-dense", 1), "forest-dense")
        self.assertEqual(self.tp.result_name("forest-dense", 4), "forest-dense-x4")
        self.assertEqual(self.tp.result_name("forest-dense", 1, 2), "forest-dense-s2")
        self.assertEqual(self.tp.result_name("forest-dense", 1, 1, "off"), "forest-dense-close-off")
        self.assertEqual(self.tp.result_name("forest-dense", 1, 1, "auto"), "forest-dense")
        import types
        a = types.SimpleNamespace(uncapped=False, refresh_mhz=1000000, size="1280x720", gpu_kind="real",
                                  target_fps=60, preset="high")
        self.assertNotIn("--refresh-rate=1000000", self.tp.weston_args(a, "1280", "720", "s"))
        a.uncapped = True
        self.assertIn("--refresh-rate=1000000", self.tp.weston_args(a, "1280", "720", "s"))
        dense = next(s for s in self.scenes if s["name"] == "forest-dense")
        os.environ["OCW_BF_FOREST_GRID"] = "/data/grid"
        try:
            args = self.tp.app_args(dense, "/data", a, "/out/r1", 60)
        finally:
            del os.environ["OCW_BF_FOREST_GRID"]
        self.assertEqual(args[:2], ["--world", "/data/grid"])
        self.assertIn("--no-vsync", args)
        self.assertNotIn("--max-fps", args)
        a.uncapped = False
        args = self.tp.app_args(dense, "/data", a, "/out/r1", 60)
        self.assertEqual(args[args.index("--max-fps") + 1], "60")

    def test_the_soak_events_scale_with_the_length(self):
        soak = next(s for s in self.scenes if s["name"] == "soak")
        full = self.tp.soak_events(soak, 1800.0)
        short = self.tp.soak_events(soak, 360.0)
        self.assertEqual(len(full), len(short))
        self.assertEqual(full[0][0], 240.0)
        self.assertAlmostEqual(short[0][0], 48.0)
        self.assertTrue(all(0 < t < 1800 for t, _ in full))


if __name__ == "__main__":
    unittest.main()
