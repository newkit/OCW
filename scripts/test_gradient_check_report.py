#!/usr/bin/env python3
"""Tests of gradient_check_report.py on a synthetic ramp.
Run: python3 scripts/test_gradient_check_report.py"""

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import gradient_check_report as g  # noqa: E402

FIELDS = ["median", "gaussian", "ends", "cap", "ease", "junctions", "built", "a", "b30", "b20"]


def ramp(raw, built, trust="good", lat=48.5, cls="Secondary", window=100):
    """A ramp whose whole loss is the Gaussian's."""
    row = [window, cls, trust, 0, 0, raw, 0.002, 0.05, raw] + [built] * 7 + [raw - (raw - built) / 2, raw - (raw - built) / 4]
    return row + [lat, 8.2, 7, "Testweg"]


def climb(name, raw, built):
    w = lambda m: {"window_m": m, "raw_any": raw, "raw": {"grade": raw, "at_m": 500, "error": 0.002, "lat": 48.5, "lon": 8.2, "road": "Testweg"},
                   "max": dict.fromkeys(FIELDS, built), "there": dict.fromkeys(FIELDS, built)}
    return {"name": name, "class": "Secondary", "length_m": 2000, "gain_raw": 160, "gain": dict.fromkeys(FIELDS, 159),
            "trust": {"good": 0.9, "doubtful": 0.1, "structure": 0, "coarse": 0}, "windows": [w(50), w(100), w(200)]}


class Report(unittest.TestCase):
    def folder(self, ramps, climbs):
        d = Path(self.enterContext(tempfile.TemporaryDirectory()))
        head = ["window", "class", "trust", "junction", "closed", "raw", "error", "around", *FIELDS, "lat", "lon", "way", "name"]
        (d / "ramps.tsv").write_text("\n".join("\t".join(map(str, r)) for r in [head, *ramps]) + "\n", encoding="utf-8")
        change = {"p99": 0.001, "p999": 0.002, "over_limit": 0.0}
        (d / "climbs.json").write_text(json.dumps({
            "roads": "test.ocwroads", "caps": "Now", "dem": [{"cell_m": 2.0, "tiles": 1}], "named": climbs, "found": climbs,
            "km": {"Secondary": {"km": 2.0, "coarse_km": 0.0}}, "changes": {"built": change},
            "solve_moves_m": {"p50": 0, "p95": 0, "p99": 0, "max": 0}}), encoding="utf-8")
        return d

    def test_bins(self):
        self.assertEqual([g.bin_of(x) for x in (-3, -1, 0, 1, 1.5, 2, 3, 4, 4.1)], [0, 0, 1, 1, 2, 2, 3, 3, 4])

    def test_a_flattened_ramp_is_counted_once_and_a_bridge_not(self):
        d = self.folder([ramp(0.18, 0.14), ramp(0.10, 0.099, lat=48.6), ramp(0.30, 0.05, "structure", 48.7)],
                        [climb("Test climb", 0.18, 0.14)])
        text = g.report(d)
        self.assertIn("| all | Secondary | 2 | 0 (0 %) | 1 (50 %) | 0 (0 %) | 1 (50 %) | 0 (0 %) |", text)
        self.assertIn("structure 1", text)
        self.assertIn("18.0 / 14.0 (**+4.0**)", text)
        # The step it is lost in, and what the options keep.
        self.assertIn("| 18.0 | 14.0 | 4.0 | 0.2 | secondary | Testweg | 48.50000,8.20000 | Gaussian 4.0 |", text)
        self.assertNotIn("48.70000", text)

    def test_one_worst_place_per_spot(self):
        d = self.folder([ramp(0.18, 0.12), ramp(0.17, 0.12, lat=48.5005), ramp(0.16, 0.12, lat=48.6)], [])
        got = g.worst([r for r in g.read_ramps(d / "ramps.tsv")], 5, g.ROADS)
        self.assertEqual([r["raw"] for r in got], [0.18, 0.16])


if __name__ == "__main__":
    unittest.main()
