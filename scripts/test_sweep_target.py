#!/usr/bin/env python3
"""Tests of sweep_target.py (spec 11.2 *Warm checkouts stay small*) on a
scratch target/ tree: what the run touched stays, the rest goes, nothing
outside target/ is touched. Run: python3 scripts/test_sweep_target.py (make test-merge-check)."""
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import sweep_target as sw  # noqa: E402

OLD, NEW, STAMP0 = 1_000_000_000, 1_900_000_000, 1_500_000_000
H1, H2, H3 = "a" * 16, "b" * 16, "c" * 16


def put(p: Path, when: int, data="x"):
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(data)
    os.utime(p, (when, when))


class SweepTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR"))
        self.root = Path(self.tmp.name)
        self.t = self.root / "target"
        for prof in ("debug", "wasm32-unknown-unknown/debug"):
            d = self.t / prof
            # used by the run: touched fingerprint, older deps (cargo leaves fresh units alone)
            put(d / ".fingerprint" / ("used-" + H1) / "invoked.timestamp", NEW)
            put(d / "deps" / ("libused-%s.rlib" % H1), OLD)
            put(d / "deps" / ("used-%s.d" % H1), OLD)
            # not used: old fingerprint, old files
            put(d / ".fingerprint" / ("gone-" + H2) / "invoked.timestamp", OLD)
            put(d / "deps" / ("libgone-%s.rlib" % H2), OLD)
            put(d / "build" / ("gone-%s" % H2) / "out" / "x", OLD)
            # built during the run without a fingerprint touch: newer than the stamp
            put(d / "deps" / ("libfresh-%s.rlib" % H3), NEW)
            put(d / "deps" / "no-hash-here.txt", OLD)
            put(d / "incremental" / "oldcrate-abc" / "s-1", OLD)
            put(d / "incremental" / "newcrate-abc" / "s-1", NEW)
        put(self.t / "debug" / "other.bin", OLD)
        put(self.root / "src" / ("lib-%s.rlib" % H2), OLD)  # outside target/
        self.stamp = self.t / sw.STAMP
        put(self.stamp, STAMP0)

    def tearDown(self):
        self.tmp.cleanup()

    def names(self, prof, kind):
        return sorted(os.listdir(self.t / prof / kind))

    def test_plan_lists_and_sweep_removes_only_untouched(self):
        plan = sw.plan(str(self.t), STAMP0)
        self.assertTrue(plan)
        self.assertTrue(all(p.startswith(str(self.t) + os.sep) for p in plan))
        self.assertEqual(sw.main(["x", "plan", str(self.t)]), 0)
        self.assertEqual(len(self.names("debug", "deps")), 5)  # plan deleted nothing
        self.assertEqual(sw.main(["x", "sweep", str(self.t)]), 0)
        for prof in ("debug", "wasm32-unknown-unknown/debug"):
            self.assertEqual(self.names(prof, "deps"), sorted(["libused-%s.rlib" % H1, "used-%s.d" % H1,
                                                              "libfresh-%s.rlib" % H3, "no-hash-here.txt"]))
            self.assertEqual(self.names(prof, ".fingerprint"), ["used-" + H1])
            self.assertEqual(self.names(prof, "build"), [])
            self.assertEqual(self.names(prof, "incremental"), ["newcrate-abc"])
        self.assertTrue((self.t / "debug" / "other.bin").exists())
        self.assertTrue((self.root / "src" / ("lib-%s.rlib" % H2)).exists())

    def test_the_cli_stamps_and_refuses_a_directory_that_is_not_a_target(self):
        me = Path(sw.__file__)
        subprocess.run([sys.executable, str(me), "stamp", str(self.t)], check=True)
        self.assertGreater(self.stamp.stat().st_mtime, STAMP0)
        # a stamp now: what is older than it and untouched goes
        subprocess.run([sys.executable, str(me), "sweep", str(self.t)], check=True, capture_output=True)
        self.assertEqual(self.names("debug", ".fingerprint"), ["used-" + H1])
        other = self.root / "stuff"
        put(other / "deps" / ("x-%s.rlib" % H2), OLD)
        put(other / sw.STAMP, NEW)
        r = subprocess.run([sys.executable, str(me), "sweep", str(other)], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0)
        self.assertIn("not a target directory", r.stdout)
        self.assertTrue((other / "deps" / ("x-%s.rlib" % H2)).exists())

    def test_without_a_stamp_nothing_is_removed(self):
        self.stamp.unlink()
        self.assertEqual(sw.main(["x", "sweep", str(self.t)]), 0)
        self.assertEqual(len(self.names("debug", ".fingerprint")), 2)


if __name__ == "__main__":
    unittest.main()
