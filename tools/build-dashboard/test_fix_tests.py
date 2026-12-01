#!/usr/bin/env python3
"""Fix commits without a test at the rider's layer (spec 11.4.3 T4,
dashboard 1.12.0): a scratch repository with a fix without a test, one with
a pure-layer test only, one with an app test and one with a script test,
a feature commit and a fix of the docs only – sorted as the dashboard shows
them."""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import dashboard as d  # noqa: E402
import fix_tests as ft  # noqa: E402

PURE_TEST = """+    #[test]
+    fn the_line_holds() {}
"""


class Repo:
    def __init__(self, root: Path):
        self.root = root
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.name", "Ada Rider")
        self.git("config", "user.email", "ada.rider@example.test")
        self.git("config", "commit.gpgsign", "false")

    def git(self, *args):
        env = dict(os.environ, GIT_CONFIG_NOSYSTEM="1", HOME=str(self.root))
        return subprocess.run(["git", "-C", str(self.root), *args], check=True, capture_output=True,
                              text=True, env=env).stdout

    def commit(self, subject: str, files: dict):
        for path, text in files.items():
            p = self.root / path
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(text)
            self.git("add", path)
        self.git("commit", "-q", "-m", subject)
        return self.git("rev-parse", "HEAD").strip()


class FixTests(unittest.TestCase):
    def test_kinds_of_fix_commits(self):
        with tempfile.TemporaryDirectory() as tmp:
            r = Repo(Path(tmp))
            r.commit("Start", {"crates/ocw-sim/src/lib.rs": "pub fn a() {}\n", "README.md": "x\n"})
            r.commit("Fix: the exit choice was never sent", {"apps/desktop/src/connection.rs": "fn send() {}\n"})
            r.commit("Fix the lamp look", {
                "crates/ocw-render/src/sky.rs": "fn lamps() {}\n",
                "crates/ocw-sim/src/lib.rs": "pub fn a() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn the_line_holds() {}\n}\n",
            })
            r.commit("Regression: restart on a server", {
                "crates/ocw-client/src/client.rs": "fn restart() {}\n#[test]\nfn a_restart_on_a_server() {}\n",
            })
            r.commit("fixes the join over the network", {
                "services/server/src/net.rs": "fn join() {}\n",
                "scripts/test-join.sh": "#!/bin/sh\necho Ada Rider joins\n",
            })
            r.commit("Built: the new map", {"crates/ocw-map/src/lib.rs": "fn map() {}\n"})
            r.commit("Fix a typo in the README", {"README.md": "y\n"})
            st = ft.scan(Path(tmp), days=14)
        self.assertEqual(st["fixes"], 4, st)
        self.assertEqual(st["counts"], {"none": 1, "pure": 1, "rider": 2})
        listed = {f["subject"]: f["kind"] for f in st["listed"]}
        self.assertEqual(listed, {"Fix: the exit choice was never sent": "none", "Fix the lamp look": "pure"})
        self.assertTrue(all(len(f["sha"]) == 10 and f["time"] for f in st["listed"]))
        text = "\n".join(ft.text(st))
        self.assertIn("1 without a test, 1 with pure-layer tests only, 2 at the rider's layer", text)
        self.assertIn("no test  Fix: the exit choice was never sent", text)

    def test_old_commits_are_left_out(self):
        with tempfile.TemporaryDirectory() as tmp:
            r = Repo(Path(tmp))
            r.commit("Fix: an old one", {"apps/web/src/plugin.rs": "fn a() {}\n"})
            st = ft.scan(Path(tmp), days=14, now=time.time() + 20 * 86400)
        self.assertEqual(st["fixes"], 0)

    def test_layers_and_subjects(self):
        self.assertEqual(ft.layer("crates/ocw-world/src/path.rs"), "pure")
        self.assertEqual(ft.layer("crates/ocw-client/src/client.rs"), "rider")
        self.assertEqual(ft.layer("apps/desktop/src/connection.rs"), "rider")
        self.assertEqual(ft.layer("scripts/test-web.py"), "rider")
        self.assertIsNone(ft.layer("SPECIFICATION.md"))
        self.assertTrue(ft.is_fix("Fix: wild mode downhill"))
        self.assertTrue(ft.is_fix("Others' bike lights: bug in the rebuild"))
        self.assertFalse(ft.is_fix("Merge: fix the exit choice"))
        self.assertFalse(ft.is_fix("Built: a prefix of the map"))
        c = ft.classify("+++ b/crates/ocw-sim/src/a.rs\n" + PURE_TEST)
        self.assertEqual((c["code"], c["kind"], c["tests"]["pure"]), (True, "pure", 1))

    def test_the_status_and_its_text(self):
        f = ft.FixTests(None)
        f.refresh()
        self.assertIsNone(f.status(), "no repository: nothing shown")
        f.state = {"days": 14, "at": 0, "fixes": 1, "counts": {"none": 1, "pure": 0, "rider": 0},
                   "listed": [{"sha": "0123456789", "time": 0, "subject": "Fix: Bea's lamps", "kind": "none",
                               "tests": {"pure": 0, "rider": 0}}]}
        status = {"overview": {"online": 0, "machines": 0, "tasks": 0, "waiting": 0, "slots_used": 0,
                               "slots_total": 0}, "machines": [], "fix_tests": f.status()}
        self.assertIn("Fix: Bea's lamps", "\n".join(ft.text(status["fix_tests"])))
        self.assertIn("panel", (HERE / "index.html").read_text())
        self.assertIn('id="fixtests"', (HERE / "index.html").read_text())
        self.assertTrue(hasattr(d, "fix_tests"))


if __name__ == "__main__":
    unittest.main()
