#!/usr/bin/env python3
"""scripts/ci-status.sh and the *GitHub CI* panel (spec 11.2 *GitHub's CI is
watched*; dashboard 1.33.0), with a stand-in `gh` that prints canned answers:
passing, failing, running, no gh, GitHub not reachable, and a failure that
repeats must not make a second event or incident."""

from __future__ import annotations

import datetime
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(REPO / "scripts"))

import ci_status as cs  # noqa: E402
import dashboard as d  # noqa: E402
import github_ci as gc  # noqa: E402

# Reads canned.json beside it: {"runs": [...], "jobs": {run: [...]}, "logs":
# {job: text}, "notes": {job: [annotation messages]}, "error": text}; counts its calls in calls.txt.
FAKE_GH = """#!%s
import json, pathlib, re, sys
here = pathlib.Path(__file__).parent
c, a = json.loads((here / "canned.json").read_text()), sys.argv[1:]
with open(here / "calls.txt", "a") as f: f.write(" ".join(a) + "\\n")
if c.get("error"):
    sys.exit(c["error"])
opt = lambda n: a[a.index(n) + 1] if n in a else None
if a[:2] == ["run", "list"]:
    if opt("--commit"):
        rs = [r for r in c["runs"] if r["headSha"] == opt("--commit")]
    elif opt("--workflow") != "ci.yml":
        sys.exit("could not find any workflows named " + opt("--workflow"))
    else:
        rs = c["runs"]
    print(json.dumps(rs[:int(opt("--limit"))]))
elif m := re.search(r"runs/(\\d+)/jobs", a[1]):
    print(json.dumps({"jobs": c["jobs"][m[1]]}))
elif m := re.search(r"check-runs/(\\d+)/annotations", a[1]):
    print(json.dumps([{"annotation_level": "failure", "message": x} for x in c["notes"].get(m[1], [])]))
elif m := re.search(r"jobs/(\\d+)/logs", a[1]):
    if m[1] not in c["logs"]: sys.exit("gh: Gone (HTTP 410)")
    print(c["logs"][m[1]])
""" % sys.executable

LOG = "\n".join("2026-12-25T10:34:43.2174561Z " + x for x in [
    "##[group]Run make deps", "error: harmless, in an earlier step", "##[endgroup]",
    "##[group]Run make web", "make web", "##[endgroup]", "\x1b[1m\x1b[92m   Compiling\x1b[0m thiserror v2.0.21",
    "\x1b[1m\x1b[91merror\x1b[0m\x1b[1m: function `f` is never used\x1b[0m", "  --> src/a.rs:325:26 ghp_abcdefghijklmnop1234",
    *["  note %d" % i for i in range(30)], "##[error]Process completed with exit code 2.", "Post job cleanup.",
    "error: after the job"])


def run(n: int, conclusion: str = "failure", status: str = "completed") -> dict:
    return {"databaseId": 1000 + n, "number": n, "headSha": "%040x" % n, "status": status, "conclusion": conclusion,
            "createdAt": "2026-12-%02dT10:00:00Z" % n, "updatedAt": "2026-12-%02dT10:40:00Z" % n,
            "url": "https://github.com/o/r/actions/runs/%d" % (1000 + n), "displayTitle": "t", "workflowName": "CI"}


def job(i: int, name: str = "web", conclusion: str = "failure") -> dict:
    return {"id": i, "name": name, "conclusion": conclusion, "html_url": "u",
            "steps": [{"name": "Set up", "conclusion": "success"}, {"name": "Build", "conclusion": conclusion}]}


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        # a scratch checkout with the script, one workflow and its own state
        self.repo, self.bin = self.tmp / "repo", self.tmp / "bin"
        (self.repo / ".github" / "workflows").mkdir(parents=True)
        (self.repo / ".github" / "workflows" / "ci.yml").write_text("name: CI\non: push\n")
        (self.repo / "scripts").mkdir()
        for f in ("ci-status.sh", "ci_status.py"):
            shutil.copy(REPO / "scripts" / f, self.repo / "scripts" / f)
        self.bin.mkdir()
        (self.bin / "gh").write_text(FAKE_GH)
        (self.bin / "gh").chmod(0o755)
        self.dir = self.repo / "test-output" / "ci-status"

    def can(self, runs=(), jobs=None, logs=None, error=None):
        (self.bin / "canned.json").write_text(json.dumps(
            {"runs": sorted(runs, key=lambda r: -r["number"]), "jobs": jobs or {}, "logs": logs or {}, "error": error}))

    def failing(self, *numbers, log=LOG, **kw):
        self.can([run(1, "success")] + [run(n) for n in numbers], {str(1000 + n): [job(7), job(8, "linux", "success")]
                                                                   for n in numbers}, {"7": log}, **kw)

    def sh(self, *args, path=None):
        env = dict(os.environ, PATH=path or "%s:%s" % (self.bin, os.environ["PATH"]), OCW_CI_STATUS_DIR=str(self.dir))
        r = subprocess.run([str(self.repo / "scripts" / "ci-status.sh"), *args], capture_output=True, text=True, env=env)
        self.assertNotIn("Traceback", r.stderr)
        return r.returncode, r.stdout

    def events(self):
        return [e["event"] for e in gc._rows(self.dir / "events.jsonl")]

    def calls(self):
        p = self.bin / "calls.txt"
        n = len(p.read_text().splitlines()) if p.exists() else 0
        p.unlink(missing_ok=True)
        return n


class ScriptTest(Base):
    def test_pass(self):
        self.can([run(1), run(2, "success"), run(3, "cancelled")])
        code, out = self.sh()
        self.assertEqual(code, 0)
        self.assertIn("CI: passed – run 2 of ", out)
        self.assertEqual(self.events(), [])

    def test_failure_since_when_and_why(self):
        self.failing(2, 3, 4)
        code, out = self.sh()
        self.assertEqual(code, 1)
        self.assertIn("CI: FAILED – run 4 of ", out)
        self.assertIn("run 2): 3 runs in a row", out)
        self.assertIn('job web, step "Build":\n    error: function `f` is never used\n      --> src/a.rs', out)
        self.assertNotIn("linux", out)
        self.assertNotIn("harmless", out)
        self.assertNotIn("after the job", out)
        self.assertNotIn("ghp_", out)
        self.assertNotIn("\x1b", out)
        self.assertEqual(len(json.loads((self.dir / "latest.json").read_text())["workflows"][0]["jobs"][0]["lines"]), 15)

    def test_the_same_failure_is_one_event_and_its_log_is_read_once(self):
        self.failing(2)
        self.sh()
        self.calls()
        self.assertEqual(self.sh()[0], 1)
        self.assertEqual(self.calls(), 1)  # the list only
        self.failing(2, 3, log=LOG.replace("325:26", "330:26"))
        self.sh()
        self.assertEqual(self.events(), ["failed"])

    def test_new_cause_and_pass_again(self):
        self.failing(2)
        self.sh()
        self.failing(2, 3, log=LOG.replace("`f` is never used", "`g` is missing"))
        self.sh()
        self.can([run(1, "success"), run(2), run(3)], {"1003": [job(7)]}, {})  # its log is gone: no new cause
        self.sh()
        self.can([run(3), run(4, "success")])
        self.assertEqual(self.sh()[0], 0)
        self.sh()
        self.assertEqual(self.events(), ["failed", "new-cause", "passed"])

    def test_a_newer_run_is_named_and_changes_nothing(self):
        self.failing(2)
        c = json.loads((self.bin / "canned.json").read_text())
        c["runs"].insert(0, run(3, "", "in_progress"))
        (self.bin / "canned.json").write_text(json.dumps(c))
        code, out = self.sh()
        self.assertEqual(code, 1)
        self.assertIn("a newer run is running: run 3", out)

    def test_an_unreadable_log_still_names_the_job(self):
        self.can([run(2)], {"1002": [job(7)]}, {})
        code, out = self.sh()
        self.assertEqual(code, 1)
        self.assertIn('job web, step "Build":\n    (its log could not be read', out)

    def test_github_out_of_reach_keeps_the_last_answer(self):
        self.failing(2)
        self.sh()
        self.failing(2, error="error connecting to api.github.com")
        code, out = self.sh()
        self.assertEqual(code, 2)
        self.assertIn("GitHub could not be asked: error connecting", out)
        self.assertIn("CI: FAILED – run 2", out)
        self.failing(2)
        self.sh()
        self.assertEqual(self.events(), ["failed"])

    def test_no_gh(self):
        only = self.tmp / "only"
        only.mkdir()
        for t in ("bash", "env", "dirname", "python3", "git"):
            (only / t).symlink_to(shutil.which(t))
        code, out = self.sh(path=str(only))
        self.assertEqual(code, 2)
        self.assertIn("gh is not installed", out)

    def test_quiet_and_json(self):
        self.failing(2)
        self.assertEqual(self.sh("--quiet"), (1, ""))
        code, out = self.sh("--json")
        self.assertEqual((code, json.loads(out)["exit"], json.loads(out)["changes"]), (1, 1, []))

    def test_since_landing(self):
        self.can([run(1, "success"), run(2), run(3, "", "queued")], {"1002": [job(7)]}, {"7": LOG})
        for n, code, word in ((1, 0, "passed"), (2, 1, "never used"), (3, 3, "not finished yet"), (9, 3, "no run of this commit")):
            got, out = self.sh("--since-landing", "%040x" % n)
            self.assertEqual(got, code)
            self.assertIn(word, out)
        self.assertEqual(self.events(), [])  # main's own state is not touched
        self.can(error="offline")
        self.assertEqual(self.sh("--since-landing", "%040x" % 1)[0], 2)

    def test_a_timeout_step_gives_githubs_words(self):
        self.assertEqual(cs.error_lines("##[group]Run apt\nGet:1 x\n##[error]The action 'apt' has timed out after 20 minutes."),
                         ["The action 'apt' has timed out after 20 minutes."])


class PanelTest(Base):
    def setUp(self):
        super().setUp()
        self.log = self.tmp / "build-log"
        self.now = datetime.datetime.now().timestamp()
        self.asked = 0
        self.ci = gc.GithubCi(self.repo, self.log, run=self.ask, clock=lambda: self.now)

    def ask(self, repo):
        self.asked += 1
        return self.sh("--quiet")[0]

    def incidents(self):
        return [r["kind"] for p in sorted(self.log.glob("*/incidents.jsonl")) for r in gc._rows(p)]

    def test_a_failure_is_an_alert_and_one_incident(self):
        self.failing(2)
        self.ci.tick()
        for _ in range(3):
            self.now += gc.POLL_S + 60
            self.ci.tick()
        self.assertEqual(self.asked, 4)
        self.assertEqual(self.incidents(), ["github-ci-failed"])
        status = gc.add_status({"alerts": [{"text": "x"}]}, self.ci)
        self.assertEqual(status["github_ci"]["level"], "bad")
        self.assertEqual(status["github_ci"]["workflows"][0]["jobs"],
                         [{"job": "web", "step": "Build", "error": "error: function `f` is never used"}])
        self.assertEqual([a.get("level") for a in status["alerts"]], [None, "bad"])
        self.assertIn("job web – error: function `f` is never used", status["alerts"][1]["text"])
        self.assertIn("FAILED", "\n".join(gc.text(status["github_ci"])))
        self.can([run(2), run(3, "success")])
        self.now += gc.POLL_S + 60
        self.ci.tick()
        self.assertEqual(self.incidents(), ["github-ci-failed", "github-ci-passed"])
        self.assertEqual(gc.add_status({}, self.ci)["alerts"], [])

    def test_incidents_come_back_after_the_collector_rewrote_the_file(self):
        self.failing(2)
        self.ci.tick()
        p = next(self.log.glob("*/incidents.jsonl"))
        p.write_text('{"time": "01:00:00", "kind": "disk-full", "text": "x"}\n')
        self.ci.tick()
        self.ci.tick()
        self.assertEqual(self.incidents(), ["disk-full", "github-ci-failed"])

    def test_not_more_often_than_every_15_minutes_also_after_a_restart(self):
        self.can([run(1, "success")])
        self.assertTrue(self.ci.tick())
        self.now += gc.POLL_S - 120
        self.assertFalse(self.ci.tick())
        self.assertFalse(gc.GithubCi(self.repo, None, run=self.ask, clock=lambda: self.now).tick())
        self.now += 180
        self.assertTrue(self.ci.tick())

    def test_backs_off_and_tells_when_github_stays_silent(self):
        self.can(error="API rate limit exceeded")
        self.ci.tick()
        self.assertEqual(self.ci.wait, 2 * gc.POLL_S)
        self.now += gc.POLL_S + 60
        self.assertFalse(self.ci.tick())
        self.assertEqual(gc.add_status({}, self.ci)["alerts"][0]["level"], "warn")
        self.can([run(1, "success")])
        self.now += gc.POLL_S
        self.assertTrue(self.ci.tick())
        self.assertEqual((self.ci.wait, gc.add_status({}, self.ci)["alerts"]), (gc.POLL_S, []))
        # The watch itself stopped answering, without an error of its own.
        self.now += gc.SILENT_S + 60
        self.assertEqual(gc.add_status({}, self.ci)["alerts"][0]["level"], "warn")

    def test_a_broken_script_never_stops_the_dashboard(self):
        def boom(repo):
            raise OSError("no such file")
        ci = gc.GithubCi(self.repo, self.log, run=boom, clock=lambda: self.now)
        ci.safe_tick()
        self.assertIn("no such file", ci.status()["error"])

    def test_status_and_page_carry_it(self):
        dash = d.Dashboard([], 5, False)
        self.failing(2)
        self.ci.tick()
        dash.github_ci = self.ci
        self.assertEqual(dash.snapshot()["github_ci"]["level"], "bad")
        self.assertIn("renderGithubCi(st.github_ci)", (HERE / "index.html").read_text())


# GitHub's answers of run 1094 of 2026-12-27, shortened.
NOT_ACQUIRED = ["The job was not acquired by Runner of type hosted even after multiple attempts",
                "Due to capacity constraints, jobs targeting macOS arm64 runners may experience longer queue times."]
BY_PERSON = ["The run was canceled by @someone.", "The operation was canceled."]


def lost(i: int, name: str) -> dict:
    return {"id": i, "name": name, "conclusion": "cancelled", "html_url": "u", "steps": []}


class NoRunnerTest(Base):
    SHA = "%040x" % 2

    def lost_run(self, *more, notes=NOT_ACQUIRED, names=("macos-app", "build-check (macos-latest)"), conclusion="failure"):
        jobs = [lost(20 + i, n) for i, n in enumerate(names)] + [job(8, "linux", "success"), *more]
        c = {"runs": [run(2, conclusion), run(1, "success")], "jobs": {"1002": jobs}, "logs": {"7": LOG},
             "notes": {str(20 + i): notes for i in range(len(names))}, "error": None}
        (self.bin / "canned.json").write_text(json.dumps(c))

    def record(self, result: str, sha: str = SHA):
        d_ = self.repo / "test-output" / "checks" / "mac-local"
        d_.mkdir(parents=True, exist_ok=True)
        (d_ / (sha + ".json")).write_text(json.dumps({"sha": sha, "result": result}))

    def test_no_runner(self):
        for conclusion in ("failure", "cancelled"):
            self.lost_run(conclusion=conclusion)
            code, out = self.sh()
            self.assertEqual(code, 4)
            self.assertIn("CI: NO RUNNER - run 2 of %s: macos-app, build-check (macos-latest) never got a machine "
                          "at GitHub; everything else passed\n" % self.SHA[:10], out)
            self.assertNotIn("FAILED", out)
            got, out = self.sh("--since-landing", self.SHA)
            self.assertEqual(got, 4)
            self.assertIn("NO RUNNER - run 2", out)
        self.assertEqual(self.events(), [])

    def test_no_runner_with_a_pass_on_our_mac(self):
        self.lost_run()
        self.assertEqual(self.sh()[0], 4)
        self.record("pass")
        for args in ((), ("--since-landing", self.SHA)):
            code, out = self.sh(*args)
            self.assertEqual(code, 0)
            self.assertIn("never got a machine at GitHub; everything else passed; passed on our own Mac", out)
        self.assertEqual(self.events(), [])

    def test_a_fail_on_our_mac(self):
        self.lost_run()
        self.record("fail")
        for args in ((), ("--since-landing", self.SHA)):
            code, out = self.sh(*args)
            self.assertEqual(code, 1)
            self.assertIn("failed on our own Mac", out)
        self.assertEqual(self.events(), ["failed"])
        self.record("pass")
        self.assertEqual(self.sh()[0], 0)
        self.assertEqual(self.events(), ["failed", "passed"])

    def test_a_real_failure_beside_a_no_runner_job(self):
        self.lost_run(job(7))
        self.record("pass")
        for args in ((), ("--since-landing", self.SHA)):
            code, out = self.sh(*args)
            self.assertEqual(code, 1)
            self.assertIn('job web, step "Build":', out)
            self.assertNotIn("NO RUNNER", out)

    def test_cancelled_by_a_person_or_after_steps_is_not_no_runner(self):
        self.lost_run(notes=BY_PERSON)
        code, out = self.sh()
        self.assertEqual(code, 1)  # as before: GitHub calls the run failed
        self.assertNotIn("NO RUNNER", out)
        self.lost_run(notes=BY_PERSON, conclusion="cancelled")
        code, out = self.sh()
        self.assertEqual(code, 0)  # no result: the run before counts
        self.assertIn("CI: passed – run 1", out)
        self.lost_run(job(9, "wasm", "cancelled"), conclusion="cancelled")  # steps ran
        self.assertIn("CI: passed – run 1", self.sh()[1])

    def test_our_mac_does_not_stand_in_for_other_machines(self):
        self.lost_run(names=("build-check (windows-latest)",))
        self.record("pass")
        code, out = self.sh()
        self.assertEqual(code, 4)
        self.assertNotIn("our own Mac", out)

    def test_an_open_failure_is_reported_passed_after_a_no_runner_run(self):
        self.failing(2)
        self.sh()
        self.can([run(1, "success"), run(2), run(3)], {"1002": [job(7)], "1003": [lost(20, "macos-app")]})
        c = json.loads((self.bin / "canned.json").read_text())
        c["notes"] = {"20": NOT_ACQUIRED}
        (self.bin / "canned.json").write_text(json.dumps(c))
        self.assertEqual(self.sh()[0], 4)
        self.record("pass", "%040x" % 3)
        self.assertEqual(self.sh()[0], 0)
        self.assertEqual(self.events(), ["failed", "passed"])

    def test_the_panel_is_amber_then_green_then_red_at_once(self):
        now = datetime.datetime.now().timestamp()
        ci = gc.GithubCi(self.repo, None, run=lambda repo: self.sh("--quiet")[0], clock=lambda: now)
        self.lost_run()
        ci.tick()
        self.assertEqual(ci.wait, gc.POLL_S)  # an answer, no back-off
        status = gc.add_status({}, ci)
        self.assertEqual((status["github_ci"]["level"], status["alerts"]), ("warn", []))
        self.assertIn("no runner", "\n".join(gc.text(status["github_ci"])))
        self.record("pass")
        ci.refresh()  # GitHub is not asked again
        self.assertEqual(gc.add_status({}, ci)["github_ci"]["level"], "ok")
        self.record("fail")
        ci.refresh()
        status = gc.add_status({}, ci)
        self.assertEqual(status["github_ci"]["level"], "bad")
        self.assertIn("failed on our own Mac", status["alerts"][0]["text"])


# A stand-in remote.sh: `enabled` and `run` answer what fake.json says.
FAKE_REMOTE = """#!%s
import json, os, pathlib, sys
c = json.loads(pathlib.Path(os.environ["FAKE"]).read_text())
if sys.argv[2] == "enabled":
    sys.exit(c.get("enabled", 0))
with open(os.environ["FAKE"] + ".calls", "a") as f:
    f.write(json.dumps([os.getcwd(), os.environ.get("OCW_REMOTE_CHECKOUT"), sys.argv[1:]]) + "\\n")
print(c.get("out", ""))
sys.exit(c.get("exit", 0))
""" % sys.executable


class MacLocalTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        self.repo = self.tmp / "repo"
        (self.repo / "scripts").mkdir(parents=True)
        shutil.copy(REPO / "scripts" / "ci-mac-local.sh", self.repo / "scripts")
        (self.repo / "scripts" / "remote.sh").write_text(FAKE_REMOTE)
        (self.repo / "scripts" / "remote.sh").chmod(0o755)
        self.env = {k: v for k, v in os.environ.items() if k != "OCW_CI_STATUS_DIR" and not k.startswith("GIT_")}
        self.env.update(FAKE=str(self.tmp / "fake.json"), TMPDIR=str(self.tmp / "t"))
        for a in (["init", "-q"], ["add", "."], ["-c", "user.name=Ada Rider", "-c", "user.email=ada@example.org",
                                                  "commit", "-qm", "x"]):
            subprocess.run(["git", *a], cwd=str(self.repo), env=self.env, check=True)
        self.sha = subprocess.run(["git", "rev-parse", "HEAD"], cwd=str(self.repo), env=self.env,
                                  capture_output=True, text=True).stdout.strip()

    def go(self, **fake):
        (self.tmp / "fake.json").write_text(json.dumps(fake))
        (self.repo / "untracked.rs").write_text("never sent")
        r = subprocess.run([str(self.repo / "scripts" / "ci-mac-local.sh"), self.sha], env=self.env,
                           capture_output=True, text=True)
        p = self.repo / "test-output" / "checks" / "mac-local" / (self.sha + ".json")
        rec = json.loads(p.read_text()) if p.exists() else None
        p.unlink(missing_ok=True)
        return r.returncode, rec

    def test_records_pass_and_fail_from_a_clean_worktree(self):
        code, rec = self.go(out="@@ocw-mac-local clippy=0 app=0")
        self.assertEqual((code, rec["result"], rec["sha"]), (0, "pass", self.sha))
        code, rec = self.go(out="@@ocw-mac-local clippy=101 app=0", exit=1)
        self.assertEqual((code, rec["result"], rec["clippy_exit"], rec["app_exit"]), (1, "fail", 101, 0))
        cwd, checkout, args = json.loads((self.tmp / "fake.json.calls").read_text().splitlines()[0])
        self.assertEqual((checkout, args[:2]), ("mac-check", ["macos", "run"]))
        self.assertNotEqual(Path(cwd), self.repo)
        self.assertFalse((Path(cwd) / "untracked.rs").exists())

    def test_nothing_is_recorded_when_the_mac_did_not_run_it(self):
        self.assertEqual(self.go(enabled=3), (2, None))
        for code in (3, 75, 255, 12):
            self.assertEqual(self.go(exit=code), (2, None))

    def test_it_runs_what_the_workflow_runs(self):
        ci = (REPO / ".github" / "workflows" / "ci.yml").read_text()
        sh = (REPO / "scripts" / "ci-mac-local.sh").read_text()
        for cmd in ("cargo clippy --workspace --all-targets", "scripts/build-macos-app.sh target/macos"):
            self.assertIn("run: " + cmd, ci)
            self.assertIn(cmd, sh)
        self.assertIn("RUSTFLAGS: -D warnings", ci)
        self.assertIn("RUSTFLAGS='-D warnings'", sh)


if __name__ == "__main__":
    unittest.main()
