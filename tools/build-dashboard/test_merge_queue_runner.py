#!/usr/bin/env python3
"""Tests of merge_queue_runner.py: when the dashboard starts a batch of the
merge queue (spec 11.2 *Batched merges*): the merge lane's slot free or busy,
an empty queue, a running batch, the error backoff, the cap, dry run / off,
and the tick that spawns run-batch."""

import sys
import tempfile
import threading
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(REPO / "scripts"))
import merge_queue  # noqa: E402
import merge_queue_runner as r  # noqa: E402


def machine(name, online=True, enabled=True, busy=False, branch=None):
    return {"name": name, "online": online, "enabled": enabled,
            "queue": {"merge_slot": {"busy": busy, "branch": branch, "waiting": []}}}


def machines(**kw):
    return {n: machine(n, **kw.get(n, {})) for n in ("marge", "leela", "macos")}


def snap(startable=1, running=False, backoff=0.0, batch=None):
    return {"startable": startable, "running": running, "backoff_until": backoff, "batch": batch}


class Decide(unittest.TestCase):
    def test_slot_free_and_a_branch_waits_starts(self):
        go, why, k = r.decide(machines(), snap(1), "on", 1000.0)
        self.assertTrue(go, why)
        self.assertEqual(k, 1)
        self.assertIn("marge", why)

    def test_lane_slot_busy_waits(self):
        go, why, _ = r.decide(machines(marge={"busy": True, "branch": "feat-x"}), snap(3), "on", 0)
        self.assertFalse(go)
        self.assertIn("busy", why)
        self.assertIn("feat-x", why)

    def test_leela_is_the_lane_while_marge_is_out(self):
        m = machines(marge={"enabled": False}, leela={"busy": True})
        self.assertFalse(r.decide(m, snap(1), "on", 0)[0])  # leela's slot busy: no start on marge either
        m = machines(marge={"online": False})
        go, why, _ = r.decide(m, snap(1), "on", 0)
        self.assertTrue(go)
        self.assertIn("leela", why)
        m = machines(marge={"online": False}, leela={"enabled": False})
        go, why, _ = r.decide(m, snap(1), "on", 0)
        self.assertFalse(go)
        self.assertIn("no merge lane", why)

    def test_empty_queue_waits(self):
        go, why, _ = r.decide(machines(), snap(0), "on", 0)
        self.assertFalse(go)
        self.assertEqual(why, "no branch waits")

    def test_running_batch_waits(self):
        go, why, _ = r.decide(machines(), snap(4, running=True, batch={"id": 7, "state": "checking"}), "on", 0)
        self.assertFalse(go)
        self.assertIn("batch 7", why)

    def test_cap(self):
        go, _, k = r.decide(machines(), snap(9), "on", 0)
        self.assertTrue(go)
        self.assertEqual(k, merge_queue.CAP)
        self.assertEqual(k, 6)
        self.assertEqual(r.decide(machines(), snap(4), "on", 0)[2], 4)

    def test_error_backoff_and_off(self):
        self.assertFalse(r.decide(machines(), snap(1, backoff=2000.0), "on", 1000.0)[0])
        self.assertTrue(r.decide(machines(), snap(1, backoff=900.0), "on", 1000.0)[0])
        self.assertFalse(r.decide(machines(), snap(1), "off", 0)[0])


class Tick(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="ocw-mq-runner-")
        self.qdir = Path(self.tmp.name) / "mq"
        self.spawned = []

        class P:
            def __init__(s, alive=True):
                s.alive = alive

            def poll(s):
                return None if s.alive else 0

        self.P = P

        def spawn(repo, log):
            self.spawned.append(log)
            return P()

        self.ms = machines()
        self.run = r.MergeQueueRunner(REPO, "on", lambda: self.ms, spawn=spawn)
        self.run.qdir = lambda: self.qdir

    def tearDown(self):
        self.tmp.cleanup()

    def test_tick_spawns_once_and_shows_the_queue(self):
        self.assertFalse(self.run.tick()["start"])  # empty queue
        merge_queue.Queue(self.qdir).add("feat-a", "a" * 40, now=1)
        self.assertTrue(self.run.tick()["start"])
        self.assertEqual(len(self.spawned), 1)
        self.assertFalse(self.run.tick()["start"])  # the process runs (batch.json not written yet)
        self.assertEqual(len(self.spawned), 1)
        st = self.run.status()
        self.assertEqual(st["waiting"], 1)
        self.assertEqual(st["entries"][0]["branch"], "feat-a")
        self.assertEqual(st["mode"], "on")
        self.run.proc.alive = False
        self.ms["marge"]["queue"]["merge_slot"]["busy"] = True
        self.assertFalse(self.run.tick()["start"])

    def test_dry_run_never_spawns(self):
        merge_queue.Queue(self.qdir).add("feat-a", "a" * 40, now=1)
        self.run.mode = "dry-run"
        last = self.run.tick()
        self.assertFalse(last["start"])
        self.assertIn("would start", last["why"])
        self.assertEqual(self.spawned, [])

    def test_loop_stops_and_errors_are_kept(self):
        self.run.machines_fn = lambda: 1 / 0
        stop = threading.Event()
        stop.set()
        self.run.loop(stop)
        self.assertIsNone(self.run.safe_tick())
        self.assertIn("ZeroDivisionError", self.run.status()["error"])
        self.assertTrue(r.text(self.run.status()))


if __name__ == "__main__":
    unittest.main()
