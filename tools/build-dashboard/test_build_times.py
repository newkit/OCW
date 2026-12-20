#!/usr/bin/env python3
"""Tests of build_times.py (the Build times card): python3 test_build_times.py"""
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import build_times as bt  # noqa: E402


def write_runs(repo, rows):
    for day, row in rows:
        d = repo / "test-output" / "build-log" / day
        d.mkdir(parents=True, exist_ok=True)
        with open(d / "runs.jsonl", "a") as f:
            f.write(json.dumps(row) + "\n")


class Card(unittest.TestCase):
    def test_empty_repo_and_a_slower_week(self):
        with tempfile.TemporaryDirectory() as t:
            repo = Path(t)
            card = bt.BuildTimes(repo)
            card.refresh()
            st = card.status()
            self.assertEqual((st["level"], st["kinds"]), ("ok", []))
            self.assertIn("steady", "\n".join(bt.text(st)))
            def r(m, s):
                return {"machine": m, "command": "cargo clippy --workspace", "seconds": s, "exit": 0}
            write_runs(repo, [("2026-12-08", r("marge", 100)), ("2026-12-09", r("marge", 100)),
                              ("2026-12-18", r("marge", 300)), ("2026-12-19", r("marge", 300))])
            card.refresh()
            st = card.status()
            self.assertEqual(st["slower"], 1)
            self.assertEqual(st["level"], "warn")
            self.assertIn("clippy", "\n".join(bt.text(st)))

    def test_unreadable_repo_shows_an_empty_card_not_a_crash(self):
        card = bt.BuildTimes(None)
        card.refresh()
        self.assertIsNone(card.status())
        self.assertEqual(bt.text(None), [])


if __name__ == "__main__":
    unittest.main()
