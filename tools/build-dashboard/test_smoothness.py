#!/usr/bin/env python3
"""The Smoothness card (spec 11.4.2 S10, dashboard 1.14.0): frame-rate
results in a scratch checkout's test-output/perf/ – grouped per machine,
app and scene, the newest last, the trend, the warnings and the task of a
scene bad twice in a row; the text output and the dashboard's status."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import dashboard as d  # noqa: E402
import smoothness as sm  # noqa: E402


def result(root: Path, day: str, scene: str, status: str, p50: float, machine="marge", app="desktop", date=None,
           causes=None, regressions=()):
    f = root / "test-output" / "perf" / day / f"{scene}.json"
    f.parent.mkdir(parents=True, exist_ok=True)
    f.write_text(json.dumps({
        "status": status, "machine": machine, "app": app, "scene": scene, "kind": "scene",
        "date": date or f"{day}T03:00:00", "gpu": "real", "baseline": True,
        "summary": {"p50_ms": p50, "p99_ms": p50 * 1.3, "low1_fps": 50.0, "hitches_per_min": 0.4},
        "rules": [{"name": "median frame time", "pass": status != "FAIL"}],
        "regressions": [{"measure": m} for m in regressions],
        "causes": causes or {},
    }))


class Smoothness(unittest.TestCase):
    def test_groups_trend_warnings_and_tasks(self):
        with tempfile.TemporaryDirectory() as t:
            root = Path(t)
            result(root, "2026-12-01", "valley", "PASS", 16.6)
            result(root, "2026-12-02", "valley", "REGRESSION", 19.5, regressions=("p50_ms",))
            result(root, "2026-12-03", "valley", "REGRESSION", 19.8, regressions=("p50_ms",),
                   causes={"tile": 3, "unexplained": 1})
            result(root, "2026-12-02", "forest", "FAIL", 21.0)
            result(root, "2026-12-03", "forest", "PASS", 16.7)
            result(root, "2026-12-03", "hills", "PASS", 9.0, app="webkit-webgl2")
            # Not a result: ignored.
            (root / "test-output" / "perf" / "2026-12-03" / "valley-r1").mkdir()
            (root / "test-output" / "perf" / "2026-12-03" / "notes.json").write_text("[1, 2]")
            st = sm.scan(root)
            rows = {(r["app"], r["scene"]): r for r in st["rows"]}
            self.assertEqual(len(rows), 3)
            v = rows[("desktop", "valley")]
            self.assertEqual(v["status"], "REGRESSION")
            self.assertEqual(v["trend"], [16.6, 19.5, 19.8])
            self.assertTrue(v["task"])
            self.assertEqual(v["causes"], {"tile": 3, "unexplained": 1})
            self.assertEqual(v["regressions"], ["p50_ms"])
            # Bad once, then good: no warning, no task.
            f = rows[("desktop", "forest")]
            self.assertEqual((f["status"], f["task"]), ("PASS", False))
            self.assertEqual((st["warnings"], st["tasks"]), (1, 1))
            lines = sm.text(st)
            self.assertIn("ride tests block (cargo test); frame-rate tests warn", lines[0])
            self.assertTrue(any("TASK: bad in the last two runs" in x for x in lines), lines)

    def test_no_runs_and_the_dashboard_status(self):
        with tempfile.TemporaryDirectory() as t:
            st = sm.scan(Path(t))
            self.assertEqual(st["rows"], [])
            self.assertIn("no frame-rate run yet", sm.text(st)[0])
            reader = sm.Smoothness(Path(t))
            self.assertIsNone(reader.status())
            reader.refresh()
            self.assertEqual(reader.status()["rows"], [])
            st = d.summarize([])
            st["smoothness"] = reader.status()
            text = d.format_text(st)
            self.assertIn("Smoothness: no frame-rate run yet", text)


if __name__ == "__main__":
    unittest.main()
