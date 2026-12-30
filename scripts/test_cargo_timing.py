#!/usr/bin/env python3
"""Tests of scripts/cargo-timing/cargo (spec 11.2 *Every run records its
profile*) with a fake cargo on PATH: python3 scripts/test_cargo_timing.py"""
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
SHIM_DIR = Path(__file__).resolve().parent / "cargo-timing"

FAKE = """#!/bin/sh
# fake cargo: logs its arguments; `nextest run --help` mentions --timings unless NO_NEXTEST_TIMINGS
echo "$@" >>"$FAKE_LOG"
case "$*" in
  "nextest run --help") [ -n "$NO_NEXTEST_TIMINGS" ] || echo "--timings[=<FMTS>]"; exit 0 ;;
esac
case "$1 $2" in
  "nextest run")
    mkdir -p target/nextest/default
    echo '<testsuites/>' >target/nextest/default/junit.xml
    exit "${FAKE_RC:-0}" ;;
esac
exit "${FAKE_RC:-0}"
"""


class Shim(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR"))
        d = Path(self.tmp.name)
        (d / "bin").mkdir()
        fake = d / "bin" / "cargo"
        fake.write_text(FAKE)
        fake.chmod(0o755)
        self.log = d / "log"
        self.work = d / "work"
        self.work.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def cargo(self, *args, **env):
        e = dict(os.environ, PATH=f"{SHIM_DIR}:{self.tmp.name}/bin:{os.environ['PATH']}", FAKE_LOG=str(self.log))
        e.pop("OCW_TIMINGS", None)
        # The fake writes under work/target. The shim also unlinks a
        # previous report there, so never let it use the caller's target.
        e.pop("CARGO_TARGET_DIR", None)
        e.update(env)
        return subprocess.run(["cargo", *args], cwd=self.work, env=e, capture_output=True, text=True)

    def calls(self):
        return [l for l in self.log.read_text().splitlines() if "--help" not in l] if self.log.exists() else []

    def test_timings_goes_right_after_the_subcommand(self):
        for sub in ("build", "check", "clippy", "test", "doc"):
            self.log.write_text("")
            self.cargo(sub, "-p", "ocw-core", "--", "-D", "warnings")
            self.assertEqual(self.calls(), [f"{sub} --timings -p ocw-core -- -D warnings"], sub)

    def test_toolchain_prefix_and_existing_timings(self):
        self.cargo("+1.99.1", "build")
        self.cargo("build", "--timings")
        self.assertEqual(self.calls(), ["+1.99.1 build --timings", "build --timings"])

    def test_other_subcommands_untouched_and_exit_code_kept(self):
        self.cargo("fmt", "--all", "--check")
        r = self.cargo("metadata", FAKE_RC="3")
        self.assertEqual(r.returncode, 3)
        self.assertEqual(self.calls(), ["fmt --all --check", "metadata"])
        self.assertEqual(self.cargo("build", FAKE_RC="101").returncode, 101)

    def test_off_with_ocw_timings_0(self):
        self.cargo("build", OCW_TIMINGS="0")
        self.assertEqual(self.calls(), ["build"])

    def test_nextest_gets_timings_and_its_junit_is_copied(self):
        r = self.cargo("nextest", "run", "--no-fail-fast", "-p", "ocw-core", FAKE_RC="100")
        self.assertEqual(r.returncode, 100)
        self.assertEqual(self.calls(), ["nextest run --timings --no-fail-fast -p ocw-core"])
        copies = list((self.work / "target" / "ocw-profile").glob("junit-*.xml"))
        self.assertEqual(len(copies), 1)

    def test_old_nextest_without_timings_runs_as_given(self):
        self.cargo("nextest", "run", "-p", "ocw-core", NO_NEXTEST_TIMINGS="1")
        self.assertEqual(self.calls(), ["nextest run -p ocw-core"])

    def test_no_junit_no_copy_and_no_failure(self):
        self.assertEqual(self.cargo("build").returncode, 0)
        self.assertFalse((self.work / "target" / "ocw-profile").exists())


if __name__ == "__main__":
    unittest.main()
