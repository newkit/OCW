#!/usr/bin/env python3
"""Tests of scripts/merge_queue.py (spec 11.2 *Batched merges*): the queue
file and its events, batch assembly in a scratch git repo with a conflicting
branch taken out, the `| next |` rows numbered once in queue order, and whole
batches with fake checks and pushes (pass, flaky, failing twice → needs
bisect, main moved, the bisection hook's resolve)."""

import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import merge_queue as mq  # noqa: E402
import spec_version as sv  # noqa: E402

SPEC = """# Open Cycling World

Version 10.85 – November 2026

| Version | Change |
|---|---|
| 10.85 | **Workshop flicker** fixed. |
| 10.84 | **Mac kiosk** (11.6). |

## 1 Introduction

Text.

## 11.2 Build machines

- **Faster merges (v10.04).** Merge checks.
"""


def with_row(text, row):
    return text.replace("|---|---|\n", "|---|---|\n" + row + "\n", 1)


def git(cwd, *args, check=True):
    return subprocess.run(["git", *args], cwd=str(cwd), capture_output=True, text=True, check=check)


class QueueFile(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="ocw-merge-queue-test-")
        self.q = mq.Queue(Path(self.tmp.name) / "mq")

    def tearDown(self):
        self.tmp.cleanup()

    def test_add_orders_by_time_and_logs_events(self):
        self.q.add("feat-b", "b" * 40, now=200)
        self.q.add("feat-a", "a" * 40, now=100)
        d = self.q.load()
        self.assertEqual([e["branch"] for e in d["entries"]], ["feat-a", "feat-b"])
        self.assertEqual(mq.Queue.position(d, "feat-b"), 2)
        ev = self.q.events()
        self.assertEqual([e["event"] for e in ev], ["queued", "queued"])
        self.assertEqual(ev[0]["branch"], "feat-b")
        # the file is plain JSON others can read
        self.assertEqual(json.loads(self.q.file.read_text())["next_batch"], 1)

    def test_re_add_keeps_the_place_and_refuses_main(self):
        self.q.add("x", "1" * 40, now=1)
        self.q.add("y", "2" * 40, now=2)
        self.q.add("x", "3" * 40, now=3)
        d = self.q.load()
        self.assertEqual([(e["branch"], e["sha"][0]) for e in d["entries"]], [("x", "3"), ("y", "2")])
        for bad in ("main", "merge/batch-3", "a b", "x;rm"):
            with self.assertRaises(ValueError):
                self.q.add(bad, "0" * 40)

    def test_remove_and_batching_entries(self):
        self.q.add("x", "1" * 40, now=1)
        self.q.add("y", "2" * 40, now=2)
        mq._set_state(self.q, ["x"], "batching", 1)
        with self.assertRaises(ValueError):
            self.q.remove("x")
        with self.assertRaises(ValueError):
            self.q.add("x", "9" * 40)
        self.q.remove("y")
        self.assertEqual([e["branch"] for e in self.q.load()["entries"]], ["x"])
        with self.assertRaises(KeyError):
            self.q.remove("nope")
        self.assertEqual(self.q.events()[-1]["event"], "removed")

    def test_select_batch_cap_and_order(self):
        entries = [{"branch": "b%d" % i, "added": 10 - i, "state": "waiting"} for i in range(9)]
        entries[0]["state"] = "bisect"
        sel = mq.select_batch(entries, cap=6)
        self.assertEqual(len(sel), 6)
        self.assertEqual([e["branch"] for e in sel], ["b8", "b7", "b6", "b5", "b4", "b3"])
        self.assertEqual(mq.CAP, 6)
        self.assertEqual(mq.select_batch([], 6), [])

    def test_recover_entries_of_a_dead_batch(self):
        self.q.add("x", "1" * 40, now=1)
        mq._set_state(self.q, ["x"], "batching", 4)
        self.q.write_batch({"id": 4, "state": "checking", "pid": 12345})
        self.assertEqual(self.q.recover(alive=lambda p: True), [])
        self.assertEqual(self.q.recover(alive=lambda p: False), ["x"])
        self.assertEqual(self.q.load()["entries"][0]["state"], "waiting")
        self.assertEqual(self.q.batch()["state"], "abandoned")

    def test_snapshot(self):
        self.q.add("x", "1" * 40, now=1)
        self.q.add("y", "2" * 40, now=2)
        mq._set_state(self.q, ["y"], "bisect", 3)
        self.q.event("rejected", branch="z", reason="conflicts with main", log="l")
        s = mq.snapshot(self.q.dir, alive=lambda p: False)
        self.assertEqual(s["waiting"], 1)
        self.assertEqual(s["startable"], 1)
        self.assertFalse(s["running"])
        self.assertEqual(s["needs_bisect"], [{"batch": 3, "branches": ["y"]}])
        self.assertEqual(s["rejected"][0]["branch"], "z")
        self.q.write_batch({"id": 5, "state": "error", "ended_ts": 1000.0})
        self.assertEqual(mq.snapshot(self.q.dir, now=1100)["backoff_until"], 1000.0 + mq.ERROR_BACKOFF_S)


class SpecOrder(unittest.TestCase):
    def test_several_next_rows_numbered_in_queue_order(self):
        # a union merge may leave the rows in any order: queue order wins
        t = with_row(with_row(with_row(SPEC, "| next | A first queued |"), "| next | C third |"), "| next | B second |")
        groups = [["| next | A first queued |"], ["| next | B second |"], ["| next | C third |"]]
        out, given = sv.renumber(sv.order_next(t, groups))
        self.assertEqual(given, ["10.88", "10.87", "10.86"])
        self.assertIn("| 10.86 | A first queued |", out)
        self.assertIn("| 10.87 | B second |", out)
        self.assertIn("| 10.88 | C third |", out)
        self.assertEqual([sv.numbers_of(out, g) for g in groups], [["10.86"], ["10.87"], ["10.88"]])
        rows = [ln for ln in out.splitlines() if ln.startswith("| 10.")]
        self.assertEqual(rows[0], "| 10.88 | C third |")

    def test_a_branch_with_two_rows_keeps_their_order_and_strays_stay_below(self):
        t = with_row(with_row(with_row(SPEC, "| next | stray |"), "| next | A2 |"), "| next | A1 |")
        t = with_row(t, "| next | B |")
        out = sv.order_next(t, [["| next | A1 |", "| next | A2 |"], ["| next | B |"]])
        self.assertEqual(sv.next_rows(out), ["| next | B |", "| next | A1 |", "| next | A2 |", "| next | stray |"])
        self.assertEqual(sv.order_next(SPEC, [["| next | x |"]]), SPEC)


class Scratch(unittest.TestCase):
    """A scratch repository with the ocw-spec driver; branches are local
    (Ctx remote=None: refs are the branch names, main is the base)."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="ocw-merge-queue-git-")
        root = Path(self.tmp.name)
        self.repo = root / "repo"
        self.repo.mkdir()
        git(self.repo, "init", "-q", "-b", "main")
        for k, v in (("user.email", "ada.rider@example.invalid"), ("user.name", "Ada Rider"),
                     ("commit.gpgsign", "false")):
            git(self.repo, "config", k, v)
        git(self.repo, "config", "merge.ocw-spec.driver",
            '"%s" "%s" merge-driver %%O %%A %%B %%L' % (sys.executable, HERE / "spec_version.py"))
        (self.repo / ".gitattributes").write_text("SPECIFICATION.md merge=ocw-spec\n")
        (self.repo / "SPECIFICATION.md").write_text(SPEC, encoding="utf-8")
        (self.repo / "code.txt").write_text("line 1\nline 2\nline 3\n")
        git(self.repo, "add", ".")
        git(self.repo, "commit", "-q", "-m", "base")
        git(self.repo, "checkout", "-q", "--detach")  # main is moved by refs only (like a push)
        self.hooks = FakeHooks()
        self.ctx = mq.Ctx(self.repo, root / "mq", root / "worktrees", hooks=self.hooks, remote=None)

    def tearDown(self):
        self.tmp.cleanup()

    def branch(self, name, row=None, files=None):
        git(self.repo, "checkout", "-q", "-b", name, "main")
        if row:
            p = self.repo / "SPECIFICATION.md"
            p.write_text(with_row(p.read_text(encoding="utf-8"), row), encoding="utf-8")
        for f, text in (files or {}).items():
            (self.repo / f).write_text(text)
        git(self.repo, "add", ".")
        git(self.repo, "commit", "-q", "-m", "work on " + name)
        git(self.repo, "checkout", "-q", "--detach", "main")

    def queue(self, *names):
        for i, n in enumerate(names):
            self.ctx.queue.add(n, git(self.repo, "rev-parse", n).stdout.strip(), now=100 + i)

    def main_log(self):
        return git(self.repo, "log", "--format=%s", "main").stdout.splitlines()


class FakeHooks:
    """merge_check: the results in order (a merge-check --merge that passes
    numbers the spec like the real one: land_spec); push: lands on the local
    main unless told to refuse first."""

    def __init__(self):
        self.checks = []
        self.pushes = []  # results in order: "ok" or "moved"
        self.calls = []
        self.gc = []
        self.catchup = []
        self.on_move = None
        self.guard_rc = 0
        self.full = []  # the full machines each check was told about

    def prepare(self, wt):
        self.calls.append(("prepare", wt.name))

    def merge_check(self, wt, log, full=()):
        rc = self.checks.pop(0) if self.checks else 0
        self.full.append(list(full))
        log.write_text("fake check exit %d\n" % rc)
        if rc == mq.merge_check.EXIT_MACHINE:
            log.write_text("%s %s\n" % (mq.merge_check.MACHINE_PROBLEM, "leela" if full else "marge"))
        self.calls.append(("check", rc))
        if rc == 0:
            spec = wt / "SPECIFICATION.md"
            out, given = sv.renumber(spec.read_text(encoding="utf-8"))
            if given:
                spec.write_text(out, encoding="utf-8")
                git(wt, "commit", "-q", "-m", "Spec: version numbers at landing (%s)" % ", ".join(given),
                    "--", "SPECIFICATION.md")
        return rc

    def failing_parts(self, wt):
        return ["tests-a"]

    def guard(self, wt, sha, old):
        return self.guard_rc, "guard"

    def push(self, wt, sha):
        what = self.pushes.pop(0) if self.pushes else "ok"
        if what == "moved":
            if self.on_move:
                self.on_move()
            return 1, " ! [rejected]        HEAD -> main (fetch first)"
        git(wt, "update-ref", "refs/heads/main", sha)
        return 0, "ok"

    def windows_catchup(self, wt, sha, name=""):
        self.catchup.append(sha)
        return getattr(self, "catchup_rc", 0), "out"

    def start_gc(self, branches, log):
        self.gc.extend(branches)
        return 0


class Assembly(Scratch):
    def test_conflicting_branch_is_taken_out_and_the_others_merge(self):
        self.branch("a", "| next | **A** |", {"a.txt": "a\n"})
        self.branch("clash-main", files={"code.txt": "line 1\nCHANGED by clash\nline 3\n"})
        git(self.repo, "checkout", "-q", "main")
        (self.repo / "code.txt").write_text("line 1\nchanged on main\nline 3\n")
        git(self.repo, "commit", "-q", "-am", "main moves")
        git(self.repo, "checkout", "-q", "--detach")
        self.branch("b", "| next | **B** |", {"b.txt": "b\n", "shared.txt": "from b\n"})
        self.branch("clash-b", files={"shared.txt": "from clash-b\n"})
        self.branch("c", "| next | **C** |", {"c.txt": "c\n"})
        wt = self.ctx.worktrees / "batch-1"
        git(self.repo, "worktree", "add", "-q", "-B", "merge/batch-1", str(wt), "main")
        self.ctx.queue._mk()
        merged, rejected = mq.assemble(self.ctx, wt, 1, ["a", "clash-main", "b", "clash-b", "nope", "c"])
        self.assertEqual([b for b, _ in merged], ["a", "b", "c"])
        rej = {r["branch"]: r for r in rejected}
        self.assertEqual(rej["clash-main"]["reason"], "conflicts with main")
        self.assertEqual(rej["clash-b"]["with"], ["b"])
        self.assertIn("conflicts with b of the batch", rej["clash-b"]["reason"])
        self.assertIn("shared.txt", rej["clash-b"]["files"])
        self.assertIn("not found", rej["nope"]["reason"])
        self.assertTrue(Path(rej["clash-b"]["log"]).is_file())
        # one merge commit per branch, the worktree clean
        log = git(wt, "log", "--first-parent", "--format=%p", "main..HEAD").stdout.splitlines()
        self.assertEqual(len(log), 3)
        self.assertTrue(all(len(parents.split()) == 2 for parents in log))  # merge commits: two parents each
        self.assertEqual(git(wt, "status", "--porcelain").stdout, "")
        # the three next rows merged by the driver without a conflict
        self.assertEqual(len(sv.next_rows((wt / "SPECIFICATION.md").read_text())), 3)


class Batches(Scratch):
    def test_batch_lands_in_queue_order_with_numbers(self):
        self.branch("a", "| next | **A** |", {"a.txt": "a\n"})
        self.branch("b", "| next | **B** |", {"b.txt": "b\n"})
        self.branch("clash", files={"a.txt": "other\n"})
        self.branch("c", "| next | **C** |", {"c.txt": "c\n"})
        self.queue("a", "b", "clash", "c")
        b = mq.run_batch(self.ctx)
        self.assertEqual(b["state"], "landed", b)
        self.assertEqual(b["merged"], ["a", "b", "c"])
        self.assertEqual([r["branch"] for r in b["rejected"]], ["clash"])
        spec = git(self.repo, "show", "main:SPECIFICATION.md").stdout
        self.assertIn("| 10.86 | **A** |", spec)
        self.assertIn("| 10.87 | **B** |", spec)
        self.assertIn("| 10.88 | **C** |", spec)
        self.assertEqual(sv.lint(spec, strict=True), [])
        ev = self.ctx.queue.events()
        landed = [e for e in ev if e["event"] == "landed"]
        self.assertEqual([(e["branch"], e["spec"]) for e in landed], [("a", ["10.86"]), ("b", ["10.87"]), ("c", ["10.88"])])
        self.assertTrue(all(e["main"] == b["sha"] for e in landed))
        rej = [e for e in ev if e["event"] == "rejected"]
        self.assertEqual(rej[0]["branch"], "clash")
        self.assertTrue(rej[0]["log"])
        self.assertEqual(self.ctx.queue.load()["entries"], [])  # landed and rejected leave the queue
        self.assertEqual(self.hooks.gc, ["a", "b", "c", "merge/batch-1"])
        self.assertEqual(self.hooks.catchup, [s for _, s in b["merged_shas"]])
        self.assertFalse((self.ctx.worktrees / "batch-1").exists())
        self.assertTrue(self.main_log()[0].startswith(mq.LANDING_SUBJECT))
        self.assertEqual(self.ctx.queue.batch()["state"], "landed")
        self.assertEqual(mq.run_batch(self.ctx)["state"], "empty-queue")

    def test_cap_takes_six_and_leaves_the_rest(self):
        names = ["f%d" % i for i in range(8)]
        for n in names:
            self.branch(n, files={n + ".txt": n})
        self.queue(*names)
        b = mq.run_batch(self.ctx)
        self.assertEqual(b["merged"], names[:6])
        self.assertEqual([e["branch"] for e in self.ctx.queue.load()["entries"]], names[6:])

    def test_flaky_check_passes_on_the_second_run(self):
        self.branch("a", files={"a.txt": "a"})
        self.queue("a")
        self.hooks.checks = [1, 0]
        b = mq.run_batch(self.ctx)
        self.assertEqual(b["state"], "landed")
        self.assertEqual([c for c in self.hooks.calls if c[0] == "check"], [("check", 1), ("check", 0)])
        self.assertEqual([e["event"] for e in self.ctx.queue.events() if e["event"] == "check-failed"], ["check-failed"])

    def test_a_full_disk_runs_the_check_again_elsewhere_and_lands(self):
        self.branch("a", files={"a.txt": "a"})
        self.queue("a")
        self.hooks.checks = [75, 0]
        b = mq.run_batch(self.ctx)
        self.assertEqual(b["state"], "landed")
        self.assertEqual(self.hooks.full, [[], ["marge"]])  # the second run avoids the full machine
        ev = [e["event"] for e in self.ctx.queue.events()]
        self.assertIn("machine-problem", ev)
        self.assertNotIn("check-failed", ev)

    def test_a_full_disk_does_not_use_up_the_flaky_rerun(self):
        self.branch("a", files={"a.txt": "a"})
        self.queue("a")
        self.hooks.checks = [75, 1, 0]
        self.assertEqual(mq.run_batch(self.ctx)["state"], "landed")

    def test_full_twice_sends_the_branches_back_and_backs_off(self):
        self.branch("a", files={"a.txt": "a"})
        self.queue("a")
        before = git(self.repo, "rev-parse", "main").stdout
        self.hooks.checks = [75, 75]
        b = mq.run_batch(self.ctx)
        self.assertEqual(b["state"], "machine-problem")
        self.assertEqual(git(self.repo, "rev-parse", "main").stdout, before)
        self.assertEqual([(e["branch"], e["state"]) for e in self.ctx.queue.load()["entries"]], [("a", "waiting")])
        ev = [e["event"] for e in self.ctx.queue.events()]
        self.assertNotIn("needs-bisect", ev)
        self.assertNotIn("rejected", ev)
        self.assertIn("batch-requeued", ev)
        snap = mq.snapshot(self.ctx.queue.dir)
        self.assertGreater(snap["backoff_until"], snap["batch"]["ended_ts"])
        self.assertFalse((self.ctx.worktrees / "batch-1").exists())

    def test_a_step_no_machine_can_run_is_named(self):
        with tempfile.TemporaryDirectory() as d:
            log = Path(d) / "check.log"
            log.write_text("x\n%s web-junction\n" % mq.merge_check.NOT_RUN)
            self.assertEqual(mq.machine_reason(log), "no available machine can run web-junction")
            log.write_text("%s leela\n" % mq.merge_check.MACHINE_PROBLEM)
            self.assertIn("disk full", mq.machine_reason(log))

    def test_failing_twice_needs_bisect_and_lands_nothing(self):
        self.branch("a", files={"a.txt": "a"})
        self.branch("b", files={"b.txt": "b"})
        self.queue("a", "b")
        before = git(self.repo, "rev-parse", "main").stdout
        self.hooks.checks = [1, 1]
        b = mq.run_batch(self.ctx)
        self.assertEqual(b["state"], "failed-needs-bisect")
        self.assertEqual(git(self.repo, "rev-parse", "main").stdout, before)
        self.assertTrue((self.ctx.worktrees / "batch-1").is_dir())  # kept for the bisection
        self.assertEqual([e["state"] for e in self.ctx.queue.load()["entries"]], ["bisect", "bisect"])
        nb = mq.needs_bisect(self.ctx.queue)
        self.assertEqual([x["id"] for x in nb], [1])
        self.assertEqual(nb[0]["merged"], ["a", "b"])
        self.assertEqual(len(nb[0]["check_logs"]), 2)
        self.assertIn("needs-bisect", [e["event"] for e in self.ctx.queue.events()])
        # held branches are not taken again; a new branch is
        self.branch("c", files={"c.txt": "c"})
        self.queue("c")
        b2 = mq.run_batch(self.ctx)
        self.assertEqual(b2["merged"], ["c"])
        # the bisection's end: b is the culprit, a goes back to the queue
        out = mq.resolve_bisect(self.ctx.queue, 1, ["b"])
        self.assertEqual(out, {"rejected": ["b"], "requeued": ["a"]})
        rej = [e for e in self.ctx.queue.events() if e["event"] == "rejected"]
        self.assertEqual(rej[-1]["branch"], "b")
        self.assertTrue(rej[-1]["log"].endswith("check-2.log"))
        self.assertEqual([(e["branch"], e["state"]) for e in self.ctx.queue.load()["entries"]], [("a", "waiting")])
        self.assertEqual(mq.needs_bisect(self.ctx.queue), [])

    def test_main_moved_drops_the_landing_commit_and_checks_again(self):
        self.branch("a", "| next | **A** |", {"a.txt": "a"})
        self.queue("a")

        def other_merge_lands():
            git(self.repo, "checkout", "-q", "main")
            p = self.repo / "SPECIFICATION.md"
            p.write_text(with_row(p.read_text(), "| 10.86 | **landed meanwhile** |"))
            (self.repo / "z.txt").write_text("z")
            git(self.repo, "add", ".")
            git(self.repo, "commit", "-q", "-m", "other landing")
            git(self.repo, "checkout", "-q", "--detach")

        self.hooks.on_move = other_merge_lands
        self.hooks.pushes = ["moved", "ok"]
        b = mq.run_batch(self.ctx)
        self.assertEqual(b["state"], "landed", b)
        spec = git(self.repo, "show", "main:SPECIFICATION.md").stdout
        self.assertIn("| 10.87 | **A** |", spec)  # numbered again above the new row
        self.assertNotIn("| 10.86 | **A** |", spec)
        subjects = self.main_log()
        self.assertEqual(sum(s.startswith(mq.LANDING_SUBJECT) for s in subjects), 1)
        self.assertEqual([c for c in self.hooks.calls if c[0] == "check"], [("check", 0), ("check", 0)])
        self.assertEqual([e["spec"] for e in self.ctx.queue.events() if e["event"] == "landed"], [["10.87"]])

    def test_guard_refusal_holds_the_batch(self):
        self.branch("a", files={"a.txt": "a"})
        self.queue("a")
        self.hooks.guard_rc = 1
        b = mq.run_batch(self.ctx)
        self.assertEqual(b["state"], "failed-guard")
        self.assertEqual(self.ctx.queue.load()["entries"][0]["state"], "held")
        mq.resolve_bisect(self.ctx.queue, b["id"], [])
        self.assertEqual(self.ctx.queue.load()["entries"][0]["state"], "waiting")

    def test_a_failing_step_after_the_push_never_sends_landed_branches_back(self):
        self.branch("a", files={"a.txt": "a"})
        self.queue("a")

        def boom(*a):
            raise OSError("no ssh")

        self.hooks.start_gc = boom
        self.hooks.windows_catchup = boom
        b = mq.run_batch(self.ctx)
        self.assertEqual(b["state"], "landed")
        self.assertEqual(self.ctx.queue.load()["entries"], [])
        self.assertEqual(len(b["warnings"]), 2)
        self.assertTrue([e for e in self.ctx.queue.events() if e["event"] == "catchup-failed"])

    def test_every_landed_merge_commit_is_noted_for_windows(self):
        self.branch("a", files={"a.txt": "a"})
        self.branch("b", files={"b.txt": "b"})
        self.queue("a")
        self.queue("b")
        self.hooks.catchup_rc = 2
        b = mq.run_batch(self.ctx)
        self.assertEqual(b["state"], "landed")
        self.assertEqual(self.hooks.catchup, [s for _, s in b["merged_shas"]])
        self.assertEqual(len([e for e in self.ctx.queue.events() if e["event"] == "catchup-failed"]), 2)

    def test_a_running_batch_blocks_a_second(self):
        self.branch("a", files={"a.txt": "a"})
        self.queue("a")
        with self.ctx.queue.batch_lock() as got:
            self.assertTrue(got)
            self.assertEqual(mq.run_batch(self.ctx)["state"], "busy")

    def test_cli_add_list_remove(self):
        env = dict(os.environ, OCW_MERGE_QUEUE_DIR=str(self.ctx.queue.dir))
        self.branch("a", files={"a.txt": "a"})
        # 'add' needs a pushed branch: a bare origin
        origin = Path(self.tmp.name) / "origin.git"
        git(self.repo, "init", "-q", "--bare", str(origin))
        git(self.repo, "remote", "add", "origin", str(origin))
        git(self.repo, "push", "-q", "origin", "a")
        run = lambda *a: subprocess.run([sys.executable, str(HERE / "merge_queue.py"), *a], cwd=str(self.repo),  # noqa: E731
                                        capture_output=True, text=True, env=env)
        self.assertEqual(run("add", "nope", "--no-check-record").returncode, 2)
        r = run("add", "a")  # no passing check record of its tree
        self.assertEqual(r.returncode, 2, r.stderr)
        self.assertIn("no passing check", r.stderr)
        r = run("add", "a", "--no-check-record")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("position 1", r.stdout)
        self.assertIn("a ", run("list").stdout)
        self.assertEqual(json.loads(run("status", "--json").stdout)["waiting"], 1)
        self.assertEqual(json.loads(run("events", "--branch", "a").stdout.splitlines()[-1])["event"], "queued")
        self.assertEqual(run("remove", "a").returncode, 0)
        self.assertEqual(run("remove", "a").returncode, 1)


class CleanUp(unittest.TestCase):
    """The clean-up after a landing runs on its own: the next batch does not wait."""

    def test_it_runs_detached_with_every_branch(self):
        with tempfile.TemporaryDirectory() as d:
            repo = Path(d)
            (repo / "scripts").mkdir()
            (repo / "scripts" / "merge_queue.py").write_text(
                "import pathlib, sys, time\ntime.sleep(1.5)\npathlib.Path('done').write_text(' '.join(sys.argv[1:]))\n")
            t0 = time.time()
            self.assertEqual(mq.Hooks(repo).start_gc(["a", "merge/batch-7"], repo / "gc.log"), 0)
            self.assertLess(time.time() - t0, 1.0)
            self.assertFalse((repo / "done").exists())
            for _ in range(100):
                if (repo / "done").exists() and (repo / "done").read_text():
                    break
                time.sleep(0.1)
            self.assertEqual((repo / "done").read_text(), "gc --log %s a merge/batch-7" % (repo / "gc.log"))

    def test_the_command_cleans_every_branch_also_after_a_failure(self):
        seen = []
        orig, orig_main = mq.Hooks.remote_gc, mq.main_checkout
        mq.main_checkout = lambda *a: Path(".")  # a build machine's copy is no git repository
        mq.Hooks.remote_gc = lambda self, b, log: seen.append((b, str(log))) or (1 if b == "a" else 0)
        try:
            self.assertEqual(mq.main(["gc", "--log", "x.log", "a", "b"]), 1)
        finally:
            mq.Hooks.remote_gc, mq.main_checkout = orig, orig_main
        self.assertEqual(seen, [("a", "x.log"), ("b", "x.log")])


if __name__ == "__main__":
    unittest.main()
