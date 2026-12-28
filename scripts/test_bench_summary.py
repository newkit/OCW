#!/usr/bin/env python3
"""Unit tests of bench_summary.py (realism plan T4b)."""

import unittest

import bench_summary as b

LINE = (
    'noise BENCH {"bench":"server","case":"bots/tick","riders":50,"connections":1,'
    '"samples":4,"median_us":%s,"p95_us":40.0,"per_rider_us":0.4}'
)


class Summary(unittest.TestCase):
    def test_collect_reads_only_bench_lines(self):
        rows = b.parse("running 1 test\n" + LINE % "20.0" + "\nok\n")
        self.assertEqual(len(rows), 1)
        self.assertIn("| server | bots/tick | 50 | 1 | 20.0 | 40.0 |", b.table(rows, "x"))

    def test_compare_gives_the_speed_up(self):
        out = b.compare(b.parse(LINE % "60.0"), b.parse(LINE % "20.0"))
        self.assertIn("| 60.0 | 20.0 | 3.00 | 40.0 | 40.0 | 1.00 | – |", out)

    def test_compare_shows_the_allocations_where_both_counted(self):
        def row(n):
            return b.parse(LINE.replace('"p95_us"', f'"allocs_per_frame":{n},"p95_us"') % "20.0")

        self.assertIn("| 40.0 | 40.0 | 1.00 | 310 → 12 |", b.compare(row(310.0), row(12.0)))


if __name__ == "__main__":
    unittest.main()
