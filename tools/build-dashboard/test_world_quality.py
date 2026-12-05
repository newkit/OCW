#!/usr/bin/env python3
"""The worlds' findings and quality levels on the dashboard (spec 4.8.10
W1, dashboard 1.15.0): two measured worlds in a scratch checkout, read as
the status and the findings endpoint give them."""

from __future__ import annotations

import json
import os
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import dashboard as d  # noqa: E402
import world_quality as wq  # noqa: E402


def quality(world: str, level: float, accepted: bool) -> dict:
    return {
        "world": world,
        "measured": "2026-12-05T12:00:00Z",
        "findings": 3,
        "level": {
            "road_m": 12345.0,
            "level_pct": level,
            "classes": {
                "junction_seam": {"invariant": "I6", "severity": "quality", "findings": 2,
                                  "affected_m": 60.0, "level_pct": 99.5},
                "junction_without_surface": {"invariant": "I4", "severity": "safety", "findings": 1,
                                             "affected_m": 30.0, "level_pct": 99.8},
            },
            "safety": {"junction_without_surface": 1},
            "tiles": [{"tile": [0, 0], "lat": 47.0, "lon": 9.0, "safety": 1, "quality": 2}],
        },
        "acceptance": {"quality_min": 80.0, "level_pct": level, "safety_failures": [],
                       "safety_pending": [["junction_without_surface", 1, "W2"]],
                       "ratchet_failures": [], "accepted": accepted},
        "golden": [{"name": "Bergstrasse", "within": False}, {"name": "Lamps", "within": True}],
        "objects": None,
        "invariants_mode": "report",
    }


def finding(cls: str, sev: str, size: float) -> dict:
    return {"class": cls, "invariant": "I6", "severity": sev, "key": "k", "lat": 47.0, "lon": 9.0,
            "x": 1.0, "z": 2.0, "tile": [0, 0], "size": size, "unit": "m", "amount": 1.0, "stage": "s"}


class WorldQualityTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.repo = Path(self.tmp.name)
        for world, level in (("liechtenstein", 93.2), ("andorra", 78.0)):
            f = self.repo / wq.SUBDIR / world
            f.mkdir(parents=True)
            (f / "quality.json").write_text(json.dumps(quality(world, level, level >= 80)))
            (f / "findings.jsonl").write_text("".join(json.dumps(r) + "\n" for r in [
                finding("junction_seam", "quality", 0.1),
                finding("junction_seam", "quality", 1.1),
                finding("junction_without_surface", "safety", 0.0),
            ]) + "not json\n")

    def tearDown(self):
        self.tmp.cleanup()

    def test_the_status_has_one_line_per_world(self):
        st = wq.WorldQuality(self.repo).status()
        names = [w["world"] for w in st["worlds"]]
        self.assertEqual(names, ["andorra", "liechtenstein"])
        li = st["worlds"][1]
        self.assertEqual(li["level"], 93.2)
        self.assertTrue(li["accepted"])
        self.assertEqual(li["road_km"], 12.3)
        self.assertEqual(li["safety"], {"junction_without_surface": 1})
        self.assertEqual(li["safety_pending"][0][2], "W2")
        self.assertEqual(li["classes"]["junction_seam"]["level"], 99.5)
        self.assertEqual(li["tiles"][0]["quality"], 2)
        self.assertEqual(li["golden"], {"cases": 2, "within": 1})
        self.assertFalse(st["worlds"][0]["accepted"])
        lines = wq.text(st)
        self.assertIn("andorra: 78.00 % of 12.3 km", "\n".join(lines))

    def test_a_changed_file_is_read_again(self):
        w = wq.WorldQuality(self.repo)
        self.assertEqual(w.status()["worlds"][1]["level"], 93.2)
        p = self.repo / wq.SUBDIR / "liechtenstein" / "quality.json"
        p.write_text(json.dumps(quality("liechtenstein", 95.0, True)))
        later = time.time() + 5
        os.utime(p, (later, later))
        self.assertEqual(w.status()["worlds"][1]["level"], 95.0)

    def test_findings_come_safety_first_and_worst_first(self):
        w = wq.WorldQuality(self.repo)
        f = w.findings("liechtenstein")
        self.assertEqual(f["total"], 3)
        self.assertEqual(f["findings"][0]["severity"], "safety")
        seams = [r["size"] for r in f["findings"] if r["class"] == "junction_seam"]
        self.assertEqual(seams, [1.1, 0.1])
        only = w.findings("liechtenstein", cls="junction_seam", limit=1)
        self.assertEqual(only["total"], 2)
        self.assertEqual(len(only["findings"]), 1)
        # Nothing outside the folder.
        self.assertIsNone(w.findings("../etc"))
        self.assertIsNone(w.findings("nowhere"))

    def test_no_measurements_no_panel(self):
        self.assertIsNone(wq.WorldQuality(Path(self.tmp.name) / "empty").status())
        self.assertIsNone(wq.WorldQuality(None).status())
        self.assertEqual(wq.text(None), [])

    def test_the_dashboard_serves_them(self):
        dash = d.Dashboard.__new__(d.Dashboard)
        dash.world_quality = wq.WorldQuality(self.repo)
        self.assertEqual(len(d.world_quality_status(dash)["worlds"]), 2)
        self.assertIsNone(d.world_quality_status(object()))


if __name__ == "__main__":
    unittest.main()
