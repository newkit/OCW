#!/usr/bin/env python3
"""What the page log (apps/web/web/ocw-log.js) writes into the browser's
storage during a ride, and what the next load finds after the page died
(spec 14 Phase 10, 10G *The log's own cost*): the cases of
scripts/web_log_cases.js on a clock of their own. Needs Node.js, no browser;
a few seconds.

    python3 scripts/test_web_log_store.py

Part of `make test-unit`, of every merge check (merge_check.py EXTRA_A) and
of GitHub's CI. Without Node.js the cases are skipped and said so; with
OCW_NEED_NODE=1 (GitHub's CI) a missing Node.js is a failure.
(scripts/test-web-log.py runs the same in a real browser with the app.)
"""
import json
import os
import shutil
import subprocess
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
LOG = HERE.parent / "apps/web/web/ocw-log.js"


class LogStore(unittest.TestCase):
    def test_a_rides_log_is_cheap_and_survives_the_page(self):
        node = shutil.which("node") or shutil.which("nodejs")
        if not node:
            self.assertNotEqual(os.environ.get("OCW_NEED_NODE"), "1", "no Node.js here")
            self.skipTest("no Node.js here: the page log's store was not tested")
        r = subprocess.run([node, str(HERE / "web_log_cases.js"), str(LOG)], capture_output=True, text=True, timeout=120)
        self.assertEqual(r.returncode, 0, r.stderr)
        got = json.loads(r.stdout)
        self.assertGreaterEqual(len(got), 13)
        for name, why in got.items():
            with self.subTest(name):
                self.assertEqual(why, "")


class RunByTheChecks(unittest.TestCase):
    def test_in_the_unit_tests_the_merge_check_and_githubs_ci(self):
        line = "python3 scripts/test_web_log_store.py"
        root = HERE.parent
        unit = (root / "Makefile").read_text().split("\ntest-unit:", 1)[1].split("\n\n", 1)[0]
        self.assertIn("\t" + line, unit)
        extra = (HERE / "merge_check.py").read_text().split("EXTRA_A = [", 1)[1].split("EXTRA_B", 1)[0]
        self.assertIn(line, extra)
        self.assertIn("OCW_NEED_NODE=1 " + line, (root / ".github/workflows/ci.yml").read_text())


if __name__ == "__main__":
    unittest.main()
