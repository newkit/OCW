#!/usr/bin/env python3
"""The merge queue, stage 2: batched merges (spec 11.2 *The merge queue*,
*Batched merges*; decided 2026-12-20).

A feature branch that passed its own check (scripts/merge-check.sh) and is
pushed is queued; its merge agent then ends. The build dashboard runs the
queue: when the merge lane's slot is free (merge_check.merge_lane(): marge,
or leela while marge is out) and a branch waits, it starts `run-batch`:

  * merge/batch-N is made from origin/main in a worktree on deb;
  * the waiting branches are merged in queue order, at most CAP = 6, one
    merge commit per branch (`git merge --no-ff`); a branch that conflicts
    (with main or with an earlier branch of the batch) is taken out and sent
    back (event `rejected` with the log), the others go on; SPECIFICATION.md
    merges with the ocw-spec driver (the version table as a union);
  * the `| next |` rows are put in queue order (one commit, only if needed)
    and `scripts/merge-check.sh --merge` checks the batch tree; on a pass it
    numbers the rows once (the first queued branch the lowest number) and
    commits the landing commit;
  * pass: the pre-push guard, the push to main, windows-catchup.sh add, an
    event `landed` per branch (merge commit, main sha, spec numbers),
    GC=1 remote-gc.sh --branch for every landed branch and the batch branch
    (detached: the next batch does not wait for the clean-up);
    a push refused because main moved: the landing commit is dropped,
    origin/main merged, the batch checked again;
  * a check that ran out of disk space, or had a step no available machine
    can run (merge_check exit 75), is no failure:
    it runs once more, on a machine with room (OCW_DISK_FULL names the full
    ones); again 75, the batch ends `machine-problem`, its branches go back
    to the queue and the dashboard waits before the next batch;
  * fail: the check runs once more (a flaky test; only the units without a
    pass run again, by the pass records of *Only what changed*); failing
    again, the batch is "failed-needs-bisect": nothing lands, its branches
    are held (state `bisect`), on_needs_bisect() is called – the hook of the
    next stage (bisection in parallel on the other machines), which ends with
    resolve_bisect(): the culprits are rejected, the rest go back to the
    queue in their order.

State in the main checkout's test-output/merge-queue/ ($OCW_MERGE_QUEUE_DIR):
  queue.json     {"next_batch": N, "entries": [{branch, sha, added, state,
                 batch}]} in queue order; state waiting | batching | bisect |
                 held
  batch.json     the current / last batch ({id, state, pid, branches, merged,
                 rejected, sha, ...}); batches/N.json every batch
  events.jsonl   the notifications: queued, removed, batch-started, rejected
                 (reason, log), check-failed, needs-bisect, landed (sha, spec),
                 batch-requeued, batch-error, batch-ended,
                 machine-problem – read by the
                 coordinator, the feature agents and the dashboard
  logs/          batch-N-BRANCH.log (a conflict), batch-N-check-K.log, ...

  scripts/merge-queue.sh add BRANCH [--no-check-record]
  scripts/merge-queue.sh list | status [--json] | events [-n N] [--branch B]
  scripts/merge-queue.sh remove BRANCH
  scripts/merge-queue.sh run-batch            (the dashboard starts it)
  scripts/merge-queue.sh bisect-done N [CULPRIT ...]   resolve a held batch
  scripts/merge-queue.sh requeue N            a held batch's branches back
"""

from __future__ import annotations

import argparse
import contextlib
import datetime
import fcntl
import json
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import merge_check  # noqa: E402
import spec_version  # noqa: E402

ROOT = HERE.parent
CAP = 6  # branches per batch (decision 2026-12-20)
PUSH_TRIES = 3  # main moved under the batch this often: the batch goes back to the queue
ERROR_BACKOFF_S = 1800  # after a batch error the dashboard waits this long before the next batch
CHECK_TIMEOUT_S = 4 * 3600
GC_TIMEOUT_S = 3600
LANDING_SUBJECT = "Spec: version numbers at landing"
RUNNING = ("assembling", "checking", "pushing", "landing")
BRANCH_RE = re.compile(r"^[A-Za-z0-9._/-]+$")


def iso(t: float | None = None) -> str:
    return datetime.datetime.fromtimestamp(time.time() if t is None else t).astimezone().isoformat(timespec="seconds")


def git(cwd, *args, check=True, env=None, input=None):
    r = subprocess.run(["git", *args], cwd=str(cwd), capture_output=True, text=True, env=env, input=input)
    if check and r.returncode:
        raise RuntimeError("git %s: %s" % (" ".join(args), (r.stderr or r.stdout).strip()))
    return r


def main_checkout(root: Path = ROOT) -> Path:
    common = git(root, "rev-parse", "--path-format=absolute", "--git-common-dir").stdout.strip()
    return Path(common).parent


def queue_dir(root: Path = ROOT) -> Path:
    return Path(os.environ.get("OCW_MERGE_QUEUE_DIR") or (main_checkout(root) / "test-output" / "merge-queue"))


def pid_alive(pid) -> bool:
    try:
        os.kill(int(pid), 0)
        return True
    except (OSError, TypeError, ValueError):
        return False


# ---------------------------------------------------------------------------
# The queue file and the event log
# ---------------------------------------------------------------------------


class Queue:
    def __init__(self, qdir: Path):
        self.dir = Path(qdir)
        self.file = self.dir / "queue.json"
        self.batch_file = self.dir / "batch.json"
        self.events_file = self.dir / "events.jsonl"
        self.logs = self.dir / "logs"

    def _mk(self):
        self.dir.mkdir(parents=True, exist_ok=True)
        self.logs.mkdir(exist_ok=True)

    @contextlib.contextmanager
    def locked(self):
        """Exclusive access to queue.json (and the event log) between processes."""
        self._mk()
        with open(self.dir / "queue.lock", "a") as f:
            fcntl.flock(f, fcntl.LOCK_EX)
            try:
                yield
            finally:
                fcntl.flock(f, fcntl.LOCK_UN)

    @contextlib.contextmanager
    def batch_lock(self):
        """Held for a whole batch: yields False if another batch runs."""
        self._mk()
        f = open(self.dir / "batch.lock", "a")
        try:
            try:
                fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except OSError:
                yield False
                return
            try:
                yield True
            finally:
                fcntl.flock(f, fcntl.LOCK_UN)
        finally:
            f.close()

    @staticmethod
    def _read(p: Path, default):
        try:
            v = json.loads(p.read_text())
            return v if isinstance(v, type(default)) else default
        except (OSError, ValueError):
            return default

    @staticmethod
    def _write(p: Path, v):
        p.parent.mkdir(parents=True, exist_ok=True)
        tmp = p.with_name(p.name + ".tmp.%d" % os.getpid())
        tmp.write_text(json.dumps(v, indent=1) + "\n")
        os.replace(tmp, p)  # readers (the dashboard) never see half a file

    def load(self) -> dict:
        d = self._read(self.file, {})
        d.setdefault("next_batch", 1)
        d.setdefault("entries", [])
        return d

    def save(self, d: dict):
        d["entries"].sort(key=lambda e: (e.get("added") or 0))
        self._write(self.file, d)

    def batch(self) -> dict:
        return self._read(self.batch_file, {})

    def write_batch(self, b: dict):
        self._write(self.batch_file, b)
        self._write(self.dir / "batches" / ("%d.json" % b["id"]), b)

    def read_batch(self, n: int) -> dict:
        return self._read(self.dir / "batches" / ("%d.json" % n), {})

    def event(self, kind: str, **kw) -> dict:
        self._mk()
        e = dict({"time": iso(), "event": kind}, **kw)
        with open(self.events_file, "a") as f:
            f.write(json.dumps(e) + "\n")
        return e

    def events(self, n: int | None = None, branch: str | None = None) -> list:
        out = []
        try:
            for line in self.events_file.read_text().splitlines():
                try:
                    e = json.loads(line)
                except ValueError:
                    continue
                if isinstance(e, dict) and (branch is None or e.get("branch") == branch):
                    out.append(e)
        except OSError:
            pass
        return out[-n:] if n else out

    # -- queue operations ----------------------------------------------------

    def add(self, branch: str, sha: str, now: float | None = None) -> dict:
        if not BRANCH_RE.match(branch) or branch in ("main", "HEAD") or branch.startswith("merge/batch-"):
            raise ValueError("not a branch to queue: %r" % branch)
        now = time.time() if now is None else now
        with self.locked():
            d = self.load()
            for e in d["entries"]:
                if e["branch"] == branch:
                    if e["state"] == "waiting":
                        e["sha"] = sha  # pushed again while waiting: keeps its place
                        self.save(d)
                        self.event("queued", branch=branch, sha=sha, again=True)
                        return e
                    raise ValueError("%s is in batch %s (state %s): wait for its result" % (branch, e.get("batch"), e["state"]))
            e = {"branch": branch, "sha": sha, "added": now, "added_at": iso(now), "state": "waiting", "batch": None}
            d["entries"].append(e)
            self.save(d)
            self.event("queued", branch=branch, sha=sha, position=self.position(d, branch))
            return e

    @staticmethod
    def position(d: dict, branch: str):
        waiting = [e["branch"] for e in d["entries"] if e["state"] == "waiting"]
        return waiting.index(branch) + 1 if branch in waiting else None

    def remove(self, branch: str, force: bool = False) -> dict:
        with self.locked():
            d = self.load()
            for e in d["entries"]:
                if e["branch"] == branch:
                    if e["state"] == "batching" and not force:
                        raise ValueError("%s is in the running batch %s" % (branch, e.get("batch")))
                    d["entries"].remove(e)
                    self.save(d)
                    self.event("removed", branch=branch)
                    return e
        raise KeyError(branch)

    def recover(self, alive=pid_alive) -> list:
        """Entries left `batching` by a batch that no longer runs (the process
        died) go back to waiting at their place."""
        b = self.batch()
        if b and b.get("state") in RUNNING and alive(b.get("pid")):
            return []
        back = []
        with self.locked():
            d = self.load()
            for e in d["entries"]:
                if e["state"] == "batching":
                    e["state"], e["batch"] = "waiting", None
                    back.append(e["branch"])
            if back:
                self.save(d)
                self.event("batch-abandoned", batch=b.get("id"), branches=back)
        if back and b and b.get("state") in RUNNING:
            b["state"], b["ended"] = "abandoned", iso()
            self.write_batch(b)
        return back


def select_batch(entries: list, cap: int = CAP) -> list:
    """The first `cap` waiting entries in queue order (when they were added)."""
    return sorted((e for e in entries if e.get("state") == "waiting"), key=lambda e: e.get("added") or 0)[:cap]


def snapshot(qdir: Path, now: float | None = None, alive=pid_alive, recent_days: int = 7, shown: int = 15) -> dict:
    """What the dashboard shows and decides on (no lock: files are replaced
    atomically)."""
    now = time.time() if now is None else now
    q = Queue(qdir)
    d = q.load()
    b = q.batch()
    running = bool(b) and b.get("state") in RUNNING and alive(b.get("pid"))
    entries = [dict(e, position=Queue.position(d, e["branch"])) for e in d["entries"]]
    # entries of a dead batch count as waiting (run-batch recovers them first)
    startable = [e for e in entries if e["state"] == "waiting" or (e["state"] == "batching" and not running)]
    ev = q.events()

    def recent(e):
        try:
            return now - datetime.datetime.fromisoformat(e["time"]).timestamp() <= recent_days * 86400
        except (KeyError, TypeError, ValueError):
            return False

    backoff = 0.0
    if b and b.get("state") in ("error", "machine-problem") and b.get("ended_ts"):
        backoff = b["ended_ts"] + ERROR_BACKOFF_S
    held = {}
    for e in entries:
        if e["state"] in ("bisect", "held"):
            held.setdefault(e.get("batch"), []).append(e["branch"])
    return {"dir": str(qdir), "entries": entries, "waiting": len([e for e in entries if e["state"] == "waiting"]),
            "startable": len(startable), "batch": b or None, "running": running, "backoff_until": backoff,
            "needs_bisect": [{"batch": k, "branches": v} for k, v in sorted(held.items(), key=lambda kv: kv[0] or 0)],
            "rejected": [e for e in ev if e.get("event") == "rejected" and recent(e)][-shown:][::-1],
            "landed": [e for e in ev if e.get("event") == "landed" and recent(e)][-shown:][::-1],
            "events": ev[-shown:][::-1]}


# ---------------------------------------------------------------------------
# The batch
# ---------------------------------------------------------------------------


class Hooks:
    """The outside world of a batch (the tests replace it)."""

    def __init__(self, repo: Path):
        self.repo = repo

    def prepare(self, wt: Path) -> None:
        """A new worktree gets its LFS files before remote.sh copies it (CLAUDE.md)."""
        if shutil.which("git-lfs"):
            git(wt, "lfs", "pull")

    def merge_check(self, wt: Path, log: Path, full=()) -> int:
        """full: machines whose disk ran full in this batch's check."""
        env = dict(os.environ)
        if full:
            env["OCW_DISK_FULL"] = " ".join(sorted(set(env.get("OCW_DISK_FULL", "").split()) | set(full)))
        with open(log, "w") as f:
            try:
                return subprocess.run([str(wt / "scripts" / "merge-check.sh"), "--merge"], cwd=str(wt), stdout=f,
                                      stderr=subprocess.STDOUT, timeout=CHECK_TIMEOUT_S, env=env).returncode
            except subprocess.TimeoutExpired:
                f.write("\nmerge-queue: the check took more than %d s: stopped\n" % CHECK_TIMEOUT_S)
                return 124

    def failing_parts(self, wt: Path) -> list:
        try:
            rec = merge_check.read_record(merge_check.tree_hash(wt), merge_check.records_dir(wt)) or {}
            return [p["part"] for p in rec.get("parts") or [] if p.get("exit")]
        except Exception:  # noqa: BLE001 – informational only
            return []

    def guard(self, wt: Path, sha: str, old: str) -> tuple:
        g = Path.home() / ".config" / "ocw-guard" / "check-push.sh"
        if not g.is_file():
            return 0, "no pre-push guard at %s" % g
        r = subprocess.run([str(g), "origin"], cwd=str(wt), capture_output=True, text=True,
                           input="refs/heads/main %s refs/heads/main %s\n" % (sha, old))
        return r.returncode, (r.stdout + r.stderr).strip()

    def push(self, wt: Path, sha: str) -> tuple:
        r = git(wt, "push", "origin", "%s:refs/heads/main" % sha, check=False)
        return r.returncode, (r.stdout + r.stderr).strip()

    def windows_catchup(self, wt: Path, sha: str, name: str = "") -> tuple:
        """Note one landed merge commit for the daily Windows run: (exit code, output)."""
        cmd = [str(wt / "scripts" / "windows-catchup.sh"), "add", sha] + ([name] if name else [])
        r = subprocess.run(cmd, cwd=str(wt), capture_output=True, text=True)
        return r.returncode, (r.stdout + r.stderr).strip()

    def remote_gc(self, branch: str, log: Path) -> int:
        with open(log, "a") as f:
            f.write("\n== GC=1 scripts/remote-gc.sh --branch %s\n" % branch)
            f.flush()
            try:
                return subprocess.run([str(self.repo / "scripts" / "remote-gc.sh"), "--branch", branch],
                                      cwd=str(self.repo), stdout=f, stderr=subprocess.STDOUT,
                                      env=dict(os.environ, GC="1"), timeout=GC_TIMEOUT_S).returncode
            except subprocess.TimeoutExpired:
                return 124

    def start_gc(self, branches: list, log: Path) -> int:
        """The clean-up of landed branches, detached (`merge_queue.py gc`): it
        copies test output and deletes checkouts on every machine, up to 20
        minutes a branch, and the next batch must not wait for it."""
        subprocess.Popen([sys.executable, str(self.repo / "scripts" / "merge_queue.py"), "gc", "--log", str(log), *branches],
                         cwd=str(self.repo), stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                         stderr=subprocess.DEVNULL, start_new_session=True)
        return 0


class Ctx:
    def __init__(self, repo: Path, qdir: Path, worktrees: Path, hooks=None, remote: str | None = "origin",
                 cap: int = CAP):
        self.repo = Path(repo)
        self.queue = Queue(qdir)
        self.worktrees = Path(worktrees)
        self.hooks = hooks or Hooks(self.repo)
        self.remote = remote
        self.cap = cap

    def ref(self, branch: str) -> str:
        return "%s/%s" % (self.remote, branch) if self.remote else branch

    @property
    def base(self) -> str:
        return self.ref("main")


def default_worktrees(repo: Path) -> Path:
    return Path(os.environ.get("OCW_MERGE_QUEUE_WORKTREES") or (repo.parent / (repo.name + "-merge-batches")))


def _conflicts(cwd: Path, a: str, b: str) -> bool:
    """Do refs a and b conflict when merged (git merge-tree, no worktree)?"""
    return git(cwd, "merge-tree", "--write-tree", "--no-messages", a, b, check=False).returncode == 1


def assemble(ctx: Ctx, wt: Path, batch_id: int, branches: list) -> tuple:
    """Merges `branches` in order into the worktree's branch, one merge
    commit each. ([(branch, merge sha)], [rejected {branch, reason, with,
    files, log}])."""
    merged, rejected = [], []
    for br in branches:
        ref = ctx.ref(br)
        log = ctx.queue.logs / ("batch-%d-%s.log" % (batch_id, re.sub(r"[^A-Za-z0-9._-]", "_", br)))
        if git(wt, "rev-parse", "--verify", "-q", ref + "^{commit}", check=False).returncode:
            log.write_text("merge-queue: %s not found (pushed?)\n" % ref)
            rejected.append({"branch": br, "reason": "not found: %s (not pushed?)" % ref, "with": [], "files": [],
                             "log": str(log)})
            continue
        r = git(wt, "merge", "--no-ff", "--no-edit", "-m", "Merge %s (merge queue, batch %d)" % (br, batch_id), ref,
                check=False)
        if r.returncode == 0:
            merged.append((br, git(wt, "rev-parse", "HEAD").stdout.strip()))
            continue
        files = [f for f in git(wt, "diff", "--name-only", "--diff-filter=U", check=False).stdout.split() if f]
        status = git(wt, "status", "--short", check=False).stdout
        git(wt, "merge", "--abort", check=False)
        git(wt, "reset", "-q", "--hard", "HEAD", check=False)
        if _conflicts(wt, ctx.base, ref):
            reason, with_ = "conflicts with main", ["main"]
        else:
            with_ = [b for b, _ in merged if _conflicts(wt, ctx.ref(b), ref)]
            reason = "conflicts with %s of the batch" % (", ".join(with_) or "the branches before it")
        log.write_text("merge-queue batch %d: %s %s\nconflicting files: %s\n\n%s\n%s\n%s\n"
                       % (batch_id, br, reason, " ".join(files) or "?", r.stdout, r.stderr, status))
        rejected.append({"branch": br, "reason": reason, "with": with_, "files": files, "log": str(log)})
    return merged, rejected


def _spec_rows(ctx: Ctx, wt: Path, branch: str) -> list:
    r = git(wt, "show", "%s:SPECIFICATION.md" % ctx.ref(branch), check=False)
    return spec_version.next_rows(r.stdout) if r.returncode == 0 else []


def order_spec(ctx: Ctx, wt: Path, batch_id: int, merged: list) -> list:
    """The batch's `| next |` rows in queue order (committed when that changes
    the file). Each branch's rows, in queue order."""
    groups = [_spec_rows(ctx, wt, b) for b, _ in merged]
    spec = wt / "SPECIFICATION.md"
    if spec.is_file() and any(groups):
        text = spec.read_text(encoding="utf-8")
        out = spec_version.order_next(text, groups)
        if out != text:
            spec.write_text(out, encoding="utf-8")
            git(wt, "commit", "-q", "-m", "Spec: next rows in queue order (merge queue, batch %d)" % batch_id,
                "--", "SPECIFICATION.md")
    return groups


def full_machines(log: Path) -> list:
    """The machines merge_check named as out of disk space in its log."""
    try:
        lines = log.read_text(errors="replace").splitlines()
    except OSError:
        return []
    return sorted({m for l in lines if l.startswith(merge_check.MACHINE_PROBLEM)
                   for m in l[len(merge_check.MACHINE_PROBLEM):].split()})


def machine_reason(log: Path) -> str:
    steps = not_run_steps(log)
    if steps:
        return "no available machine can run " + ", ".join(steps)
    return "disk full or short of memory: free space on the build machines"


def not_run_steps(log: Path) -> list:
    """The steps merge_check named as run on no machine in its log."""
    try:
        lines = log.read_text(errors="replace").splitlines()
    except OSError:
        return []
    return sorted({s for l in lines if l.startswith(merge_check.NOT_RUN) for s in l[len(merge_check.NOT_RUN):].split()})


def check_with_retry(ctx: Ctx, wt: Path, batch: dict, tag: str) -> str:
    """"pass", "fail" or "machine". The merge check, and once more when it
    fails (a flaky test: the second run repeats only the units without a
    recorded pass). A full disk is not a failure: the check runs once more
    elsewhere, and again full, the batch is not judged ("machine")."""
    runs, failures, full, retried = 0, 0, set(), False
    while failures < 2:
        runs += 1
        log = ctx.queue.logs / ("batch-%d-check-%s%d.log" % (batch["id"], tag, runs))
        batch.setdefault("check_logs", []).append(str(log))
        batch["state"] = "checking"
        ctx.queue.write_batch(batch)
        rc = ctx.hooks.merge_check(wt, log, sorted(full))
        if rc == 0:
            return "pass"
        branches = [b for b, _ in batch.get("merged_shas", [])]
        if rc == merge_check.EXIT_MACHINE:
            machines = full_machines(log)
            full.update(machines)
            ctx.queue.event("machine-problem", batch=batch["id"], reason=machine_reason(log), machines=machines,
                            again=not retried, log=str(log), branches=branches)
            if retried:
                return "machine"
            retried = True
            continue
        failures += 1
        parts = ctx.hooks.failing_parts(wt)
        batch.setdefault("failed_parts", []).append(parts)
        ctx.queue.event("check-failed", batch=batch["id"], attempt=failures, exit=rc, parts=parts, log=str(log),
                        branches=branches)
    return "fail"


def _head_subject(wt: Path) -> str:
    return git(wt, "log", "-1", "--format=%s").stdout.strip()


def _main_moved(out: str) -> bool:
    return bool(re.search(r"non-fast-forward|fetch first|\[rejected\]|stale info|failed to update ref", out))


def on_needs_bisect(ctx: Ctx, batch: dict) -> None:
    """THE HOOK FOR BISECTION (the next stage). Called when a batch failed its
    check twice: nothing landed, batch.json / batches/N.json has state
    `failed-needs-bisect`, its worktree (batch["worktree"], branch
    merge/batch-N), its merged branches in queue order (batch["merged"]) and
    the check logs (batch["check_logs"]); the branches are held in the queue
    (state `bisect`). The bisection (in parallel on the other machines) ends
    with resolve_bisect(ctx.queue, N, culprits): the culprits are rejected
    with their logs, the others go back to the queue at their places. For
    now only the event is written; the coordinator (or `merge-queue.sh
    bisect-done N CULPRIT...`) resolves it."""
    ctx.queue.event("needs-bisect", batch=batch["id"], branches=batch.get("merged", []),
                    logs=batch.get("check_logs", []), worktree=batch.get("worktree"))


def needs_bisect(q: Queue) -> list:
    """The batches waiting for a bisection (state failed-needs-bisect, not
    resolved): their batch records."""
    held = sorted({e.get("batch") for e in q.load()["entries"] if e["state"] == "bisect" and e.get("batch")})
    return [q.read_batch(n) or {"id": n} for n in held]


def resolve_bisect(q: Queue, batch_id: int, culprits: list, logs: dict | None = None, reason: str = "") -> dict:
    """Ends a held batch: each culprit is rejected (event with its log: logs
    [branch] or the batch's last check log) and leaves the queue; the other
    held branches of the batch go back to waiting at their places."""
    b = q.read_batch(batch_id)
    default_log = (b.get("check_logs") or [None])[-1]
    out = {"rejected": [], "requeued": []}
    with q.locked():
        d = q.load()
        for e in list(d["entries"]):
            if e.get("batch") != batch_id or e["state"] not in ("bisect", "held"):
                continue
            if e["branch"] in culprits:
                d["entries"].remove(e)
                out["rejected"].append(e["branch"])
            else:
                e["state"], e["batch"] = "waiting", None
                out["requeued"].append(e["branch"])
        q.save(d)
    for br in out["rejected"]:
        q.event("rejected", branch=br, batch=batch_id, reason=reason or "the batch's check fails with it (bisection)",
                log=(logs or {}).get(br) or default_log)
    if b:
        b["state"], b["resolved"] = "bisected", dict(out, time=iso())
        q._write(q.dir / "batches" / ("%d.json" % batch_id), b)
        if q.batch().get("id") == batch_id:
            q._write(q.batch_file, b)
    q.event("batch-resolved", batch=batch_id, **out)
    return out


def _set_state(q: Queue, branches: list, state: str, batch_id=None):
    with q.locked():
        d = q.load()
        for e in d["entries"]:
            if e["branch"] in branches:
                e["state"], e["batch"] = state, batch_id
        q.save(d)


def _drop(q: Queue, branches: list):
    with q.locked():
        d = q.load()
        d["entries"] = [e for e in d["entries"] if e["branch"] not in branches]
        q.save(d)


def _safe(batch: dict, what: str, fn, *args):
    """A step after the push: its failure is noted, never fatal."""
    try:
        return fn(*args)
    except Exception as e:  # noqa: BLE001
        batch.setdefault("warnings", []).append("%s: %s: %s" % (what, type(e).__name__, e))
        return None


def note_windows_catchup(ctx: Ctx, batch: dict, wt: Path, merged: list) -> None:
    """Note every landed branch's merge commit with windows-catchup.sh.

    The merge commit, not the batch's tip: the tip is the spec-only landing
    commit, whose diff against its first parent holds no Rust, so `add` skipped
    it ("changes no Rust code") and pending.txt stayed empty (2026-12-21). A
    failing `add` (exit code, exception) is an event `catchup-failed`.
    """
    for br, msha in merged:
        try:
            rc, out = ctx.hooks.windows_catchup(wt, msha, br)
        except Exception as e:  # noqa: BLE001
            rc, out = 1, "%s: %s" % (type(e).__name__, e)
            batch.setdefault("warnings", []).append("windows-catchup %s: %s" % (br, out))
        if rc:
            ctx.queue.event("catchup-failed", branch=br, batch=batch["id"], sha=msha, rc=rc, output=out[-1000:])


def _remove_worktree(ctx: Ctx, wt: Path, branch: str):
    git(ctx.repo, "worktree", "remove", "--force", str(wt), check=False)
    if wt.exists():
        shutil.rmtree(wt, ignore_errors=True)
        git(ctx.repo, "worktree", "prune", check=False)
    git(ctx.repo, "branch", "-q", "-D", branch, check=False)


def run_batch(ctx: Ctx) -> dict:
    q = ctx.queue
    with q.batch_lock() as got:
        if not got:
            return {"state": "busy"}
        q.recover()
        with q.locked():
            d = q.load()
            sel = select_batch(d["entries"], ctx.cap)
            if not sel:
                return {"state": "empty-queue"}
            n = d["next_batch"]
            d["next_batch"] = n + 1
            for e in d["entries"]:
                if e in sel:
                    e["state"], e["batch"] = "batching", n
            q.save(d)
        names = [e["branch"] for e in sel]
        wt = ctx.worktrees / ("batch-%d" % n)
        batch = {"id": n, "branch": "merge/batch-%d" % n, "state": "assembling", "pid": os.getpid(),
                 "started": iso(), "branches": names, "worktree": str(wt), "merged": [], "rejected": []}
        q.write_batch(batch)
        q.event("batch-started", batch=n, branches=names)
        try:
            _run(ctx, batch, wt)
        except Exception as e:  # noqa: BLE001 – the branches go back, the dashboard backs off
            if batch.get("landed"):
                _drop(q, batch["landed"])
            _set_state(q, [b for b in names if b not in batch.get("landed", []) and b not in
                           [r["branch"] for r in batch["rejected"]]], "waiting")
            batch["state"], batch["error"] = "error", "%s: %s" % (type(e).__name__, e)
            _remove_worktree(ctx, wt, batch["branch"])
            q.event("batch-error", batch=n, error=batch["error"])
        batch["ended"], batch["ended_ts"] = iso(), time.time()
        q.write_batch(batch)
        q.event("batch-ended", batch=n, state=batch["state"], sha=batch.get("sha"))
        return batch


def _run(ctx: Ctx, batch: dict, wt: Path):
    q, n = ctx.queue, batch["id"]
    if ctx.remote:
        git(ctx.repo, "fetch", "-q", ctx.remote)
    if git(ctx.repo, "config", "--get", "merge.ocw-spec.driver", check=False).returncode:
        spec_version.install_driver(ctx.repo)
    if wt.exists():
        _remove_worktree(ctx, wt, batch["branch"])
    wt.parent.mkdir(parents=True, exist_ok=True)
    git(ctx.repo, "worktree", "add", "-q", "-B", batch["branch"], str(wt), ctx.base)
    ctx.hooks.prepare(wt)

    merged, rejected = assemble(ctx, wt, n, batch["branches"])
    batch["merged"] = [b for b, _ in merged]
    batch["merged_shas"] = merged
    batch["rejected"] = rejected
    for r in rejected:
        q.event("rejected", branch=r["branch"], batch=n, reason=r["reason"], log=r["log"], files=r["files"],
                conflicts_with=r["with"])
    _drop(q, [r["branch"] for r in rejected])
    if not merged:
        batch["state"] = "empty"
        _remove_worktree(ctx, wt, batch["branch"])
        return
    groups = order_spec(ctx, wt, n, merged)

    for attempt in range(1, PUSH_TRIES + 1):
        result = check_with_retry(ctx, wt, batch, "" if attempt == 1 else "main%d-" % attempt)
        if result == "machine":
            batch["state"] = "machine-problem"
            _set_state(q, batch["merged"], "waiting")
            q.event("batch-requeued", batch=n, branches=batch["merged"],
                    reason="twice no result of the check: " + machine_reason(Path(batch["check_logs"][-1])))
            _remove_worktree(ctx, wt, batch["branch"])
            return
        if result == "fail":
            batch["state"] = "failed-needs-bisect"
            _set_state(q, batch["merged"], "bisect", n)
            q.write_batch(batch)
            on_needs_bisect(ctx, batch)
            return
        batch["state"] = "pushing"
        q.write_batch(batch)
        sha = git(wt, "rev-parse", "HEAD").stdout.strip()
        old = git(wt, "rev-parse", ctx.base).stdout.strip()
        rc, out = ctx.hooks.guard(wt, sha, old)
        if rc:
            batch["state"], batch["guard"] = "failed-guard", out
            _set_state(q, batch["merged"], "held", n)
            q.event("guard-refused", batch=n, branches=batch["merged"], output=out[-2000:])
            return
        rc, out = ctx.hooks.push(wt, sha)
        if rc == 0:
            batch["sha"] = sha
            break
        if not _main_moved(out) or attempt == PUSH_TRIES:
            raise RuntimeError("push refused: %s" % out[-500:])
        # main moved: drop the landing commit, take in origin/main, check again
        if _head_subject(wt).startswith(LANDING_SUBJECT):
            git(wt, "reset", "-q", "--hard", "HEAD^")
        if ctx.remote:
            git(ctx.repo, "fetch", "-q", ctx.remote)
        r = git(wt, "merge", "--no-edit", "-m", "Merge origin/main into merge/batch-%d" % n, ctx.base, check=False)
        if r.returncode:
            git(wt, "merge", "--abort", check=False)
            batch["state"] = "requeued"
            _set_state(q, batch["merged"], "waiting")
            q.event("batch-requeued", batch=n, branches=batch["merged"],
                    reason="main moved and conflicts with the batch: the next batch sorts it out")
            _remove_worktree(ctx, wt, batch["branch"])
            return
        q.event("main-moved", batch=n, attempt=attempt)

    batch["state"] = "landing"
    q.write_batch(batch)
    sha = batch["sha"]
    # main has the batch now: nothing below may send its branches back to the queue
    batch["landed"] = list(batch["merged"])
    note_windows_catchup(ctx, batch, wt, merged)
    landed_text = (wt / "SPECIFICATION.md").read_text(encoding="utf-8") if (wt / "SPECIFICATION.md").is_file() else ""
    for (br, msha), rows in zip(merged, groups):
        nums = spec_version.numbers_of(landed_text, rows) if rows else []
        q.event("landed", branch=br, batch=n, sha=msha, main=sha, spec=nums)
    _drop(q, batch["landed"])
    gclog = q.logs / ("batch-%d-gc.log" % n)
    batch["gc"] = _safe(batch, "remote-gc", ctx.hooks.start_gc, batch["landed"] + [batch["branch"]], gclog)
    batch["state"] = "landed"
    _remove_worktree(ctx, wt, batch["branch"])


# ---------------------------------------------------------------------------
# Command line
# ---------------------------------------------------------------------------


def check_record_ok(tree: str, root: Path) -> bool:
    rec = merge_check.read_record(tree, merge_check.records_dir(root))
    return bool(rec) and rec.get("exit") == 0


def status_text(s: dict) -> str:
    lines = ["merge queue (%s): %d waiting" % (s["dir"], s["waiting"])]
    for e in s["entries"]:
        lines.append("  %-3s %-40s %-10s %-8s %s%s" % (e.get("position") or "-", e["branch"], (e.get("sha") or "")[:10],
                                                     e["state"], e.get("added_at") or "",
                                                     " (batch %s)" % e["batch"] if e.get("batch") else ""))
    b = s.get("batch")
    if b:
        lines.append("batch %s: %s%s – %s" % (b.get("id"), b.get("state"), " (running)" if s["running"] else "",
                                             ", ".join(b.get("merged") or b.get("branches") or [])))
    for nb in s["needs_bisect"]:
        lines.append("held (needs bisect): batch %s: %s" % (nb["batch"], ", ".join(nb["branches"])))
    for e in s["events"][:10]:
        lines.append("  %s %-14s %s" % (e.get("time"), e.get("event"),
                                        " ".join("%s=%s" % (k, v) for k, v in e.items() if k not in ("time", "event"))))
    return "\n".join(lines)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0], epilog=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    a_ = sub.add_parser("add", help="queue a pushed branch that passed its check")
    a_.add_argument("branch")
    a_.add_argument("--no-check-record", action="store_true", help="queue without a passing check record of its tree")
    sub.add_parser("list", help="the queue")
    st = sub.add_parser("status", help="the queue, the batch, the last events")
    st.add_argument("--json", action="store_true")
    ev = sub.add_parser("events", help="the event log (JSON lines)")
    ev.add_argument("-n", type=int, default=20)
    ev.add_argument("--branch")
    rm = sub.add_parser("remove", help="take a branch out of the queue")
    rm.add_argument("branch")
    rm.add_argument("--force", action="store_true", help="also from a running batch's list (the batch goes on)")
    sub.add_parser("run-batch", help="assemble, check and land one batch (the dashboard starts it)")
    gc = sub.add_parser("gc", help="clean up landed branches on the build machines (a landed batch starts it by itself)")
    gc.add_argument("--log", required=True)
    gc.add_argument("branches", nargs="+", metavar="BRANCH")
    bd = sub.add_parser("bisect-done", help="resolve a held batch: CULPRITs rejected, the rest back to the queue")
    bd.add_argument("batch", type=int)
    bd.add_argument("culprits", nargs="*")
    rq = sub.add_parser("requeue", help="a held batch's branches back to the queue (no culprit)")
    rq.add_argument("batch", type=int)
    a = ap.parse_args(argv)

    qdir = queue_dir()
    q = Queue(qdir)
    if a.cmd == "add":
        cwd = Path.cwd()
        r = git(cwd, "fetch", "-q", "origin", a.branch, check=False)
        r2 = git(cwd, "rev-parse", "--verify", "-q", "origin/%s^{commit}" % a.branch, check=False)
        if r.returncode or r2.returncode:
            print("merge-queue: origin/%s not found – push the branch first" % a.branch, file=sys.stderr)
            return 2
        sha = r2.stdout.strip()
        tree = git(cwd, "rev-parse", sha + "^{tree}").stdout.strip()
        if not a.no_check_record and not check_record_ok(tree, cwd):
            print("merge-queue: no passing check of origin/%s's tree %s (test-output/checks/): run "
                  "scripts/merge-check.sh on the pushed commit first (or --no-check-record)" % (a.branch, tree[:12]),
                  file=sys.stderr)
            return 2
        try:
            e = q.add(a.branch, sha)
        except ValueError as err:
            print("merge-queue: %s" % err, file=sys.stderr)
            return 2
        print("merge-queue: %s (%s) queued, position %s; results in %s"
              % (a.branch, sha[:10], Queue.position(q.load(), a.branch), q.events_file))
        return 0
    if a.cmd in ("list", "status"):
        s = snapshot(qdir)
        if getattr(a, "json", False):
            print(json.dumps(s, indent=1))
        else:
            print(status_text(s) if a.cmd == "status" else "\n".join(status_text(s).splitlines()[:len(s["entries"]) + 1]))
        return 0
    if a.cmd == "events":
        for e in q.events(a.n, a.branch):
            print(json.dumps(e))
        return 0
    if a.cmd == "remove":
        try:
            q.remove(a.branch, a.force)
        except KeyError:
            print("merge-queue: %s is not queued" % a.branch, file=sys.stderr)
            return 1
        except ValueError as err:
            print("merge-queue: %s" % err, file=sys.stderr)
            return 2
        print("merge-queue: %s removed" % a.branch)
        return 0
    if a.cmd == "gc":
        hooks = Hooks(main_checkout())
        return 0 if all([hooks.remote_gc(b, Path(a.log)) == 0 for b in a.branches]) else 1
    if a.cmd == "run-batch":
        repo = main_checkout()
        b = run_batch(Ctx(repo, qdir, default_worktrees(repo)))
        print(json.dumps({k: b.get(k) for k in ("id", "state", "merged", "rejected", "sha", "error")}))
        return 0 if b.get("state") in ("landed", "empty", "empty-queue", "busy") else 1
    if a.cmd == "bisect-done":
        print(json.dumps(resolve_bisect(q, a.batch, a.culprits)))
        return 0
    if a.cmd == "requeue":
        print(json.dumps(resolve_bisect(q, a.batch, [])))
        return 0
    return 2


if __name__ == "__main__":
    sys.exit(main())
