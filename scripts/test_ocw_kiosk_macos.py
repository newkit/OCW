#!/usr/bin/env python3
"""Tests of scripts/ocw-kiosk-macos.sh (the macOS kiosk, spec 11.3): the
LaunchAgent's plist, the atomic build swap of `deploy` (the last good build
kept, a failing build never switched to), `rollback` and the app's command
line (muted by default). Runs with /bin/bash (macOS: bash 3.2) on macOS and
Linux, without launchctl or the app. Run: python3 scripts/test_ocw_kiosk_macos.py
(make test-kiosk-macos)."""
import os
import plistlib
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "ocw-kiosk-macos.sh")
APP = "Open Cycling World.app"


class KioskMacos(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="ocw-kiosk-macos-test.")
        self.dir = os.path.join(self.tmp, "kiosk & co")  # an XML-special name
        self.agents = os.path.join(self.tmp, "LaunchAgents")
        self.n = 0

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def kiosk(self, *args, env=None, check=True):
        e = {k: v for k, v in os.environ.items() if not k.startswith("OCW_KIOSK_")}
        e.update(OCW_KIOSK_DIR=self.dir, OCW_KIOSK_AGENT_DIR=self.agents, OCW_KIOSK_SKIP_VERIFY="1")
        e.update(env or {})
        p = subprocess.run(["/bin/bash", SCRIPT, *args], env=e, capture_output=True, text=True)
        if check:
            self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
        return p

    def stage(self, executable=True):
        """A staged fake build: a bundle whose binary is a shell script."""
        self.n += 1
        st = os.path.join(self.tmp, "stage%d" % self.n)
        macos = os.path.join(st, APP, "Contents", "MacOS")
        os.makedirs(macos)
        exe = os.path.join(macos, "ocw-desktop")
        with open(exe, "w") as f:
            f.write("#!/bin/sh\necho ocw-desktop build %d\n" % self.n)
        os.chmod(exe, 0o755 if executable else 0o644)
        with open(os.path.join(st, "ocw-desktop.args"), "w") as f:
            f.write("--virtual\n--power 500\n")
        shutil.copy(SCRIPT, os.path.join(st, "ocw-kiosk-macos.sh"))
        shutil.copy(os.path.join(HERE, "kiosk-macos.env"), os.path.join(st, "kiosk-macos.env"))
        return st

    def link(self, name):
        p = os.path.join(self.dir, name)
        return os.readlink(p) if os.path.islink(p) else None

    def builds(self):
        return sorted(os.listdir(os.path.join(self.dir, "builds")))

    def test_plist_is_a_keepalive_agent_in_the_desktop_session(self):
        text = self.kiosk("plist").stdout
        p = plistlib.loads(text.encode())
        self.assertEqual(p["Label"], "it.newk.ocw.kiosk")
        self.assertEqual(p["ProgramArguments"], ["/bin/bash", os.path.join(self.dir, "ocw-kiosk-macos.sh"), "run"])
        self.assertTrue(p["KeepAlive"])
        self.assertTrue(p["RunAtLoad"])
        self.assertEqual(p["LimitLoadToSessionType"], "Aqua")
        self.assertEqual(p["EnvironmentVariables"]["OCW_KIOSK_DIR"], self.dir)
        self.assertEqual(p["StandardErrorPath"], os.path.join(self.dir, "logs", "launchd.log"))
        if sys.platform == "darwin":
            f = os.path.join(self.tmp, "a.plist")
            with open(f, "w") as fh:
                fh.write(text)
            subprocess.run(["plutil", "-lint", f], check=True, capture_output=True)

    def test_deploy_swaps_atomically_and_keeps_the_last_good_build(self):
        self.kiosk("deploy", "--stage", self.stage(), "--version", "v1")
        first = self.link("current")
        self.assertTrue(first.startswith("builds/"))
        self.assertIsNone(self.link("previous"))
        with open(os.path.join(self.dir, "VERSION")) as f:
            self.assertEqual(f.read().strip(), "v1")
        for name in ("ocw-kiosk-macos.sh", "kiosk.env", "ocw-desktop.args"):
            self.assertTrue(os.path.isfile(os.path.join(self.dir, name)), name)
        self.assertTrue(os.access(os.path.join(self.dir, "ocw-kiosk-macos.sh"), os.X_OK))

        self.kiosk("deploy", "--stage", self.stage(), "--version", "v2")
        second = self.link("current")
        self.assertNotEqual(second, first)
        self.assertEqual(self.link("previous"), first)

        self.kiosk("deploy", "--stage", self.stage(), "--version", "v3")
        third = self.link("current")
        self.assertEqual(self.link("previous"), second)
        # Only the current and the previous build stay; no temp folders.
        self.assertEqual(self.builds(), sorted(os.path.basename(b) for b in (second, third)))

        # A build that fails its check is never switched to.
        p = self.kiosk("deploy", "--stage", self.stage(executable=False), "--version", "v4", check=False)
        self.assertNotEqual(p.returncode, 0)
        self.assertIn("keeps", p.stderr)
        self.assertEqual(self.link("current"), third)
        self.assertEqual(self.link("previous"), second)
        self.assertEqual(len(self.builds()), 2)
        with open(os.path.join(self.dir, "VERSION")) as f:
            self.assertEqual(f.read().strip(), "v3")

        self.kiosk("rollback")
        self.assertEqual(self.link("current"), second)
        self.assertEqual(self.link("previous"), third)

    def test_the_kiosk_is_muted_by_default_and_joins_the_public_server(self):
        self.kiosk("deploy", "--stage", self.stage(), "--version", "v1")
        out = self.kiosk("dry-run").stdout
        cmd = next(l for l in out.splitlines() if "ocw-desktop" in l and "OCW_HOME" in l)
        self.assertIn("OCW_AUDIO=off", cmd)
        self.assertIn("--fullscreen", cmd)
        self.assertIn("--join public", cmd)
        self.assertIn("OCW_ARGS_FILE=", cmd)
        self.assertIn("caffeinate -di", out)
        # kiosk-local.env wins over kiosk.env: sound on, ride alone.
        with open(os.path.join(self.dir, "kiosk-local.env"), "w") as f:
            f.write("OCW_KIOSK_AUDIO=on\nOCW_KIOSK_JOIN=\nOCW_KIOSK_AWAKE=0\n")
        out = self.kiosk("dry-run").stdout
        self.assertIn("OCW_KIOSK_AWAKE=0", out)
        cmd = next(l for l in out.splitlines() if "OCW_HOME" in l)
        self.assertNotIn("OCW_AUDIO", cmd)
        self.assertNotIn("--join", cmd)
        # A deploy keeps kiosk-local.env.
        self.kiosk("deploy", "--stage", self.stage(), "--version", "v2")
        self.assertTrue(os.path.isfile(os.path.join(self.dir, "kiosk-local.env")))


if __name__ == "__main__":
    unittest.main()
