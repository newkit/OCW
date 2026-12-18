#!/usr/bin/env python3
"""The Checks panel (spec 11.2 *Only what changed*, stage 2; dashboard
1.21.0): the nightly and the traced full runs and the skip-bug alarm read
from a scratch checkout's test-output/checks/; levels, staleness, the text
output and the dashboard's status."""

from __future__ import annotations

import datetime
import json
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import checks as ck  # noqa: E402
import dashboard as d  # noqa: E402

NOW = datetime.datetime(2026, 12, 18, 12, 0, tzinfo=datetime.timezone.utc).timestamp()


def iso(hours_ago: float) -> str:
    return datetime.datetime.fromtimestamp(NOW - hours_ago * 3600, datetime.timezone.utc).isoformat(timespec="seconds")


def write(root: Path, rel: str, data):
    p = root / "test-output" / "checks" / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(data if isinstance(data, str) else json.dumps(data))


class ChecksTest(unittest.TestCase):
    def test_nothing_yet_is_a_warning(self):
        with tempfile.TemporaryDirectory() as t:
            st = ck.scan(Path(t), NOW)
        self.assertEqual(st["level"], "warn")
        self.assertNotIn("nightly", st)
        text = "\n".join(ck.text(st))
        self.assertIn("no run yet (scripts/check-nightly.sh run)", text)
        self.assertIn("no run yet (scripts/check-nightly.sh trace)", text)

    def test_passing_runs_are_ok_and_old_ones_stale(self):
        with tempfile.TemporaryDirectory() as t:
            root = Path(t)
            write(root, "nightly/latest.json", {"time": iso(10), "head": "a" * 40, "exit": 0, "failed": [],
                                                "machines": {"leela": ["tests-a"], "macos": ["lint"]}, "skip_bugs": 0})
            write(root, "trace/latest.json", {"time": iso(48), "head": "b" * 40, "status": "PASS",
                                              "why": "every read is in the inputs file", "unknown": {}})
            st = ck.scan(root, NOW)
            self.assertEqual(st["level"], "ok")
            self.assertEqual(st["nightly"]["machines"], ["leela", "macos"])
            self.assertEqual(st["nightly"]["head"], "a" * 10)
            write(root, "nightly/latest.json", {"time": iso(40), "head": "a", "exit": 0})
            st = ck.scan(root, NOW)
            self.assertTrue(st["nightly"]["stale"])
            self.assertEqual(st["level"], "warn")
            self.assertIn("STALE", "\n".join(ck.text(st)))

    def test_unknown_reads_and_skip_bugs(self):
        with tempfile.TemporaryDirectory() as t:
            root = Path(t)
            write(root, "nightly/latest.json", {"time": iso(1), "head": "c", "exit": 1, "failed": ["tests-b"]})
            write(root, "trace/latest.json", {
                "time": iso(2), "head": "d", "status": "FAIL", "why": "1 unknown read(s) in 1 crate(s)",
                "unknown": {"ocw-client": [{"pattern": "scripts/new.sh", "files": ["scripts/new.sh"]}]},
                "suggestion": '[inputs]\nocw-client = ["scripts/new.sh"]'})
            st = ck.scan(root, NOW)
            self.assertEqual(st["level"], "warn")
            self.assertEqual(st["trace"]["unknown"], {"ocw-client": ["scripts/new.sh"]})
            bugs = [{"time": iso(300), "kind": "tests", "name": "ocw-sim", "platform": "linux", "cause": "old"},
                    {"time": iso(3), "kind": "tests", "name": "ocw-world", "platform": "linux",
                     "cause": "another tree, same fingerprint: an input the fingerprint misses, or a flaky test",
                     "tests": ["a::b"], "pass": {"branch": "agent-x", "time": iso(30)}, "run": {"head": "e" * 40}}]
            write(root, "skip-bugs.jsonl", "\n".join(json.dumps(b) for b in bugs) + "\nnot json\n")
            st = ck.scan(root, NOW)
            self.assertEqual(st["level"], "bad")
            self.assertEqual((st["skip_bugs"], st["recent_skip_bugs"]), (2, 1))
            self.assertEqual(st["bugs"][0]["name"], "ocw-world", "newest first")
            self.assertEqual(st["bugs"][0]["pass_branch"], "agent-x")
            text = "\n".join(ck.text(st))
            self.assertIn("ocw-client reads scripts/new.sh", text)
            self.assertIn("skip bugs: 1 in the last 7 days, 2 in all", text)
            self.assertIn("tests ocw-world on linux", text)

    def test_the_dashboard_shows_it(self):
        html = (HERE / "index.html").read_text()
        self.assertIn('id="checks"', html)
        self.assertIn("renderChecks(st.checks)", html)
        with tempfile.TemporaryDirectory() as t:
            reader = ck.Checks(Path(t))
            self.assertIsNone(reader.status())
            reader.refresh()
            st = d.summarize([])
            st["checks"] = reader.status()
            text = d.format_text(st)
        self.assertIn("Checks (full runs; spec 11.2 *Only what changed*): warn", text)
        self.assertIn("skip bugs: 0 in the last 7 days", text)

if __name__ == "__main__":
    unittest.main()
