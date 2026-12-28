"""Tests of the build priority setting (dashboard 1.18.0, spec 11.2 *Build
priority*): the dashboard's choice in build-machines.toml and its precedence
over machines.toml and the OS default, the POST API, the log, and "apply to
running jobs" (priority_apply.py) – the POSIX snippet is run for real on a
child process of this test."""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.request
from http.server import ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import answers  # noqa: E402
import build_machines as bm  # noqa: E402
import dashboard as d  # noqa: E402
import priority_apply as pa  # noqa: E402

MACHINES = """\
[defaults]
port = 22

[[machine]]
name = "marge"
os = "linux"
host = "marge.example.lan"

[[machine]]
name = "tuned"
os = "linux"
priority = "low"
nice = 10
host = "tuned.example.lan"

[[machine]]
name = "win"
os = "windows"
host = "win.example.lan"

[[machine]]
name = "mac"
os = "macos"
host = "mac.example.lan"
"""


def machines():
    defaults, ms = d.parse_machines(MACHINES)
    return [d.Machine(m, defaults, Path("/cfg")) for m in ms]


class PrecedenceTest(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp())
        self.bm = bm.BuildMachines(self.dir / bm.FILE_NAME, self.dir / "log")
        self.ms = {m.name: m for m in machines()}

    def tearDown(self):
        shutil.rmtree(self.dir)

    def eff(self, name):
        p = self.bm.effective(self.ms[name])["priority"]
        return p["level"], p["source"], p["nice"], p["dashboard"]

    def test_without_a_choice_machines_toml_then_the_os_default(self):
        self.assertEqual(self.eff("marge"), ("normal", "default", 15, False))
        self.assertEqual(self.eff("mac"), ("low", "default", 15, False))
        self.assertEqual(self.eff("tuned"), ("low", "machines.toml", 10, False))

    def test_dashboard_choice_wins_and_clears(self):
        self.bm.update(self.ms["mac"], priority="normal")
        self.assertEqual(self.eff("mac"), ("normal", "dashboard", 15, True))
        self.bm.update(self.ms["tuned"], priority="background")
        # machines.toml's nice belongs to machines.toml's level
        self.assertEqual(self.eff("tuned"), ("background", "dashboard", 19, True))
        self.bm.update(self.ms["tuned"], nice=7)
        self.assertEqual(self.eff("tuned"), ("background", "dashboard", 7, True))
        self.bm.update(self.ms["tuned"], priority="default", nice="")
        self.assertEqual(self.eff("tuned"), ("low", "machines.toml", 10, False))
        self.bm.update(self.ms["mac"], priority="default")
        self.assertEqual(self.eff("mac"), ("low", "default", 15, False))

    def test_a_nice_alone_keeps_the_level(self):
        self.bm.update(self.ms["tuned"], nice=3)
        self.assertEqual(self.eff("tuned"), ("low", "dashboard", 3, True))
        self.bm.update(self.ms["marge"], nice=5)
        self.assertEqual(self.eff("marge"), ("normal", "dashboard", 5, True))

    def test_stored_in_the_file_like_slots_and_slots_stay_alone(self):
        self.bm.update(self.ms["marge"], priority="low", nice=12)
        text = self.bm.path.read_text()
        self.assertIn('priority = "low"', text)
        self.assertIn("nice = 12", text)
        self.assertNotIn("slots =", text, "a priority change pins no slot count")
        e = bm.parse(text)["marge"]
        self.assertEqual((e["priority"], e["nice"], e["slots"]), ("low", 12, None))
        self.assertEqual(self.bm.effective(self.ms["marge"])["slots_source"], "default")

    def test_validation_and_junk(self):
        for kw in ({"priority": "lowest"}, {"priority": 5}, {"nice": 20}, {"nice": -1}, {"nice": "x"}, {"nice": True}):
            with self.assertRaises(ValueError, msg=kw):
                self.bm.update(self.ms["marge"], **kw)
        self.assertFalse(self.bm.path.exists())
        junk = '[[machine]]\nname = "marge"\npriority = "lowest"\nnice = 99\n'
        e = bm.parse(junk)["marge"]
        self.assertEqual((e["priority"], e["nice"]), (None, None))

    def test_the_change_is_logged(self):
        self.bm.update(self.ms["mac"], priority="background", nice=18, by="Ada")
        line = json.loads(next((self.dir / "log").glob("*/" + bm.LOG_NAME)).read_text().splitlines()[-1])
        self.assertEqual(line["changes"]["priority"], ["low (nice 15, default)", "background (nice 18, dashboard)"])
        self.assertEqual(line["by"], "Ada")

    def test_a_deploy_server_has_none(self):
        dep = d.Machine({"name": "srv", "roles": ["deploy"], "host": "x"}, {}, Path("/cfg"))
        self.assertIsNone(self.bm.effective(dep)["priority"])
        with self.assertRaises(ValueError):
            self.bm.update(dep, priority="low")

    def test_the_status_carries_it(self):
        self.bm.update(self.ms["mac"], priority="normal")
        states = d.apply_settings([{"name": n} for n in self.ms], list(self.ms.values()), self.bm)
        by = {s["name"]: s["priority"] for s in states}
        self.assertEqual((by["mac"]["level"], by["mac"]["source"], by["mac"]["config"]["level"]), ("normal", "dashboard", "low"))
        self.assertEqual(by["marge"]["source"], "default")


class ApplyOutputTest(unittest.TestCase):
    def test_snippets_per_os(self):
        self.assertIn("ionice -c3", pa.snippet("linux", "low", None))
        self.assertIn("ionice -c2 -n4", pa.snippet("linux", "normal", None))
        self.assertIn("want=15", pa.snippet("linux", "low", None))
        self.assertIn("want=19", pa.snippet("linux", "background", None))
        self.assertIn("want=4", pa.snippet("linux", "low", 4))
        self.assertIn("want=0", pa.snippet("linux", "normal", 9))
        self.assertIn("os=macos", pa.snippet("macos", "background", None))
        self.assertIn("taskpolicy -b -p", pa.snippet("macos", "background", None))
        w = pa.snippet("Windows", "low", None)
        self.assertIn("$class = 'BelowNormal'", w)
        self.assertIn("'Idle'", pa.snippet("windows", "background", None))
        self.assertEqual(w.count("{"), w.count("}"))
        with self.assertRaises(ValueError):
            pa.snippet("linux", "lowest", None)

    def test_parse_and_summary(self):
        r = pa.parse_output("@@error nope\n@@result total=5 changed=3 unchanged=1 failed=1\r\n")
        self.assertEqual((r["total"], r["changed"], r["unchanged"], r["failed"], r["errors"]), (5, 3, 1, 1, ["nope"]))
        self.assertIn("1 refused", pa.summary(dict(r, error="")))
        self.assertIn("no running jobs", pa.summary({"total": 0, "error": ""}))
        res = pa.apply_to_running(machines()[0], "low", None, lambda m, s, t: "garbage")
        self.assertIn("no result", res["error"])

        def boom(m, s, t):
            raise RuntimeError("timeout after 40 s")

        res = pa.apply_to_running(machines()[0], "low", None, boom)
        self.assertEqual((res["total"], res["error"]), (None, "timeout after 40 s"))


@unittest.skipUnless(sys.platform.startswith("linux") and shutil.which("ionice"), "Linux with ionice")
class RealSnippetTest(unittest.TestCase):
    """The POSIX snippet on real processes: a marked job (and its child) is
    re-prioritised, an unmarked process is left alone."""

    def ni(self, pid):
        return int(subprocess.run(["ps", "-o", "ni=", "-p", str(pid)], capture_output=True, text=True).stdout)

    def run_snippet(self, level, tasks):
        script = pa.snippet("linux", level, None)
        out = subprocess.run(["/bin/sh", "-c", script], capture_output=True, text=True,
                             env=dict(os.environ, OCW_TASKS_TMP=str(tasks.parent)), timeout=30).stdout
        return pa.parse_output(out)

    def test_marked_job_changes_and_others_do_not(self):
        tasks = Path(tempfile.mkdtemp()) / "ocw-tasks"
        tasks.mkdir()
        # the job: a shell with a child, like a run's shell and its cargo
        job = subprocess.Popen(["/bin/sh", "-c", "sleep 60 & wait"])
        other = subprocess.Popen(["sleep", "60"])
        try:
            time.sleep(0.5)
            (tasks / ("%d-1.json" % job.pid)).write_text('{"state":"running"}')
            before_other = self.ni(other.pid)
            r = self.run_snippet("background", tasks)
            self.assertEqual((r["total"], r["changed"], r["failed"]), (2, 2, 0), r)
            self.assertEqual(self.ni(job.pid), 19)
            self.assertEqual(self.ni(other.pid), before_other, "a process without a task file is never touched")
            kids = subprocess.run(["pgrep", "-P", str(job.pid)], capture_output=True, text=True).stdout.split()
            self.assertTrue(kids and all(self.ni(int(k)) == 19 for k in kids))
            r = self.run_snippet("background", tasks)
            self.assertEqual((r["changed"], r["unchanged"]), (0, 2), "a second apply changes nothing")
            if os.geteuid() != 0:
                # raising it back needs a privilege: refused, reported, not fatal
                r = self.run_snippet("normal", tasks)
                self.assertGreaterEqual(r["failed"], 1, r)
                self.assertTrue(r["errors"])
        finally:
            subprocess.run(["pkill", "-P", str(job.pid)], capture_output=True)
            for p in (job, other):
                p.kill()
                p.wait()
            shutil.rmtree(tasks)


class ApplyApiTest(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp())
        dash = d.Dashboard(machines(), use_control=False)
        dash.build_machines = bm.BuildMachines(self.dir / bm.FILE_NAME, self.dir / "log")
        dash.token = answers.load_token(self.dir / "dashboard-token")
        self.calls = []

        def applier(m, level, nice):
            self.calls.append((m.name, level, nice))
            return {"machine": m.name, "level": level, "nice": nice, "total": 3, "changed": 2, "unchanged": 0,
                    "failed": 1, "errors": [], "error": "", "summary": "3 processes: 2 changed, 1 refused"}

        dash.priority_applier = applier
        self.dash = dash
        self.srv = ThreadingHTTPServer(("127.0.0.1", 0), d.make_handler(dash))
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()
        self.base = "http://127.0.0.1:%d" % self.srv.server_address[1]

    def tearDown(self):
        self.srv.shutdown()
        self.srv.server_close()
        shutil.rmtree(self.dir)

    def post(self, body, token="auto"):
        headers = {"Content-Type": "application/json", answers.TOKEN_HEADER: self.dash.token if token == "auto" else token}
        r = urllib.request.Request(self.base + "/api/machines", data=json.dumps(body).encode(), headers=headers, method="POST")
        try:
            with urllib.request.urlopen(r, timeout=10) as resp:
                return resp.status, json.loads(resp.read())
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read() or b"{}")

    def test_set_without_apply_changes_only_new_jobs(self):
        code, res = self.post({"machine": "marge", "priority": "low", "nice": 12})
        self.assertEqual((code, res["settings"]["priority"]["level"], res["settings"]["priority"]["nice"]), (200, "low", 12))
        self.assertNotIn("applied", res)
        self.assertEqual(self.calls, [])

    def test_set_and_apply_logs_an_event(self):
        code, res = self.post({"machine": "marge", "priority": "background", "apply_running": True, "by": "Ada"})
        self.assertEqual(code, 200)
        self.assertEqual(self.calls, [("marge", "background", 19)])
        self.assertEqual(res["applied"]["failed"], 1)
        lines = [json.loads(x) for x in next((self.dir / "log").glob("*/" + bm.LOG_NAME)).read_text().splitlines()]
        self.assertEqual([x.get("kind") for x in lines], [None, "priority-apply"])
        ev = lines[-1]
        self.assertEqual((ev["machine"], ev["by"], ev["processes"], ev["failed"]), ("marge", "Ada", 3, 1))

    def test_apply_alone_uses_the_effective_priority(self):
        code, res = self.post({"machine": "mac", "apply_running": True})
        self.assertEqual((code, self.calls), (200, [("mac", "low", 15)]))
        self.assertFalse(self.dash.build_machines.path.exists(), "nothing stored by an apply alone")

    def test_token_and_validation(self):
        self.assertEqual(self.post({"machine": "marge", "priority": "low", "apply_running": True}, "wrong")[0], 403)
        for body in ({"machine": "marge", "priority": "lowest"}, {"machine": "marge", "nice": 40},
                     {"machine": "marge", "nice": "5; rm -rf /"}, {"machine": "marge", "priority": ["low"]}):
            self.assertEqual(self.post(body)[0], 400, body)
        self.assertEqual(self.calls, [])
        self.assertFalse(self.dash.build_machines.path.exists())


if __name__ == "__main__":
    unittest.main()
