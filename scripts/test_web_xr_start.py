#!/usr/bin/env python3
"""The start of a VR session in the browser (apps/web/web/ocw-xr.js) against
a made-up headset that leaves questions open (spec 14 Phase 14, 14I *A start
that hung*). Needs Node.js, no browser and no graphics card; about a second.

    python3 scripts/test_web_xr_start.py

Part of `make test-unit`, of every merge check (merge_check.py EXTRA_A) and
of GitHub's CI. Without Node.js the cases are skipped and said so; with
OCW_NEED_NODE=1 (GitHub's CI) a missing Node.js is a failure, so that they
run at least there for everything that lands.
"""
import contextlib
import importlib.util
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
PAGE = HERE.parent / "apps/web/web/ocw-xr.js"


class XrStart(unittest.TestCase):
    def script(self):
        spec = importlib.util.spec_from_file_location("web_xr", HERE / "test-web-xr.py")
        xr = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(xr)
        return xr

    def test_the_boot_wait_uses_the_log_until_the_app_can_answer(self):
        run = self.script().Run(None, mock.Mock(), [], "test")
        run.page_xr = mock.Mock(side_effect=TimeoutError("Runtime.evaluate"))
        run.xr = mock.Mock(side_effect=TimeoutError("Runtime.evaluate"))
        self.assertIn("not within 0 s", run.reach("the app started", lambda: run.ticking, 0))
        run.wait = lambda seconds: setattr(run, "ticking", True)
        self.assertIsNone(run.reach("the app started", lambda: run.ticking, 1))
        run.page_xr.assert_not_called()
        run.xr.assert_not_called()

    def test_an_expected_end_between_reads_is_seen_but_a_failed_start_still_fails(self):
        run = self.script().Run(None, mock.Mock(), [], "test")
        run.ticking = True
        ended = {"state": "ended", "failed": "no frame"}
        run.page_xr = mock.Mock(side_effect=[{"state": "running"}, ended, ended])
        run.xr = lambda: {}
        self.assertIsNone(run.reach("ended by the page", lambda: run.page_xr()["state"] == "ended", 1))
        run.page_xr = lambda: ended
        why = run.reach("a first frame", lambda: run.page_xr()["state"] == "running", 1)
        self.assertIn("the session ended first (no frame)", why)

    def test_enter_only_fails_on_a_page_exception_even_if_the_buttons_are_clear(self):
        xr = self.script()
        web, cdp = mock.Mock(), mock.Mock()
        server = web.web_serve.return_value
        server.missing_build.return_value = None
        server.server.return_value.server_address = ("127.0.0.1", 1)
        web.start_browser.return_value = mock.Mock(), cdp
        cdp.call.return_value = {"targetInfos": [{"type": "page", "targetId": "p"}], "sessionId": "s"}

        def enter(run, cdp, url, args, iwer, base, w, h, summary, checks):
            checks["buttons_clear"] = True
            cdp.events = [{"method": "Runtime.exceptionThrown", "params": {"exceptionDetails": {"text": "broken"}}}]

        xr.test_web = mock.Mock(return_value=web)
        xr.enter_cases = enter
        xr.web_browser = mock.Mock()
        xr.web_browser.describe.return_value = "fake"
        xr.subprocess = mock.Mock()
        xr.subprocess.run.return_value.stdout = "iwer"
        with tempfile.TemporaryDirectory() as out, contextlib.redirect_stdout(io.StringIO()) as result:
            argv = ["test-web-xr.py", "--only", "enter", "--out", out, "--chromium", "fake"]
            with mock.patch.object(sys, "argv", argv), self.assertRaises(SystemExit) as stopped:
                xr.main()
        self.assertEqual(stopped.exception.code, 1)
        got = json.loads(result.getvalue())
        self.assertFalse(got["ok"])
        self.assertTrue(got["checks"]["buttons_clear"])
        self.assertFalse(got["checks"]["no_errors"])
        self.assertEqual(got["errors"], ["broken"])

    def test_no_open_question_stops_the_start(self):
        node = shutil.which("node") or shutil.which("nodejs")
        if not node:
            self.assertNotEqual(os.environ.get("OCW_NEED_NODE"), "1", "no Node.js here")
            self.skipTest("no Node.js here: the starts of a VR session were not tested")
        r = subprocess.run([node, str(HERE / "web_xr_start_cases.js"), str(PAGE)],
                           capture_output=True, text=True, timeout=120)
        self.assertEqual(r.returncode, 0, r.stderr)
        got = json.loads(r.stdout)
        self.assertGreaterEqual(len(got), 20)
        for name, why in got.items():
            with self.subTest(name):
                self.assertEqual(why, "")

    def test_every_question_of_the_start_has_a_limit(self):
        # A bare await of a browser's promise in enter() is how the Quest 3
        # hung (2026-12-26): each goes through settle().
        page = PAGE.read_text(encoding="utf-8")
        start = page[page.index("async function grantedSession()"):page.index("async function exit()")]
        for ask in ("requestSession(", "makeXRCompatible()", "requestReferenceSpace(", "updateTargetFrameRate("):
            self.assertIn(ask, start)
            self.assertIsNone(re.search(r"await [\w.]+\." + re.escape(ask), start), ask)


class RunByTheChecks(unittest.TestCase):
    """The cases stand in the way of a landing: in no other check was the
    start of a session looked at without a graphics card."""

    def test_in_the_unit_tests_the_merge_check_and_githubs_ci(self):
        line = "python3 scripts/test_web_xr_start.py"
        root = HERE.parent
        unit = (root / "Makefile").read_text().split("\ntest-unit:", 1)[1].split("\n\n", 1)[0]
        self.assertIn("\t" + line, unit)
        extra = (HERE / "merge_check.py").read_text().split("EXTRA_A = [", 1)[1].split("EXTRA_B", 1)[0]
        self.assertIn(line, extra)
        self.assertIn("OCW_NEED_NODE=1 " + line, (root / ".github/workflows/ci.yml").read_text())


if __name__ == "__main__":
    unittest.main()
