"""The cleanup rules of the build machines' disks (spec 11.2) – the one rule
set used by both `scripts/remote-gc.sh` (remote_gc.py) and the dashboard's
janitor (janitor.py).

A branch counts as merged when it is fully contained in one of the
integration branches: `main` and `realism` (env `OCW_GC_INTEGRATION_BRANCHES`,
names separated by spaces or commas; `main` always counts), as they are on
origin (`main` also as the local branch). The reason names the branch it landed
on. The integration branches themselves are never finished. "Commits of its
own": the branch's tip is no state of an integration branch (not on a
first-parent line, never in origin's reflog), or the branch's own reflog shows
that it made that commit; a branch just made from an older state has neither.

A build machine holds the main checkout and, next to it, one checkout per
branch that was ever built there (`<repo>-<branch, "/" as "-">`, made by
`scripts/remote.sh`). Each is sorted into a class by its name; the rule of
the class says whether its `target/` goes, and whether the whole checkout
goes too:

* never touched, except that a target/ above the size cap (`warm_max_gb`,
  80 GB) is cleared in the fixed checkouts HEAD, merge, nightly and trace:
  the main checkout (no cap), `<repo>-HEAD` (the release / deploy
  checkout of detached builds), `<repo>-merge` (the warm merge checkout
  every merge check reuses, `OCW_REMOTE_MERGE=1`; spec 11.2 *Faster
  merges*: its target/ stays warm on purpose), `<repo>-nightly` and
  `<repo>-trace` (the warm checkouts of the nightly and the traced full
  runs, spec 11.2 *Only what changed*), a directory with a `.git` of its own (a
  clone such as `<repo>-ART`: remote.sh's checkouts are plain copies), a
  checkout a live task marker names (running or waiting), and anything
  used or synced within the last hour (`target_idle_h`, env
  `OCW_GC_TARGET_IDLE_H`, default 1; user 2026-12-19, was 24 h) – except an agent checkout whose
  branch is gone;
* agent (`worktree-agent-*`): branch gone → at once; merged with
  its local worktree removed; merged with commits of its own (so
  not a fresh agent, whose branch also looks merged) and not synced for
  2 days (`agent_days`), even while the local worktree exists;
* merge (`merge-*`, branch `merge/…`; not `<repo>-merge` itself): branch gone or merged, or
  not synced for 3 days (`merge_days`);
* release (`release-X.Y.Z`): the newest release (the highest version among
  the tags, Cargo.toml and the checkouts there) stays; older ones go when
  not synced for 7 days (`release_days`);
* other (`fix-*`, `strava-*`, `agent-*`, …): merged with commits
  of its own; no branch of that name (gone, or a name given by hand) → when
  not synced for 14 days (`other_days`); an open branch stays.

The whole checkout directory goes when its `target/` may go by a rule
above for a reason that does not end (branch gone or merged, no branch, an
older release), it was not synced for 30 days (`checkout_days`), no local
worktree uses the branch and it holds no file under `test-output/` or
`data/` (output that may never have been fetched: such a checkout stays and
the plan says so).

Cleanup on merge (`remote-gc.sh --branch BRANCH`, op `branchco`): after the
branch's `test-output/` was copied to the coordinator (and the art collector
ran), the branch's WHOLE checkout directory goes – `OCW-<branch>` and
`OCW-merge-<branch>` – on every reachable machine, except the main checkout,
`<repo>-HEAD`, the warm checkouts, a busy checkout (live task marker) and one
synced within `branch_recent_h` (1 h). `data/` goes with it only when it is
under 1 GB; a larger `data/` stays in place (the rest of the checkout goes) and
is listed. A checkout whose copy failed is not deleted.

Low-disk mode (`low_free_gb`, default 15 GB): when the checkouts' disk has
less free space than that, the target/ of every agent, merge and other
checkout whose branch is merged (or gone) is deleted too, even
when it was synced within `target_idle_h`, oldest first, until the free space,
with what the plan already frees, is back above the threshold; each
deletion says "low disk (X free, below Y)". Open (unmerged) branches, the
main checkout, `<repo>-HEAD`, `<repo>-merge`, release checkouts and busy
checkouts stay.
If the rename of a target/ to `target.ocw-gc.PID` fails (a full disk), it is
deleted in place instead (`rm -rf`; on Windows the long-path delete).

Other trees: `scripts/remote.sh` also builds other repositories next to
this one (`OCW_REMOTE_TREE`, the private hosting repository `ocw-server`),
into the sibling of the machine's repo_path named like the tree
(`~/src/ocw-server`, its branches `ocw-server-<branch>`). Their checkouts
follow the same rules with that repository's branches (`other_trees`):
only when its checkout is next to this one here; without it nothing of
that tree is touched.

Loose checkouts: folders next to the main checkout that `remote.sh` made
under another name (a tree given with `OCW_REMOTE_TREE`, e.g. a before / after
worktree, is named after its own folder: `swipe-before-HEAD`,
`main-tree-HEAD`). The proof is the folder's `.ocw-sync/`; without it, with a
`.git` of its own, as a symlink, or named like the main checkout, `<repo>-*`
or another tree's checkouts (`ocw-server*`) a folder is never one. Only its
`target/` goes, once it was idle for 24 h (`loose_idle_h`), no task names it
and no process runs in it; under disk pressure and in low-disk mode after
`target_idle_h` like the other finished checkouts. The folder, its sources,
`test-output/` and `data/` always stay. The machine checks all of it again
right before the deletion.

Besides: `target.ocw-gc.*` / `target.ocw-janitor.*` (and `<checkout>.ocw-gc.*`)
left by a failed deletion, older than 1 h (`stray_h`); the browser profiles
our web tests leave in the temp directory (`ocw-chromium-*`), older than
24 h (`temp_h`) and not named by a running process; release output folders
`~/ocw-release-X.Y.Z` older than the newest release and not changed for 7
days, unless they hold world packages; and, on Linux / macOS, old scratch folders in /tmp (`tmp_hours`, 12 h):
`tmp.*` folders of `mktemp -d` whose top level holds only app-scratch names
(`config`, `data`, `worlds`, `cache`, `home`, `runtime`, `state`, `xdg`,
`logs`; any other entry keeps the folder and the plan says so),
`appimage_extracted_*` and `ocw-lean-site-*`, owned by the build user and
not open by any process (/proc cwd and fds, `lsof +D` on the Mac) – /tmp there is
RAM (tmpfs), so above 50 % used the janitor runs a pass at once; never
`ocw-tasks`, the slot locks, `.X11-unix`, `systemd-private-*` or other
users' files. Never: sources of a kept checkout,
world data, the sccache cache (capped by `sccache_size`), task markers
(`remote.sh` sweeps those of dead processes on every run).

Deletions on Linux and macOS are gentle: lowest CPU and idle I/O priority; a folder above 256 MB goes in portions with a pause between them and
none while the machine's I/O pressure is high; a pass deletes at most 60 GB
per machine (no limit above 90 % used) and ends after 30 minutes. What it
leaves of a renamed folder (`*.ocw-gc.*`) goes first in the next pass. Windows
deletes in one piece as before.

"Last synced" is read on the machine: the newest of the checkout's
`.ocw-sync/` (rewritten by every sync), `.ocw-last-run` (touched by every
run) and cargo's directories in `target/`; without any of them the
directory's own time. Ages are counted with the machine's clock.

Everything here is pure (decisions, snippet texts, parsers) and
unit-tested in test_cleanup_rules.py.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
from pathlib import Path

AGENT_PREFIX = "worktree-agent-"
# Long-lived branches that work lands on (spec 11.2); `main` always counts.
INTEGRATION_ENV = "OCW_GC_INTEGRATION_BRANCHES"
INTEGRATION_DEFAULT = ("main", "realism")
HEAD_NAME = "HEAD"
# Fixed checkouts reused by many branches (remote.sh OCW_REMOTE_CHECKOUT /
# OCW_REMOTE_MERGE): kept warm, never cleaned (class "warm").
WARM_NAMES = ("merge", "nightly", "trace")
# what each warm checkout is for (the reason a pass keeps it)
WARM_WHY = {"merge": "warm merge checkout, reused by every merge check (never cleaned)",
            "nightly": "warm nightly checkout, reused by every nightly full run (never cleaned)",
            "trace": "warm trace checkout, reused by every traced weekly run (never cleaned)"}
STRAY_MARKS = (".ocw-gc.", ".ocw-janitor.")
TEMP_PREFIXES = ("ocw-chromium-",)
# Scratch folders of runs in the (RAM-backed) /tmp of Linux / macOS machines:
# `mktemp -d` folders `tmp.XXXXXXXXXX` – only when every top-level entry is an
# app-scratch name from SCRATCH_ALLOWED (anything else: kept and reported) –,
# extracted AppImages and the lean-site folders.
SCRATCH_PREFIXES = ("appimage_extracted_", "ocw-lean-site-")
SCRATCH_ALLOWED = ("config", "data", "worlds", "cache", "home", "runtime", "state", "xdg", "logs")
TMPFS_PRESSURE_PCT = 50.0   # RAM-backed /tmp above this share used: a pass at once (janitor)
RELOUT_RE = re.compile(r"^ocw-release-(\d+)\.(\d+)\.(\d+)$")
RELEASE_RE = re.compile(r"^release-(\d+)\.(\d+)\.(\d+)$")
_SAFE_NAME = re.compile(r"^[A-Za-z0-9._+-]+$")
CLASSES = ("main", "head", "warm", "foreign", "agent", "merge", "release", "other", "loose")
# "loose|NAME" is the target/ of a loose checkout, "loose|NAME/target.ocw-gc.PID"
# what a failed deletion left there: a kind of its own, so "target" stays
# limited to the names of the main checkout's branches.
KINDS = ("target", "checkout", "branchco", "stray", "temp", "relout", "scratch", "loose")

# The thresholds, in one place: (default, unit in seconds, what it is).
LIMITS = {
    "target_idle_h": (1.0, 3600, "never touch a checkout used or synced within this many hours (except agent, branch gone); "
                                 "a finished checkout's target/ goes once it was idle this long (was 24 h until 2026-12-19; "
                                 "OCW_GC_RECENT_H still works as a fallback)"),
    "agent_days": (2.0, 86400, "agent checkout merged with its own commits: not synced for this many days"),
    "merge_days": (3.0, 86400, "merge checkout: not synced for this many days (whatever its branch)"),
    "release_days": (7.0, 86400, "release checkout / release output folder older than the newest release: idle days"),
    "other_days": (14.0, 86400, "other checkout without a branch of its name: not synced for this many days"),
    "checkout_days": (30.0, 86400, "the whole checkout directory goes after this many days (no test-output/, data/)"),
    "loose_idle_h": (24.0, 3600, "loose checkout (made by remote.sh under another name than <repo>-*, e.g. a before / after "
                                 "tree): its target/ goes once it was idle this many hours (only the target/, ever)"),
    "stray_h": (1.0, 3600, "leftover of a failed deletion (target.ocw-gc.*): older than this many hours"),
    "temp_h": (24.0, 3600, "browser profile of a web test in the temp directory: older than this many hours"),
    "tmp_hours": (12.0, 3600, "scratch folder in /tmp (tmp.* with only app-scratch entries, appimage_extracted_*, "
                          "ocw-lean-site-*), ours, not open by any process: older than this many hours"),
    "warm_max_gb": (80.0, 1e9, "size cap of a fixed checkout (merge, nightly, trace; HEAD once idle for target_idle_h): its target/ is cleared when it is above "
                               "this many GB and the checkout is not busy (warm checkouts are otherwise never cleaned)"),
    "branch_recent_h": (1.0, 3600, "cleanup on merge (--branch): a branch checkout synced within this many hours is kept "
                                   "(run it again later)"),
    "low_free_gb": (15.0, 1e9, "low-disk mode: when the checkouts' disk has less free space than this many GB, also "
                               "delete the target/ of merged branches synced within target_idle_h, oldest first, "
                               "until this much is free (open branches stay)"),
    # Gentle deletions (spec 11.2; Linux and macOS, Windows deletes as before)
    "pass_max_gb": (60.0, 1e9, "gentle deletion: at most this many GB per pass and machine, the oldest / largest first; the "
                               "rest goes in the next pass (0: no limit)"),
    "pass_full_pct": (90.0, 1, "gentle deletion: above this many % of disk used OCW_GC_PASS_MAX_GB does not apply"),
    "pass_max_min": (30.0, 60, "gentle deletion: a pass stops deleting after this many minutes; the rest goes in the next pass"),
    "portion_files": (1000.0, 1, "gentle deletion: a large folder goes in portions of at most this many files"),
    "portion_gb": (1.0, 1e9, "gentle deletion: … and about this many GB"),
    "portion_pause_s": (1.0, 1, "gentle deletion: seconds between two portions"),
    "io_max_pct": (40.0, 1, "gentle deletion: no further portion while the machine's I/O pressure (/proc/pressure/io, some "
                            "avg10) is above this many % (macOS has no such file: not checked)"),
    "io_wait_min": (10.0, 60, "gentle deletion: wait at most this many minutes for the pressure to fall, then leave the rest for "
                              "the next pass"),
}


def env_name(key: str) -> str:
    return "OCW_GC_" + key.upper()


def limits(env=None) -> dict:
    """The thresholds in seconds: the defaults, each overridden by its
    environment variable (OCW_GC_RECENT_H=48, OCW_GC_MERGE_DAYS=5, …;
    fractions allowed, a negative or unreadable value keeps the default)."""
    env = os.environ if env is None else env
    out = {}
    for key, (default, unit, _what) in LIMITS.items():
        v = default
        try:
            raw = env.get(env_name(key))
            if raw in (None, "") and key == "target_idle_h":
                raw = env.get("OCW_GC_RECENT_H")  # the old name
            if raw not in (None, ""):
                f = float(raw)
                if f >= 0:
                    v = f
        except (TypeError, ValueError):
            pass
        out[key] = v * unit
    return out


def integration_branches(env=None) -> tuple:
    """The branches that finished work lands on: `main` first, then those of
    OCW_GC_INTEGRATION_BRANCHES (default: realism)."""
    env = os.environ if env is None else env
    names = [n for n in re.split(r"[\s,]+", env.get(INTEGRATION_ENV) or "") if n] or list(INTEGRATION_DEFAULT)
    return tuple(dict.fromkeys(["main"] + names))


def limits_help(lim: dict | None = None) -> str:
    lim = limits() if lim is None else lim
    rows = []
    for key, (default, unit, what) in LIMITS.items():
        rows.append("  %-22s %-5g (default %g)  %s" % (env_name(key), lim[key] / unit, default, what))
    rows.append("  %s  %s (default %s)  a branch contained in one of these on origin counts as merged; main always does" % (
        INTEGRATION_ENV, " ".join(integration_branches()), " ".join(INTEGRATION_DEFAULT)))
    return "\n".join(rows)


# --------------------------------------------------------------------------
# Names
# --------------------------------------------------------------------------


def dir_suffix(branch: str) -> str:
    """The checkout directory suffix remote.sh gives a branch."""
    return branch.replace("/", "-")


def version_of(text: str):
    m = re.search(r"(\d+)\.(\d+)\.(\d+)", text or "")
    return tuple(int(x) for x in m.groups()) if m else None


def fmt_version(v) -> str:
    return ".".join(str(x) for x in v) if v else "?"


def classify(name: str, base: str):
    """(class, suffix) of a directory next to the main checkout `base`
    ("OCW"); (None, None) for a directory that is no checkout of it."""
    if name == base:
        return "main", ""
    if not name.startswith(base + "-"):
        return None, None
    s = name[len(base) + 1:]
    if s == HEAD_NAME:
        return "head", s
    if s in WARM_NAMES:
        return "warm", s
    if s.startswith(AGENT_PREFIX):
        return "agent", s
    if s == "merge" or s.startswith("merge-"):
        return "merge", s
    if RELEASE_RE.match(s):
        return "release", s
    return "other", s


def is_stray(name: str) -> bool:
    return any(m in name for m in STRAY_MARKS)


def is_loose_name(name: str, base: str) -> bool:
    """Whether a folder next to the main checkout `base` may be a loose
    checkout by its name (the machine must prove it: `.ocw-sync/`, no `.git`,
    no symlink): one plain name that is not the main checkout (in any case:
    two of our systems ignore it), `<base>-*`, another tree's checkout or a
    leftover. None next to another tree (`base` in OTHER_TREES): the main
    checkout's own inventory lists them."""
    low = name.lower()
    others = [t.lower() for t in OTHER_TREES]
    if base.lower() in others or not _SAFE_NAME.match(name) or name[0] in ".-" or ".." in name or is_stray(name):
        return False
    if low == base.lower() or name.startswith(base + "-"):
        return False
    return not any(low == t or low.startswith(t + "-") for t in others)


def fmt_age(s) -> str:
    s = int(max(0, s or 0))
    if s >= 86400:
        return "%dd %dh" % (s // 86400, s % 86400 // 3600)
    if s >= 3600:
        return "%dh %02dm" % (s // 3600, s % 3600 // 60)
    return "%dm" % (s // 60)


def gb(n) -> str:
    return "%.1f GB" % ((n or 0) / 1e9)


# --------------------------------------------------------------------------
# Git facts (on the coordinator)
# --------------------------------------------------------------------------


def branch_state(suffix: str, facts: dict) -> str:
    """"integration" (main, realism, …: never finished), "gone" (no branch
    gives this directory name), "merged-own" (merged into an integration
    branch, with commits of its own), "merged-fresh" (its tip is a state of
    an integration branch that it did not make: a branch just made, or
    fast-forwarded) or "open"."""
    if suffix in facts.get("integration", ()):
        return "integration"
    if suffix not in facts.get("branches", ()):
        return "gone"
    if suffix in facts.get("own", ()):
        return "merged-own"
    if suffix in facts.get("merged", ()):
        return "merged-fresh"
    return "open"


def merged_into(suffix: str, facts: dict) -> str:
    """The integration branch a merged branch landed on (for the reason)."""
    return facts.get("into", {}).get(suffix, "main")


def make_facts(branches, merged=(), own=(), worktrees=(), release=None, into=None, integration=None) -> dict:
    """Facts from branch names; two branches with one directory name
    (a/b and a-b) count as the more careful state of the two. `into`: merged
    branch -> the integration branch it is in (main when not named)."""
    branches, merged, own = set(branches), set(merged), set(own)
    integration = integration_branches() if integration is None else integration
    by = {}
    for b in branches:
        by.setdefault(dir_suffix(b), []).append(b)
    return {
        "branches": set(by),
        "merged": {s for s, bs in by.items() if all(b in merged for b in bs)},
        "own": {s for s, bs in by.items() if all(b in own for b in bs)},
        "into": {s: next((into[b] for b in bs if into[b] != "main"), "main")
                 for s, bs in by.items() if into and all(b in into for b in bs)},
        "integration": {dir_suffix(b) for b in integration},
        "worktrees": {dir_suffix(b) for b in worktrees},
        "release": release,
    }


# Reflog subjects of entries that made a commit (not "branch: Created from",
# "reset:", a fast-forward or a rebase, which can all end on another's commit).
_COMMITTED = ("commit", "cherry-pick", "revert", "am:")


def git_facts(repo: Path, main: str = "main", integration=None) -> dict:
    """The facts of the repository at `repo`: its branches, those contained
    in an integration branch (integration_branches(): on origin, main also as
    the local branch), those of them with commits of their own, the branches
    of live worktrees and the newest release (tags vX.Y.Z and main's
    Cargo.toml). A branch has commits of its own when its tip is no state of
    an integration branch (on none's first-parent line, not in origin's
    reflog) or its reflog shows that it made that commit."""
    def git(*a):
        return subprocess.run(["git", "-C", str(repo)] + list(a), capture_output=True, text=True,
                              timeout=60).stdout
    integration = integration_branches() if integration is None else tuple(integration)
    integration = tuple(dict.fromkeys((main,) + tuple(b for b in integration if b != "main")))
    tips = {}
    for l in git("for-each-ref", "--format=%(objectname) %(refname:short)", "refs/heads").splitlines():
        sha, _, name = l.partition(" ")
        if name:
            tips[name] = sha
    if main not in tips:
        # Without the branch list every checkout would look like "branch gone".
        raise RuntimeError("no branch %r in %s: no git facts, nothing is decided" % (main, repo))
    into, states = {}, set()
    for name in integration:
        remote = "refs/remotes/origin/" + name
        refs = [remote, "refs/heads/" + name] if name == main else [remote]
        for ref in refs:
            if not git("rev-parse", "--verify", "--quiet", ref).strip():
                continue  # no such branch there (e.g. another tree without realism)
            merged = git("for-each-ref", "--merged", ref, "--format=%(refname:short)", "refs/heads").split()
            line = set(git("rev-list", "--first-parent", ref).split())
            if ref == "refs/heads/" + main and (tips[main] not in line or main not in merged):
                raise RuntimeError("git gave no history of %r in %s: nothing is decided" % (main, repo))
            for b in merged:
                into.setdefault(b, name)
            states |= line
        states |= set(git("reflog", "show", "--format=%H", remote, "--").split())
    if main not in into:
        raise RuntimeError("git gave no history of %r in %s: nothing is decided" % (main, repo))

    def committed(branch):
        log = git("reflog", "show", "--format=%H %gs", "refs/heads/" + branch, "--")
        return any(sha == tips[branch] and (what.startswith(_COMMITTED) or "Merge made by" in what)
                   for sha, _, what in (l.partition(" ") for l in log.splitlines()))

    own = {b for b in into if b not in integration and (tips.get(b) not in states or committed(b))}
    wt = {l[len("branch refs/heads/"):] for l in git("worktree", "list", "--porcelain").splitlines()
          if l.startswith("branch refs/heads/")}
    versions = [v for v in (version_of(t) for t in git("tag", "--list", "v[0-9]*").split()) if v]
    m = re.search(r'^version\s*=\s*"(\d+\.\d+\.\d+)"', git("show", main + ":Cargo.toml"), re.M)
    if m:
        versions.append(version_of(m.group(1)))
    return make_facts(tips, set(into), own, wt, max(versions) if versions else None, into, integration)


# --------------------------------------------------------------------------
# The rules
# --------------------------------------------------------------------------


def last_synced(c: dict):
    """Epoch of the checkout's last sync or use; None when unknown."""
    t = max(c.get("sync") or 0, c.get("used") or 0)
    return t or (c.get("mtime") or None)


def decide(c: dict, facts: dict, lim: dict, now: float, newest_release=None) -> dict:
    """The rule for one checkout: {"action": "keep" | "target" | "checkout",
    "reason", "cls", "state", "idle", "note"?}. `c`: {"name", "cls",
    "suffix", "busy", "sync", "used", "mtime", "target_bytes" (None: no
    target/), "out_bytes", "other_bytes"}."""
    cls, suffix = c["cls"], c["suffix"]
    last = last_synced(c)
    idle = None if last is None else max(0.0, now - last)
    state = branch_state(suffix, facts) if cls in ("agent", "merge", "other") else None
    live = suffix in facts.get("worktrees", ())
    out = {"cls": cls, "state": state, "idle": idle}

    def keep(reason, merged_recent=False):
        return dict(out, action="keep", reason=reason, merged_recent=merged_recent)

    if cls == "main":
        return keep("main checkout")
    if cls == "head":
        # Like a warm checkout: the checkout stays, a target/ above the cap goes.
        # Only once it was idle, so a release's files can be fetched first.
        tb = c.get("target_bytes")
        if (tb is not None and tb > lim["warm_max_gb"] and not c.get("busy")
                and idle is not None and idle >= lim["target_idle_h"]):
            return dict(out, action="target", reason="release / deploy checkout's target/ is %s, above the %s cap (OCW_GC_WARM_MAX_GB)" % (
                gb(tb), gb(lim["warm_max_gb"])))
        return keep("release / deploy checkout (only a size cap on its target/)")
    if cls == "warm":
        tb = c.get("target_bytes")
        if tb is not None and tb > lim["warm_max_gb"] and not c.get("busy"):
            return dict(out, action="target", reason="warm checkout's target/ is %s, above the %s cap (OCW_GC_WARM_MAX_GB)" % (
                gb(tb), gb(lim["warm_max_gb"])))
        return keep(WARM_WHY.get(c.get("suffix") or "", WARM_WHY["merge"]))
    if cls == "foreign":
        return keep("has a .git of its own: not a remote.sh checkout (never cleaned)")
    if c.get("busy"):
        return keep("in use (running or waiting task)")
    if c.get("open"):
        return keep("in use (a process runs in it)")
    if idle is None:
        return keep("last sync unknown")
    ago = fmt_age(idle)
    if cls == "loose":
        why = "loose checkout (made by remote.sh, not named after the main one)"
        if c.get("target_bytes") is None:
            return keep("%s, no target/ (the folder always stays)" % why)
        if idle < lim["loose_idle_h"]:
            return keep("%s, idle for only %s" % (why, ago), idle >= lim["target_idle_h"])
        return dict(out, action="target", reason="%s, idle for %s" % (why, ago))
    if state == "integration":
        return keep("integration branch (never treated as finished)")
    recent = idle < lim["target_idle_h"]
    landed = "merged into %s" % merged_into(suffix, facts)
    why, final = None, False  # final: the reason cannot end (the whole checkout may go)
    if cls == "agent":
        if state == "gone":
            why, final, recent = "branch gone", True, False
        elif state.startswith("merged") and not live:
            why, final = landed + ", worktree removed", True
        elif state == "merged-own":
            if idle >= lim["agent_days"]:
                why = "%s (with its own commits), not synced for %s" % (landed, ago)
            else:
                return keep("%s, synced %s ago (worktree exists)" % (landed, ago), True)
        elif state == "merged-fresh":
            if idle < lim["other_days"]:
                return keep("new agent branch (no commits of its own yet)")
            why = "agent branch without commits of its own, not synced for %s" % ago
        else:
            return keep("branch open")
    elif cls == "merge":
        if state == "gone":
            why, final = "branch gone", True
        elif state.startswith("merged"):
            why, final = landed, True
        elif idle >= lim["merge_days"]:
            why = "merge checkout not synced for %s" % ago
        else:
            return keep("merge in progress (branch open, synced %s ago)" % ago)
    elif cls == "release":
        v = version_of(suffix)
        if newest_release is None or v >= newest_release:
            return keep("newest release checkout")
        if idle < lim["release_days"]:
            return keep("older release (newest: %s), synced %s ago" % (fmt_version(newest_release), ago))
        why, final = "older release (newest: %s), not synced for %s" % (fmt_version(newest_release), ago), True
    else:
        if state == "merged-own":
            why, final = landed, True
        elif state == "gone":
            if idle < lim["other_days"]:
                return keep("no branch of this name, synced %s ago" % ago)
            why, final = "no branch of this name, not synced for %s" % ago, True
        elif state == "merged-fresh":
            if idle < lim["other_days"]:
                return keep("branch without commits of its own (new, or fast-forwarded), synced %s ago" % ago)
            why = "branch without commits of its own (new, or fast-forwarded), not synced for %s" % ago
        else:
            return keep("branch open")
    if recent:
        return keep("%s, but synced %s ago" % (why, ago), True)
    has_target = c.get("target_bytes") is not None
    if final and idle >= lim["checkout_days"] and not live:
        if c.get("out_bytes"):
            note = "checkout kept: test-output/ or data/ in it (%s) may never have been fetched" % gb(c["out_bytes"])
            if has_target:
                return dict(out, action="target", reason=why, note=note)
            return keep("%s; %s" % (why, note))
        return dict(out, action="checkout", reason="%s; whole checkout: idle for %s" % (why, ago))
    if not has_target:
        return keep("%s; no target/ (sources stay until idle for %s)" % (why, fmt_age(lim["checkout_days"])))
    return dict(out, action="target", reason=why)


def plan(inv: dict, facts: dict, lim: dict | None = None, now: float | None = None) -> dict:
    """What the rules do on one machine: {"items": [...], "newest_release"}.
    An item: {"kind" (target | checkout | stray | temp | relout), "cls",
    "name", "op" ("kind|name": what the delete snippet takes), "path" (for
    the log), "bytes" (freed if deleted), "delete", "reason", "note",
    "idle", "busy"}. `inv` is a parsed inventory; ages use its clock."""
    lim = limits() if lim is None else lim
    now = inv.get("now") or now or 0
    versions = [facts.get("release")] + [version_of(c["suffix"]) for c in inv.get("checkouts", []) if c["cls"] == "release"]
    versions += [version_of(r["name"]) for r in inv.get("relout", [])]
    versions = [v for v in versions if v]
    newest = max(versions) if versions else None
    items = []
    for c in inv.get("checkouts", []):
        d = decide(c, facts, lim, now, newest)
        tb = c.get("target_bytes")
        whole = (tb or 0) + (c.get("other_bytes") or 0) + (c.get("out_bytes") or 0)
        kind = "checkout" if d["action"] == "checkout" else "loose" if c["cls"] == "loose" else "target"
        items.append({
            "kind": kind, "cls": d["cls"], "name": c["name"], "op": "%s|%s" % (kind, c["name"]),
            "path": c["name"] + ("/" if kind == "checkout" else "/target"),
            "bytes": whole if kind == "checkout" else (tb or 0), "delete": d["action"] != "keep",
            "reason": d["reason"], "note": d.get("note"), "idle": d["idle"],
            "busy": bool(c.get("busy") or c.get("open")), "has_target": tb is not None, "rest_bytes": (c.get("other_bytes") or 0) + (c.get("out_bytes") or 0),
            "out_bytes": c.get("out_bytes") or 0, "state": d["state"],
            "merged_recent": bool(d.get("merged_recent"))})
        for s in c.get("strays", []):
            items.append(_aged("loose" if c["cls"] == "loose" else "stray", c["cls"], c["name"] + "/" + s["name"],
                               c["name"] + "/" + s["name"], s, now, lim["stray_h"], "left by an unfinished deletion",
                               c.get("busy") or c.get("open")))
    for s in inv.get("strays", []):
        items.append(_aged("stray", "other", s["name"], s["name"] + "/", s, now, lim["stray_h"],
                           "checkout left by an unfinished deletion", False))
    for t in inv.get("temp", []):
        items.append(_aged("temp", "temp", t["name"], "tmp/" + t["name"], t, now, lim["temp_h"],
                           "browser profile of a web test", t.get("in_use"), "a running process uses it"))
    for t in inv.get("scratch", []):
        what = "scratch folder in /tmp"
        it = _aged("scratch", "scratch", t["name"], "tmp/" + t["name"], t, now, lim["tmp_hours"], what,
                   t.get("in_use"), "open by a running process")
        if t["name"].startswith("tmp.") and t.get("entries") is not None:
            odd = [e for e in t["entries"] if e not in SCRATCH_ALLOWED]
            if odd or not t["entries"]:
                it.update(delete=False, reason="tmp.* folder with %s (not app scratch: kept)" % (
                    ", ".join(odd[:4]) if odd else "nothing in it"))
        items.append(it)
    for r in inv.get("relout", []):
        v = version_of(r["name"])
        it = _aged("relout", "release-output", r["name"], "~/" + r["name"], r, now, lim["release_days"],
                   "output of an older release (newest: %s)" % fmt_version(newest), False)
        if v >= newest:
            it.update(delete=False, reason="output of the newest release")
        elif r.get("worlds"):
            it.update(delete=False, reason="holds world packages (never deleted)")
        items.append(it)
    return {"items": items, "newest_release": newest}


def _aged(kind, cls, name, path, e, now, limit, what, busy, busy_text="in use (running or waiting task)") -> dict:
    age = max(0.0, now - (e.get("mtime") or now))
    it = {"kind": kind, "cls": cls, "name": name, "op": "%s|%s" % (kind, name), "path": path,
          "bytes": e.get("bytes") or 0, "idle": age, "busy": bool(busy), "note": None}
    if busy:
        return dict(it, delete=False, reason=busy_text)
    if age < limit:
        return dict(it, delete=False, reason="%s, only %s old" % (what, fmt_age(age)))
    return dict(it, delete=True, reason="%s, %s old" % (what, fmt_age(age)))


def branch_item(base: str, branch: str) -> dict:
    """Cleanup on merge: the whole checkout of that branch (after its
    test-output/ was copied away; `data/` over 1 GB stays), whatever the
    rules say (the coordinator names the branch it merged or abandoned)."""
    name = base + "-" + dir_suffix(branch)
    cls, _ = classify(name, base)
    if (cls in (None, "main", "head", "warm") or dir_suffix(branch) in {dir_suffix(b) for b in integration_branches()}
            or not _SAFE_NAME.match(name)):
        raise ValueError("refusing branch %r" % branch)
    return {"kind": "branchco", "cls": cls, "name": name, "op": "branchco|" + name, "path": name,
            "bytes": 0, "delete": True, "reason": "cleanup on merge (--branch %s)" % branch, "note": None}


def lru_candidates(p: dict, idle_s: float) -> list:
    """Under disk pressure: kept checkouts whose target/ may go anyway –
    agent, merge, other and loose checkouts idle for `idle_s`, oldest first."""
    c = [i for i in p["items"] if i["kind"] in ("target", "loose") and not i["delete"] and i.get("has_target") and not i["busy"]
         and i["cls"] in ("agent", "merge", "other", "loose") and i["idle"] is not None and i["idle"] >= idle_s]
    # oldest first (by whole hours), the largest first among equal age
    return sorted(c, key=lambda i: (-int(i["idle"] // 3600), -(i["bytes"] or 0)))


def low_disk_candidates(p: dict) -> list:
    """Low-disk mode: kept checkouts of merged (or gone) branches – agent,
    merge and other – whose target/ stays only because it was synced within
    `target_idle_h`, and loose checkouts idle for at least `target_idle_h`;
    oldest first. Open branches, the main checkout, HEAD,
    releases and busy checkouts are never in it."""
    c = [i for i in p["items"] if i["kind"] in ("target", "loose") and not i["delete"] and i.get("has_target")
         and not i["busy"] and i.get("merged_recent") and i["cls"] in ("agent", "merge", "other", "loose")]
    return sorted(c, key=lambda i: -(i["idle"] or 0))


def apply_low_disk(p: dict, disk: dict, lim: dict) -> list:
    """Marks for deletion (in place: delete, reason) the low-disk
    candidates, oldest first, until the disk's free space, with what the
    plan already frees, is back at `low_free_gb`. Returns the marked items;
    nothing when the free space is not below the threshold or unknown."""
    free, need = disk.get("free"), lim.get("low_free_gb")
    if free is None or not need or free >= need:
        return []
    free += sum(i["bytes"] or 0 for i in p["items"] if i["delete"])
    out = []
    for i in low_disk_candidates(p):
        if free >= need:
            break
        i["delete"] = True
        i["reason"] = "low disk (%s free, below %s): %s" % (gb(disk["free"]), gb(need), i["reason"])
        free += i["bytes"] or 0
        out.append(i)
    return out


# --------------------------------------------------------------------------
# Gentle deletions: a pass's limit (spec 11.2)
# --------------------------------------------------------------------------

NO_LIMIT = float("inf")
SMALL_KB = 262144      # a folder below 256 MB goes in one piece
BIG_FILE_KB = 4096     # a file from 4 MB on is counted and removed by itself
IO_POLL_S = 5          # between two looks at the I/O pressure


def pass_budget(lim: dict, pct, os_name: str = "linux") -> float:
    """How many bytes one pass may delete on a machine whose checkouts' disk
    is `pct` % used: OCW_GC_PASS_MAX_GB; NO_LIMIT above OCW_GC_PASS_FULL_PCT
    (a nearly full disk comes first), with the setting 0 and on Windows."""
    most = lim.get("pass_max_gb", 60e9)
    if os_name == "windows" or not most or (pct is not None and pct > lim.get("pass_full_pct", 90.0)):
        return NO_LIMIT
    return most


def pass_limit(items: list, budget: float) -> tuple:
    """(now, later): what one pass deletes of `items` ({"path", "bytes",
    "idle", "level"?}). Within the budget: all, in the given order. Else
    ordered by level, what an earlier pass left unfinished first, then the
    oldest (whole hours), the largest first among equal age, until the budget
    is reached. The item that crosses it is still in: the machine stops in
    the middle of it and the next pass goes on there, so a folder larger than
    the limit goes too."""
    if sum(i.get("bytes") or 0 for i in items) <= budget:
        return list(items), []
    order = sorted(items, key=lambda i: (i.get("level") or 0, not is_stray(i["path"]), -int((i.get("idle") or 0) // 3600),
                                         -(i.get("bytes") or 0)))
    now, total = [], 0
    for n, i in enumerate(order):
        if total >= budget:
            return now, order[n:]
        now.append(i)
        total += i.get("bytes") or 0
    return now, []


def gentle_opts(lim: dict | None = None, budget: float | None = None, left_s: float | None = None) -> dict:
    """The settings of a gentle deletion for posix_delete and the janitor's
    sweep. `budget`: bytes this call may delete (default: the pass's limit;
    NO_LIMIT: all), `left_s`: seconds left of the pass."""
    lim = limits() if lim is None else lim
    get = lambda k: lim.get(k, LIMITS[k][0] * LIMITS[k][1])  # noqa: E731
    budget = pass_budget(lim, None) if budget is None else budget
    return {"max_kb": -1 if budget == NO_LIMIT else int(max(0, budget) // 1024), "full_pct": get("pass_full_pct"),
            "max_s": int(max(0, get("pass_max_min") if left_s is None else min(left_s, get("pass_max_min")))),
            "files": max(1, int(get("portion_files"))), "kb": max(1, int(get("portion_gb") // 1024)),
            "pause_s": get("portion_pause_s"), "io_pct": int(get("io_max_pct")), "wait_s": int(get("io_wait_min")),
            "small_kb": SMALL_KB, "big_kb": BIG_FILE_KB, "poll_s": IO_POLL_S}


def totals(items: list) -> dict:
    """Per class: {"delete": [n, bytes], "keep": [n, bytes]}."""
    out = {}
    for i in items:
        t = out.setdefault(i["cls"], {"delete": [0, 0], "keep": [0, 0]})
        k = t["delete" if i["delete"] else "keep"]
        k[0] += 1
        k[1] += i["bytes"] or 0
    return out


def safe_op(op: str, base: str) -> bool:
    """A delete op the snippets may get: "kind|name" with plain names, a
    checkout of `base` that is neither the main one nor a fixed one (of
    HEAD, merge, nightly and trace only the target/: the size cap; strays
    may sit in any checkout), a loose checkout's target/ (or a leftover of
    it; the machine proves that it is one), temp and release output names by
    pattern."""
    kind, _, name = op.partition("|")
    parts = name.split("/")
    if kind not in KINDS or not all(_SAFE_NAME.match(x) and x not in (".", "..") for x in parts):
        return False
    if kind == "loose":
        return is_loose_name(parts[0], base) and (
            len(parts) == 1 or (len(parts) == 2 and parts[1].startswith("target.") and is_stray(parts[1])))
    cls, _ = classify(parts[0], base)
    if kind == "target" and len(parts) == 1 and cls in ("warm", "head"):
        return not is_stray(name)  # the size cap (decide): the fixed checkout's target/ only
    if kind in ("target", "checkout", "branchco"):
        return len(parts) == 1 and cls in ("agent", "merge", "release", "other") and not is_stray(name)
    if kind == "stray":
        if len(parts) == 1:
            return cls is not None and cls != "main" and is_stray(name)
        return len(parts) == 2 and cls is not None and parts[1].startswith("target.") and is_stray(parts[1])
    if kind == "temp":
        return len(parts) == 1 and name.startswith(TEMP_PREFIXES)
    if kind == "scratch":
        return len(parts) == 1 and (name.startswith(SCRATCH_PREFIXES) or (name.startswith("tmp.") and len(name) > 4))
    return len(parts) == 1 and bool(RELOUT_RE.match(name))


# --------------------------------------------------------------------------
# Remote snippets: inventory and deletion. POSIX ones run under /bin/sh
# (never the login shell: the Mac's is zsh, where an unmatched glob aborts
# the command); the Windows ones are PowerShell.
# --------------------------------------------------------------------------


def _sh_path(p: str) -> str:
    """A POSIX shell word for a path from machines.toml ("~/src/OCW")."""
    if p == "~" or p.startswith("~/"):
        return '"$HOME"' + _shq(p[1:]) if len(p) > 1 else '"$HOME"'
    return _shq(p)


def _shq(s: str) -> str:
    return "'" + s.replace("'", "'\\''") + "'"


def _psq(s: str) -> str:
    return "'" + s.replace("'", "''") + "'"


# (Its variables have names of their own: sh functions share the caller's.
# OCW_TASKS_DIR moves the marker directory in the tests, OCW_GC_TMP the temp
# directories searched: the tests must not see the machine's own.)
POSIX_BUSY = (r'''busy() { for bm in "${OCW_TASKS_DIR:-/tmp/ocw-tasks}"/*.json; do [ -e "$bm" ] || continue; bq=${bm##*/}; bq=${bq%%-*}; '''
              r'''grep -q "\"checkout\":\"$1\"" "$bm" && ps -p "$bq" >/dev/null 2>&1 && return 0; done; return 1; }''')


# `loose NAME`: the folder NAME in $p is a loose checkout (see the module's
# text), decided on the machine by the folder itself; `open_in DIR`: one of
# our processes has its directory, program or an open file in DIR.
POSIX_LOOSE = r'''loose() {
  [ "$lo" = 1 ] || return 1
  case "$1" in ""|[.-]*|*..*|*[!A-Za-z0-9._+-]*|*.ocw-gc.*|*.ocw-janitor.*|"$b"|"$b"-*) return 1 ;; esac
  case "$(printf %s "$1" | tr A-Z a-z)" in "$(printf %s "$b" | tr A-Z a-z)"|@OTHERS@) return 1 ;; esac
  ls -A "$p" 2>/dev/null | grep -Fx -e "$1" >/dev/null || return 1
  [ -d "$p/$1" ] && [ ! -L "$p/$1" ] && [ -d "$p/$1/.ocw-sync" ] && [ ! -L "$p/$1/.ocw-sync" ] || return 1
  [ ! -e "$p/$1/.git" ] && [ ! -L "$p/$1/.git" ] && [ ! -L "$p/$1/target" ]
}
open_in() {
  oq=$(cd "$1" 2>/dev/null && pwd -P) || return 1
  if [ -d /proc/self ]; then
    [ -n "$(find /proc/[0-9]*/cwd /proc/[0-9]*/exe /proc/[0-9]*/fd -maxdepth 1 \( -lname "$oq" -o -lname "$oq/*" \) -print -quit 2>/dev/null)" ]
  elif command -v lsof >/dev/null 2>&1; then
    lsof -n -P -u "$(id -u)" -Fn 2>/dev/null | awk -v q="n$oq" '$0 == q || index($0, q "/") == 1 { f = 1 } END { exit !f }'
  else return 1; fi
}'''


def _loose_sh(base: str) -> str:
    """The shell variable `lo` (loose checkouts are looked for next to the
    main tree only) and the functions of POSIX_LOOSE."""
    others = "|".join("%s|%s-*" % (t.lower(), t.lower()) for t in OTHER_TREES)
    return "lo=%d\n" % (base.lower() not in [t.lower() for t in OTHER_TREES]) + POSIX_LOOSE.replace("@OTHERS@", others)


def posix_inventory(repo_path: str) -> str:
    """Read-only: the machine's clock, the disks, every checkout (sizes of
    target/, of test-output/ + data/ when they hold files, of the rest; last
    sync and use; leftovers of failed deletions), the loose checkouts (lines
    "l", with "a process runs in it" instead of "has a .git"), our web tests' browser
    profiles in the temp directory, release output folders, and the
    checkouts of live task markers."""
    return r"""
export LC_ALL=C
r=@REPO@; p=${r%/*}; b=${r##*/}
@LOOSE@
mt() { stat -c %Y "$@" 2>/dev/null || stat -f %m "$@" 2>/dev/null; }
newest() { for f in "$@"; do [ -e "$f" ] && mt "$f"; done | sort -n | tail -n 1; }
kb() { du -sk "$1" 2>/dev/null | cut -f1; }
echo "@@now $(date +%s)"
echo @@disks; df -Pk "$HOME" "$p" 2>/dev/null | tail -n +2
echo @@checkouts
t=c
for d in "$r" "$r"-* : "$p"/*; do
  [ "$d" = : ] && { t=l; continue; }
  [ -d "$d" ] || continue
  n=${d##*/}
  [ $t = c ] || loose "$n" || continue
  tk=-1; [ -d "$d/target" ] && tk=$(kb "$d/target")
  ok=0; all=0
  if [ "$d" != "$r" ]; then
    for s in test-output data; do
      if [ -d "$d/$s" ] && [ -n "$(find "$d/$s" -type f 2>/dev/null | head -n 1)" ]; then k=$(kb "$d/$s"); ok=$((ok + ${k:-0})); fi
    done
    all=$(kb "$d")
  fi
  sy=$(newest "$d/.ocw-sync" "$d/.ocw-sync/synced.txt" "$d/.ocw-last-run")
  us=$(newest "$d/target" "$d"/target/*/deps "$d"/target/*/.fingerprint "$d"/target/*/incremental)
  dm=$(mt "$d"); gi=0; [ -e "$d/.git" ] && gi=1
  [ $t = l ] && open_in "$d" && gi=1
  echo "$t ${all:-0} ${tk:-0} $ok ${sy:-0} ${us:-0} ${dm:-0} $gi $n"
  for g in "$d"/target.ocw-gc.* "$d"/target.ocw-janitor.*; do
    [ -e "$g" ] || continue; k=$(kb "$g"); gm=$(mt "$g"); echo "s ${k:-0} ${gm:-0} $n/${g##*/}"
  done
done
echo @@temp
for t in ${OCW_GC_TMP:-${TMPDIR:-/tmp} /tmp}; do
  for g in "$t"/ocw-chromium-*; do
    [ -d "$g" ] || continue
    u=0; pgrep -f "${g##*/}" >/dev/null 2>&1 && u=1
    k=$(kb "$g"); gm=$(newest "$g" "$g"/*); echo "t ${k:-0} ${gm:-0} $u ${g##*/}"
  done
done
echo @@scratch
inuse() { if [ -d /proc/self ]; then
    [ -n "$(find /proc/[0-9]*/cwd /proc/[0-9]*/fd -maxdepth 1 \( -lname "$1" -o -lname "$1/*" \) -print -quit 2>/dev/null)" ] && return 0
  elif command -v lsof >/dev/null 2>&1; then [ -n "$(lsof +D "$1" 2>/dev/null)" ] && return 0; fi
  pgrep -f "${1##*/}" >/dev/null 2>&1; }
for t in ${OCW_GC_TMP:-${TMPDIR:-/tmp} /tmp}; do
  for g in "$t"/tmp.* "$t"/appimage_extracted_* "$t"/ocw-lean-site-*; do
    [ -d "$g" ] && [ ! -L "$g" ] && [ -O "$g" ] || continue
    u=0; inuse "$g" && u=1
    e=-; case "${g##*/}" in tmp.*) e=$(ls -A "$g" 2>/dev/null | tr '\n' ','); [ -n "$e" ] || e=,; esac
    k=$(kb "$g"); gm=$(newest "$g" "$g"/* "$g"/*/*); echo "x ${k:-0} ${gm:-0} $u ${g##*/} $e"
  done
done
echo @@tmpfs
td=${OCW_GC_TMP:-/tmp}; td=${td%% *}
echo "m $(df -Pk "$td" 2>/dev/null | tail -n 1 | awk '{print $2, $3}') $(stat -f -c %T "$td" 2>/dev/null)"
echo @@relout
for g in "$HOME"/ocw-release-*; do
  [ -d "$g" ] || continue
  w=0; ls "$g" 2>/dev/null | grep -qi "^world" && w=1
  k=$(kb "$g"); gm=$(newest "$g" "$g"/*); echo "r ${k:-0} ${gm:-0} $w ${g##*/}"
done
echo @@busy
for g in "${OCW_TASKS_DIR:-/tmp/ocw-tasks}"/*.json; do [ -e "$g" ] || continue; q=${g##*/}; q=${q%%-*}; ps -p "$q" >/dev/null 2>&1 && sed -n 's/.*"checkout":"\([^"]*\)".*/\1/p' "$g"; done
echo @@end
""".replace("@REPO@", _sh_path(repo_path)).replace("@LOOSE@", _loose_sh(base_name(repo_path)))


# The lowest priorities the machine has: `$gn CMD` (idle I/O class where there
# is an ionice, macOS: nice only).
POSIX_NICE = r'''gn=; nice -n 19 true 2>/dev/null && gn="nice -n 19"; ionice -c3 true 2>/dev/null && gn="ionice -c3 $gn"'''

# `gentle DIR KB`: removes DIR (KB large); status 1 and the reason in $stop
# (limit, time, io, error) when it left some of it for the next pass. A large
# DIR goes in portions: find lists its files, xargs hands them in batches to a
# shell that looks at the limits before each portion (exit 255 ends xargs);
# the emptied directories go last. $OGC_ST holds "KB deleted so far, reason".
# File names travel NUL-separated and as arguments only. A leftover
# (*.ocw-gc.*) is dated back, so the next pass takes it at once; while it is
# being deleted it is fresh, so no second pass works on it.
# OCW_GC_PSI: another pressure file (the tests' fake reader).
POSIX_GENTLE = r'''
OGC_MAX=@MAXKB@; OGC_KB=@KB@; OGC_BIG=@BIG@; OGC_PAUSE=@PAUSE@; OGC_IO=@IO@; OGC_WAIT=@WAIT@; OGC_POLL=@POLL@
OGC_END=$(( $(date +%s) + @MAXS@ )); OGC_PSI=${OCW_GC_PSI:-/proc/pressure/io}
OGC_SF=-c; stat -c %b / >/dev/null 2>&1 || OGC_SF=-f
df -Pk "$p" 2>/dev/null | tail -n 1 | awk -v f=@FULL@ '{ exit !($3 + $4 > 0 && 100 * $3 > f * ($3 + $4)) }' && OGC_MAX=-1
OGC_ST=/dev/null
if [ "$dry" = 0 ]; then OGC_ST=$(mktemp 2>/dev/null) || OGC_ST=/dev/null; fi
[ "$OGC_ST" = /dev/null ] || trap 'rm -f "$OGC_ST"' EXIT
export OGC_MAX OGC_KB OGC_BIG OGC_PAUSE OGC_IO OGC_WAIT OGC_POLL OGC_END OGC_PSI OGC_SF OGC_ST
OGC_F='
osave() { { echo "$ou $ow" >"$OGC_ST"; } 2>/dev/null; }
oload() { ou=0; ow=; read -r ou ow <"$OGC_ST"; ou=${ou:-0}; }
ook() {
  if [ "$OGC_MAX" -ge 0 ] && [ "$ou" -ge "$OGC_MAX" ]; then ow=limit; return 1; fi
  o0=$(date +%s)
  while :; do
    o1=$(date +%s)
    if [ "$o1" -ge "$OGC_END" ]; then ow=time; return 1; fi
    oq=$(sed -n "s/^some avg10=\([0-9]*\).*/\1/p" "$OGC_PSI" 2>/dev/null)
    [ "${oq:-0}" -gt "$OGC_IO" ] || return 0
    if [ $((o1 - o0)) -ge "$OGC_WAIT" ]; then ow=io; return 1; fi
    sleep "$OGC_POLL"
  done
}
'
OGC_B='
[ $# -gt 0 ] || exit 0
oload; oa=0; os=0
[ "$ou" -gt 0 ] && sleep "$OGC_PAUSE"
ook || { osave; exit 255; }
for ob in $(stat "$OGC_SF" %b -- "$@" 2>/dev/null); do
  [ $# -gt 0 ] || break
  of=$1; shift; ok=$((ob / 2))
  if [ "$ok" -lt "$OGC_BIG" ]; then set -- "$@" "$of"; os=$((os + ok)); continue; fi
  if [ "$oa" -ge "$OGC_KB" ]; then oa=0; osave; sleep "$OGC_PAUSE"; ook || { osave; exit 255; }; fi
  rm -f -- "$of"; ou=$((ou + ok)); oa=$((oa + ok))
done
[ $# -eq 0 ] || rm -f -- "$@"
ou=$((ou + os)); osave; exit 0
'
eval "$OGC_F"
stop=; ou=0; ow=
may() { [ -z "$stop" ] || return 1; ook || { stop=$ow; return 1; }; }
gentle() {
  o2=$ou
  if [ "$2" -ge @SMALL@ ]; then
    osave
    if $gn find "$1" ! -type d -print0 </dev/null 2>/dev/null | $gn xargs -0 -n @FILES@ /bin/sh -c "$OGC_F$OGC_B" ogc 2>/dev/null; then ow=
    else stop=error; fi
    [ "$OGC_ST" = /dev/null ] || oload
    [ -z "$stop" ] || stop=${ow:-error}
    ow=
    if [ -n "$stop" ]; then
      case "$1" in *.ocw-gc.*|*.ocw-janitor.*) o3=$(( $(date +%s) - 86400 ))
        touch -c -t "$(date -d "1970-01-01 UTC $o3 seconds" +%Y%m%d%H%M 2>/dev/null || date -r "$o3" +%Y%m%d%H%M)" "$1" 2>/dev/null ;; esac
      ogone=$((ou - o2)); [ "$ogone" -le "$2" ] || ogone=$2
      return 1
    fi
  fi
  $gn rm -rf "$1" 2>/dev/null
  ou=$((o2 + $2)); return 0
}'''


def _gentle_sh(o: dict) -> str:
    out = POSIX_NICE + POSIX_GENTLE
    for key, name in (("MAXKB", "max_kb"), ("MAXS", "max_s"), ("FULL", "full_pct"), ("FILES", "files"), ("KB", "kb"),
                      ("PAUSE", "pause_s"), ("IO", "io_pct"), ("WAIT", "wait_s"), ("SMALL", "small_kb"), ("BIG", "big_kb"),
                      ("POLL", "poll_s")):
        out = out.replace("@%s@" % key, "%g" % o[name] if isinstance(o[name], float) else str(int(o[name])))
    return out


DATA_KEEP_KB = 1048576  # a branch checkout's data/ of this size (1 GB) or more stays when the checkout goes


def posix_delete(repo_path: str, dry: bool = False, recent_s: int = 3600, gentle: dict | None = None) -> str:
    """Deletes the ops read from stdin (lines "kind name", see ops_stdin):
    never the main checkout or <repo>-HEAD, never a checkout a live task
    marker names (checked right before each deletion), never a checkout with
    files under test-output/ or data/; target/ and whole checkouts are
    renamed first, so a run starting meanwhile sees no half-deleted
    directory. A loose checkout loses its target/ (or a leftover of it) only
    if the folder proves to be one (POSIX_LOOSE), is used by no task and no
    process and was not synced or built in within `recent_s`; that is checked
    twice, the second time right before the rename. The names come on stdin, not in the command line, so `pgrep`
    for a browser profile's name does not find this shell. The removal is gentle
    (POSIX_GENTLE with `gentle`, see gentle_opts): lowest priorities, large
    folders in portions, waiting while the I/O pressure is high, and an end at
    the pass's limits. Prints
    "@@deleted|would|busy|gone|kept|recent|refused|failed KIND NAME [KB]",
    "@@partial KIND NAME KB WHY" (KB of it gone, the rest is left for the next
    pass) and "@@later KIND NAME 0 WHY" (not begun)."""
    gentle = gentle_opts() if gentle is None else gentle
    return r"""
export LC_ALL=C
r=@REPO@; p=${r%/*}; b=${r##*/}; dry=@DRY@
mt() { stat -c %Y "$@" 2>/dev/null || stat -f %m "$@" 2>/dev/null; }
newest() { for f in "$@"; do [ -e "$f" ] && mt "$f"; done | sort -n | tail -n 1; }
@BUSY@
@LOOSE@
@GENTLE@
lstate() { loose "$1" || { echo refused; return; }
  if busy "$1" || open_in "$p/$1"; then echo busy; return; fi
  ly=$(newest "$p/$1/.ocw-sync" "$p/$1/.ocw-sync/synced.txt" "$p/$1/.ocw-last-run" "$p/$1/target" "$p/$1"/target/*/deps "$p/$1"/target/*/.fingerprint "$p/$1"/target/*/incremental)
  if [ $(( $(date +%s) - ${ly:-0} )) -lt @RECENT@ ]; then echo recent; else echo ok; fi; }
inuse() { if [ -d /proc/self ]; then
    [ -n "$(find /proc/[0-9]*/cwd /proc/[0-9]*/fd -maxdepth 1 \( -lname "$1" -o -lname "$1/*" \) -print -quit 2>/dev/null)" ] && return 0
  elif command -v lsof >/dev/null 2>&1; then [ -n "$(lsof +D "$1" 2>/dev/null)" ] && return 0; fi
  pgrep -f "${1##*/}" >/dev/null 2>&1; }
while read -r k n; do
  [ -n "$n" ] || continue
  case "$n" in /*|*..*|*/*/*) echo "@@refused $k $n"; continue ;; esac
  c=; g=; x=
  case "$k" in
    target) c=$n; x="$p/$n/target"; g="$p/$n/target.ocw-gc.$$" ;;
    checkout|branchco) c=$n; x="$p/$n"; g="$p/$n.ocw-gc.$$" ;;
    stray) c=${n%%/*}; x="$p/$n"; case "$n" in *.ocw-gc.*|*.ocw-janitor.*) ;; *) echo "@@refused $k $n"; continue ;; esac ;;
    temp) for t in ${OCW_GC_TMP:-${TMPDIR:-/tmp} /tmp}; do [ -z "$x" ] && [ -d "$t/$n" ] && x="$t/$n"; done; case "$n" in ocw-chromium-*) ;; *) echo "@@refused $k $n"; continue ;; esac ;;
    scratch) for t in ${OCW_GC_TMP:-${TMPDIR:-/tmp} /tmp}; do [ -z "$x" ] && [ -d "$t/$n" ] && x="$t/$n"; done; case "$n" in appimage_extracted_*|ocw-lean-site-*|tmp.?*) ;; *) echo "@@refused $k $n"; continue ;; esac ;;
    loose) c=${n%%/*}
      case "$n" in "$c") x="$p/$n/target"; g="$p/$n/target.ocw-gc.$$" ;; "$c"/target.ocw-gc.*|"$c"/target.ocw-janitor.*) x="$p/$n" ;; *) echo "@@refused $k $n"; continue ;; esac
      [ -e "$p/$c" ] || { echo "@@gone $k $n"; continue; }
      ls=$(lstate "$c"); [ "$ls" = ok ] || { echo "@@$ls $k $n"; continue; } ;;
    relout) x="$HOME/$n"; case "$n" in ocw-release-[0-9]*) ;; *) echo "@@refused $k $n"; continue ;; esac ;;
    *) echo "@@refused $k $n"; continue ;;
  esac
  case "$k" in target|checkout|branchco) case "$n" in "$b"|*/*) echo "@@refused $k $n"; continue ;; "$b"-HEAD|"$b"-merge|"$b"-nightly|"$b"-trace) [ "$k" = target ] || { echo "@@refused $k $n"; continue; } ;; "$b"-*) ;; *) echo "@@refused $k $n"; continue ;; esac ;; esac
  case "$c" in "") ;; "$b"|"$b"-*) ;; *) [ "$k" = loose ] || { echo "@@refused $k $n"; continue; } ;; esac
  if [ -z "$x" ] || [ ! -e "$x" ]; then echo "@@gone $k $n"; continue; fi
  case "$k" in target|checkout|branchco) [ -e "$p/$n/.git" ] && { echo "@@refused $k $n"; continue; } ;; esac
  if [ -n "$c" ] && busy "$c"; then echo "@@busy $k $n"; continue; fi
  if [ "$k" = temp ] && pgrep -f "$n" >/dev/null 2>&1; then echo "@@busy $k $n"; continue; fi
  if [ "$k" = scratch ]; then
    [ -L "$x" ] || [ ! -O "$x" ] && { echo "@@refused $k $n"; continue; }
    if inuse "$x"; then echo "@@busy $k $n"; continue; fi
    case "$n" in tmp.*) for z in "$x"/* "$x"/.[!.]*; do [ -e "$z" ] || continue; case "${z##*/}" in @ALLOWED@) ;; *) odd=1 ;; esac; done ;; esac
    if [ "${odd:-0}" = 1 ]; then odd=0; echo "@@kept $k $n"; continue; fi
  fi
  if [ "$k" = checkout ] && [ -n "$(find "$x/test-output" "$x/data" -type f 2>/dev/null | head -n 1)" ]; then echo "@@kept $k $n"; continue; fi
  if [ "$k" = relout ] && ls "$x" 2>/dev/null | grep -qi "^world"; then echo "@@kept $k $n"; continue; fi
  dk=0
  if [ "$k" = branchco ]; then
    sy=$(newest "$x/.ocw-sync" "$x/.ocw-sync/synced.txt" "$x/.ocw-last-run"); sy=${sy:-0}
    if [ "$sy" -gt 0 ] && [ $(( $(date +%s) - sy )) -lt @RECENT@ ]; then echo "@@recent $k $n"; continue; fi
    ot=$(du -sk "$x/test-output" 2>/dev/null | cut -f1); dk=$(du -sk "$x/data" 2>/dev/null | cut -f1); dk=${dk:-0}
    echo "@@sizes $k $n ${ot:-0} $dk"
  fi
  if [ "$dry" = 0 ] && ! may; then echo "@@later $k $n 0 $stop"; continue; fi
  s=$($gn du -sk "$x" 2>/dev/null | cut -f1)
  if [ "$k" = branchco ] && [ "$dk" -ge @DATAKEEP@ ]; then  # a big data/ stays in place, the rest goes
    if [ "$dry" = 1 ]; then echo "@@would $k $n $(( ${s:-0} - dk ))"; continue; fi
    if mv "$x" "$g" 2>/dev/null; then
      if mkdir "$x" && mv "$g/data" "$x/data"; then
        gentle "$g" $(( ${s:-0} - dk )) || { echo "@@partial $k $n $ogone $stop"; continue; }
        if [ -e "$g" ]; then echo "@@failed $k $n"; else echo "@@deleted $k $n $(( ${s:-0} - dk ))"; fi
      else [ -e "$x" ] || mv "$g" "$x"; echo "@@failed $k $n"; fi
    else echo "@@failed $k $n"; fi
    continue
  fi
  if [ "$dry" = 1 ]; then echo "@@would $k $n ${s:-0}"; continue; fi
  if [ "$k" = loose ]; then ls=$(lstate "$c"); [ "$ls" = ok ] || { echo "@@$ls $k $n"; continue; }; fi  # du took its time
  if [ -n "$g" ] && mv "$x" "$g" 2>/dev/null; then x=$g; [ -L "$x" ] || touch -c "$x" 2>/dev/null; fi  # rename failed (full disk): delete in place
  gentle "$x" "${s:-0}" || { echo "@@partial $k $n $ogone $stop"; continue; }
  if [ -e "$x" ]; then echo "@@failed $k $n"; else echo "@@deleted $k $n ${s:-0}"; fi
done
echo @@end
""".replace("@REPO@", _sh_path(repo_path)).replace("@DRY@", "1" if dry else "0").replace("@BUSY@", POSIX_BUSY) \
        .replace("@LOOSE@", _loose_sh(base_name(repo_path))).replace("@GENTLE@", _gentle_sh(gentle)) \
        .replace("@RECENT@", str(int(recent_s))).replace("@DATAKEEP@", str(DATA_KEEP_KB)) \
        .replace("@ALLOWED@", "|".join(SCRATCH_ALLOWED))


def ops_stdin(ops: list, base: str) -> str:
    """The stdin of posix_delete: one "kind name" line per (checked) op."""
    for op in ops:
        if not safe_op(op, base):
            raise ValueError("unsafe cleanup op %r" % op)
    return "".join(op.replace("|", " ", 1) + "\n" for op in ops)


WINDOWS_BUSY = r"""function OcwBusy { Get-ChildItem -LiteralPath (Join-Path $env:TEMP 'ocw-tasks') -Filter '*.json' | ForEach-Object {
  if (Get-Process -Id ($_.BaseName -split '-')[0]) { try { ([IO.File]::ReadAllText($_.FullName).TrimStart([char]0xFEFF) | ConvertFrom-Json).checkout } catch {} } } }
$busy = @(OcwBusy)"""

WINDOWS_FUNCS = r"""function Sz($p) { [int64]((Get-ChildItem -LiteralPath $p -Recurse -File -Force | Measure-Object Length -Sum).Sum) }
function Mt($p) { $n = 0; foreach ($f in $p) { $i = Get-Item -LiteralPath $f -Force; if ($i) { $u = ([DateTimeOffset]$i.LastWriteTimeUtc).ToUnixTimeSeconds(); if ($u -gt $n) { $n = $u } } }; $n }"""

# The twin of POSIX_LOOSE. It decides from listings, so what cannot be read
# is no loose checkout; the names are compared with the folder's real case.
WINDOWS_LOOSE = r"""function OcwLoose($c) {
  if (-not $lo -or $c -cnotmatch '^[A-Za-z0-9_+][A-Za-z0-9._+-]*$' -or $c -match '\.\.|\.ocw-(gc|janitor)\.') { return $false }
  if ($c -eq $leaf -or $c.StartsWith($leaf + '-', [StringComparison]::Ordinal)) { return $false }
  foreach ($o in @OTHERS@) { if ($c -eq $o -or $c -like ($o + '-*')) { return $false } }
  $i = @(Get-ChildItem -LiteralPath $parent -Directory -Force | Where-Object { $_.Name -ceq $c })
  if ($i.Count -ne 1 -or ($i[0].Attributes -band [IO.FileAttributes]::ReparsePoint)) { return $false }
  $e = @(Get-ChildItem -LiteralPath $i[0].FullName -Force)
  if (@($e | Where-Object { $_.Name -eq '.git' }).Count) { return $false }
  if (@($e | Where-Object { $_.Name -eq 'target' -and ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) }).Count) { return $false }
  @($e | Where-Object { $_.Name -eq '.ocw-sync' -and $_.PSIsContainer -and -not ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) }).Count -eq 1 }
function OcwOpen($c) { $q = (Join-Path $parent $c) + '\'
  @(Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith($q, [StringComparison]::OrdinalIgnoreCase) }).Count -gt 0 }"""


def _loose_ps(base: str) -> str:
    return "$lo = %s\n" % ("$false" if base.lower() in [t.lower() for t in OTHER_TREES] else "$true") + \
        WINDOWS_LOOSE.replace("@OTHERS@", "@(%s)" % ", ".join(_psq(t) for t in OTHER_TREES))


# Long-path safe removal: Remove-Item fails on paths over 260 characters
# (release targets hold deep bundle paths; on 2026-11-28 two renamed
# target.ocw-gc.PID folders stayed on Win11Builder), so what is left goes
# with cmd's `rd` on the \\?\ form of the path, which has no such limit.
WINDOWS_RM = r"""function OcwRemove($p) { Remove-Item -LiteralPath $p -Recurse -Force
  if (Test-Path -LiteralPath $p) { $q = (Get-Item -LiteralPath $p -Force).FullName; if ($q -and -not $q.StartsWith('\\')) { & cmd.exe /d /c ('rd /s /q "\\?\' + $q + '"') 2>&1 | Out-Null } } }"""


def windows_inventory(repo_path: str) -> str:
    return r"""
$ErrorActionPreference = 'SilentlyContinue'; $ProgressPreference = 'SilentlyContinue'
$r = @REPO@; $parent = Split-Path $r; $leaf = Split-Path -Leaf $r
@FUNCS@
@LOOSE@
$o = [ordered]@{}
$o.now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
$want = @($r.Substring(0, 1).ToUpper(), 'C')
$o.disks = @([System.IO.DriveInfo]::GetDrives() | Where-Object { $_.DriveType -eq 'Fixed' -and $_.IsReady -and $want -contains $_.Name.Substring(0, 1).ToUpper() } |
  ForEach-Object { [ordered]@{ name = $_.Name.Substring(0, 2); total = [int64]$_.TotalSize; used = [int64]($_.TotalSize - $_.TotalFreeSpace); free = [int64]$_.AvailableFreeSpace } })
$o.checkouts = @(Get-ChildItem -LiteralPath $parent -Directory -Force | Where-Object { $_.Name -eq $leaf -or $_.Name -like ($leaf + '-*') -or (OcwLoose $_.Name) } | ForEach-Object {
  $d = $_.FullName; $t = Join-Path $d 'target'; $main = ($_.Name -eq $leaf); $ls = [bool](OcwLoose $_.Name); $op = ($ls -and (OcwOpen $_.Name))
  $tb = [int64]-1; $ob = [int64]0; $rest = [int64]0; $strays = @()
  foreach ($e in Get-ChildItem -LiteralPath $d -Force) {
    $isT = ($e.PSIsContainer -and $e.Name -eq 'target'); $isS = ($e.Name -like 'target.ocw-gc.*' -or $e.Name -like 'target.ocw-janitor.*')
    if ($main -and -not ($isT -or $isS)) { continue }
    if ($e.PSIsContainer) { $s = Sz $e.FullName } else { $s = [int64]$e.Length }
    if ($isT) { $tb = $s }
    elseif ($isS) { $strays += [ordered]@{ name = $e.Name; bytes = $s; mtime = (Mt @($e.FullName)) } }
    elseif ($e.Name -eq 'test-output' -or $e.Name -eq 'data') { $ob += $s }
    else { $rest += $s }
  }
  $us = @($t); if ($tb -ge 0) { $us += @(Get-ChildItem -LiteralPath $t -Directory -Force | ForEach-Object { Join-Path $_.FullName 'deps'; Join-Path $_.FullName '.fingerprint'; Join-Path $_.FullName 'incremental' }) }
  [ordered]@{ name = $_.Name; target = $tb; out = $ob; other = $rest; strays = $strays; mtime = (Mt @($d)); used = (Mt $us); git = [int](Test-Path -LiteralPath (Join-Path $d '.git')); loose = [int]$ls; open = [int]$op
    sync = (Mt @((Join-Path $d '.ocw-sync'), (Join-Path $d '.ocw-sync\manifest.tsv'), (Join-Path $d '.ocw-last-run'))) } })
$o.temp = @(Get-ChildItem -LiteralPath $env:TEMP -Directory -Force -Filter 'ocw-chromium-*' | ForEach-Object {
  [ordered]@{ name = $_.Name; bytes = (Sz $_.FullName); mtime = (Mt (@($_.FullName) + @(Get-ChildItem -LiteralPath $_.FullName -Force | ForEach-Object { $_.FullName }))); in_use = 0 } })
$o.relout = @(Get-ChildItem -LiteralPath $env:USERPROFILE -Directory -Force -Filter 'ocw-release-*' | ForEach-Object {
  $kids = @(Get-ChildItem -LiteralPath $_.FullName -Force)
  [ordered]@{ name = $_.Name; bytes = (Sz $_.FullName); mtime = (Mt (@($_.FullName) + @($kids | ForEach-Object { $_.FullName }))); worlds = [int][bool](@($kids | Where-Object { $_.Name -like 'world*' }).Count) } })
@BUSY@
$o.busy = $busy
$o | ConvertTo-Json -Depth 6 -Compress
""".replace("@REPO@", _psq(repo_path)).replace("@FUNCS@", WINDOWS_FUNCS).replace("@BUSY@", WINDOWS_BUSY) \
        .replace("@LOOSE@", _loose_ps(base_name(repo_path)))


def windows_delete(repo_path: str, ops: list, dry: bool = False, recent_s: int = 3600) -> str:
    """The PowerShell twin of posix_delete (the ops are part of the script:
    it is sent encoded, so no process list shows them)."""
    base = base_name(repo_path)
    for op in ops:
        if not safe_op(op, base):
            raise ValueError("unsafe cleanup op %r" % op)
    return r"""
$ErrorActionPreference = 'SilentlyContinue'; $ProgressPreference = 'SilentlyContinue'
$r = @REPO@; $parent = Split-Path $r; $leaf = Split-Path -Leaf $r; $dry = @DRY@
@FUNCS@
@RM@
@LOOSE@
@BUSY@
function OcwState($c) {
  if (-not (OcwLoose $c)) { return 'refused' }
  if (($busy -contains $c) -or (OcwOpen $c)) { return 'busy' }
  $d = Join-Path $parent $c; $t = Join-Path $d 'target'
  $sy = Mt (@((Join-Path $d '.ocw-sync'), (Join-Path $d '.ocw-sync\manifest.tsv'), (Join-Path $d '.ocw-last-run'), $t) + @(Get-ChildItem -LiteralPath $t -Directory -Force | ForEach-Object { Join-Path $_.FullName 'deps'; Join-Path $_.FullName '.fingerprint'; Join-Path $_.FullName 'incremental' }))
  if (([DateTimeOffset]::UtcNow.ToUnixTimeSeconds() - $sy) -lt @RECENT@) { 'recent' } else { 'ok' } }
foreach ($op in @(@OPS@)) {
  $k, $n = $op -split '\|', 2
  $c = $null; $g = $null; $x = $null; $tag = $k + ' ' + $n
  if ($n -match '^[\\/]|\.\.|/.*/|\\') { '@@refused ' + $tag; continue }
  if ($k -eq 'target') { $c = $n; $x = Join-Path (Join-Path $parent $n) 'target'; $g = 'target.ocw-gc.' + $PID }
  elseif ($k -eq 'checkout' -or $k -eq 'branchco') { $c = $n; $x = Join-Path $parent $n; $g = $n + '.ocw-gc.' + $PID }
  elseif ($k -eq 'stray' -and $n -match '\.ocw-(gc|janitor)\.') { $c = ($n -split '/')[0]; $x = Join-Path $parent ($n -replace '/', '\') }
  elseif ($k -eq 'temp' -and $n -like 'ocw-chromium-*') { $x = Join-Path $env:TEMP $n }
  elseif ($k -eq 'relout' -and $n -match '^ocw-release-[0-9]') { $x = Join-Path $env:USERPROFILE $n }
  elseif ($k -eq 'loose' -and $n -match '^[^/]+(/target\.ocw-(gc|janitor)\.[^/]+)?$') {
    $c = ($n -split '/')[0]; $x = Join-Path $parent ($n -replace '/', '\')
    if ($c -eq $n) { $x = Join-Path $x 'target'; $g = 'target.ocw-gc.' + $PID }
    if (-not (Test-Path -LiteralPath (Join-Path $parent $c))) { '@@gone ' + $tag; continue }
    $st = OcwState $c; if ($st -ne 'ok') { '@@' + $st + ' ' + $tag; continue } }
  else { '@@refused ' + $tag; continue }
  if (($k -eq 'target' -or $k -eq 'checkout' -or $k -eq 'branchco') -and ($n -eq $leaf -or ($k -ne 'target' -and ($n -eq ($leaf + '-HEAD') -or $n -eq ($leaf + '-merge') -or $n -eq ($leaf + '-nightly') -or $n -eq ($leaf + '-trace'))) -or $n -match '/' -or -not $n.StartsWith($leaf + '-'))) { '@@refused ' + $tag; continue }
  if ($k -ne 'loose' -and $c -and $c -ne $leaf -and -not $c.StartsWith($leaf + '-')) { '@@refused ' + $tag; continue }
  if (-not (Test-Path -LiteralPath $x)) { '@@gone ' + $tag; continue }
  if (($k -eq 'target' -or $k -eq 'checkout' -or $k -eq 'branchco') -and (Test-Path -LiteralPath (Join-Path (Join-Path $parent $n) '.git'))) { '@@refused ' + $tag; continue }
  if ($c -and ($busy -contains $c)) { '@@busy ' + $tag; continue }
  if ($k -eq 'checkout') {
    $has = $false; foreach ($s in 'test-output', 'data') { if (Get-ChildItem -LiteralPath (Join-Path $x $s) -Recurse -File -Force | Select-Object -First 1) { $has = $true } }
    if ($has) { '@@kept ' + $tag; continue } }
  if ($k -eq 'relout' -and @(Get-ChildItem -LiteralPath $x -Force | Where-Object { $_.Name -like 'world*' }).Count) { '@@kept ' + $tag; continue }
  $dk = [int64]0
  if ($k -eq 'branchco') {
    $sy = Mt @((Join-Path $x '.ocw-sync'), (Join-Path $x '.ocw-sync\manifest.tsv'), (Join-Path $x '.ocw-last-run'))
    if ($sy -gt 0 -and ([DateTimeOffset]::UtcNow.ToUnixTimeSeconds() - $sy) -lt @RECENT@) { '@@recent ' + $tag; continue }
    $ot = [int64]((Sz (Join-Path $x 'test-output')) / 1024); $dk = [int64]((Sz (Join-Path $x 'data')) / 1024)
    '@@sizes ' + $tag + ' ' + $ot + ' ' + $dk }
  $kb = [int64]((Sz $x) / 1024)
  if ($k -eq 'branchco' -and $dk -ge @DATAKEEP@) {  # a big data/ stays in place, the rest goes
    if ($dry) { '@@would ' + $tag + ' ' + ($kb - $dk); continue }
    $y = Join-Path (Split-Path $x) $g; Rename-Item -LiteralPath $x -NewName $g
    if ((Test-Path -LiteralPath $y) -and -not (Test-Path -LiteralPath $x)) {
      [void](New-Item -ItemType Directory -Path $x); Move-Item -LiteralPath (Join-Path $y 'data') -Destination (Join-Path $x 'data')
      OcwRemove $y
      if (Test-Path -LiteralPath $y) { '@@failed ' + $tag } else { '@@deleted ' + $tag + ' ' + ($kb - $dk) }
    } else { '@@failed ' + $tag }
    continue }
  if ($dry) { '@@would ' + $tag + ' ' + $kb; continue }
  if ($k -eq 'loose') { $busy = @(OcwBusy); $st = OcwState $c; if ($st -ne 'ok') { '@@' + $st + ' ' + $tag; continue } }  # Sz took its time
  if ($g) { $y = Join-Path (Split-Path $x) $g; Rename-Item -LiteralPath $x -NewName $g; if (Test-Path -LiteralPath $y) { $x = $y } }  # rename failed (full disk): delete in place
  OcwRemove $x
  if (Test-Path -LiteralPath $x) { '@@failed ' + $tag } else { '@@deleted ' + $tag + ' ' + $kb }
}
'@@end'
""".replace("@REPO@", _psq(repo_path)).replace("@DRY@", "$true" if dry else "$false") \
        .replace("@FUNCS@", WINDOWS_FUNCS).replace("@RM@", WINDOWS_RM).replace("@BUSY@", WINDOWS_BUSY) \
        .replace("@LOOSE@", _loose_ps(base)) \
        .replace("@RECENT@", str(int(recent_s))).replace("@DATAKEEP@", str(DATA_KEEP_KB)) \
        .replace("@OPS@", ", ".join(_psq(op) for op in ops))


# --------------------------------------------------------------------------
# Parsers
# --------------------------------------------------------------------------


def _checkout(name, base, target, out, other, sync, used, mtime, busy, strays, git=False, loose=False,
              in_use=False):
    cls, suffix = ("loose" if is_loose_name(name, base) else None, name) if loose else classify(name, base)
    if cls is None or not _SAFE_NAME.match(name):
        return None
    if git and cls not in ("main", "head", "warm", "loose"):
        cls = "foreign"
    return {"name": name, "cls": cls, "suffix": suffix, "target_bytes": None if target < 0 else target,
            "out_bytes": out, "other_bytes": max(0, other), "sync": sync, "used": used, "mtime": mtime,
            "busy": name in busy, "open": bool(in_use), "strays": strays}


def _split_strays(checkouts: list):
    """Renamed whole checkouts (<name>.ocw-gc.PID) are leftovers, not checkouts."""
    keep, strays = [], []
    for c in checkouts:
        if c is None:
            continue
        if is_stray(c["name"]):
            if c["cls"] != "main":
                strays.append({"name": c["name"], "mtime": c["mtime"],
                               "bytes": (c["target_bytes"] or 0) + c["out_bytes"] + c["other_bytes"]})
        else:
            keep.append(c)
    return keep, strays


def parse_posix_inventory(text: str, base: str) -> dict:
    sec, cur = {}, None
    for line in text.splitlines():
        s = line.strip()
        m = re.fullmatch(r"@@(\w+)(?: (\d+))?", s)
        if m:
            cur = m.group(1)
            sec[cur] = [m.group(2)] if m.group(2) else []
        elif cur:
            sec[cur].append(line)
    disks, seen = [], set()
    for i, l in enumerate(sec.get("disks", [])):
        f = l.split()
        if len(f) >= 6 and f[1].isdigit() and f[0] not in seen:
            seen.add(f[0])
            disks.append({"name": "home" if i == 0 else "src", "total": int(f[1]) * 1024,
                          "used": int(f[2]) * 1024, "free": int(f[3]) * 1024})
    busy = {l.strip() for l in sec.get("busy", []) if l.strip()}
    rows, strays = [], {}
    for l in sec.get("checkouts", []):
        f = l.split(None, 8)
        try:
            if f and f[0] in ("c", "l") and len(f) == 9:
                rows.append((f[8], [int(x) for x in f[1:8]], f[0] == "l"))
            elif f and f[0] == "s" and len(f) >= 4:
                f = l.split(None, 3)
                owner, _, sname = f[3].partition("/")
                if _SAFE_NAME.match(sname or "") and is_stray(sname):
                    strays.setdefault(owner, []).append({"name": sname, "bytes": int(f[1]) * 1024, "mtime": int(f[2])})
        except ValueError:
            continue
    checkouts = []
    for name, (all_kb, t_kb, o_kb, sync, used, mtime, flag), loose in rows:
        t = -1 if t_kb < 0 else t_kb * 1024
        sb = sum(s["bytes"] for s in strays.get(name, []))
        other = (all_kb - max(t_kb, 0) - o_kb) * 1024 - sb
        checkouts.append(_checkout(name, base, t, o_kb * 1024, other, sync, used, mtime, busy, strays.get(name, []),
                                   git=bool(flag) and not loose, loose=loose, in_use=bool(flag) and loose))
    checkouts, whole = _split_strays(checkouts)
    temp, relout, names = [], [], set()
    for l in sec.get("temp", []):
        f = l.split(None, 4)
        if len(f) == 5 and f[0] == "t" and f[4] not in names and f[4].startswith(TEMP_PREFIXES) and _SAFE_NAME.match(f[4]):
            names.add(f[4])
            temp.append({"name": f[4], "bytes": int(f[1]) * 1024, "mtime": int(f[2]), "in_use": f[3] == "1"})
    scratch, snames = [], set()
    for l in sec.get("scratch", []):
        f = l.split(None, 5)
        if len(f) >= 5 and f[0] == "x" and f[4] not in snames and _SAFE_NAME.match(f[4]) and (
                f[4].startswith(SCRATCH_PREFIXES) or (f[4].startswith("tmp.") and len(f[4]) > 4)):
            snames.add(f[4])
            ent = None
            if f[4].startswith("tmp.") and len(f) == 6:
                ent = [e for e in f[5].strip().split(",") if e]
            scratch.append({"name": f[4], "bytes": int(f[1]) * 1024, "mtime": int(f[2]), "in_use": f[3] == "1",
                            "entries": ent})
    tmpfs = {}
    for l in sec.get("tmpfs", []):
        f = l.split()
        if len(f) >= 3 and f[0] == "m" and f[1].isdigit() and f[2].isdigit() and int(f[1]) > 0:
            used_pct = round(100.0 * int(f[2]) / int(f[1]), 1)
            tmpfs = {"total": int(f[1]) * 1024, "used": int(f[2]) * 1024, "pct": used_pct,
                     "ram": len(f) > 3 and f[3] in ("tmpfs", "ramfs")}
    for l in sec.get("relout", []):
        f = l.split(None, 4)
        if len(f) == 5 and f[0] == "r" and RELOUT_RE.match(f[4]):
            relout.append({"name": f[4], "bytes": int(f[1]) * 1024, "mtime": int(f[2]), "worlds": f[3] == "1"})
    now = sec.get("now") or [None]
    # The checkouts live on the disk of the repo's directory (the last df line).
    return {"now": int(now[0]) if now[0] else None, "disks": disks, "disk": disks[-1] if disks else {},
            "checkouts": checkouts, "strays": whole, "temp": temp, "relout": relout, "scratch": scratch,
            "tmpfs": tmpfs}


def parse_windows_inventory(text: str, base: str) -> dict:
    start = text.find("{")
    data = json.loads(text[start:]) if start >= 0 else {}
    lst = lambda v: v if isinstance(v, list) else ([v] if v else [])  # noqa: E731
    num = lambda v: int(v or 0)  # noqa: E731
    disks = [{"name": d.get("name"), "total": d.get("total"), "used": d.get("used"), "free": d.get("free")}
             for d in lst(data.get("disks"))]
    busy = {str(b) for b in lst(data.get("busy"))}
    checkouts = []
    for c in lst(data.get("checkouts")):
        strays = [{"name": str(s.get("name")), "bytes": num(s.get("bytes")), "mtime": num(s.get("mtime"))}
                  for s in lst(c.get("strays")) if _SAFE_NAME.match(str(s.get("name"))) and is_stray(str(s.get("name")))]
        checkouts.append(_checkout(str(c.get("name")), base, num(c.get("target")) if c.get("target") is not None else -1,
                                   num(c.get("out")), num(c.get("other")), num(c.get("sync")), num(c.get("used")),
                                   num(c.get("mtime")), busy, strays, bool(c.get("git")),
                                   bool(c.get("loose")), bool(c.get("open"))))
    checkouts, whole = _split_strays(checkouts)
    temp = [{"name": str(t.get("name")), "bytes": num(t.get("bytes")), "mtime": num(t.get("mtime")),
             "in_use": bool(t.get("in_use"))} for t in lst(data.get("temp"))
            if str(t.get("name")).startswith(TEMP_PREFIXES) and _SAFE_NAME.match(str(t.get("name")))]
    relout = [{"name": str(r.get("name")), "bytes": num(r.get("bytes")), "mtime": num(r.get("mtime")),
               "worlds": bool(r.get("worlds"))} for r in lst(data.get("relout")) if RELOUT_RE.match(str(r.get("name")))]
    return {"now": num(data.get("now")) or None, "disks": disks,
            "disk": next((d for d in disks if d["name"] != "C:"), disks[0] if disks else {}),
            "checkouts": checkouts, "strays": whole, "temp": temp, "relout": relout}


# why a deletion stopped before its end (the snippets' WHY), for people
STOPPED = {"limit": "the pass's limit is reached (OCW_GC_PASS_MAX_GB)", "time": "the pass's time is up (OCW_GC_PASS_MAX_MIN)",
           "io": "the machine's I/O pressure stayed high (OCW_GC_IO_MAX_PCT)", "error": "the removal broke off"}


def stopped_text(r: dict) -> str:
    """For a "partial" or "later" result: what happened and why."""
    return "%s: %s; the rest goes in the next pass" % ("partly deleted" if r.get("result") == "partial" else "not begun",
                                                      STOPPED.get(r.get("why"), "stopped"))


def parse_results(text: str) -> dict:
    """op ("kind|name") -> {"result", "bytes"} from the delete snippets' lines;
    a whole-checkout op also gets "test_output" and "data" (bytes, from its
    "@@sizes" line)."""
    out = {}
    for l in text.splitlines():
        l = l.strip()
        m = re.match(r"@@(deleted|would|busy|gone|kept|refused|failed|recent|partial|later)\s+(\w+)\s+(\S+)(?:\s+(\d+)(?:\s+(\w+))?)?\s*$", l)
        if m:
            out.setdefault("%s|%s" % (m.group(2), m.group(3)), {}).update(
                result=m.group(1), bytes=int(m.group(4)) * 1024 if m.group(4) else None,
                **({"why": m.group(5)} if m.group(5) else {}))
            continue
        m = re.match(r"@@sizes\s+(\w+)\s+(\S+)\s+(\d+)\s+(\d+)\s*$", l)
        if m:
            out.setdefault("%s|%s" % (m.group(1), m.group(2)), {}).update(
                test_output=int(m.group(3)) * 1024, data=int(m.group(4)) * 1024)
    return out


def base_name(repo_path: str) -> str:
    return re.split(r"[\\/]", repo_path.rstrip("\\/"))[-1]


# The other trees remote.sh builds (OCW_REMOTE_TREE): names of sibling
# repositories of the main checkout.
OTHER_TREES = ("ocw-server",)


def other_trees(main_repo: Path, names=OTHER_TREES) -> list:
    """(name, local checkout) of the other trees whose git checkout is next
    to the main one here (their branches decide; none → not cleaned)."""
    return [(n, main_repo.parent / n) for n in names if (main_repo.parent / n / ".git").exists()]


def tree_path(repo_path: str, name: str) -> str:
    """The machine's checkout of tree `name`: the sibling of repo_path (as
    scripts/remote.sh puts it)."""
    head = repo_path.rstrip("\\/")
    sep = "\\" if "\\" in head else "/"
    cut = max(head.rfind("/"), head.rfind("\\"))
    return (head[:cut] + sep if cut >= 0 else "") + name


def tree_machine(m, name: str):
    """A copy of machine `m` whose repo_path is tree `name`'s checkout."""
    import copy
    v = copy.copy(m)
    v.repo_path = tree_path(m.repo_path, name)
    return v


# --------------------------------------------------------------------------
# Text (the dry-run output of remote-gc.sh and `make janitor-plan`)
# --------------------------------------------------------------------------


def plan_text(p: dict, verbose: bool = False, delete: bool = False) -> list:
    """Lines for one machine's plan: every deletion with its size and rule,
    what is kept and why (kept items without anything to free are counted by
    reason unless `verbose`), the totals per class and the leftovers."""
    verb = "delete" if delete else "would delete"
    out, quiet = [], {}
    for i in sorted(p["items"], key=lambda i: (not i["delete"], i["cls"], i["name"])):
        what = i["path"] + (" (whole checkout)" if i["kind"] == "checkout" else "")
        if i["delete"]:
            out.append("  %-12s %9s  %-52s %s: %s" % (verb, gb(i["bytes"]), what, i["cls"], i["reason"]))
            if i.get("note"):
                out.append("  %-12s %9s  %-52s %s" % ("", "", "", i["note"]))
        elif verbose or i["bytes"] >= 50e6 or i["kind"] != "target":
            out.append("  %-12s %9s  %-52s %s: %s" % ("keep", gb(i["bytes"]), what, i["cls"], i["reason"]))
        else:
            k = (i["cls"], re.sub(r"\d+d \d+h|\d+h \d+m|\b\d+m\b", "…", i["reason"]))
            q = quiet.setdefault(k, [0, 0])
            q[0] += 1
            q[1] += i.get("rest_bytes") or 0
    for (cls, reason), (n, rest) in sorted(quiet.items()):
        out.append("  %-12s %9s  %-52s %s: %s" % ("keep", gb(rest), "%d checkout(s) without target/" % n, cls, reason))
    out.append("  per class:")
    for cls, t in sorted(totals(p["items"]).items()):
        out.append("    %-15s %s %3d (%s), keep %3d (%s)" % (cls, verb, t["delete"][0], gb(t["delete"][1]),
                                                             t["keep"][0], gb(t["keep"][1])))
    left = [i for i in p["items"] if i.get("rest_bytes") is not None and i["cls"] not in ("main", "head", "warm", "foreign")]
    rest = sum(i.get("rest_bytes") or 0 for i in left)
    outb = sum(i.get("out_bytes") or 0 for i in left)
    out.append("  not target/: %s in %d checkouts (sources, synced files), of it test-output/ + data/: %s in %d" % (
        gb(rest), len(left), gb(outb), sum(1 for i in left if i.get("out_bytes"))))
    return out
