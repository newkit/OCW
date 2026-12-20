#!/usr/bin/env python3
"""The merge queue's runner and panel (spec 11.2 *Batched merges*, decided
2026-12-20; dashboard 1.27.0).

The dashboard runs the queue (no timer of its own): every TICK_S it reads
the queue (scripts/merge_queue.py's files in the main checkout's
test-output/merge-queue/) and the machines' status, and starts one batch
(`scripts/merge_queue.py run-batch`, as its own systemd scope so a dashboard
restart does not stop it) when

  * the runner is on (`--merge-queue on`, default; the kill switch is
    OCW_MERGE_QUEUE=off or dry-run in the dashboard's environment),
  * no batch runs and no batch error happened in the last
    merge_queue.ERROR_BACKOFF_S,
  * at least one branch waits,
  * the merge lane (merge_check.merge_lane(): marge, or leela while marge is
    disabled or offline) exists and its merge slot is free.

The batch takes at most merge_queue.CAP (6) branches. The panel shows the
queue, the batch, the branches held for a bisection, the recent landings and
rejections (the feature agent of a rejected branch is resumed by the
coordinator) and the runner's last decision.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

MODES = ("on", "dry-run", "off")
TICK_S = 30


def _scripts(repo: Path):
    p = str(Path(repo) / "scripts")
    if p not in sys.path:
        sys.path.insert(0, p)


def default_mode() -> str:
    m = os.environ.get("OCW_MERGE_QUEUE", "on").strip().lower()
    return m if m in MODES else "on"


def lane_of(machines: dict) -> list:
    """merge_check.merge_lane() on the dashboard's own status (online and
    enabled come from the status: no remote.sh call)."""
    import merge_check
    return merge_check.merge_lane(machines, enabled=lambda n: True)


def decide(machines: dict, snap: dict, mode: str, now: float, lane_fn=lane_of, cap: int | None = None) -> tuple:
    """(start a batch?, why, how many branches it would take)."""
    if cap is None:
        import merge_queue
        cap = merge_queue.CAP
    if mode == "off":
        return False, "the runner is off (OCW_MERGE_QUEUE=off)", 0
    if snap.get("running"):
        b = snap.get("batch") or {}
        return False, "batch %s runs (%s)" % (b.get("id"), b.get("state")), 0
    n = int(snap.get("startable") or 0)
    if not n:
        return False, "no branch waits", 0
    if (snap.get("backoff_until") or 0) > now:
        return False, "the last batch ended with an error: next try in %d min" % ((snap["backoff_until"] - now) // 60 + 1), 0
    lane = lane_fn(machines or {})
    if not lane:
        return False, "no merge lane: marge and leela disabled or offline", 0
    ms = ((((machines or {}).get(lane[0]) or {}).get("queue") or {}).get("merge_slot")) or {}
    if ms.get("busy"):
        return False, "the merge slot of %s is busy (%s)" % (lane[0], ms.get("branch") or "?"), 0
    k = min(cap, n)
    return True, "%s's merge slot is free: batch of %d of %d waiting branch%s" % (lane[0], k, n, "" if n == 1 else "es"), k


def spawn_batch(repo: Path, log: Path):
    """Starts run-batch apart from the dashboard's unit (a restart of the
    dashboard must not stop a batch): a transient systemd user scope where
    there is one, else a new session."""
    cmd = [sys.executable, str(Path(repo) / "scripts" / "merge_queue.py"), "run-batch"]
    if shutil.which("systemd-run") and os.environ.get("XDG_RUNTIME_DIR"):
        cmd = ["systemd-run", "--user", "--scope", "--quiet", "--collect",
               "--unit", "ocw-merge-batch-%d" % int(time.time())] + cmd
    log.parent.mkdir(parents=True, exist_ok=True)
    f = open(log, "a")
    try:
        return subprocess.Popen(cmd, cwd=str(repo), stdout=f, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                                start_new_session=True, env=dict(os.environ, PYTHONDONTWRITEBYTECODE="1"))
    finally:
        f.close()


class MergeQueueRunner:
    def __init__(self, repo: Path | None, mode: str = "on", machines_fn=None, spawn=spawn_batch, clock=time.time):
        self.repo = Path(repo) if repo else None
        self.mode = mode
        self.machines_fn = machines_fn  # -> {name: machine status}
        self.spawn = spawn
        self.clock = clock
        self.lock = threading.Lock()
        self.proc = None
        self.last = {"time": None, "start": False, "why": "not run yet"}
        self.snap = None
        self.error = None
        if self.repo is not None:
            _scripts(self.repo)

    def qdir(self) -> Path:
        import merge_queue
        return Path(os.environ.get("OCW_MERGE_QUEUE_DIR") or (self.repo / "test-output" / "merge-queue"))

    def tick(self) -> dict:
        import merge_queue
        now = self.clock()
        snap = merge_queue.snapshot(self.qdir(), now)
        if self.proc is not None and self.proc.poll() is None:
            snap["running"] = True  # started, batch.json not written yet
        machines = self.machines_fn() if self.machines_fn else {}
        start, why, k = decide(machines, snap, self.mode, now)
        if start and self.mode == "dry-run":
            why, start = "dry run – would start: " + why, False
        if start:
            self.proc = self.spawn(self.repo, self.qdir() / "logs" / "runner.log")
            snap["running"] = True
        with self.lock:
            self.snap = snap
            self.last = {"time": now, "start": start, "why": why, "take": k}
            self.error = None
        return self.last

    def safe_tick(self):
        try:
            return self.tick()
        except Exception as e:  # noqa: BLE001 – never stops the dashboard
            with self.lock:
                self.error = "%s: %s" % (type(e).__name__, e)
            return None

    def loop(self, stop: threading.Event):
        while not stop.is_set():
            self.safe_tick()
            stop.wait(TICK_S)

    def status(self) -> dict | None:
        if self.repo is None:
            return None
        with self.lock:
            s = dict(self.snap or {})
            s["mode"] = self.mode
            s["decision"] = dict(self.last)
            if self.error:
                s["error"] = self.error
        s.pop("dir", None)
        return s


def text(s) -> list:
    if not s:
        return []
    out = ["merge queue (%s): %s waiting; %s" % (s.get("mode"), s.get("waiting", 0), (s.get("decision") or {}).get("why"))]
    for e in s.get("entries") or []:
        out.append("  %s %s %s%s" % (e.get("position") or "-", e.get("branch"), e.get("state"),
                                     " (batch %s)" % e["batch"] if e.get("batch") else ""))
    b = s.get("batch")
    if b:
        out.append("  batch %s: %s – %s" % (b.get("id"), b.get("state"), ", ".join(b.get("merged") or b.get("branches") or [])))
    for r in (s.get("rejected") or [])[:5]:
        out.append("  rejected %s: %s (%s)" % (r.get("branch"), r.get("reason"), r.get("log")))
    for nb in s.get("needs_bisect") or []:
        out.append("  held, needs bisect: batch %s: %s" % (nb.get("batch"), ", ".join(nb.get("branches") or [])))
    if s.get("error"):
        out.append("  error: %s" % s["error"])
    return out
