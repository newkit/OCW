#!/usr/bin/env python3
"""Tests of scripts/build_trends.py: python3 scripts/test_build_trends.py"""
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import build_trends as bt  # noqa: E402


def run(day, machine, cmd, secs, wait=0, exit=0, **kw):
    return dict({"day": day, "machine": machine, "command": cmd, "seconds": secs, "wait_s": wait, "exit": exit}, **kw)


def prof(crate_s, test_s):
    return {"timings": {"top": [{"crate": "ocw-world", "kind": "lib", "s": crate_s},
                                {"crate": "ocw-render", "kind": "lib", "s": 5.0}]},
            "tests": {"slow": [{"test": "ocw-world loopback::slow", "s": test_s}]}}


class Kinds(unittest.TestCase):
    def test_kind_of(self):
        self.assertEqual(bt.kind_of("cargo test --workspace"), "workspace tests")
        self.assertEqual(bt.kind_of("cargo nextest run -p ocw-world"), "crate tests")
        self.assertEqual(bt.kind_of("cargo clippy --workspace --all-targets"), "clippy")
        self.assertEqual(bt.kind_of("make test-web-build"), "web build")
        self.assertIsNone(bt.kind_of("ocw_rc=0; ocw_s=1; ( cargo fmt )"))
        self.assertIsNone(bt.kind_of("ls"))


class Report(unittest.TestCase):
    def test_trend_wait_taken_off_and_failures_left_out(self):
        runs = [run("2026-12-19", "marge", "cargo clippy", 130, wait=30),
                run("2026-12-19", "marge", "cargo clippy", 300, exit=1),
                run("2026-12-18", "marge", "cargo clippy", 200),
                run("2026-12-10", "marge", "cargo clippy", 50),
                run("2026-12-09", "marge", "cargo clippy", 70)]
        rep = bt.report_from(runs, [], today="2026-12-19")
        (k,) = rep["kinds"]
        self.assertEqual((k["kind"], k["machine"], k["runs"]), ("clippy", "marge", 2))
        self.assertEqual(k["median_s"], 150.0)  # median of 100 and 200
        self.assertEqual(k["before_s"], 60.0)
        self.assertEqual(k["change_pct"], 150)
        self.assertEqual(k["daily"][-1], 100.0)

    def test_merge_check_parts_come_from_the_records(self):
        checks = [{"day": "2026-12-19", "parts": [{"part": "tests-a", "machine": "leela", "exit": 0, "seconds": 600, "steps": []},
                                                   {"part": "lint", "machine": "macos", "exit": 1, "seconds": 90, "steps": []}]}]
        rep = bt.report_from([], checks, today="2026-12-19")
        self.assertEqual([(r["kind"], r["machine"], r["median_s"]) for r in rep["kinds"]],
                         [("merge-check tests-a", "leela", 600.0)])

    def test_growers_crates_and_tests_from_runs_and_check_steps(self):
        runs = []
        for d, s in (("2026-12-08", 10), ("2026-12-09", 10), ("2026-12-18", 25), ("2026-12-19", 27)):
            runs.append(run(d, "marge", "cargo test --workspace", 100, **prof(s, s / 2)))
        checks = [{"day": "2026-12-19", "parts": [{"part": "tests-a", "machine": "marge", "exit": 0, "seconds": 5,
                                                    "steps": [{"step": "units", "profile": prof(26, 13)}]}]}]
        rep = bt.report_from(runs, checks, today="2026-12-19")
        (g,) = rep["crate_growers"]  # ocw-render stayed at 5 s: not a grower
        self.assertEqual((g["name"], g["before_s"], g["median_s"]), ("ocw-world", 10.0, 26.0))
        self.assertEqual(g["delta_s"], 16.0)
        self.assertEqual(rep["test_growers"][0]["name"], "ocw-world loopback::slow")
        self.assertEqual(rep["slowest_crates"][0]["name"], "ocw-world")
        self.assertEqual(rep["profiled_runs"], 4)

    def test_one_sample_is_no_grower(self):
        runs = [run("2026-12-19", "marge", "cargo test --workspace", 1, **prof(50, 9)),
                run("2026-12-09", "marge", "cargo test --workspace", 1, **prof(5, 1))]
        rep = bt.report_from(runs, [], today="2026-12-19")
        self.assertEqual(rep["crate_growers"], [])

    def test_runs_without_a_profile_still_count(self):
        rep = bt.report_from([run("2026-12-19", "macos", "cargo check -p ocw-core", 30, timings=None, tests=None)], [],
                             today="2026-12-19")
        self.assertEqual(rep["kinds"][0]["kind"], "check")
        self.assertEqual(rep["slowest_crates"], [])
        self.assertIn("nothing recorded yet", bt.text(rep))

    def test_load_reads_the_files_and_tolerates_junk(self):
        with tempfile.TemporaryDirectory() as d:
            repo = Path(d)
            day = repo / "test-output" / "build-log" / "2026-12-19"
            day.mkdir(parents=True)
            (day / "runs.jsonl").write_text(json.dumps(run("x", "marge", "cargo clippy", 60)) + "\nnot json\n")
            ch = repo / "test-output" / "checks"
            ch.mkdir(parents=True)
            (ch / "abc.json").write_text(json.dumps({"time": "2026-12-19T10:00:00+01:00", "parts": []}))
            (ch / "bad.json").write_text("{")
            rep = bt.report(repo)
            self.assertEqual((rep["runs"], rep["checks"], rep["today"]), (1, 1, "2026-12-19"))
            self.assertIn("clippy", bt.text(rep))
            self.assertEqual(bt.report(repo / "none")["runs"], 0)


if __name__ == "__main__":
    unittest.main()
