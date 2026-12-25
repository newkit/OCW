"""Tests of cleanup_rules.py: the rule of every checkout class with made-up
listings, the thresholds, the snippets (the POSIX ones run here under
/bin/sh against a scratch directory; the PowerShell ones are checked as
text – `remote-gc.sh --selftest MACHINE` runs them on a Windows machine),
the parsers and the git facts of a scratch repository."""

import json
import os
import shutil
import subprocess
import tempfile
import threading
import time
import unittest
from pathlib import Path

import cleanup_rules as r
import janitor

GB = 10 ** 9
NOW = 1_800_000_000
H, D = 3600, 86400
LIM = r.limits({})


def co(suffix, idle=5 * D, gb=10, busy=False, out=0, other=1, target=True, strays=()):
    name = "OCW-" + suffix if suffix else "OCW"
    cls, s = r.classify(name, "OCW")
    return {"name": name, "cls": cls, "suffix": s, "target_bytes": gb * GB if target else None, "out_bytes": out,
            "other_bytes": other * GB, "sync": NOW - idle, "used": 0, "mtime": NOW - idle, "busy": busy,
            "strays": list(strays)}


# Made-up branches: what the coordinator's git knows.
FACTS = r.make_facts(
    branches=["main", "worktree-agent-open", "worktree-agent-new", "worktree-agent-done", "worktree-agent-donelive",
              "merge/hud", "merge-open", "fix-saddle", "fix-open", "fix-ff"],
    merged=["main", "worktree-agent-new", "worktree-agent-done", "worktree-agent-donelive", "merge/hud", "fix-saddle",
            "fix-ff"],
    own=["worktree-agent-done", "worktree-agent-donelive", "merge/hud", "fix-saddle"],
    worktrees=["main", "worktree-agent-open", "worktree-agent-new", "worktree-agent-donelive"],
    release=(0, 2, 7))


def decide(c, lim=LIM, newest=(0, 2, 7), facts=FACTS):
    d = r.decide(c, facts, lim, NOW, newest)
    return d["action"], d["reason"]


class ClassTest(unittest.TestCase):
    def test_classes_by_name(self):
        names = {"OCW": "main", "OCW-HEAD": "head", "OCW-worktree-agent-a1": "agent", "OCW-merge-hud": "merge",
                 "OCW-merge-batch-2026-11-16": "merge", "OCW-merge": "warm", "OCW-nightly": "warm", "OCW-trace": "warm", "OCW-release-0.2.1": "release",
                 "OCW-release-0.2.7-webtest": "other", "OCW-fix-thumb-framing": "other", "OCW-agent-vr-x1": "other",
                 "OCW-strava-pending": "other", "OCW-merger": "other"}
        self.assertEqual({n: r.classify(n, "OCW")[0] for n in names}, names)
        self.assertEqual(r.classify("OCW-ART", "OCW"), ("other", "ART"))  # a sibling repo: see test_a_clone_is_foreign
        self.assertEqual(r.classify("other", "OCW"), (None, None))
        self.assertEqual(r.classify("OCWX", "OCW"), (None, None))

    def test_branch_names_with_slashes(self):
        self.assertEqual(r.dir_suffix("merge/hud"), "merge-hud")
        self.assertEqual(r.branch_state("merge-hud", FACTS), "merged-own")
        # a/b and a-b share a directory: the more careful state counts
        f = r.make_facts(["x/y", "x-y"], merged=["x/y"], own=["x/y"])
        self.assertEqual(r.branch_state("x-y", f), "open")

    def test_version_order_is_numeric(self):
        self.assertGreater(r.version_of("release-0.2.10"), r.version_of("release-0.2.9"))
        self.assertEqual(r.version_of("ocw-release-1.10.3"), (1, 10, 3))
        self.assertIsNone(r.version_of("release-next"))


class ScratchTest(unittest.TestCase):
    def inv(self, **kw):
        sc = [
            {"name": "tmp.old1", "bytes": 2 * GB, "mtime": NOW - 2 * D, "in_use": False, "entries": ["config", "data", "worlds"]},
            {"name": "tmp.new1", "bytes": GB, "mtime": NOW - 2 * H, "in_use": False, "entries": ["config"]},
            {"name": "tmp.used", "bytes": GB, "mtime": NOW - 2 * D, "in_use": True, "entries": ["data"]},
            {"name": "tmp.mine", "bytes": GB, "mtime": NOW - 2 * D, "in_use": False, "entries": ["config", "notes.txt"]},
            {"name": "tmp.empty", "bytes": 0, "mtime": NOW - 2 * D, "in_use": False, "entries": []},
            {"name": "appimage_extracted_ab12", "bytes": 3 * GB, "mtime": NOW - 13 * H, "in_use": False, "entries": None},
            {"name": "ocw-lean-site-x", "bytes": GB, "mtime": NOW - 13 * H, "in_use": True, "entries": None}]
        return {"now": NOW, "checkouts": [], "scratch": sc, **kw}

    def test_age_in_use_and_allowed_names(self):
        items = {i["name"]: i for i in r.plan(self.inv(), FACTS, LIM)["items"]}
        got = {n: i["delete"] for n, i in items.items()}
        self.assertEqual(got, {"tmp.old1": True, "tmp.new1": False, "tmp.used": False, "tmp.mine": False,
                               "tmp.empty": False, "appimage_extracted_ab12": True, "ocw-lean-site-x": False})
        self.assertIn("notes.txt", items["tmp.mine"]["reason"])
        self.assertIn("open by a running process", items["tmp.used"]["reason"])
        self.assertIn("2h 00m old", items["tmp.new1"]["reason"])
        self.assertEqual(items["tmp.old1"]["op"], "scratch|tmp.old1")

    def test_limit_env_and_help(self):
        self.assertEqual(r.limits({})["tmp_hours"], 12 * 3600)
        self.assertEqual(r.limits({"OCW_GC_TMP_HOURS": "1"})["tmp_hours"], 3600)
        self.assertIn("OCW_GC_TMP_HOURS", r.limits_help())

    def test_safe_ops(self):
        for ok in ("scratch|tmp.AbC123", "scratch|appimage_extracted_ff", "scratch|ocw-lean-site-1"):
            self.assertTrue(r.safe_op(ok, "OCW"), ok)
        for bad in ("scratch|ocw-tasks", "scratch|tmp", "scratch|tmp.", "scratch|.X11-unix", "scratch|systemd-private-1",
                    "scratch|tmp.a/b", "scratch|../etc", "scratch|ocw-chromium-1"):
            self.assertFalse(r.safe_op(bad, "OCW"), bad)


class NeverTest(unittest.TestCase):
    def test_the_nightly_and_trace_checkouts_are_never_cleaned(self):
        # OCW-nightly / OCW-trace (scripts/check-nightly.sh, spec 11.2 *Only
        # what changed*): synced once a day / week, kept warm.
        for name, what in (("nightly", "nightly full run"), ("trace", "traced weekly run")):
            for idle in (2 * D, 400 * D):
                a, why = decide(co(name, idle=idle))
                self.assertEqual(a, "keep")
                self.assertIn(what, why)
            self.assertFalse(r.safe_op("checkout|OCW-" + name, "OCW"))

    def test_a_warm_checkout_above_the_size_cap_loses_its_target(self):
        # spec 11.2 *Warm checkouts stay small*: OCW_GC_WARM_MAX_GB (80):
        # above it (and not busy) the target/ goes, never the checkout.
        self.assertEqual(LIM["warm_max_gb"], 80 * GB)
        for name in ("merge", "nightly", "trace"):
            a, why = decide(co(name, gb=79))
            self.assertEqual(a, "keep")
            a, why = decide(co(name, gb=177))
            self.assertEqual(a, "target")
            self.assertIn("above the 80.0 GB cap", why)
            self.assertEqual(decide(co(name, gb=177, busy=True))[0], "keep")
            self.assertTrue(r.safe_op("target|OCW-" + name, "OCW"))
            self.assertFalse(r.safe_op("checkout|OCW-" + name, "OCW"))
        lim = r.limits({"OCW_GC_WARM_MAX_GB": "200"})
        self.assertEqual(decide(co("merge", gb=177), lim=lim)[0], "keep")
        p = r.plan({"now": NOW, "checkouts": [co("merge", gb=177)], "strays": [], "temps": [], "relouts": [],
                    "disk": {"free": 10 ** 12, "total": 10 ** 12}}, FACTS, LIM)
        it = p["items"][0]
        self.assertEqual((it["op"], it["delete"], it["bytes"]), ("target|OCW-merge", True, 177 * GB))

    def test_the_head_checkout_above_the_size_cap_loses_its_target(self):
        # Win11Builder, 2026-12-22: OCW-HEAD/target had grown to 168 GB, its
        # disk was full, and the janitor kept it as "never cleaned".
        for idle in (2 * D, 400 * D):
            self.assertEqual(decide(co("HEAD", gb=79, idle=idle))[0], "keep")
            a, why = decide(co("HEAD", gb=168, idle=idle))
            self.assertEqual(a, "target")
            self.assertIn("above the 80.0 GB cap", why)
        # a build runs there, or its release files may still be fetched
        self.assertEqual(decide(co("HEAD", gb=168, idle=2 * D, busy=True))[0], "keep")
        self.assertEqual(decide(co("HEAD", gb=168, idle=H / 2))[0], "keep")
        self.assertTrue(r.safe_op("target|OCW-HEAD", "OCW"))
        for op in ("checkout|OCW-HEAD", "branchco|OCW-HEAD", "target|OCW"):
            self.assertFalse(r.safe_op(op, "OCW"), op)

    def test_the_machine_side_guards_allow_only_the_target_of_a_fixed_checkout(self):
        # Windows refused every op on a fixed checkout, so the size cap never
        # worked there. (The POSIX guard runs for real in the delete tests.)
        s = r.windows_delete("B:\\src\\OCW", ["target|OCW-HEAD", "target|OCW-merge"])
        guard = next(l for l in s.splitlines() if "'-nightly'" in l and "@@refused" in l)
        self.assertIn("$n -eq $leaf -or ($k -ne 'target' -and (", guard)
        for name in ("-HEAD", "-merge", "-nightly", "-trace"):
            self.assertGreater(guard.index("'%s'" % name), guard.index("$k -ne 'target' -and"))

    def test_the_warm_merge_checkout_is_never_cleaned(self):
        # OCW-merge (remote.sh OCW_REMOTE_MERGE=1, spec 11.2 *Faster merges*):
        # reused by every merge check, so its target/ stays – whatever the
        # facts say (there is no branch "merge"), however long it was idle,
        # also on a low disk.
        for idle in (1 * D, 40 * D, 400 * D):
            a, why = decide(co("merge", idle=idle))
            self.assertEqual(a, "keep")
            self.assertIn("warm merge checkout", why)
        inv = {"now": NOW, "checkouts": [co("merge", idle=400 * D), co("merge-hud", idle=400 * D)],
               "strays": [], "temps": [], "relouts": [], "disk": {"free": 1, "total": 10 ** 12}}
        p = r.plan(inv, FACTS, LIM)
        deleted = {i["name"] for i in p["items"] if i["delete"]}
        self.assertNotIn("OCW-merge", deleted)
        self.assertIn("OCW-merge-hud", deleted)
        self.assertEqual([i for i in r.low_disk_candidates(p) if i["name"] == "OCW-merge"], [])
        self.assertEqual([i for i in r.lru_candidates(p, 0) if i["name"] == "OCW-merge"], [])

    def test_main_and_a_head_below_the_cap_are_never_cleaned(self):
        self.assertEqual(decide(co("", idle=400 * D))[0], "keep")
        a, why = decide(co("HEAD", idle=400 * D))
        self.assertEqual(a, "keep")
        self.assertIn("release / deploy", why)

    def test_busy_checkout_is_kept_whatever_its_branch(self):
        for s in ("worktree-agent-gone", "merge-hud", "release-0.2.1", "fix-saddle"):
            a, why = decide(co(s, idle=90 * D, busy=True))
            self.assertEqual((a, why), ("keep", "in use (running or waiting task)"), s)

    def test_recently_synced_is_kept(self):
        for s in ("worktree-agent-done", "merge-hud", "merge-gone", "fix-saddle"):
            a, why = decide(co(s, idle=23 * 60))
            self.assertEqual(a, "keep", s)
            self.assertIn("but synced 23m ago", why)
        self.assertEqual(decide(co("merge-hud", idle=25 * H))[0], "target")
        # the old window of 24 h is one setting away
        day = r.limits({"OCW_GC_TARGET_IDLE_H": "24"})
        self.assertEqual(decide(co("merge-hud", idle=23 * H), day)[0], "keep")

    def test_a_clone_is_foreign(self):
        # A directory with a .git next to the main checkout (a clone of another
        # repository whose name starts alike) is no remote.sh checkout.
        c = dict(co("ART", idle=400 * D), cls="foreign")
        a, why = decide(c)
        self.assertEqual(a, "keep")
        self.assertIn(".git", why)
        inv = r.parse_posix_inventory("@@checkouts\nc 9 5 0 1 1 1 1 OCW-ART\nc 9 5 0 1 1 1 0 OCW-fix-x\n", "OCW")
        self.assertEqual([c["cls"] for c in inv["checkouts"]], ["foreign", "other"])
        self.assertEqual(r.lru_candidates(r.plan({"now": NOW, "checkouts": [c]}, FACTS, LIM), 0), [])

    def test_unknown_last_sync_is_kept(self):
        c = dict(co("merge-hud"), sync=0, used=0, mtime=0)
        self.assertEqual(decide(c), ("keep", "last sync unknown"))

    def test_last_sync_is_the_newest_of_sync_and_use(self):
        c = dict(co("merge-hud", idle=9 * D), used=NOW - 20 * 60)
        self.assertEqual(decide(c)[0], "keep")


class AgentTest(unittest.TestCase):
    def test_branch_gone_goes_at_once(self):
        self.assertEqual(decide(co("worktree-agent-gone", idle=60)), ("target", "branch gone"))

    def test_merged_and_worktree_removed(self):
        self.assertEqual(decide(co("worktree-agent-done", idle=2 * D)), ("target", "merged into main, worktree removed"))

    def test_merged_with_own_commits_and_a_live_worktree_after_two_days(self):
        a, why = decide(co("worktree-agent-donelive", idle=47 * H))
        self.assertEqual(a, "keep")
        a, why = decide(co("worktree-agent-donelive", idle=49 * H))
        self.assertEqual(a, "target")
        self.assertIn("with its own commits", why)

    def test_fresh_agent_branch_is_kept(self):
        # a new agent's branch has no commits yet: it looks merged into main
        a, why = decide(co("worktree-agent-new", idle=5 * D))
        self.assertEqual((a, why), ("keep", "new agent branch (no commits of its own yet)"))
        # … until nothing was synced for 14 days
        self.assertEqual(decide(co("worktree-agent-new", idle=15 * D))[0], "target")

    def test_open_branch_is_kept(self):
        self.assertEqual(decide(co("worktree-agent-open", idle=200 * D)), ("keep", "branch open"))


class MergeTest(unittest.TestCase):
    def test_gone_or_merged(self):
        self.assertEqual(decide(co("merge-voice", idle=2 * D)), ("target", "branch gone"))
        self.assertEqual(decide(co("merge-hud", idle=2 * D)), ("target", "merged into main"))

    def test_open_goes_after_three_days_without_a_sync(self):
        self.assertEqual(decide(co("merge-open", idle=2 * D))[0], "keep")
        a, why = decide(co("merge-open", idle=4 * D))
        self.assertEqual((a, why), ("target", "merge checkout not synced for 4d 0h"))


class ReleaseTest(unittest.TestCase):
    def test_newest_stays_older_go_after_a_week(self):
        self.assertEqual(decide(co("release-0.2.7", idle=300 * D)), ("keep", "newest release checkout"))
        self.assertEqual(decide(co("release-0.2.6", idle=6 * D))[0], "keep")
        a, why = decide(co("release-0.2.6", idle=8 * D))
        self.assertEqual(a, "target")
        self.assertIn("older release (newest: 0.2.7)", why)

    def test_the_newest_is_the_highest_version_anywhere(self):
        inv = {"now": NOW, "checkouts": [co("release-0.2.9", idle=20 * D), co("release-0.2.10", idle=20 * D)]}
        p = r.plan(inv, dict(FACTS, release=(0, 2, 7)), LIM)
        self.assertEqual(p["newest_release"], (0, 2, 10))
        self.assertEqual({i["name"]: i["delete"] for i in p["items"]},
                         {"OCW-release-0.2.9": True, "OCW-release-0.2.10": False})
        # the tags know a newer release than any checkout there: both are old
        p = r.plan(inv, dict(FACTS, release=(0, 3, 0)), LIM)
        self.assertEqual([i["delete"] for i in p["items"]], [True, True])


class OtherTest(unittest.TestCase):
    def test_merged_branch_goes(self):
        self.assertEqual(decide(co("fix-saddle", idle=2 * D)), ("target", "merged into main"))

    def test_open_branch_stays(self):
        self.assertEqual(decide(co("fix-open", idle=100 * D)), ("keep", "branch open"))

    def test_no_branch_of_that_name_after_14_days(self):
        self.assertEqual(decide(co("strava-pending", idle=13 * D))[0], "keep")
        a, why = decide(co("strava-pending", idle=15 * D))
        self.assertEqual((a, why), ("target", "no branch of this name, not synced for 15d 0h"))

    def test_branch_without_own_commits_after_14_days(self):
        self.assertEqual(decide(co("fix-ff", idle=3 * D))[0], "keep")
        self.assertEqual(decide(co("fix-ff", idle=15 * D))[0], "target")


class WholeCheckoutTest(unittest.TestCase):
    def test_idle_30_days_and_no_output(self):
        for s in ("worktree-agent-gone", "merge-hud", "fix-saddle", "strava-pending", "release-0.2.1"):
            self.assertEqual(decide(co(s, idle=29 * D))[0], "target", s)
            a, why = decide(co(s, idle=31 * D))
            self.assertEqual(a, "checkout", s)
            self.assertIn("whole checkout: idle for 31d 0h", why)
        # also when its target/ is gone already
        self.assertEqual(decide(co("merge-hud", idle=31 * D, target=False))[0], "checkout")
        self.assertEqual(decide(co("merge-hud", idle=29 * D, target=False))[0], "keep")

    def test_output_that_may_not_be_fetched_keeps_the_checkout(self):
        d = r.decide(co("merge-hud", idle=40 * D, out=3 * GB), FACTS, LIM, NOW)
        self.assertEqual(d["action"], "target")
        self.assertIn("test-output/ or data/ in it (3.0 GB) may never have been fetched", d["note"])
        a, why = decide(co("merge-hud", idle=40 * D, out=3 * GB, target=False))
        self.assertEqual(a, "keep")
        self.assertIn("may never have been fetched", why)

    def test_never_for_a_reason_that_may_end_or_a_live_worktree(self):
        self.assertEqual(decide(co("merge-open", idle=40 * D))[0], "target")  # an open branch: only target/
        self.assertEqual(decide(co("worktree-agent-donelive", idle=40 * D))[0], "target")
        self.assertEqual(decide(co("worktree-agent-open", idle=400 * D))[0], "keep")

    def test_sizes_in_the_plan(self):
        inv = {"now": NOW, "checkouts": [co("merge-hud", idle=31 * D, gb=10, other=2), co("merge-voice", idle=2 * D)]}
        items = {i["name"]: i for i in r.plan(inv, FACTS, LIM)["items"]}
        self.assertEqual((items["OCW-merge-hud"]["kind"], items["OCW-merge-hud"]["bytes"], items["OCW-merge-hud"]["path"]),
                         ("checkout", 12 * GB, "OCW-merge-hud/"))
        self.assertEqual((items["OCW-merge-voice"]["op"], items["OCW-merge-voice"]["bytes"]),
                         ("target|OCW-merge-voice", 10 * GB))


def loose(name="swipe-before-HEAD", idle=5 * D, gb=10, target=True, **kw):
    c = dict(co("x", idle=idle, gb=gb, target=target), name=name, cls="loose", suffix=name)
    return dict(c, **kw)


class LooseTest(unittest.TestCase):
    """Folders remote.sh made under another name (OCW_REMOTE_TREE)."""

    def test_only_the_target_after_a_day(self):
        self.assertEqual(LIM["loose_idle_h"], 24 * H)
        self.assertEqual(decide(loose(idle=23 * H))[0], "keep")
        a, why = decide(loose(idle=25 * H, out_bytes=5 * GB))
        self.assertEqual(a, "target")
        self.assertIn("loose checkout", why)
        self.assertIn("idle for 1d 1h", why)
        # never the whole folder, however old and empty
        self.assertEqual(decide(loose(idle=900 * D))[0], "target")
        a, why = decide(loose(idle=900 * D, target=False))
        self.assertEqual(a, "keep")
        self.assertIn("folder always stays", why)
        self.assertEqual(decide(loose(idle=5 * H), r.limits({"OCW_GC_LOOSE_IDLE_H": "4"}))[0], "target")

    def test_in_use_or_unknown_stays(self):
        self.assertEqual(decide(loose(busy=True)), ("keep", "in use (running or waiting task)"))
        self.assertEqual(decide(loose(open=True)), ("keep", "in use (a process runs in it)"))
        self.assertEqual(decide(loose(sync=0, used=0, mtime=0)), ("keep", "last sync unknown"))

    def test_a_full_disk_takes_it_after_the_short_idle_time(self):
        inv = {"now": NOW, "checkouts": [
            loose("a-HEAD", idle=5 * H), loose("b-HEAD", idle=59 * 60), loose("c-HEAD", idle=5 * H, busy=True),
            loose("d-HEAD", idle=5 * H, open=True), loose("e-HEAD", idle=5 * H, target=False)]}
        p = r.plan(inv, FACTS, LIM)
        self.assertFalse(any(i["delete"] for i in p["items"]))
        self.assertEqual([i["op"] for i in r.lru_candidates(p, LIM["target_idle_h"])], ["loose|a-HEAD"])
        got = r.apply_low_disk(p, {"free": 0}, LIM)
        self.assertEqual([i["op"] for i in got], ["loose|a-HEAD"])
        self.assertIn("low disk", got[0]["reason"])

    def test_names(self):
        for ok in ("swipe-before-HEAD", "rel-0.2.13-HEAD", "main-tree", "humps-base-humps-base", "ocw-main-e1p2", "OCWX",
                   "ocw-serverless"):
            self.assertTrue(r.is_loose_name(ok, "OCW"), ok)
            self.assertTrue(r.safe_op("loose|" + ok, "OCW"), ok)
            self.assertTrue(r.safe_op("loose|%s/target.ocw-gc.7" % ok, "OCW"), ok)
            for kind in ("target", "checkout", "branchco", "stray"):  # the other kinds take no such name
                self.assertFalse(r.safe_op("%s|%s" % (kind, ok), "OCW"), (kind, ok))
            self.assertFalse(r.safe_op("stray|%s/target.ocw-gc.7" % ok, "OCW"))
        for bad in ("OCW", "ocw", "OCW-HEAD", "OCW-fix-x", "ocw-server", "ocw-server-HEAD", "OCW-Server", "", ".", "..", ".cache",
                    "-rf", "a..b", "a b", "a;b", "a*", "../a", "/a", "a\\b", "a/b", "a/target", "a/target.x", "a/../target.ocw-gc.1",
                    "a/b/target.ocw-gc.1", "a.ocw-gc.5", "a/data.ocw-gc.1"):
            self.assertFalse(r.safe_op("loose|" + bad, "OCW"), bad)
        # next to another tree nothing is loose (OCW's checkouts are its neighbours)
        for n in ("OCW", "OCW-fix-x", "swipe-before-HEAD"):
            self.assertFalse(r.safe_op("loose|" + n, "ocw-server"), n)

    def test_the_inventory_says_which_are_loose(self):
        inv = r.parse_posix_inventory(
            "@@checkouts\nl 90 50 10 5 6 7 0 a-HEAD\nl 90 50 10 5 6 7 1 b-HEAD\nc 9 5 0 1 1 1 0 c-HEAD\nl 9 5 0 1 1 1 0 OCW-x\n"
            "l 9 5 0 1 1 1 0 ocw-server\ns 20 3 a-HEAD/target.ocw-gc.3\n@@busy\na-HEAD\n@@end\n", "OCW")
        self.assertEqual([(c["name"], c["cls"], c["busy"], c["open"]) for c in inv["checkouts"]],
                         [("a-HEAD", "loose", True, False), ("b-HEAD", "loose", False, True)])
        self.assertEqual(inv["checkouts"][0]["strays"][0]["name"], "target.ocw-gc.3")
        inv = r.parse_windows_inventory(json.dumps({"checkouts": [
            {"name": "a-HEAD", "target": 5, "loose": 1, "open": 0}, {"name": "b-HEAD", "target": 5, "loose": 1, "open": 1},
            {"name": "c-HEAD", "target": 5, "loose": 0}, {"name": "OCW-x", "target": 5, "loose": 1}]}), "OCW")
        self.assertEqual([(c["name"], c["cls"], c["open"]) for c in inv["checkouts"]],
                         [("a-HEAD", "loose", False), ("b-HEAD", "loose", True)])

    def test_the_dry_run_lists_every_one_with_its_reason(self):
        inv = {"now": NOW, "checkouts": [loose("a-HEAD"), loose("b-HEAD", idle=2 * H, gb=0),
                                         loose("c-HEAD", target=False)]}
        text = r.plan_text(r.plan(inv, FACTS, LIM))
        for name, verb, why in (("a-HEAD", "would delete", "idle for 5d 0h"), ("b-HEAD", "keep", "idle for only 2h 00m"),
                                ("c-HEAD", "keep", "no target/")):
            line = next(x for x in text if name + "/target" in x)
            self.assertIn(verb, line)
            self.assertIn(why, line)

    def test_windows_snippets(self):
        s = r.windows_delete("D:\\src\\OCW", ["loose|swipe-HEAD", "loose|swipe-HEAD/target.ocw-gc.4"], False, 1800)
        self.assertNotRegex(s, r"@[A-Z]+@")
        self.assertIn("$lo = $true", s)
        self.assertIn("function OcwLoose($c)", s)
        self.assertIn("foreach ($o in @('ocw-server'))", s)
        # checked twice: before the size is taken and right before the rename
        self.assertEqual(s.count("$st = OcwState $c"), 2)
        self.assertLess(s.rindex("$st = OcwState $c"), s.rindex("Rename-Item"))
        self.assertIn("$lo = $false", r.windows_delete("D:\\src\\ocw-server", []))
        self.assertIn("(OcwLoose $_.Name)", r.windows_inventory("D:\\src\\OCW"))
        with self.assertRaises(ValueError):
            r.windows_delete("D:\\src\\OCW", ["loose|OCW-x"])
        # a full batch of janitor.run_ops still fits a Windows command line (32767 characters, base64 of UTF-16)
        s = r.windows_delete("D:\\src\\OCW", ["target|OCW-worktree-agent-" + "a" * 40] * 40)
        self.assertLess(len(s.encode("utf-16-le")) * 4 // 3, 30000)


class ThresholdTest(unittest.TestCase):
    def test_defaults_and_env(self):
        self.assertEqual((LIM["target_idle_h"], LIM["agent_days"], LIM["merge_days"], LIM["release_days"], LIM["other_days"],
                          LIM["checkout_days"]), (1 * H, 2 * D, 3 * D, 7 * D, 14 * D, 30 * D))
        lim = r.limits({"OCW_GC_TARGET_IDLE_H": "48", "OCW_GC_MERGE_DAYS": "0.5", "OCW_GC_OTHER_DAYS": "x",
                        "OCW_GC_CHECKOUT_DAYS": "-1"})
        self.assertEqual((lim["target_idle_h"], lim["merge_days"], lim["other_days"], lim["checkout_days"]),
                         (48 * H, 12 * H, 14 * D, 30 * D))

    def test_thresholds_move_the_decisions(self):
        c = co("merge-hud", idle=30 * H)
        self.assertEqual(decide(c)[0], "target")
        self.assertEqual(decide(c, r.limits({"OCW_GC_TARGET_IDLE_H": "48"}))[0], "keep")
        c = co("release-0.2.1", idle=3 * D)
        self.assertEqual(decide(c)[0], "keep")
        self.assertEqual(decide(c, r.limits({"OCW_GC_RELEASE_DAYS": "2"}))[0], "target")
        c = co("fix-saddle", idle=10 * D)
        self.assertEqual(decide(c, r.limits({"OCW_GC_CHECKOUT_DAYS": "9"}))[0], "checkout")

    def test_help_lists_every_threshold(self):
        text = r.limits_help()
        for key in r.LIMITS:
            self.assertIn(r.env_name(key), text)


class LeftoverTest(unittest.TestCase):
    def inv(self):
        return {"now": NOW, "checkouts": [
            co("HEAD", strays=[{"name": "target.ocw-gc.16184", "bytes": 7 * GB, "mtime": NOW - 5 * D}]),
            co("worktree-agent-open", strays=[{"name": "target.ocw-janitor.7", "bytes": GB, "mtime": NOW - 600}]),
            co("fix-open", busy=True, strays=[{"name": "target.ocw-gc.9", "bytes": GB, "mtime": NOW - 5 * D}])],
            "strays": [{"name": "OCW-merge-x.ocw-gc.44", "bytes": 2 * GB, "mtime": NOW - 3 * H}],
            "temp": [{"name": "ocw-chromium-old", "bytes": GB, "mtime": NOW - 2 * D, "in_use": False},
                     {"name": "ocw-chromium-new", "bytes": GB, "mtime": NOW - 2 * H, "in_use": False},
                     {"name": "ocw-chromium-used", "bytes": GB, "mtime": NOW - 9 * D, "in_use": True}],
            "relout": [{"name": "ocw-release-0.2.1", "bytes": GB, "mtime": NOW - 20 * D, "worlds": False},
                       {"name": "ocw-release-0.2.3", "bytes": 5 * GB, "mtime": NOW - 20 * D, "worlds": True},
                       {"name": "ocw-release-0.2.6", "bytes": GB, "mtime": NOW - 3 * D, "worlds": False},
                       {"name": "ocw-release-0.2.7", "bytes": GB, "mtime": NOW - 30 * D, "worlds": False}]}

    def test_strays_temp_and_release_output(self):
        items = {i["path"]: i for i in r.plan(self.inv(), FACTS, LIM)["items"] if i["kind"] != "target"}
        got = {p: (i["kind"], i["delete"]) for p, i in items.items()}
        self.assertEqual(got, {
            "OCW-HEAD/target.ocw-gc.16184": ("stray", True),              # also in the release / deploy checkout
            "OCW-worktree-agent-open/target.ocw-janitor.7": ("stray", False),  # a deletion may still run
            "OCW-fix-open/target.ocw-gc.9": ("stray", False),             # busy checkout
            "OCW-merge-x.ocw-gc.44/": ("stray", True),
            "tmp/ocw-chromium-old": ("temp", True), "tmp/ocw-chromium-new": ("temp", False),
            "tmp/ocw-chromium-used": ("temp", False),
            "~/ocw-release-0.2.1": ("relout", True), "~/ocw-release-0.2.3": ("relout", False),
            "~/ocw-release-0.2.6": ("relout", False), "~/ocw-release-0.2.7": ("relout", False)})
        self.assertIn("world packages", items["~/ocw-release-0.2.3"]["reason"])
        self.assertIn("newest release", items["~/ocw-release-0.2.7"]["reason"])
        self.assertIn("running process", items["tmp/ocw-chromium-used"]["reason"])

    def test_totals_and_text(self):
        p = r.plan(self.inv(), FACTS, LIM)
        t = r.totals(p["items"])
        self.assertEqual(t["temp"], {"delete": [1, GB], "keep": [2, 2 * GB]})
        text = "\n".join(r.plan_text(p))
        self.assertIn("would delete", text)
        self.assertIn("head: left by an unfinished deletion, 5d 0h old", text)
        self.assertIn("per class:", text)

    def test_lru_candidates_oldest_first_never_main_head_release_or_busy(self):
        inv = {"now": NOW, "checkouts": [co(""), co("HEAD"), co("release-0.2.7"), co("worktree-agent-open", idle=3 * D),
                                         co("fix-open", idle=9 * D), co("merge-open", idle=2 * D, busy=True),
                                         co("worktree-agent-new", idle=2 * H)]}
        c = r.lru_candidates(r.plan(inv, FACTS, LIM), 24 * H)
        self.assertEqual([i["name"] for i in c], ["OCW-fix-open", "OCW-worktree-agent-open"])


class TargetIdleTest(unittest.TestCase):
    def test_one_hour_minimum(self):
        for suffix in ("worktree-agent-done", "merge-hud", "fix-saddle"):
            self.assertEqual(decide(co(suffix, idle=59 * 60))[0], "keep", suffix)
            self.assertEqual(decide(co(suffix, idle=61 * 60))[0], "target", suffix)

    def test_busy_and_warm_and_fixed_kept(self):
        self.assertEqual(decide(co("merge-hud", idle=5 * D, busy=True))[0], "keep")
        for s in ("", "HEAD", "merge", "nightly", "trace"):
            self.assertEqual(decide(co(s, idle=5 * D, gb=10))[0], "keep", s)

    def test_old_env_name_still_read(self):
        self.assertEqual(r.limits({"OCW_GC_RECENT_H": "6"})["target_idle_h"], 6 * H)
        self.assertEqual(r.limits({"OCW_GC_RECENT_H": "6", "OCW_GC_TARGET_IDLE_H": "2"})["target_idle_h"], 2 * H)

    def test_lru_order_oldest_then_largest(self):
        inv = {"now": NOW, "checkouts": [co("worktree-agent-open", idle=5 * H + 60, gb=10),
                                         co("fix-open", idle=5 * H + 1800, gb=40),
                                         co("merge-open", idle=9 * H, gb=5),
                                         co("bisect-x", idle=30 * 60, gb=90)]}
        c = r.lru_candidates(r.plan(inv, FACTS, LIM), LIM["target_idle_h"])
        self.assertEqual([i["name"] for i in c], ["OCW-merge-open", "OCW-fix-open", "OCW-worktree-agent-open"])


# the former 24 h window: low-disk mode matters for checkouts synced within it
DAY = r.limits({"OCW_GC_TARGET_IDLE_H": "24"})


class DiskEmergencyTest(unittest.TestCase):
    def test_above_90_takes_open_and_realism_targets_idle_an_hour(self):
        facts = r.make_facts(["main", "open-one", "done", "just"], merged=["main", "done", "just"],
                             own=["done", "just"], into={"done": "realism", "just": "realism"})
        inv = {"now": NOW, "disk": {"used": 490 * GB, "free": 10 * GB},
               "checkouts": [co("done", idle=2 * H, gb=40), co("open-one", idle=3 * H, gb=70),
                             co("just", idle=600, gb=78)]}
        p = janitor.plan_machine(inv, facts, NOW, LIM)
        self.assertEqual(p["level"], 92)
        got = {a["path"]: a["reason"] for a in p["actions"]}
        self.assertEqual(sorted(got), ["OCW-done/target", "OCW-open-one/target"])  # synced 10 min ago stays
        self.assertEqual(got["OCW-done/target"], "merged into realism")
        self.assertIn("least recently used", got["OCW-open-one/target"])


class LowDiskTest(unittest.TestCase):
    def inv(self):
        return {"now": NOW, "checkouts": [
            co(""), co("HEAD"), co("release-0.2.7"),
            co("worktree-agent-done", idle=3 * H, gb=10),     # merged, recent: candidate
            co("merge-hud", idle=10 * H, gb=12),
            co("fix-saddle", idle=20 * H, gb=8),
            co("worktree-agent-open", idle=2 * H, gb=20),     # open: never
            co("fix-open", idle=22 * H, gb=20),
            co("worktree-agent-donelive", idle=1 * H, gb=9, busy=True)]}

    def planned(self, free_gb):
        p = r.plan(self.inv(), FACTS, DAY)
        disk = {"free": free_gb * GB}
        return p, r.apply_low_disk(p, disk, DAY)

    def test_default_threshold_is_documented(self):
        self.assertEqual(LIM["low_free_gb"], 15 * GB)
        self.assertIn("OCW_GC_LOW_FREE_GB", r.limits_help())
        self.assertEqual(r.limits({"OCW_GC_LOW_FREE_GB": "5"})["low_free_gb"], 5 * GB)

    def test_not_low_does_nothing(self):
        p, got = self.planned(20)
        self.assertEqual(got, [])
        self.assertFalse(any(i["delete"] for i in p["items"]))

    def test_oldest_first_and_stops_at_the_threshold(self):
        # 0.1 GB free, need 15: fix-saddle (idle 20 h, 8 GB), then merge-hud
        # (10 h, 12 GB) - 20 GB, enough; worktree-agent-done (3 h) stays.
        p, got = self.planned(0.1)
        self.assertEqual([i["name"] for i in got], ["OCW-fix-saddle", "OCW-merge-hud"])
        self.assertIn("low disk", got[0]["reason"])
        self.assertIn("merged into main", got[0]["reason"])
        deleted = {i["name"] for i in p["items"] if i["delete"]}
        self.assertEqual(deleted, {"OCW-fix-saddle", "OCW-merge-hud"})

    def test_everything_merged_when_far_below(self):
        p = r.plan(self.inv(), FACTS, DAY)
        got = r.apply_low_disk(p, {"free": 0}, r.limits({"OCW_GC_LOW_FREE_GB": "100", "OCW_GC_TARGET_IDLE_H": "24"}))
        self.assertEqual([i["name"] for i in got], ["OCW-fix-saddle", "OCW-merge-hud", "OCW-worktree-agent-done"])

    def test_open_main_head_release_and_busy_are_kept(self):
        p, got = self.planned(0.0)
        names = {i["name"] for i in p["items"] if i["delete"]}
        self.assertFalse(names & {"OCW", "OCW-HEAD", "OCW-release-0.2.7", "OCW-worktree-agent-open", "OCW-fix-open",
                                  "OCW-worktree-agent-donelive"})

    def test_unknown_free_space_does_nothing(self):
        p = r.plan(self.inv(), FACTS, LIM)
        self.assertEqual(r.apply_low_disk(p, {}, LIM), [])


class SafetyTest(unittest.TestCase):
    def test_ops(self):
        ok = ["target|OCW-merge-hud", "checkout|OCW-worktree-agent-a1", "stray|OCW-HEAD/target.ocw-gc.5",
              "stray|OCW/target.ocw-janitor.5", "stray|OCW-merge-x.ocw-gc.44", "target|OCW-merge", "target|OCW-nightly", "target|OCW-HEAD", "temp|ocw-chromium-ab_1",
              "relout|ocw-release-0.2.1"]
        for op in ok:
            self.assertTrue(r.safe_op(op, "OCW"), op)
        bad = ["target|OCW", "checkout|OCW", "branchco|OCW-HEAD", "checkout|OCW-HEAD", "checkout|OCW-nightly",
               "checkout|OCW-merge", "target|other", "target|OCW-a/target",
               "checkout|OCW-a/..", "target|../OCW-a", "target|OCW-a b", "target|OCW-a;rm", "stray|OCW-a/target",
               "stray|OCW-a/data.ocw-gc.1", "stray|OCW.ocw-gc.1", "stray|OCW-a", "temp|ocw", "temp|ocw-tasks",
               "temp|x/ocw-chromium-1", "relout|ocw-release-0.2.7-worlds", "relout|ocw-world-release-0.2.1",
               "rm|OCW-a", "target|", "checkout|OCW-a.ocw-gc.1"]
        for op in bad:
            self.assertFalse(r.safe_op(op, "OCW"), op)

    def test_unsafe_ops_never_reach_a_snippet(self):
        with self.assertRaises(ValueError):
            r.ops_stdin(["target|OCW-x; rm -rf ~"], "OCW")
        with self.assertRaises(ValueError):
            r.windows_delete("B:\\src\\OCW", ["target|x'; Remove-Item C:\\"])
        with self.assertRaises(ValueError):
            r.windows_delete("B:\\src\\OCW", ["checkout|OCW-HEAD"])
        with self.assertRaises(ValueError):
            r.windows_delete("B:\\src\\OCW", ["checkout|OCW-merge"])

    def test_branch_cleanup_refuses_main_and_head(self):
        self.assertEqual(r.branch_item("OCW", "merge/hud")["op"], "branchco|OCW-merge-hud")
        # the whole-checkout op is allowed for a branch checkout only
        self.assertTrue(r.safe_op("branchco|OCW-merge-hud", "OCW"))
        for bad in ("OCW", "OCW-HEAD", "OCW-merge", "OCW-nightly", "OCW-trace", "OCW-x/y", "OCW-x.ocw-gc.3", "other-x"):
            self.assertFalse(r.safe_op("branchco|" + bad, "OCW"), bad)
        for b in ("HEAD", "merge", "x y", "a;b"):
            with self.assertRaises(ValueError):
                r.branch_item("OCW", b)
        # remote-gc.sh --branch merge/X cleans OCW-merge-X, never the warm OCW-merge
        self.assertEqual(r.branch_item("OCW", "merge/x")["name"], "OCW-merge-x")
        import contextlib
        import io
        import remote_gc
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            self.assertEqual(remote_gc.main(["--branch", "merge"]), 2)
        self.assertIn("refusing branch 'merge'", err.getvalue())


class SnippetTextTest(unittest.TestCase):
    def test_windows_whole_checkout_snippet(self):
        s = r.windows_delete("B:\\src\\OCW", ["branchco|OCW-fix-x"], False, 1800)
        self.assertNotRegex(s, r"@[A-Z]+@")
        self.assertIn("-lt 1800", s)
        self.assertIn("-ge %d" % r.DATA_KEEP_KB, s)
        self.assertIn("$k -eq 'branchco'", s)
        for warm in ("-HEAD", "-merge", "-nightly", "-trace"):
            self.assertIn("$n -eq ($leaf + '%s')" % warm, s)
        with self.assertRaises(ValueError):
            r.windows_delete("B:\\src\\OCW", ["branchco|OCW-merge"])
        with self.assertRaises(ValueError):
            r.windows_delete("B:\\src\\OCW", ["branchco|OCW"])

    def test_paths_are_quoted(self):
        self.assertIn('r="$HOME"\'/src/OCW\'', r.posix_inventory("~/src/OCW"))
        self.assertIn("r='/data/it'\\''s/OCW'", r.posix_delete("/data/it's/OCW"))
        self.assertIn("$r = 'B:\\src\\OCW'", r.windows_inventory("B:\\src\\OCW"))
        self.assertIn("$r = 'D:\\o''c\\OCW'", r.windows_delete("D:\\o'c\\OCW", ["target|OCW-merge-hud"]))
        self.assertIn("@('target|OCW-merge-hud', 'temp|ocw-chromium-x')",
                      r.windows_delete("B:\\src\\OCW", ["target|OCW-merge-hud", "temp|ocw-chromium-x"]))

    def test_posix_snippets_do_not_depend_on_the_login_shell(self):
        # They are sent as `/bin/sh -c SCRIPT` (dashboard.run_ssh): the Mac's
        # login shell is zsh, where an unmatched glob aborts the command. No
        # bashisms either, and the names to delete come on stdin.
        for s in (r.posix_inventory("~/src/OCW"), r.posix_delete("~/src/OCW")):
            for bad in ("[[", "${!", "<<<", "mapfile", "local ", "function ", "=~"):
                self.assertNotIn(bad, s, bad)
            self.assertNotIn("@", s.replace("@@", "").replace('"$@"', ""))  # every placeholder filled
        self.assertNotIn("OCW-merge-hud", r.posix_delete("~/src/OCW"))
        self.assertEqual(r.ops_stdin(["target|OCW-merge-hud", "stray|OCW-HEAD/target.ocw-gc.1"], "OCW"),
                         "target OCW-merge-hud\nstray OCW-HEAD/target.ocw-gc.1\n")

    def test_windows_deletion_is_long_path_safe(self):
        s = r.windows_delete("B:\\src\\OCW", ["target|OCW-release-0.2.1"])
        # Remove-Item fails beyond 260 characters: what is left goes with rd on the \\?\ path
        self.assertIn("function OcwRemove($p)", s)  # not "Rm": rm is an alias of Remove-Item and wins over a function
        self.assertIn("""'rd /s /q "\\\\?\\' + $q + '"'""", s)
        self.assertIn("\n  OcwRemove $x\n", s)
        self.assertNotIn("Remove-Item -LiteralPath $x", s)
        self.assertIn("'@@failed ' + $tag", s)
        self.assertIn("'target.ocw-gc.' + $PID", s)  # the name the next inventory sweeps

    def test_windows_free_space_from_driveinfo(self):
        s = r.windows_inventory("B:\\src\\OCW")
        self.assertIn("[System.IO.DriveInfo]::GetDrives()", s)  # Win32_LogicalDisk is denied over ssh, Get-PSDrive says 0
        for bad in ("Get-CimInstance", "Get-PSDrive", "Get-WmiObject"):
            self.assertNotIn(bad, s)
        self.assertIn("'target.ocw-gc.*'", s)

    def test_windows_snippets_fill_every_placeholder_and_never_touch_head(self):
        for s in (r.windows_inventory("B:\\src\\OCW"), r.windows_delete("B:\\src\\OCW", ["target|OCW-a"], True)):
            self.assertNotRegex(s, r"@[A-Z]+@")
        self.assertIn("$n -eq ($leaf + '-HEAD')", r.windows_delete("B:\\src\\OCW", []))
        self.assertIn("$n -eq ($leaf + '-merge')", r.windows_delete("B:\\src\\OCW", []))
        self.assertIn("$dry = $true", r.windows_delete("B:\\src\\OCW", [], True))


def put(p: Path, size=10, age=0.0):
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_bytes(b"x" * size)
    if age:
        t = time.time() - age
        os.utime(p, (t, t))


@unittest.skipUnless(os.path.exists("/bin/sh") and shutil.which("du"), "needs a POSIX shell")
class PassLimitTest(unittest.TestCase):
    """How much one pass deletes (gentle deletions, spec 11.2)."""

    def item(self, path, gb, idle_h, level=0):
        return {"path": path, "bytes": gb * 10 ** 9, "idle": idle_h * H, "level": level}

    def test_the_budget(self):
        self.assertEqual(r.pass_budget(LIM, 80), 60e9)
        self.assertEqual(r.pass_budget(LIM, 90), 60e9)
        self.assertEqual(r.pass_budget(LIM, 90.1), r.NO_LIMIT, "a nearly full disk comes first")
        self.assertEqual(r.pass_budget(LIM, None), 60e9)
        self.assertEqual(r.pass_budget(LIM, 50, "windows"), r.NO_LIMIT)
        self.assertEqual(r.pass_budget(r.limits({"OCW_GC_PASS_MAX_GB": "0"}), 50), r.NO_LIMIT)
        self.assertEqual(r.pass_budget(r.limits({"OCW_GC_PASS_MAX_GB": "5", "OCW_GC_PASS_FULL_PCT": "70"}), 71), r.NO_LIMIT)

    def test_within_the_budget_everything_goes_in_the_given_order(self):
        items = [self.item("OCW-a/target", 10, 2), self.item("OCW-b/target", 20, 50)]
        self.assertEqual(r.pass_limit(items, 60e9), (items, []))
        self.assertEqual(r.pass_limit(items * 20, r.NO_LIMIT), (items * 20, []))

    def test_over_it_leftovers_then_oldest_then_largest_and_the_rest_waits(self):
        items = [self.item("OCW-new/target", 40, 2), self.item("OCW-old/target", 30, 90),
                 self.item("OCW-lru/target", 90, 900, level=90), self.item("OCW-old2/target", 35, 90.5),
                 self.item("OCW-x/target.ocw-gc.7", 5, 1.5)]
        now, later = r.pass_limit(items, 60e9)
        # 5 + 35 GB, then the 30 GB one that crosses 60 GB: the machine stops inside it
        self.assertEqual([i["path"] for i in now], ["OCW-x/target.ocw-gc.7", "OCW-old2/target", "OCW-old/target"])
        self.assertEqual([i["path"] for i in later], ["OCW-new/target", "OCW-lru/target"])

    def test_a_folder_larger_than_the_limit_is_begun(self):
        big = [self.item("OCW-merge/target", 177, 5)]
        self.assertEqual(r.pass_limit(big, 60e9), (big, []))
        self.assertEqual(r.pass_limit(big, 0), ([], big))

    def test_options_for_the_machine(self):
        o = r.gentle_opts(LIM)
        self.assertEqual((o["max_kb"], o["full_pct"], o["max_s"], o["files"], o["pause_s"], o["io_pct"], o["wait_s"]),
                         (58593750, 90, 1800, 1000, 1, 40, 600))
        self.assertEqual(r.gentle_opts(LIM, r.NO_LIMIT, 100)["max_kb"], -1)
        self.assertEqual(r.gentle_opts(LIM, 2048, 100)["max_s"], 100)
        self.assertEqual((r.gentle_opts(LIM, -5, -5)["max_kb"], r.gentle_opts(LIM, 1, -5)["max_s"]), (0, 0))


class PosixRunTest(unittest.TestCase):
    """The POSIX snippets against a scratch "machine" (HOME and TMPDIR moved)."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="ocw-gc-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        # The snippets ask `pgrep -f NAME` whether a scratch folder is in use:
        # with one name for every copy of this test, copies running side by
        # side (or two agents' checks) saw each other's du / rm / find as a user.
        self.u = "-" + self.tmp.name.rsplit("-", 1)[-1]
        src = self.tmp / "src"
        self.repo = src / "OCW"
        put(self.repo / "target" / "debug" / "deps" / "a.rlib", 5000)
        put(self.repo / "target.ocw-gc.77" / "x", 3000)
        put(self.repo / "data" / "pilot" / "world.pkg", 100)
        put(src / "OCW-HEAD" / "target" / "x", 100)
        put(src / "OCW-merge" / "target" / "x", 100)
        put(src / "OCW-merge-hud" / "target" / "debug" / "deps" / "b.rlib", 9000)
        put(src / "OCW-merge-hud" / ".ocw-sync" / "synced.txt", 10)
        put(src / "OCW-merge-hud" / "crates" / "lib.rs", 2000)
        put(src / "OCW-fix-saddle" / "test-output" / "shot.jpg", 4000)
        put(src / "OCW-fix-saddle" / "crates" / "lib.rs", 100)
        put(src / "OCW-worktree-agent-a1" / "crates" / "lib.rs", 100)
        (src / "OCW-worktree-agent-a1" / "test-output").mkdir()  # empty: no output
        put(src / "OCW-merge-x.ocw-gc.5" / "crates" / "lib.rs", 100)
        put(src / "not-ours" / "target" / "x", 100)
        put(src / "OCW-ART" / "target" / "x", 100)
        put(src / "OCW-ART" / ".git" / "HEAD", 10)
        put(self.tmp / "tmp" / f"ocw-chromium-abc{self.u}" / "Default" / "Cache", 6000)
        put(self.tmp / "tmp" / "ocw-tasks-other" / "x", 10)
        tp = self.tmp / "tmp"
        put(tp / f"tmp.Old111{self.u}" / "config" / "ocw.toml", 100, age=2 * 86400)
        put(tp / f"tmp.Old111{self.u}" / "data" / "x", 100, age=2 * 86400)
        put(tp / f"tmp.Fresh2{self.u}" / "config" / "ocw.toml", 100)
        put(tp / f"tmp.Odd333{self.u}" / "config" / "a", 100, age=2 * 86400)
        put(tp / f"tmp.Odd333{self.u}" / "notes.txt", 100, age=2 * 86400)
        put(tp / f"appimage_extracted_ab{self.u}" / "AppRun", 100, age=2 * 86400)
        put(tp / f"ocw-lean-site-q{self.u}" / "index.html", 100, age=2 * 86400)
        put(tp / "ocw-tasks" / "1.json", 5, age=9 * 86400)
        put(tp / "systemd-private-x" / "y", 5, age=9 * 86400)
        for d in (f"tmp.Old111{self.u}", f"tmp.Odd333{self.u}", f"appimage_extracted_ab{self.u}", f"ocw-lean-site-q{self.u}"):
            t = time.time() - 2 * 86400
            for dp, dn, fn in os.walk(tp / d):
                os.utime(dp, (t, t))
        put(self.tmp / "home" / "ocw-release-0.2.1" / "OpenCyclingWorld-0.2.1-web.zip", 100)
        put(self.tmp / "home" / "ocw-release-0.2.3" / "worlds" / "w.pkg", 100)
        put(self.tmp / "home" / "ocw-release-0.2.7-worlds" / "w.pkg", 100)
        self.env = dict(os.environ, HOME=str(self.tmp / "home"), TMPDIR=str(self.tmp / "tmp"),
                        OCW_TASKS_DIR=str(self.tmp / "tasks"), OCW_GC_TMP=str(self.tmp / "tmp"),
                        OCW_GC_PSI=str(self.tmp / "psi"))  # never this machine's real pressure
        self.pressure(0)

    def pressure(self, avg10):
        (self.tmp / "psi").write_text("some avg10=%.2f avg60=0.00 avg300=0.00 total=1\n"
                                      "full avg10=99.00 avg60=0.00 avg300=0.00 total=1\n" % avg10)

    def gentle(self, ops, **kw):
        """Deletes with small portions (5 files, 40 KB) and without pauses."""
        o = dict(r.gentle_opts(LIM), full_pct=101, small_kb=1, big_kb=16, files=5, kb=40, pause_s=0, poll_s=1)
        o.update(kw)
        return r.parse_results(self.sh(r.posix_delete(str(self.repo), False, 0, o), r.ops_stdin(ops, "OCW")))

    def bulk(self, name="OCW-bulk", n=20, size=8192):
        t = self.repo.parent / name / "target"
        for i in range(n):
            put(t / "debug" / ("dir %d" % (i % 4)) / ("f'%d $x" % i), size)
        put(t / "debug" / "deps" / "line\nbreak", 10)
        (t / "debug" / "link").symlink_to(self.repo / "data")
        return t

    def left(self, t):
        g = list(t.parent.glob("target.ocw-gc.*"))
        return g[0] if g else None

    def test_gentle_removes_a_large_folder_in_portions(self):
        t = self.bulk()
        put(t / "debug" / "big.rlib", 300000)
        res = self.gentle(["target|OCW-bulk"])["target|OCW-bulk"]
        self.assertEqual(res["result"], "deleted")
        self.assertFalse(t.exists() or self.left(t))
        self.assertTrue((self.repo / "data" / "pilot" / "world.pkg").is_file(), "a link's target is never followed")

    def test_gentle_stops_at_the_limit_and_the_next_pass_goes_on(self):
        t = self.bulk()
        other = self.bulk("OCW-bulk2")
        res = self.gentle(["target|OCW-bulk", "target|OCW-bulk2"], max_kb=60)
        one = res["target|OCW-bulk"]
        self.assertEqual((one["result"], one["why"]), ("partial", "limit"))
        self.assertTrue(60 * 1024 <= one["bytes"] < 160 * 1024, one)
        self.assertEqual(res["target|OCW-bulk2"], {"result": "later", "bytes": 0, "why": "limit"})
        self.assertTrue(other.is_dir(), "not begun: not even renamed")
        g = self.left(t)
        files = [f for f in g.rglob("*") if f.is_file() and not f.is_symlink()]
        self.assertTrue(0 < len(files) < 20)
        # the leftovers rule takes it at once, first in the next pass
        inv = self.inventory()
        items = r.plan(inv, r.make_facts(["main"], merged=["main"]), LIM)["items"]
        i = next(i for i in items if i["name"] == "OCW-bulk/" + g.name)
        self.assertEqual((i["kind"], i["delete"]), ("stray", True))
        self.assertEqual(self.gentle([i["op"]])[i["op"]]["result"], "deleted")
        self.assertFalse(g.exists())

    def test_the_limit_does_not_apply_on_a_nearly_full_disk(self):
        t = self.bulk()
        res = self.gentle(["target|OCW-bulk"], max_kb=60, full_pct=0)
        self.assertEqual(res["target|OCW-bulk"]["result"], "deleted")
        self.assertFalse(self.left(t))

    def test_high_pressure_waits_then_leaves_it_for_the_next_pass(self):
        t = self.bulk()
        self.pressure(75)
        t0 = time.time()
        res = self.gentle(["target|OCW-bulk"], wait_s=2)
        self.assertEqual(res["target|OCW-bulk"], {"result": "later", "bytes": 0, "why": "io"})
        self.assertGreaterEqual(time.time() - t0, 1)
        self.assertTrue(t.is_dir())

    def test_it_goes_on_when_the_pressure_falls(self):
        t = self.bulk()
        self.pressure(75)
        timer = threading.Timer(1.5, self.pressure, (12,))
        timer.start()
        self.addCleanup(timer.cancel)
        self.assertEqual(self.gentle(["target|OCW-bulk"], wait_s=60)["target|OCW-bulk"]["result"], "deleted")
        self.assertFalse(t.exists())

    def test_pressure_rising_in_the_middle_stops_between_two_portions(self):
        t = self.bulk(n=40)
        # a `sleep` (the pause between portions) that raises the pressure
        bindir = self.tmp / "bin"
        bindir.mkdir()
        (bindir / "sleep").write_text('#!/bin/sh\necho "some avg10=80.00 avg60=0" >"$OCW_GC_PSI"\n')
        (bindir / "sleep").chmod(0o755)
        self.env["PATH"] = str(bindir) + os.pathsep + self.env["PATH"]
        res = self.gentle(["target|OCW-bulk"], wait_s=0)["target|OCW-bulk"]
        self.assertEqual((res["result"], res["why"]), ("partial", "io"))
        self.assertGreater(res["bytes"], 0)
        self.assertTrue(self.left(t).is_dir())

    def test_a_pass_out_of_time_begins_nothing(self):
        t = self.bulk()
        self.assertEqual(self.gentle(["target|OCW-bulk"], max_s=0)["target|OCW-bulk"]["why"], "time")
        self.assertTrue(t.is_dir())

    def test_without_ionice_and_a_pressure_file_it_still_deletes(self):
        self.bulk()
        (self.tmp / "psi").unlink()
        bindir = self.tmp / "bin"
        bindir.mkdir()
        (bindir / "ionice").write_text("#!/bin/sh\nexit 1\n")
        (bindir / "ionice").chmod(0o755)
        self.env["PATH"] = str(bindir) + os.pathsep + self.env["PATH"]
        self.assertEqual(self.gentle(["target|OCW-bulk"])["target|OCW-bulk"]["result"], "deleted")

    def marker(self, pid, checkout):
        put(self.tmp / "tasks" / ("%d-1.json" % pid), 0)
        (self.tmp / "tasks" / ("%d-1.json" % pid)).write_text(
            '{"v":1,"pid":%d,"state":"running","slot":1,"checkout":"%s","branch":"x"}\n' % (pid, checkout))

    def test_a_live_task_marker_protects_its_checkout(self):
        self.marker(os.getpid(), "OCW-merge-hud")          # a running task
        self.marker(2 ** 22 + 12345, "OCW-worktree-agent-a1")  # the marker of a dead process
        inv = self.inventory()
        self.assertEqual({c["name"] for c in inv["checkouts"] if c["busy"]}, {"OCW-merge-hud"})
        put(self.repo.parent / "OCW-merge-hud" / "target.ocw-gc.3" / "x", 10)
        res = self.delete(["target|OCW-merge-hud", "checkout|OCW-merge-hud", "stray|OCW-merge-hud/target.ocw-gc.3",
                           "checkout|OCW-worktree-agent-a1"])
        self.assertEqual({k: v["result"] for k, v in res.items()}, {
            "target|OCW-merge-hud": "busy", "checkout|OCW-merge-hud": "busy",
            "stray|OCW-merge-hud/target.ocw-gc.3": "busy", "checkout|OCW-worktree-agent-a1": "deleted"})
        self.assertTrue((self.repo.parent / "OCW-merge-hud" / "target" / "debug" / "deps" / "b.rlib").is_file())

    def sh(self, script, stdin=""):
        res = subprocess.run(["/bin/sh", "-c", script], input=stdin, capture_output=True, text=True, env=self.env,
                             timeout=120)
        self.assertEqual(res.stderr, "")
        return res.stdout

    def inventory(self):
        return r.parse_posix_inventory(self.sh(r.posix_inventory(str(self.repo))), "OCW")

    def test_inventory(self):
        inv = self.inventory()
        self.assertAlmostEqual(inv["now"], time.time(), delta=60)
        self.assertTrue(inv["disk"]["used"])
        cs = {c["name"]: c for c in inv["checkouts"]}
        self.assertEqual(sorted(cs), ["OCW", "OCW-ART", "OCW-HEAD", "OCW-fix-saddle", "OCW-merge", "OCW-merge-hud",
                                      "OCW-worktree-agent-a1"])
        self.assertEqual(cs["OCW-ART"]["cls"], "foreign")
        self.assertEqual(cs["OCW-merge"]["cls"], "warm")
        self.assertEqual([s["name"] for s in cs["OCW"]["strays"]], ["target.ocw-gc.77"])
        self.assertEqual(cs["OCW"]["out_bytes"], 0)  # the main checkout's data/ is not even measured
        self.assertGreater(cs["OCW-merge-hud"]["target_bytes"], 0)
        self.assertGreater(cs["OCW-merge-hud"]["other_bytes"], 0)
        self.assertAlmostEqual(cs["OCW-merge-hud"]["sync"], time.time(), delta=60)
        self.assertIsNone(cs["OCW-fix-saddle"]["target_bytes"])
        self.assertGreater(cs["OCW-fix-saddle"]["out_bytes"], 0)
        self.assertEqual(cs["OCW-worktree-agent-a1"]["out_bytes"], 0)  # an empty test-output/ is no output
        self.assertEqual([s["name"] for s in inv["strays"]], ["OCW-merge-x.ocw-gc.5"])
        self.assertEqual([(t["name"], t["in_use"]) for t in inv["temp"]], [(f"ocw-chromium-abc{self.u}", False)])
        self.assertEqual({x["name"]: x["worlds"] for x in inv["relout"]},
                         {"ocw-release-0.2.1": False, "ocw-release-0.2.3": True})

    def delete(self, ops, dry=False, recent_s=3600):
        return r.parse_results(self.sh(r.posix_delete(str(self.repo), dry, recent_s), r.ops_stdin(ops, "OCW")))

    def branch_checkout(self, name, data=100, age=3 * H):
        src = self.repo.parent
        put(src / name / "crates" / "lib.rs", 2000)
        put(src / name / "target" / "debug" / "x", 9000)
        put(src / name / "test-output" / "2026-12-18" / "shot.jpg", 4000)
        put(src / name / "data" / "pilot" / "w.pkg", data)
        put(src / name / ".ocw-sync" / "synced.txt", 10, age=age)
        t = time.time() - age
        os.utime(src / name / ".ocw-sync", (t, t))
        return src / name

    def test_branch_checkout_goes_whole(self):
        d = self.branch_checkout("OCW-worktree-agent-old")
        res = self.delete(["branchco|OCW-worktree-agent-old"], dry=True)
        e = res["branchco|OCW-worktree-agent-old"]
        self.assertEqual(e["result"], "would")
        self.assertGreater(e["test_output"], 0)
        self.assertTrue(d.is_dir())
        res = self.delete(["branchco|OCW-worktree-agent-old"])
        self.assertEqual(res["branchco|OCW-worktree-agent-old"]["result"], "deleted")
        self.assertFalse(d.exists())
        self.assertEqual(self.delete(["branchco|OCW-worktree-agent-old"])["branchco|OCW-worktree-agent-old"]["result"], "gone")
        self.assertEqual([p.name for p in self.repo.parent.iterdir() if p.name.startswith("OCW-worktree-agent-old")], [])

    def test_branch_checkout_synced_within_the_hour_stays(self):
        d = self.branch_checkout("OCW-worktree-agent-new", age=600)
        res = self.delete(["branchco|OCW-worktree-agent-new"])
        self.assertEqual(res["branchco|OCW-worktree-agent-new"]["result"], "recent")
        self.assertTrue((d / "test-output" / "2026-12-18" / "shot.jpg").is_file())
        # the limit is a parameter (OCW_GC_BRANCH_RECENT_H)
        res = self.delete(["branchco|OCW-worktree-agent-new"], recent_s=60)
        self.assertEqual(res["branchco|OCW-worktree-agent-new"]["result"], "deleted")

    def test_branch_checkout_big_data_stays_in_place(self):
        from unittest import mock
        d = self.branch_checkout("OCW-fix-big", data=300 * 1024)
        with mock.patch.object(r, "DATA_KEEP_KB", 200):  # "1 GB" in the test: 200 KB
            res = self.delete(["branchco|OCW-fix-big"], dry=True)
            self.assertGreaterEqual(res["branchco|OCW-fix-big"]["data"], 300 * 1024)
            self.assertEqual(res["branchco|OCW-fix-big"]["result"], "would")
            self.assertTrue((d / "crates").is_dir())
            res = self.delete(["branchco|OCW-fix-big"])
        self.assertEqual(res["branchco|OCW-fix-big"]["result"], "deleted")
        self.assertEqual(sorted(p.name for p in d.iterdir()), ["data"])
        self.assertEqual((d / "data" / "pilot" / "w.pkg").stat().st_size, 300 * 1024)
        self.assertEqual([p.name for p in self.repo.parent.iterdir() if p.name.startswith("OCW-fix-big.ocw-gc.")], [])

    def test_branch_checkout_small_data_goes_with_it(self):
        from unittest import mock
        d = self.branch_checkout("OCW-fix-small", data=100)
        with mock.patch.object(r, "DATA_KEEP_KB", 200):
            res = self.delete(["branchco|OCW-fix-small"])
        self.assertEqual(res["branchco|OCW-fix-small"]["result"], "deleted")
        self.assertFalse(d.exists())

    def test_branch_checkout_refusals_in_the_snippet(self):
        # even when the op list is not checked (stdin written by hand) the machine refuses
        src = self.repo.parent
        self.branch_checkout("OCW-nightly")
        put(src / "OCW-ART" / "crates" / "lib.rs", 10, age=3 * H)
        stdin = "".join("branchco %s\n" % n for n in ("OCW", "OCW-HEAD", "OCW-merge", "OCW-nightly", "OCW-ART", "x/y", "../OCW-x"))
        res = r.parse_results(self.sh(r.posix_delete(str(self.repo), False, 3600), stdin))
        self.assertEqual({k: v["result"] for k, v in res.items()}, {
            "branchco|OCW": "refused", "branchco|OCW-HEAD": "refused", "branchco|OCW-merge": "refused",
            "branchco|OCW-nightly": "refused", "branchco|OCW-ART": "refused", "branchco|x/y": "refused",
            "branchco|../OCW-x": "refused"})
        for n in ("OCW", "OCW-HEAD", "OCW-merge", "OCW-nightly", "OCW-ART"):
            self.assertTrue((src / n).is_dir(), n)

    def flow(self, delete, fetch_ok=True, collect_ok=True, name="OCW-fix-flow"):
        """remote_gc.branch_cleanup against this scratch machine, with fake copy steps that log their order."""
        import types
        import remote_gc
        calls = []
        m = types.SimpleNamespace(name="fakebox", os="linux", repo_path=str(self.repo), roles=[])

        def ssh(mm, script, timeout, stdin=None):
            res = subprocess.run(["/bin/sh", "-c", script], input=stdin or "", capture_output=True, text=True,
                                 env=self.env, timeout=120)
            return res.stdout

        def fetch(mm, n, dest, main_repo):
            calls.append(("fetch", n, (self.repo.parent / n).is_dir()))
            if fetch_ok:
                (dest / "test-output").mkdir(parents=True)
            return fetch_ok, "" if fetch_ok else "exit 23"

        def collect(staged, main_repo):
            calls.append(("collect", len(staged), (self.repo.parent / name).is_dir()))
            return [(collect_ok, "collected")] + [(True, "art collector ran")]

        logged = []
        lines, freed, kept = remote_gc.branch_cleanup(
            [m], ssh, delete, name.replace("OCW-", ""), r.limits({}), logged.append, self.repo, (),
            fetch=fetch, collect=collect, stage_root=self.tmp)
        return calls, lines, freed, kept, logged

    def test_flow_dry_run_changes_nothing(self):
        d = self.branch_checkout("OCW-fix-flow")
        calls, lines, freed, kept, logged = self.flow(False)
        self.assertEqual((calls, logged), ([], []))
        self.assertTrue((d / "test-output").is_dir())
        self.assertTrue(any("would delete" in l and "OCW-fix-flow (whole checkout)" in l for l in lines), lines)
        self.assertTrue(any("would copy" in l for l in lines), lines)

    def test_flow_copies_then_collects_then_deletes(self):
        d = self.branch_checkout("OCW-fix-flow")
        calls, lines, freed, kept, logged = self.flow(True)
        # the checkout still existed when it was fetched and when the collectors ran
        self.assertEqual(calls, [("fetch", "OCW-fix-flow", True), ("collect", 1, True)])
        self.assertFalse(d.exists())
        self.assertGreater(freed, 0)
        self.assertEqual([x["action"] for x in logged], ["copy", "delete"])
        self.assertTrue(any(l.strip().startswith("deleted") for l in lines), lines)

    def test_flow_failed_copy_keeps_the_checkout(self):
        d = self.branch_checkout("OCW-fix-flow")
        calls, lines, freed, kept, logged = self.flow(True, fetch_ok=False)
        self.assertTrue((d / "test-output" / "2026-12-18" / "shot.jpg").is_file())
        self.assertEqual(freed, 0)
        self.assertTrue(any("NOT deleted" in l for l in lines), lines)
        self.assertNotIn("delete", [x["action"] for x in logged])

    def test_flow_failed_collector_keeps_the_checkout(self):
        d = self.branch_checkout("OCW-fix-flow")
        calls, lines, freed, kept, logged = self.flow(True, collect_ok=False)
        self.assertTrue((d / "test-output").is_dir())
        self.assertTrue(any("NOT deleted" in l for l in lines), lines)

    def test_flow_lists_a_big_data_dir_and_keeps_it(self):
        from unittest import mock
        d = self.branch_checkout("OCW-fix-flow", data=300 * 1024)
        with mock.patch.object(r, "DATA_KEEP_KB", 200):
            calls, lines, freed, kept, logged = self.flow(True)
        self.assertEqual(sorted(p.name for p in d.iterdir()), ["data"])
        self.assertEqual(len(kept), 1)
        self.assertTrue(kept[0][0].endswith("OCW-fix-flow/data on fakebox"), kept)
        self.assertGreaterEqual(kept[0][1], 300 * 1024)

    def test_flow_leaves_main_head_and_warm_checkouts(self):
        src = self.repo.parent
        self.branch_checkout("OCW-fix-flow")
        before = sorted(p.name for p in src.iterdir())
        self.flow(True)
        self.assertEqual(sorted(p.name for p in src.iterdir()), [n for n in before if n != "OCW-fix-flow"])

    def test_branch_checkout_busy_stays(self):
        d = self.branch_checkout("OCW-fix-busy")
        self.marker(os.getpid(), "OCW-fix-busy")
        res = self.delete(["branchco|OCW-fix-busy"])
        self.assertEqual(res["branchco|OCW-fix-busy"]["result"], "busy")
        self.assertTrue((d / "test-output").is_dir())

    def test_scratch_inventory_and_delete(self):
        inv = self.inventory()
        sc = {x["name"]: x for x in inv["scratch"]}
        self.assertEqual(sorted(sc), [f"appimage_extracted_ab{self.u}", f"ocw-lean-site-q{self.u}", f"tmp.Fresh2{self.u}", f"tmp.Odd333{self.u}", f"tmp.Old111{self.u}"])
        self.assertEqual(sorted(sc[f"tmp.Old111{self.u}"]["entries"]), ["config", "data"])
        self.assertIn("notes.txt", sc[f"tmp.Odd333{self.u}"]["entries"])
        self.assertIsNone(sc[f"ocw-lean-site-q{self.u}"]["entries"])
        self.assertFalse(any(x["in_use"] for x in sc.values()))
        plan = {i["name"]: i["delete"] for i in r.plan(inv, FACTS, LIM)["items"] if i["kind"] == "scratch"}
        self.assertEqual(plan, {f"appimage_extracted_ab{self.u}": True, f"ocw-lean-site-q{self.u}": True, f"tmp.Fresh2{self.u}": False,
                                f"tmp.Odd333{self.u}": False, f"tmp.Old111{self.u}": True})
        # the delete snippet re-checks: an odd tmp.* folder is kept even if asked for
        ops = [f"scratch|tmp.Old111{self.u}", f"scratch|tmp.Odd333{self.u}", f"scratch|appimage_extracted_ab{self.u}", f"scratch|ocw-lean-site-q{self.u}"]
        res = self.delete(ops)
        self.assertEqual({k: v["result"] for k, v in res.items()},
                         {f"scratch|tmp.Old111{self.u}": "deleted", f"scratch|tmp.Odd333{self.u}": "kept",
                          f"scratch|appimage_extracted_ab{self.u}": "deleted", f"scratch|ocw-lean-site-q{self.u}": "deleted"})
        tp = self.tmp / "tmp"
        for gone in (f"tmp.Old111{self.u}", f"appimage_extracted_ab{self.u}", f"ocw-lean-site-q{self.u}"):
            self.assertFalse((tp / gone).exists(), gone)
        for stays in (f"tmp.Odd333{self.u}", f"tmp.Fresh2{self.u}", "ocw-tasks", "systemd-private-x", "ocw-tasks-other"):
            self.assertTrue((tp / stays).exists(), stays)

    def test_scratch_in_use_is_busy(self):
        d = self.tmp / "tmp" / f"tmp.Old111{self.u}" / "config"
        proc = subprocess.Popen(["sleep", "30"], cwd=d)
        self.addCleanup(proc.kill)
        inv = self.inventory()
        self.assertTrue({x["name"]: x for x in inv["scratch"]}[f"tmp.Old111{self.u}"]["in_use"])
        res = self.delete([f"scratch|tmp.Old111{self.u}"])
        self.assertEqual(res[f"scratch|tmp.Old111{self.u}"]["result"], "busy")
        self.assertTrue((self.tmp / "tmp" / f"tmp.Old111{self.u}").exists())

    # ---- loose checkouts (made by remote.sh under another name)

    def loose_checkout(self, name="swipe-before-HEAD", age=30 * H, sync=True):
        d = self.repo.parent / name
        put(d / "crates" / "lib.rs", 2000)
        put(d / "target" / "debug" / "deps" / "b.rlib", 9000)
        put(d / "test-output" / "2026-12-22" / "shot.jpg", 4000)
        put(d / "data" / "pilot" / "w.pkg", 500)
        if sync:
            put(d / ".ocw-sync" / "synced.txt", 10)
            put(d / ".ocw-last-run", 0)
        self.age(d, age)
        return d

    def age(self, d, age):
        t = time.time() - age
        for dp, _dn, fn in os.walk(d):
            for f in fn + ["."]:
                os.utime(os.path.join(dp, f), (t, t))

    def raw_delete(self, stdin, repo=None):
        """The snippet with lines ops_stdin() did not check."""
        res = r.parse_results(self.sh(r.posix_delete(str(repo or self.repo)), stdin))
        return {k: v["result"] for k, v in res.items()}

    def test_loose_checkout_loses_its_target_and_nothing_else(self):
        d = self.loose_checkout()
        put(d / "target.ocw-gc.12" / "x", 3000)
        self.age(d, 30 * H)
        before = sorted(p.name for p in self.repo.parent.iterdir())
        inv = self.inventory()
        c = {x["name"]: x for x in inv["checkouts"]}["swipe-before-HEAD"]
        self.assertEqual((c["cls"], c["busy"], c["open"]), ("loose", False, False))
        self.assertGreater(c["target_bytes"], 0)
        self.assertGreater(c["out_bytes"], 0)
        items = {i["path"]: i for i in r.plan(inv, FACTS, LIM)["items"] if i["cls"] == "loose"}
        self.assertEqual({p: (i["op"], i["delete"]) for p, i in items.items()}, {
            "swipe-before-HEAD/target": ("loose|swipe-before-HEAD", True),
            "swipe-before-HEAD/target.ocw-gc.12": ("loose|swipe-before-HEAD/target.ocw-gc.12", True)})
        ops = [i["op"] for i in items.values()]
        self.assertEqual({v["result"] for v in self.delete(ops, dry=True).values()}, {"would"})
        self.assertTrue((d / "target").is_dir())
        self.assertEqual({k: v["result"] for k, v in self.delete(ops).items()}, {op: "deleted" for op in ops})
        self.assertEqual(sorted(p.name for p in d.iterdir()), [".ocw-last-run", ".ocw-sync", "crates", "data", "test-output"])
        for f in ("test-output/2026-12-22/shot.jpg", "data/pilot/w.pkg", "crates/lib.rs"):
            self.assertTrue((d / f).is_file(), f)
        self.assertEqual(sorted(p.name for p in self.repo.parent.iterdir()), before)
        self.age(d, 30 * H)
        self.assertEqual(self.delete(["loose|swipe-before-HEAD"])["loose|swipe-before-HEAD"]["result"], "gone")

    def test_loose_lookalikes_are_neither_listed_nor_deleted(self):
        src = self.repo.parent
        self.loose_checkout("plain-HEAD", sync=False)                # no .ocw-sync/: not remote.sh's
        put(self.loose_checkout("clone-HEAD") / ".git" / "HEAD", 5)  # a clone
        put(self.loose_checkout("wt-HEAD") / ".git", 5)              # a git worktree: .git is a file
        put(self.loose_checkout("file-HEAD", sync=False) / ".ocw-sync", 5)  # a file, not the directory
        self.loose_checkout("ocw-server")                            # another tree: its own inventory
        self.loose_checkout("ocw-server-HEAD")
        real = self.loose_checkout("real-HEAD")
        (src / "link-HEAD").symlink_to(real)
        elsewhere = self.loose_checkout("moved-HEAD")
        shutil.move(str(elsewhere / "target"), str(self.tmp / "target-elsewhere"))
        (elsewhere / "target").symlink_to(self.tmp / "target-elsewhere")
        for n in ("clone-HEAD", "wt-HEAD", "file-HEAD", "real-HEAD"):
            self.age(src / n, 30 * H)
        self.assertEqual([c["name"] for c in self.inventory()["checkouts"] if c["cls"] == "loose"], ["real-HEAD"])
        bad = ["plain-HEAD", "clone-HEAD", "wt-HEAD", "file-HEAD", "ocw-server", "ocw-server-HEAD", "link-HEAD",
               "moved-HEAD", "not-ours", "OCW", "OCW-HEAD", "OCW-merge-hud", "OCW-ART"]
        got = self.raw_delete("".join("loose %s\n" % n for n in bad))
        self.assertEqual(got, {"loose|" + n: "refused" for n in bad})
        for n in bad:
            self.assertTrue((src / n / "target").is_dir(), n)
        self.assertTrue((self.tmp / "target-elsewhere" / "debug" / "deps" / "b.rlib").is_file())
        self.assertTrue((real / "target" / "debug" / "deps" / "b.rlib").is_file())

    def test_loose_the_machine_refuses_other_paths(self):
        d = self.loose_checkout()
        put(d / "crates" / "target.ocw-gc.1" / "x", 10)
        self.age(d, 30 * H)
        lines = ["../src/swipe-before-HEAD", "/etc", "swipe-before-HEAD/..", "swipe-before-HEAD/crates",
                 "swipe-before-HEAD/target", "swipe-before-HEAD/test-output", "swipe-before-HEAD/crates/target.ocw-gc.1",
                 ".", "..", ".hidden", "-rf", "swipe*", "s?ipe-before-HEAD", "SWIPE-before-HEAD/target.ocw-gc.9"]
        out = self.sh(r.posix_delete(str(self.repo)), "".join("loose %s\n" % x for x in lines))
        # (on a file system that ignores case the last one must not be taken for the folder either)
        res = [x.split()[0] for x in out.splitlines() if x.startswith("@@") and x != "@@end"]
        self.assertEqual(len(res), len(lines))
        self.assertLessEqual(set(res), {"@@refused", "@@gone"})
        # no other kind takes a loose checkout: never the whole folder
        for k in ("target", "checkout", "branchco", "stray"):
            self.assertEqual(self.raw_delete("%s swipe-before-HEAD\n" % k), {k + "|swipe-before-HEAD": "refused"})
        # next to another tree there are none
        put(self.repo.parent / "ocw-server" / "target" / "x", 10)
        self.assertEqual(self.raw_delete("loose swipe-before-HEAD\n", self.repo.parent / "ocw-server"),
                         {"loose|swipe-before-HEAD": "refused"})
        self.assertNotIn("swipe", self.sh(r.posix_inventory(str(self.repo.parent / "ocw-server"))))
        self.assertTrue((d / "target" / "debug" / "deps" / "b.rlib").is_file())
        self.assertTrue((d / "crates" / "target.ocw-gc.1" / "x").is_file())

    def test_loose_busy_stays(self):
        d = self.loose_checkout()
        self.marker(os.getpid(), "swipe-before-HEAD")
        inv = self.inventory()
        i = next(i for i in r.plan(inv, FACTS, LIM)["items"] if i["cls"] == "loose")
        self.assertEqual((i["delete"], i["reason"]), (False, "in use (running or waiting task)"))
        self.assertEqual(self.delete(["loose|swipe-before-HEAD"])["loose|swipe-before-HEAD"]["result"], "busy")
        self.assertTrue((d / "target").is_dir())

    def test_loose_with_a_process_in_it_stays(self):
        # started by hand (remote.sh ssh): no task marker names the folder
        d = self.loose_checkout()
        proc = subprocess.Popen(["sleep", "60"], cwd=d / "target" / "debug")
        self.addCleanup(proc.wait)
        self.addCleanup(proc.kill)
        i = next(i for i in r.plan(self.inventory(), FACTS, LIM)["items"] if i["cls"] == "loose")
        self.assertEqual((i["delete"], i["reason"]), (False, "in use (a process runs in it)"))
        self.assertEqual(self.delete(["loose|swipe-before-HEAD"])["loose|swipe-before-HEAD"]["result"], "busy")
        self.assertTrue((d / "target").is_dir())

    def test_loose_synced_since_the_inventory_stays(self):
        d = self.loose_checkout()
        put(d / ".ocw-sync" / "synced.txt", 12)
        self.assertEqual(self.delete(["loose|swipe-before-HEAD"])["loose|swipe-before-HEAD"]["result"], "recent")
        self.assertTrue((d / "target").is_dir())

    def test_loose_is_checked_again_right_before_the_deletion(self):
        # `du` of a big target/ takes minutes; a task that starts meanwhile keeps it
        d = self.loose_checkout()
        bindir = self.tmp / "bin"
        bindir.mkdir()
        marker = self.tmp / "tasks" / ("%d-1.json" % os.getpid())
        marker.parent.mkdir()
        (bindir / "du").write_text("#!/bin/sh\necho '{\"checkout\":\"swipe-before-HEAD\"}' >'%s'\nexec %s \"$@\"\n" % (
            marker, shutil.which("du")))
        (bindir / "du").chmod(0o755)
        self.env["PATH"] = str(bindir) + os.pathsep + self.env["PATH"]
        self.assertEqual(self.delete(["loose|swipe-before-HEAD"])["loose|swipe-before-HEAD"]["result"], "busy")
        self.assertTrue((d / "target" / "debug" / "deps" / "b.rlib").is_file())

    def test_tmpfs_section_parses(self):
        inv = r.parse_posix_inventory("@@now 5\n@@tmpfs\nm 16000000 9000000 tmpfs\n@@end\n", "OCW")
        self.assertEqual((inv["tmpfs"]["pct"], inv["tmpfs"]["ram"]), (56.2, True))
        inv = r.parse_posix_inventory("@@now 5\n@@tmpfs\nm 100 10 ext2/ext3\n@@end\n", "OCW")
        self.assertFalse(inv["tmpfs"]["ram"])

    def test_dry_run_deletes_nothing(self):
        res = self.delete(["target|OCW-merge-hud", f"temp|ocw-chromium-abc{self.u}"], dry=True)
        self.assertEqual({k: v["result"] for k, v in res.items()},
                         {"target|OCW-merge-hud": "would", f"temp|ocw-chromium-abc{self.u}": "would"})
        self.assertGreater(res["target|OCW-merge-hud"]["bytes"], 0)
        self.assertTrue((self.repo.parent / "OCW-merge-hud" / "target").is_dir())

    def test_rename_fails_deletes_in_place(self):
        # a `mv` that always fails (a full disk): the target/ is still deleted
        bindir = self.tmp / "bin"
        bindir.mkdir()
        (bindir / "mv").write_text("#!/bin/sh\nexit 1\n")
        (bindir / "mv").chmod(0o755)
        self.env["PATH"] = str(bindir) + os.pathsep + self.env["PATH"]
        res = self.delete(["target|OCW-merge-hud"])
        self.assertEqual(res["target|OCW-merge-hud"]["result"], "deleted")
        self.assertFalse((self.repo.parent / "OCW-merge-hud" / "target").exists())
        self.assertTrue((self.repo.parent / "OCW-merge-hud" / "crates" / "lib.rs").is_file())

    def test_deletes_what_it_is_told_and_nothing_else(self):
        src = self.repo.parent
        res = self.delete(["target|OCW-merge-hud", "stray|OCW/target.ocw-gc.77", "stray|OCW-merge-x.ocw-gc.5",
                           "checkout|OCW-worktree-agent-a1", "checkout|OCW-fix-saddle", f"temp|ocw-chromium-abc{self.u}",
                           "relout|ocw-release-0.2.1", "relout|ocw-release-0.2.3", "target|OCW-merge-none"])
        self.assertEqual({k: v["result"] for k, v in res.items()}, {
            "target|OCW-merge-hud": "deleted", "stray|OCW/target.ocw-gc.77": "deleted",
            "stray|OCW-merge-x.ocw-gc.5": "deleted", "checkout|OCW-worktree-agent-a1": "deleted",
            "checkout|OCW-fix-saddle": "kept",       # files under test-output/: checked on the machine again
            f"temp|ocw-chromium-abc{self.u}": "deleted", "relout|ocw-release-0.2.1": "deleted",
            "relout|ocw-release-0.2.3": "kept",      # world packages
            "target|OCW-merge-none": "gone"})
        left = sorted(p.name for p in src.iterdir())
        self.assertEqual(left, ["OCW", "OCW-ART", "OCW-HEAD", "OCW-fix-saddle", "OCW-merge", "OCW-merge-hud", "not-ours"])
        self.assertEqual(sorted(p.name for p in (src / "OCW-merge-hud").iterdir()), [".ocw-sync", "crates"])
        self.assertEqual(sorted(p.name for p in self.repo.iterdir()), ["data", "target"])
        self.assertTrue((src / "OCW-fix-saddle" / "test-output" / "shot.jpg").is_file())
        self.assertEqual(sorted(p.name for p in (self.tmp / "tmp").iterdir()),
                         [f"appimage_extracted_ab{self.u}", f"ocw-lean-site-q{self.u}", "ocw-tasks", "ocw-tasks-other", "systemd-private-x",
                          f"tmp.Fresh2{self.u}", f"tmp.Odd333{self.u}", f"tmp.Old111{self.u}"])  # scratch folders are not in these ops
        self.assertEqual(sorted(p.name for p in (self.tmp / "home").iterdir()),
                         ["ocw-release-0.2.3", "ocw-release-0.2.7-worlds"])

    def test_the_machine_refuses_what_must_never_go(self):
        # Lines no caller sends (ops_stdin checks them): the snippet refuses them by itself.
        out = self.sh(r.posix_delete(str(self.repo)),
                      "target OCW\ncheckout OCW\nbranchco OCW-HEAD\ncheckout OCW-HEAD\ntarget not-ours\n"
                      "checkout ../src/OCW-merge-hud\nstray OCW-merge-hud/crates\ntemp ocw-tasks-other\n"
                      "relout ocw-release-0.2.7-worlds/..\nrm OCW-merge-hud\ntarget OCW-merge-hud/../OCW\n"
                      "target OCW-ART\ncheckout OCW-ART\ncheckout OCW-merge\ncheckout OCW-trace\n")
        res = [l.split()[0] for l in out.splitlines() if l.startswith("@@") and l != "@@end"]
        self.assertEqual(res, ["@@refused"] * 15)
        self.assertTrue((self.repo.parent / "OCW-merge" / "target" / "x").is_file())
        self.assertTrue((self.repo.parent / "OCW-ART" / "target" / "x").is_file())
        self.assertTrue((self.repo / "target" / "debug" / "deps" / "a.rlib").is_file())
        self.assertTrue((self.repo.parent / "OCW-HEAD" / "target" / "x").is_file())
        self.assertTrue((self.repo.parent / "not-ours" / "target" / "x").is_file())

    def test_the_size_cap_deletes_only_the_target_of_the_head_checkout(self):
        src = self.repo.parent
        rest = sorted(p.name for p in (src / "OCW-HEAD").iterdir() if p.name != "target")
        self.assertTrue((src / "OCW-HEAD" / "target" / "x").is_file())
        self.sh(r.posix_delete(str(self.repo)), "target OCW-HEAD\n")
        self.assertFalse((src / "OCW-HEAD" / "target").exists())
        self.assertEqual(sorted(p.name for p in (src / "OCW-HEAD").iterdir()), rest)

    def test_plan_from_a_real_inventory(self):
        facts = r.make_facts(["main", "merge/hud"], merged=["main", "merge/hud"], own=["merge/hud"])
        inv = self.inventory()
        inv["now"] += 2 * D  # two days later
        todo = sorted(i["op"] for i in r.plan(inv, facts, LIM)["items"] if i["delete"])
        self.assertEqual(todo, [f"scratch|appimage_extracted_ab{self.u}", f"scratch|ocw-lean-site-q{self.u}", f"scratch|tmp.Fresh2{self.u}",
                                f"scratch|tmp.Old111{self.u}", "stray|OCW-merge-x.ocw-gc.5", "stray|OCW/target.ocw-gc.77",
                                "target|OCW-merge-hud", f"temp|ocw-chromium-abc{self.u}"])  # tmp.Odd333 has notes.txt: kept


class ParserTest(unittest.TestCase):
    def test_posix_lines(self):
        text = ("@@now 1800000000\n@@disks\n/dev/sda2 1000 600 300 67% /home\n/dev/sda2 1000 600 300 67% /home\n"
                "@@checkouts\nc 0 2048 0 0 1700000000 1700000001 1 OCW\n"
                "c 5000 1024 100 1700000100 1700000050 1700000000 0 OCW-worktree-agent-x\n"
                "s 500 1700000000 OCW-worktree-agent-x/target.ocw-gc.4\n"
                "c 9 -1 0 0 0 1700000000 0 OCW-bisect-1\nc 9 9 9 9 9 9 0 junk-dir\nc 9 9 9 9 9 9 0 OCW-bad name\nnoise\n"
                "@@temp\nt 10 5 0 ocw-chromium-a\nt 10 5 0 ocw-chromium-a\nt 1 1 1 ocw-other\n"
                "@@relout\nr 7 6 1 ocw-release-0.2.3\nr 7 6 0 ocw-release-0.2.7-stage\n"
                "@@busy\nOCW-worktree-agent-x\n@@end\n")
        inv = r.parse_posix_inventory(text, "OCW")
        self.assertEqual(inv["now"], 1800000000)
        self.assertEqual(len(inv["disks"]), 1)  # same file system once
        self.assertEqual(inv["disk"]["used"], 600 * 1024)
        self.assertEqual([(c["name"], c["cls"], c["busy"]) for c in inv["checkouts"]],
                         [("OCW", "main", False), ("OCW-worktree-agent-x", "agent", True), ("OCW-bisect-1", "other", False)])
        x = inv["checkouts"][1]
        self.assertEqual((x["target_bytes"], x["out_bytes"], x["other_bytes"], x["sync"], x["used"]),
                         (1024 * 1024, 100 * 1024, (5000 - 1024 - 100 - 500) * 1024, 1700000100, 1700000050))
        self.assertEqual(x["strays"], [{"name": "target.ocw-gc.4", "bytes": 500 * 1024, "mtime": 1700000000}])
        self.assertIsNone(inv["checkouts"][2]["target_bytes"])
        self.assertEqual([t["name"] for t in inv["temp"]], ["ocw-chromium-a"])
        self.assertEqual([(x["name"], x["worlds"]) for x in inv["relout"]], [("ocw-release-0.2.3", True)])

    def test_windows_json(self):
        text = "#< CLIXML\n" + json.dumps({
            "now": 1800000000,
            "disks": [{"name": "C:", "total": 100, "used": 95, "free": 5}, {"name": "B:", "total": 1000, "used": 500, "free": 500}],
            "checkouts": [
                {"name": "OCW-worktree-agent-y", "target": 4096, "out": 0, "other": 10, "sync": 1700000000, "used": 5,
                 "mtime": 3, "strays": {"name": "target.ocw-gc.25528", "bytes": 7, "mtime": 9}},
                {"name": "OCW-release-0.2.1", "target": -1, "out": 0, "other": 10, "sync": 0, "used": 0, "mtime": 3, "strays": []},
                {"name": "OCW-merge-z.ocw-gc.9", "target": -1, "out": 0, "other": 10, "sync": 0, "used": 0, "mtime": 3}],
            "temp": {"name": "ocw-chromium-q", "bytes": 5, "mtime": 4, "in_use": 0},
            "relout": [], "busy": "OCW-worktree-agent-y"})
        inv = r.parse_windows_inventory(text, "OCW")
        self.assertEqual(inv["disk"]["name"], "B:")
        self.assertEqual([(c["name"], c["cls"], c["busy"], c["target_bytes"]) for c in inv["checkouts"]],
                         [("OCW-worktree-agent-y", "agent", True, 4096), ("OCW-release-0.2.1", "release", False, None)])
        self.assertEqual(inv["checkouts"][0]["strays"][0]["name"], "target.ocw-gc.25528")
        self.assertEqual([s["name"] for s in inv["strays"]], ["OCW-merge-z.ocw-gc.9"])
        self.assertEqual(inv["temp"][0]["name"], "ocw-chromium-q")

    def test_results(self):
        res = r.parse_results("@@deleted target OCW-a 1024\r\n@@busy checkout OCW-b\nnoise\n@@gone target OCW-c\n"
                              "@@failed stray OCW-d/target.ocw-gc.1\n@@would temp ocw-chromium-x 2\n@@kept relout ocw-release-0.2.3\n@@end\n")
        self.assertEqual(res, {
            "target|OCW-a": {"result": "deleted", "bytes": 1024 * 1024}, "checkout|OCW-b": {"result": "busy", "bytes": None},
            "target|OCW-c": {"result": "gone", "bytes": None},
            "stray|OCW-d/target.ocw-gc.1": {"result": "failed", "bytes": None},
            "temp|ocw-chromium-x": {"result": "would", "bytes": 2048},
            "relout|ocw-release-0.2.3": {"result": "kept", "bytes": None}})


@unittest.skipUnless(shutil.which("git"), "needs git")
class IntegrationTest(unittest.TestCase):
    """Work that lands on `realism` (only on origin, as here: no local branch)."""

    def setUp(self):
        tmp = Path(tempfile.mkdtemp(prefix="ocw-gc-git-"))
        self.addCleanup(shutil.rmtree, tmp, True)
        self.repo = tmp / "repo"
        self.repo.mkdir()
        self.git("init", "-q", "-b", "main")
        (self.repo / "Cargo.toml").write_text('version = "0.2.0"\n')
        self.git("add", "Cargo.toml")
        self.git("commit", "-q", "-m", "one")
        self.git("init", "-q", "--bare", str(tmp / "origin.git"))
        self.git("remote", "add", "origin", str(tmp / "origin.git"))
        self.git("push", "-q", "origin", "main", "main:realism", "main:other-line")
        # a topic landed with a merge commit
        self.work("topic")
        self.land("land", "topic")
        # a branch made at what is realism's tip now, without commits
        self.git("branch", "idle-old", "origin/realism")
        # a landing branch that realism was fast-forwarded to
        self.work("more")
        self.land("land-two", "more")
        # realism moves on by a branch that merged it in: idle-old's tip leaves the first-parent line
        self.work("third")
        self.git("checkout", "-q", "third")
        self.git("merge", "-q", "--no-ff", "-m", "realism into third", "origin/realism")
        self.git("push", "-q", "origin", "third:realism")
        self.git("branch", "idle-new", "origin/realism")
        self.work("still-open")
        self.work("elsewhere")
        self.git("push", "-q", "origin", "elsewhere:other-line")
        self.git("checkout", "-q", "main")

    def git(self, *a):
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.org", "-c", "commit.gpgsign=false"]
                       + list(a), cwd=self.repo, check=True, capture_output=True)

    def work(self, branch):
        self.git("checkout", "-q", "--no-track", "-b", branch, "origin/realism")
        self.git("commit", "-q", "--allow-empty", "-m", branch)

    def land(self, landing, topic):
        self.git("checkout", "-q", "--no-track", "-b", landing, "origin/realism")
        self.git("merge", "-q", "--no-ff", "-m", "merge " + topic, topic)
        self.git("push", "-q", "origin", landing + ":realism")

    def test_merged_into_realism(self):
        f = r.git_facts(self.repo, integration=("main", "realism"))
        state = {s: r.branch_state(s, f) for s in ("topic", "land", "more", "land-two", "third", "idle-old",
                                                     "idle-new", "still-open", "elsewhere", "realism", "main")}
        self.assertEqual(state, {
            "topic": "merged-own", "land": "merged-own", "more": "merged-own", "land-two": "merged-own",
            "third": "merged-own", "idle-old": "merged-fresh", "idle-new": "merged-fresh", "still-open": "open",
            "elsewhere": "open",  # only on origin/other-line, which is no integration branch
            "realism": "integration", "main": "integration"})
        d = r.decide(co("topic", idle=2 * H), f, LIM, NOW)
        self.assertEqual((d["action"], d["reason"]), ("target", "merged into realism"))
        d = r.decide(co("topic", idle=60), f, LIM, NOW)
        self.assertEqual((d["action"], d["reason"]), ("keep", "merged into realism, but synced 1m ago"))
        self.assertEqual(r.decide(co("idle-old", idle=2 * D), f, LIM, NOW)["action"], "keep")
        for suffix in ("realism", "main"):
            self.assertEqual(r.decide(co(suffix, idle=60 * D), f, LIM, NOW)["action"], "keep")

    def test_the_list_is_configurable(self):
        f = r.git_facts(self.repo, integration=("other-line",))  # main always counts
        self.assertEqual(r.branch_state("elsewhere", f), "merged-own")
        self.assertEqual(r.merged_into("elsewhere", f), "other-line")
        self.assertEqual(r.branch_state("still-open", f), "open")
        self.assertEqual(r.integration_branches({}), ("main", "realism"))
        self.assertEqual(r.integration_branches({"OCW_GC_INTEGRATION_BRANCHES": "a, b main"}), ("main", "a", "b"))
        self.assertIn("OCW_GC_INTEGRATION_BRANCHES", r.limits_help())
        # a name origin does not have is skipped
        self.assertEqual(r.branch_state("topic", r.git_facts(self.repo, integration=("nothing",))), "open")

    def test_cleanup_on_merge_refuses_an_integration_branch(self):
        for name in ("main", "realism"):
            with self.assertRaises(ValueError):
                r.branch_item("OCW", name)


class GitFactsTest(unittest.TestCase):
    def test_scratch_repository(self):
        tmp = Path(tempfile.mkdtemp(prefix="ocw-gc-git-"))
        self.addCleanup(shutil.rmtree, tmp, True)
        repo = tmp / "repo"

        def git(*a, cwd=repo):
            subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.org", "-c", "commit.gpgsign=false",
                            "-c", "tag.gpgsign=false"] + list(a), cwd=cwd, check=True, capture_output=True)
        repo.mkdir()
        git("init", "-q", "-b", "main")
        (repo / "Cargo.toml").write_text('[workspace.package]\nversion = "0.2.10"\n')
        git("add", "Cargo.toml")
        git("commit", "-q", "-m", "one")
        git("tag", "v0.2.9")
        git("branch", "worktree-agent-done")
        git("branch", "merge/hud")
        git("checkout", "-q", "worktree-agent-done")
        git("commit", "-q", "--allow-empty", "-m", "work")
        git("checkout", "-q", "merge/hud")
        git("merge", "-q", "--no-ff", "-m", "merge the agent", "worktree-agent-done")
        git("checkout", "-q", "main")
        git("merge", "-q", "--ff-only", "merge/hud")
        git("branch", "worktree-agent-new")
        git("worktree", "add", "-q", str(tmp / "live"), "worktree-agent-new")
        git("checkout", "-q", "-b", "worktree-agent-open")
        git("commit", "-q", "--allow-empty", "-m", "two")
        git("checkout", "-q", "main")
        f = r.git_facts(repo)
        state = lambda s: r.branch_state(s, f)  # noqa: E731
        self.assertEqual(state("worktree-agent-done"), "merged-own")   # merged with a merge commit
        self.assertEqual(state("worktree-agent-new"), "merged-fresh")  # a new agent's branch looks merged
        self.assertEqual(state("merge-hud"), "merged-own")             # it made the commit main was fast-forwarded to
        self.assertEqual(state("worktree-agent-open"), "open")
        self.assertEqual(state("worktree-agent-gone"), "gone")
        self.assertEqual(f["worktrees"], {"main", "worktree-agent-new"})
        self.assertEqual(f["release"], (0, 2, 10))  # Cargo.toml's 0.2.10 is newer than the tag v0.2.9
        # the rules on these facts (like the old remote-gc.sh verdict, and more)
        lim = r.limits({})
        d = lambda s, idle: r.decide(co(s, idle=idle), f, lim, NOW)["action"]  # noqa: E731
        self.assertEqual(d("worktree-agent-done", 2 * D), "target")
        self.assertEqual(d("worktree-agent-new", 2 * D), "keep")
        self.assertEqual(d("worktree-agent-open", 2 * D), "keep")
        self.assertEqual(d("worktree-agent-gone", 60), "target")
        self.assertEqual(d("merge-hud", 2 * D), "target")
        self.assertEqual(d("bisect-123", 2 * D), "keep")

    def test_no_facts_no_decisions(self):
        # A failing git (no repository there) must not make every branch look gone.
        tmp = Path(tempfile.mkdtemp(prefix="ocw-gc-git-"))
        self.addCleanup(shutil.rmtree, tmp, True)
        with self.assertRaises(RuntimeError):
            r.git_facts(tmp / "nowhere")


if __name__ == "__main__":
    unittest.main()
