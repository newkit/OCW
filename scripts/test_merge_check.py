#!/usr/bin/env python3
"""Unit tests of scripts/merge_check.py (spec 11.2 *Faster merges*): the
test halves cover the workspace, the machine plan, the step script, tree
hashes and the skip rule against a scratch repository. No machine, no
network. Run: python3 scripts/test_merge_check.py (make test-merge-check)."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import merge_check as mc  # noqa: E402


ROOT_DIR = Path(__file__).resolve().parent.parent


class PartitionTest(unittest.TestCase):
    def test_the_halves_cover_every_workspace_crate_once(self):
        members = mc.workspace_members()
        self.assertGreater(len(members), 20)
        a, b, new = mc.halves(members)
        self.assertEqual(new, [], "add the new crate(s) to TESTS_A or TESTS_B in scripts/merge_check.py")
        self.assertEqual(set(a) | set(b), set(members))
        self.assertEqual(set(a) & set(b), set())
        self.assertEqual(set(mc.TESTS_A) | set(mc.TESTS_B), set(members), "no stale names in the lists")

    def test_a_new_crate_is_still_tested(self):
        members = dict(mc.workspace_members(), **{"ocw-new": {"dir": "crates/ocw-new", "lib": True}})
        a, b, new = mc.halves(members)
        self.assertEqual(new, ["ocw-new"])
        self.assertIn("ocw-new", b)

    def test_every_part_of_make_check(self):
        p = mc.parts(mc.workspace_members())
        self.assertEqual(sorted(p), ["lint", "tests-a", "tests-b", "voice", "wasm"])
        steps = {s: c for ps in p.values() for s, c in ps}
        self.assertIn("cargo fmt --all -- --check", steps["fmt"])
        self.assertIn("-D warnings", steps["clippy"])
        self.assertIn("--features ocw-desktop/voice", steps["clippy-voice"])
        self.assertIn("spec_questions.py lint", steps["spec-lint"])
        # one shared detection (scripts/find-clang.sh), no clang++-21 by name; Windows has its own form
        self.assertIn("scripts/find-clang.sh", steps["clippy-voice"])
        self.assertNotIn("clang++-21", steps["clippy-voice"])
        self.assertIn("exit 1", steps["clippy-voice"])
        self.assertIn("LIBCLANG_PATH", mc.VOICE_CLIPPY_WIN)
        self.assertIn("--features ocw-desktop/voice", mc.VOICE_CLIPPY_WIN)
        self.assertEqual(steps["test-wasm"], "make test-wasm")
        self.assertEqual(steps["test-web-build"], "make test-web-build")
        self.assertIn("test-world-patches.sh", steps["world-patches"])
        self.assertIn("--features webxr --lib webxr", steps["webxr"])
        # The Makefile's test-unit has exactly these extra lines.
        mk = (mc.ROOT / "Makefile").read_text()
        body = mk.split("\ntest-unit:", 1)[1].split("\n\n", 1)[0]
        self.assertIn("cargo test -p ocw-web --features webxr --lib webxr", body.replace("$(CARGO)", "cargo"))
        self.assertIn("scripts/test-world-patches.sh", body)

    def test_tests_use_nextest_with_doctests_and_fall_back(self):
        members = {"x": {"lib": True}, "y": {"lib": False}}
        (name, cmd), = mc.tests_steps(["x", "y"], members, [])
        self.assertIn("cargo nextest run --no-fail-fast -p x -p y", cmd)
        self.assertIn("cargo test --doc --no-fail-fast -p x ||", cmd)  # only crates with a lib have doctests
        self.assertIn("else", cmd)
        self.assertIn("cargo test --no-fail-fast -p x -p y", cmd)


class PlanTest(unittest.TestCase):
    def test_plans(self):
        # both halves on the first (least busy) Linux machine
        self.assertEqual(mc.plan(True, ["leela", "marge"]), {"macos": ["lint", "wasm"], "leela": ["tests-a", "tests-b", "voice"]})  # dynamic mode moves it to marge
        self.assertEqual(mc.plan(True, ["marge"]), {"macos": ["lint", "wasm"], "marge": ["tests-a", "tests-b", "voice"]})
        # Mac busy: lint and wasm on the other Linux machine
        self.assertEqual(mc.plan(False, ["marge", "leela"]), {"marge": ["tests-a", "tests-b", "voice"], "leela": ["lint", "wasm"]})
        # leela least busy: the voice clippy still goes to marge, which has clang-21
        self.assertEqual(mc.plan(False, ["leela", "marge"]), {"leela": ["tests-a", "tests-b"], "marge": ["lint", "wasm", "voice"]})
        # one Linux machine only: everything there, tests first
        self.assertEqual(mc.plan(False, ["marge"]), {"marge": ["tests-a", "tests-b", "lint", "wasm", "voice"]})
        # the Mac never takes the voice clippy (its C++ headers are missing) while marge or another Linux machine is there
        # no voice toolchain host: the first machine, where it fails clearly
        self.assertEqual(mc.plan(True, []), {"macos": ["lint", "wasm", "tests-a", "tests-b", "voice"]})
        self.assertIn("voice", mc.plan(False, ["leela"])["leela"])
        self.assertIn("exit 1", mc.VOICE_CLIPPY)
        with self.assertRaises(RuntimeError):
            mc.plan(False, [])
        for p in (mc.plan(True, ["a", "b"]), mc.plan(True, ["a"]), mc.plan(False, ["a", "b"]), mc.plan(False, ["a"]),
                  mc.plan(True, [])):
            self.assertEqual(sorted(x for ps in p.values() for x in ps), ["lint", "tests-a", "tests-b", "voice", "wasm"])

    def test_available_machines(self):
        st = {"marge": {"online": True, "enabled": True, "queue": {"used": 2, "waiting": 1}},
              "leela": {"online": True, "enabled": True, "queue": {"used": 0, "waiting": 0}},
              "macos": {"online": True, "enabled": True, "queue": {"used": 0, "waiting": 0}}}
        yes = lambda n: True  # noqa: E731
        self.assertEqual(mc.available(st, yes), (True, ["leela", "marge"]))
        st["macos"]["queue"]["used"] = 1  # its slot is taken: not the Mac
        st["leela"]["enabled"] = False     # battery guard
        self.assertEqual(mc.available(st, yes), (False, ["marge"]))
        st["leela"]["enabled"] = True
        self.assertEqual(mc.available(st, lambda n: n != "leela"), (False, ["marge"]))
        st["marge"]["queue"] = {"used": 0, "waiting": 0, "merge": ["merge"]}  # a merge check counts
        st["leela"]["queue"] = {"used": 0, "waiting": 0}
        self.assertEqual(mc.available(st, yes)[1], ["leela", "marge"])


class ThirdLinuxMachineTest(unittest.TestCase):
    """ocw-ibg-build, the big builder with a slow link to deb, as a third Linux machine."""

    def test_it_is_a_linux_candidate_and_last_in_the_fixed_order(self):
        self.assertEqual(mc.LINUX, ("marge", "leela", "ct5000", "ocw-ibg-build", "paris"))
        self.assertEqual(mc.platform("ocw-ibg-build"), "linux")
        st = {n: {"online": True, "enabled": True, "queue": {"used": 1, "waiting": 0}} for n in mc.LINUX}
        yes = lambda n: True  # noqa: E731
        self.assertEqual(mc.available(st, yes)[1], ["marge", "leela", "ct5000", "ocw-ibg-build", "paris"])  # ties: the fixed order
        st["marge"]["queue"]["used"] = 3
        self.assertEqual(mc.available(st, yes)[1], ["leela", "ct5000", "ocw-ibg-build", "paris", "marge"])  # least busy first

    def test_nightly_prefers_the_heavy_machine_on_equal_load(self):
        st = {n: {"online": True, "enabled": True, "queue": {"used": 0, "waiting": 0}} for n in mc.LINUX}
        yes = lambda n: True  # noqa: E731
        _, lin = mc.available(st, yes, heavy=("ocw-ibg-build",))
        self.assertEqual(lin[0], "ocw-ibg-build")
        st["ocw-ibg-build"]["queue"]["used"] = 2  # busier: fewer jobs win
        _, lin = mc.available(st, yes, heavy=("ocw-ibg-build",))
        self.assertEqual(lin[0], "marge")
        self.assertEqual(list(mc.nightly_plan(False, lin)), ["marge"])

    def test_heavy_comes_from_the_config_flag_not_the_name(self):
        flags = {("ocw-ibg-build", "heavy"): True}
        self.assertEqual(mc.heavy_machines(mc.LINUX, lambda n, k: flags.get((n, k), False)), ("ocw-ibg-build",))
        self.assertEqual(mc.heavy_machines(mc.LINUX, lambda n, k: False), ())

    def test_plans_with_three_linux_machines_use_two(self):
        # the test halves on the first, lint + wasm on the second; the third stays free
        p = mc.plan(False, ["ocw-ibg-build", "marge", "leela"])
        self.assertEqual(p, {"ocw-ibg-build": ["tests-a", "tests-b"], "marge": ["lint", "wasm", "voice"]})
        p = mc.plan(True, ["ocw-ibg-build", "marge", "leela"])
        self.assertEqual(sorted(x for ps in p.values() for x in ps), ["lint", "tests-a", "tests-b", "voice", "wasm"])

    def test_ct5000_comes_before_ocw_ibg_build_for_heavy_runs(self):
        self.assertEqual(mc.platform("ct5000"), "linux")
        st = {n: {"online": True, "enabled": True, "queue": {"used": 1, "waiting": 0}} for n in mc.LINUX}
        _, lin = mc.available(st, lambda n: True, heavy=("ct5000", "ocw-ibg-build"))
        self.assertEqual(lin[:2], ["ct5000", "ocw-ibg-build"])

    def test_the_voice_clippy_runs_on_either_voice_host(self):
        self.assertEqual(mc.VOICE_HOSTS, ["marge", "ct5000", "ocw-ibg-build", "paris"])
        p = mc.plan(False, ["ocw-ibg-build", "leela"])
        self.assertIn("voice", p["ocw-ibg-build"])
        p = mc.plan(False, ["leela", "ocw-ibg-build"])
        self.assertEqual(p, {"leela": ["tests-a", "tests-b"], "ocw-ibg-build": ["lint", "wasm", "voice"]})

    def test_a_merge_slot_of_the_third_machine_is_taken_when_the_others_are_busy(self):
        st = _st(**{"marge": (True, []), "leela": (True, []), "ocw-ibg-build": (False, [])})
        self.assertEqual(mc.merge_slot_free(st, list(mc.LINUX), "me"), ["ct5000", "ocw-ibg-build", "paris"])


def _st(**kw):
    """A dashboard status: machine=(busy, [waiting branch since...], enabled)."""
    out = {}
    for n, (busy, waiting, *rest) in kw.items():
        out[n] = {"online": True, "enabled": rest[0] if rest else True,
                  "queue": {"used": 0, "waiting": 0, "merge_slot": {
                      "busy": busy, "waiting": [{"branch": b, "since": t} for b, t in waiting]}}}
    return out


# The former two-machine choice (marge, leela) for the Claims mechanics; the
# merge lane itself (one machine) is tested on its own.
TWO = lambda st: mc.linux_candidates(st, lambda n: True)  # noqa: E731


class FirstFreeSlotTest(unittest.TestCase):
    """The Linux machine is taken when its merge slot frees (decision 2026-12-18)."""

    def test_the_free_machine_is_taken_in_the_fixed_order(self):
        st = _st(marge=(False, []), leela=(False, []))
        self.assertEqual(mc.merge_slot_free(st, ["marge", "leela"], "me"), ["marge", "leela"])
        st = _st(marge=(True, []), leela=(False, []))
        self.assertEqual(mc.merge_slot_free(st, ["marge", "leela"], "me"), ["leela"])

    def test_both_busy_nothing_is_free(self):
        st = _st(marge=(True, []), leela=(True, []))
        self.assertEqual(mc.merge_slot_free(st, ["marge", "leela"], "me"), [])

    def test_older_waiters_go_first(self):
        # one other check waits on both machines since before us: it gets the first free slot
        st = _st(marge=(False, [("other", 10), ("me", 20)]), leela=(True, [("other", 10), ("me", 20)]))
        self.assertEqual(mc.merge_slot_free(st, ["marge", "leela"], "me"), [])
        st = _st(marge=(False, [("other", 10), ("me", 20)]), leela=(False, [("other", 10), ("me", 20)]))
        self.assertEqual(mc.merge_slot_free(st, ["marge", "leela"], "me"), ["leela"])
        # a younger waiter does not hold us back
        st = _st(marge=(False, [("me", 10), ("other", 30)]), leela=(True, []))
        self.assertEqual(mc.merge_slot_free(st, ["marge", "leela"], "me"), ["marge"])

    def test_claimed_machines_are_excluded(self):
        st = _st(marge=(False, []), leela=(False, []))
        self.assertEqual(mc.merge_slot_free(st, ["marge", "leela"], "me", exclude={"marge"}), ["leela"])

    def test_a_disabled_machine_is_never_a_candidate(self):
        st = _st(marge=(False, []), leela=(False, [], False))
        self.assertEqual(mc.linux_candidates(st, lambda n: True), ["marge"])
        st = _st(marge=(False, []), leela=(False, []))
        st["marge"]["online"] = False
        self.assertEqual(mc.linux_candidates(st, lambda n: True), ["leela"])

    def test_one_merge_lane_marge_first_leela_only_without_marge(self):
        # decision 2026-12-20: every merge check uses one machine's merge slot
        st = _st(marge=(True, []), leela=(False, []))
        self.assertEqual(mc.merge_lane(st, lambda n: True), ["marge"])  # busy marge still the lane
        st = _st(marge=(False, [], False), leela=(False, []))
        self.assertEqual(mc.merge_lane(st, lambda n: True), ["leela"])
        st = _st(marge=(False, [], False), leela=(False, [], False))
        self.assertEqual(mc.merge_lane(st, lambda n: True), [])

    def test_in_one_lane_a_second_merge_waits_for_marge_and_never_takes_leela(self):
        busy = _st(marge=(True, []), leela=(False, []))
        free = _st(marge=(False, []), leela=(False, []))
        calls = []
        sts = iter([busy, busy, free, free])
        c = mc.Claims("me", ["marge"], lambda: next(sts), sleep=lambda s: calls.append(s), poll=30,
                      lane=lambda st: mc.merge_lane(st, lambda n: True))
        self.assertEqual(c.take("tests"), "marge")  # leela was free all the time
        self.assertEqual(calls, [30, 30])

    def test_claims_wait_until_a_slot_frees_and_pick_the_first(self):
        seq = [_st(marge=(True, []), leela=(True, [])), _st(marge=(True, []), leela=(True, [])),
               _st(marge=(True, []), leela=(False, []))]
        calls = []
        sts = iter(seq + [seq[-1]] * 5)
        c = mc.Claims("me", ["marge", "leela"], lambda: next(sts), sleep=lambda s: calls.append(s), poll=30, lane=TWO)
        self.assertEqual(c.take("tests"), "leela")  # marge frees later: leela was first
        self.assertEqual(len(calls), 2)  # it waited twice, every 30 s
        self.assertEqual(calls, [30, 30])

    def test_the_second_part_group_avoids_the_first_ones_machine(self):
        st = _st(marge=(False, []), leela=(False, []))
        c = mc.Claims("me", ["marge", "leela"], lambda: st, sleep=lambda s: None, poll=1, lane=TWO)
        self.assertEqual(c.take("tests"), "marge")
        self.assertEqual(c.take("lint"), "leela")
        # only the same machine left: the second group waits (never takes the claimed one)
        st2 = _st(marge=(False, []), leela=(True, []))
        c2 = mc.Claims("me", ["marge", "leela"], iter([st2, st2, _st(marge=(False, []), leela=(False, []))]).__next__,
                       sleep=lambda s: None, poll=1, lane=TWO)
        self.assertEqual(c2.take("tests"), "marge")
        self.assertEqual(c2.take("lint"), "leela")

    def test_without_the_dashboard_the_first_candidate_is_taken(self):
        c = mc.Claims("me", ["marge", "leela"], lambda: None, sleep=lambda s: None, poll=1)
        self.assertEqual(c.take("tests"), "marge")
        self.assertEqual(c.take("lint"), "leela")

    def test_the_waiting_markers_stay_until_each_machine_is_taken(self):
        spawned = {}

        class P:
            def __init__(self, n): self.n, self.dead = n, False
            def terminate(self): self.dead = True
        w = mc.Waiting("my-branch", ["marge", "leela"], spawn=lambda n, sh: spawned.setdefault(n, (P(n), sh))[0])
        self.assertEqual(sorted(spawned), ["leela", "marge"])
        sh = spawned["marge"][1]
        self.assertIn('"kind":"merge"', sh)
        self.assertIn('"state":"waiting"', sh)
        self.assertIn("my-branch", sh)
        self.assertIn("marge or leela", sh)  # says on which machines it waits
        st = _st(marge=(False, []), leela=(False, []))
        c = mc.Claims("my-branch", ["marge", "leela"], lambda: st, waiting=w, sleep=lambda s: None, poll=1, lane=TWO)
        c.expected = 2
        c.take("tests")
        self.assertTrue(spawned["marge"][0].dead)
        self.assertFalse(spawned["leela"][0].dead)
        c.take("lint")
        self.assertTrue(spawned["leela"][0].dead)


class ScriptTest(unittest.TestCase):
    def test_steps_all_run_and_report(self):
        s = mc.script([("p/one", "echo hi"), ("p/two", "exit 3"), ("q/three", "true")])
        r = subprocess.run(["bash", "-c", s], capture_output=True, text=True)
        self.assertEqual(r.returncode, 1)
        steps = mc.parse_steps(r.stdout)
        self.assertEqual([(x["step"], x["exit"]) for x in steps], [("p/one", 0), ("p/two", 3), ("q/three", 0)])
        rows = mc.part_rows({"m": {"parts": ["p", "q", "r"], "steps": steps, "exit": 1}})
        self.assertEqual([(x["part"], x["exit"]) for x in rows], [("p", 3), ("q", 0), ("r", 1)])
        r = subprocess.run(["bash", "-c", mc.script([("a/b", "true")])], capture_output=True)
        self.assertEqual(r.returncode, 0)


    def test_a_warm_checkout_run_is_stamped_and_swept_and_keeps_the_exit_code(self):
        # spec 11.2 *Warm checkouts stay small*: the sweep comes after every step, failed ones too.
        plain = mc.script([("a/b", "true")])
        self.assertNotIn("sweep_target", plain)
        s = mc.script([("p/one", "exit 3"), ("p/two", "true")], sweep=True)
        self.assertLess(s.index("sweep_target.py stamp"), s.index("@@step p/one"))
        self.assertGreater(s.index("sweep_target.py sweep"), s.index("@@step p/two"))
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as d:
            r = subprocess.run(["bash", "-c", s], capture_output=True, text=True, cwd=d)  # no scripts/ here: sweep skipped
        self.assertEqual(r.returncode, 1)
        self.assertEqual([(x["step"], x["exit"]) for x in mc.parse_steps(r.stdout)], [("p/one", 3), ("p/two", 0)])
        r = subprocess.run(["bash", "-c", mc.script([("a/b", "true")], sweep=True)], capture_output=True, cwd=ROOT_DIR)
        self.assertEqual(r.returncode, 0)


class ProfileTest(unittest.TestCase):
    """The per-step profile lines (spec 11.2 *Every run records its profile*)."""

    def test_a_step_prints_a_profile_line_and_the_exit_codes_stay(self):
        s = mc.script([("p/one", "exit 3"), ("p/two", "true")])
        self.assertIn("build_profile.py profile", s)
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as d:
            r = subprocess.run(["bash", "-c", s], capture_output=True, text=True, cwd=d)  # no scripts/: profiling fails quietly
        self.assertEqual(r.returncode, 1)
        self.assertEqual([(x["step"], x["exit"]) for x in mc.parse_steps(r.stdout)], [("p/one", 3), ("p/two", 0)])
        self.assertNotIn("@@profile", r.stdout)
        r = subprocess.run(["bash", "-c", s], capture_output=True, text=True, cwd=ROOT_DIR)
        self.assertEqual(r.returncode, 1)
        self.assertEqual(sorted(mc.parse_profiles(r.stdout)), ["p/one", "p/two"])

    def test_parse_profiles_and_texts(self):
        text = ('output a\n@@step p/one 0 5\n@@profile p/one {"timings":null,"tests":{"count":2}}\nout b\n'
                '@@step p/two 1 7\n@@profile p/two {broken\n')
        self.assertEqual(mc.parse_profiles(text), {"p/one": {"timings": None, "tests": {"count": 2}}})
        # the profile lines never become part of a step's output (the skip-bug scan reads it)
        self.assertEqual(mc.step_texts(text), {"p/one": "output a", "p/two": "out b"})


class LabelTest(unittest.TestCase):
    def test_task_label_and_waiting_marker(self):
        self.assertEqual(mc.task_label(["tests-a", "tests-b"], "merge check merge/x"), "merge check merge/x: tests-a + tests-b")
        mc.LABEL["prefix"] = "nightly check"
        self.assertEqual(mc.task_label(["lint", "wasm"]), "nightly check: lint + wasm")
        sh = mc.WAIT_MARKER_SH.replace("BRANCH", "merge/x").replace("CANDS", "marge or leela")
        self.assertIn('"label":"merge check merge/x: waiting for the merge lane"', sh)


class RecordTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="ocw-mc-test-", dir=os.environ.get("TMPDIR")))
        self.addCleanup(subprocess.run, ["rm", "-rf", str(self.tmp)])
        self.repo = self.tmp / "repo"
        self.repo.mkdir()
        self.g("init", "-q", "-b", "main")
        (self.repo / ".gitignore").write_text("ignored/\n")
        (self.repo / "SPECIFICATION.md").write_text("spec\n")
        (self.repo / "lib.rs").write_text("fn a() {}\n")
        self.g("add", "-A")
        self.g("commit", "-q", "-m", "one")
        self.rdir = self.tmp / "checks"

    def g(self, *a):
        return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", *a], cwd=self.repo,
                              capture_output=True, text=True, check=True).stdout.strip()

    def test_tree_hash_is_the_working_tree(self):
        t0 = mc.tree_hash(self.repo)
        self.assertEqual(t0, self.g("rev-parse", "HEAD^{tree}"))
        (self.repo / "ignored").mkdir()
        (self.repo / "ignored" / "x").write_text("x")
        self.assertEqual(mc.tree_hash(self.repo), t0, "ignored files do not count")
        (self.repo / "new.rs").write_text("y")
        t1 = mc.tree_hash(self.repo)
        self.assertNotEqual(t1, t0, "untracked files count")
        self.assertEqual(self.g("status", "--porcelain"), "?? new.rs", "the real index is untouched")

    def test_a_same_size_edit_right_after_a_commit_counts(self):
        # git's racy-clean check compares a file's mtime with the index
        # file's; the scratch index must keep the real one's mtime, or an
        # edit of the same size in the same second as the commit is missed.
        for i in range(5):
            (self.repo / "lib.rs").write_text("fn %s() {}\n" % "bcdef"[i])
            self.g("commit", "-q", "-am", "c%d" % i)
            (self.repo / "lib.rs").write_text("fn z() {}\n")
            self.assertNotEqual(mc.tree_hash(self.repo), self.g("rev-parse", "HEAD^{tree}"))
            self.g("checkout", "-q", "lib.rs")

    def test_skip_rule(self):
        t0 = mc.tree_hash(self.repo)
        self.assertEqual(mc.decide(t0, [], self.rdir, self.repo)[0], "full")
        mc.write_record({"tree": t0, "exit": 1}, self.rdir)
        self.assertEqual(mc.decide(t0, [], self.rdir, self.repo)[0], "full", "a failed check does not count")
        mc.write_record({"tree": t0, "exit": 0, "time": "t"}, self.rdir)
        self.assertEqual(mc.decide(t0, [], self.rdir, self.repo)[0], "skip", "same tree: nothing to run")
        self.assertEqual(mc.decide(t0, [], self.rdir, self.repo, force=True)[0], "full")
        # A merge that only adds a version row: the spec lint only.
        (self.repo / "SPECIFICATION.md").write_text("spec\nrow\n")
        (self.repo / "docs").mkdir()
        (self.repo / "docs" / "notes.md").write_text("n\n")
        t1 = mc.tree_hash(self.repo)
        kind, base, why = mc.decide(t1, [("HEAD", t0)], self.rdir, self.repo)
        self.assertEqual((kind, base), ("spec-lint", t0))
        self.assertIn("SPECIFICATION.md", why)
        # ... but not when code changed too, or a README a test may read.
        (self.repo / "lib.rs").write_text("fn b() {}\n")
        self.assertEqual(mc.decide(mc.tree_hash(self.repo), [("HEAD", t0)], self.rdir, self.repo)[0], "full")
        (self.repo / "lib.rs").write_text("fn a() {}\n")
        (self.repo / "crates").mkdir()
        (self.repo / "crates" / "README.md").write_text("r\n")
        self.assertEqual(mc.decide(mc.tree_hash(self.repo), [("HEAD", t0)], self.rdir, self.repo)[0], "full")
        # An unchecked base does not count.
        self.assertEqual(mc.decide(t1, [("HEAD", "0" * 40)], self.rdir, self.repo)[0], "full")

    def test_merge_commit_bases(self):
        self.g("checkout", "-q", "-b", "feature")
        (self.repo / "lib.rs").write_text("fn c() {}\n")
        self.g("commit", "-q", "-am", "feature")
        feat = self.g("rev-parse", "HEAD^{tree}")
        self.g("checkout", "-q", "main")
        (self.repo / "SPECIFICATION.md").write_text("spec\nmain moved\n")
        self.g("commit", "-q", "-am", "spec")
        self.g("merge", "-q", "--no-ff", "-m", "merge", "feature")
        labels = [l for l, _ in mc.head_bases(self.repo)]
        self.assertEqual(labels, ["HEAD^1", "HEAD^2", "HEAD"])
        bases = dict(mc.head_bases(self.repo))
        self.assertEqual(bases["HEAD^2"], feat)
        mc.write_record({"tree": feat, "exit": 0}, self.rdir)
        # main moved only in the spec since the branch's check: spec lint only
        kind, base, _ = mc.decide(mc.tree_hash(self.repo), mc.head_bases(self.repo), self.rdir, self.repo)
        self.assertEqual((kind, base), ("spec-lint", feat))

    def test_records_are_json_by_tree(self):
        p = mc.write_record({"tree": "abc", "exit": 0}, self.rdir)
        self.assertEqual(p.name, "abc.json")
        self.assertEqual(json.loads(p.read_text())["exit"], 0)
        self.assertTrue(mc.passed("abc", self.rdir))
        self.assertFalse(mc.passed("abd", self.rdir))

    def test_doc_paths(self):
        self.assertTrue(mc.docs_only(["SPECIFICATION.md", "CLAUDE.md", "README.md", "docs/reference/x.jpg"]))
        for p in ("crates/ocw-assets/CREDITS.md", "artwork/3dmodels/README.md", "tools/build-dashboard/README.md",
                  "Cargo.toml", "scripts/merge_check.py"):
            self.assertFalse(mc.docs_only([p]), p)
        self.assertFalse(mc.docs_only([]))


def _disks(st, **free_gb):
    """Adds the checkouts' free space (GB; None: unknown) to a made-up status."""
    for n, f in free_gb.items():
        st[n]["disks"] = [{"role": "home", "free": 3 * 1024 ** 3},
                          {"role": "checkouts", "free": None if f is None else f * 1024 ** 3}]
    return st


class DiskRoomTest(unittest.TestCase):
    """No new jobs on a full disk (scripts/disk_room.py)."""

    def setUp(self):
        self.env = {k: os.environ.pop(k, None) for k in ("OCW_MIN_FREE_GB", "OCW_DISK_FULL")}

    def tearDown(self):
        for k, v in self.env.items():
            os.environ.pop(k, None)
            if v is not None:
                os.environ[k] = v

    def test_the_rule(self):
        dr, gib = mc.disk_room, 1024 ** 3
        st = {"a": {"disk_free": 10 * gib}, "b": {"disk_free": 90 * gib}, "c": {}, "d": {"disk_free": 20 * gib}}
        self.assertEqual(dr.with_room(["a", "b", "c"], st)[0], ["b", "c"])  # unknown counts as room
        self.assertEqual(dr.with_room(["a", "b"], None), (["a", "b"], []))  # no dashboard: as before
        names, notes = dr.with_room(["a", "d"], st)
        self.assertEqual(names, ["d"])  # all low: the most free one, with a warning
        self.assertIn("every candidate's disk is low", notes[-1])
        # the checkouts' disk, not the small home disk
        self.assertEqual(dr.free_bytes({"disk_free": gib, "disks": [{"role": "checkouts", "free": 80 * gib}]}), 80 * gib)
        os.environ["OCW_MIN_FREE_GB"] = "5"
        self.assertFalse(dr.low("a", st))
        os.environ["OCW_DISK_FULL"] = "b"
        self.assertTrue(dr.low("b", st))

    def test_the_plan_leaves_low_machines_out(self):
        st = _st(**{n: (False, []) for n in ("marge", "leela", "ocw-ibg-build", "macos")})
        _disks(st, marge=100, leela=10, **{"ocw-ibg-build": 80, "macos": 90})
        yes = lambda n: True  # noqa: E731
        self.assertEqual(mc.available(st, yes), (True, ["marge", "ocw-ibg-build"]))
        _disks(st, macos=4)
        self.assertFalse(mc.available(st, yes)[0])
        _disks(st, marge=8, leela=20, **{"ocw-ibg-build": 12})
        self.assertEqual(mc.available(st, yes)[1], ["leela"])  # all low: the most free

    def test_the_merge_lane_falls_back_while_marges_disk_is_low(self):
        yes = lambda n: True  # noqa: E731
        lane = lambda marge, leela, busy=(False, False): mc.merge_lane(  # noqa: E731
            _disks(_st(marge=(busy[0], []), leela=(busy[1], [])), marge=marge, leela=leela), yes)
        self.assertEqual(lane(90, 10), ["marge"])
        self.assertEqual(lane(10, 90), ["leela"])
        self.assertEqual(lane(20, 10), ["marge"])  # all low: the most free
        # marge's merge check still runs: no second lane beside it
        self.assertEqual(lane(10, 90, (True, False)), ["marge"])
        # ... and after marge recovered, a check still running on leela keeps the lane
        self.assertEqual(lane(90, 10, (False, True)), ["leela"])
        st = _disks(_st(marge=(False, []), leela=(False, [])), marge=10, leela=90)
        self.assertIn("the merge lane falls back to leela", mc.lane_note(st, ["leela"], yes))
        _disks(st, marge=90)
        self.assertIsNone(mc.lane_note(st, ["marge"], yes))


class DiskFullVerdictTest(unittest.TestCase):
    """A part that ran out of disk space is a machine problem, not a test failure."""

    def run_of(self, exit, *steps, log=""):
        """One machine's result: steps = (part/step, exit, output)."""
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        p = Path(d.name) / "run.log"
        p.write_text(log)
        return {"parts": sorted({s[0].split("/")[0] for s in steps}), "exit": exit, "log": str(p), "seconds": 1,
                "steps": [{"step": s[0], "exit": s[1], "seconds": 1} for s in steps],
                "texts": {s[0]: s[2] for s in steps}}

    def verdict(self, **results):
        return mc.verdict(mc.part_rows(results), results)

    def test_only_disk_failures_exit_75(self):
        full = "error: failed to write: No space left on device (os error 28)"
        rc, parts, machines = self.verdict(leela=self.run_of(1, ("tests-a/tests", 101, full)),
                                           macos=self.run_of(0, ("lint/fmt", 0, "")))
        self.assertEqual((rc, parts, machines), (mc.EXIT_MACHINE, {("tests-a", "leela")}, ["leela"]))
        win = "There is not enough space on the disk. (os error 112)"
        self.assertEqual(self.verdict(box=self.run_of(1, ("lint/clippy", 101, win)))[0], mc.EXIT_MACHINE)

    def test_the_sync_running_full_counts(self):
        res = self.run_of(1, log="rsync: write failed: No space left on device (28)")
        res["parts"] = ["wasm"]
        self.assertEqual(self.verdict(leela=res)[0], mc.EXIT_MACHINE)

    def test_a_machine_short_of_memory_ran_nothing(self):
        # remote.sh's own words (spec 11.2 *Memory guard*)
        self.assertIn("remote.sh: gave up: still short of memory", (mc.ROOT / "scripts" / "remote.sh").read_text())
        res = self.run_of(75, log="remote.sh: gave up: still short of memory after 60 min (2.4 GB …). Nothing was run.\n")
        res["parts"] = ["tests-a", "tests-b"]
        rc, _, machines = self.verdict(leela=res)
        self.assertEqual((rc, machines), (mc.EXIT_MACHINE, ["leela"]))
        # ended for its ceiling: a failure, the change may need that much
        res = self.run_of(137, log="remote.sh: this job was ended for its memory: it passed its ceiling\n")
        res["parts"] = ["tests-a"]
        self.assertEqual(self.verdict(leela=res)[0], 1)

    def test_real_failures_stay_failures(self):
        full = "No space left on device"
        self.assertEqual(self.verdict(leela=self.run_of(1, ("tests-a/tests", 101, full)),
                                      marge=self.run_of(1, ("wasm/test-wasm", 2, "assertion failed")))[0], 1)
        # Linux' os error 112 is not a full disk
        self.assertEqual(self.verdict(marge=self.run_of(1, ("tests-a/tests", 101, "Host is down (os error 112)")))[0], 1)
        # the words in a passing step's output decide nothing
        self.assertEqual(self.verdict(marge=self.run_of(1, ("lint/fmt", 0, full), ("lint/clippy", 101, "E0308")))[0], 1)
        self.assertEqual(self.verdict(marge=self.run_of(0, ("lint/fmt", 0, full)))[0], 0)


class SkippedStepTest(unittest.TestCase):
    """A step its machine cannot run is no pass (2026-12-28: paris' skip of web-junction was
    recorded as one, leela's WebKit without its system libraries failed the check)."""

    ALL = {"tests-a": [("tests", "true"), ("web-junction", "J"), ("web-light", "L")]}

    def result(self, machine, *steps, exit=0):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        log = Path(d.name) / "run.log"
        log.write_text("log of %s\n" % machine)
        return {"machine": machine, "parts": sorted({s.split("/")[0] for s, _ in steps}), "exit": exit, "seconds": 1,
                "steps": [{"step": s, "exit": x, "seconds": 1} for s, x in steps], "texts": {}, "log": str(log)}

    def status(self, **load):
        return {n: {"online": True, "enabled": True, "disk_free": 10 ** 12, "queue": {"used": u, "waiting": 0}} for n, u in load.items()}

    def rerun(self, results, answers, status):
        """answers: machine -> the exit of every step there (None: nothing was run). -> [(machine, steps)]"""
        ran = []

        def run(machine, name, parts):
            ran.append((machine, parts[name]))
            x = answers[machine]
            return self.result(machine, *([] if x is None else [("%s/%s" % (name, n), x) for n, _ in parts[name]]),
                               exit=0 if x in (0, mc.SKIPPED) else 1)
        with mock.patch("builtins.print"):
            mc.rerun_skipped(results, self.ALL, run, lambda: status, lambda n: True)
        return ran

    def test_the_real_script_reports_a_skip_and_goes_on(self):
        s = mc.script([("tests-a/web-junction", "echo $OCW_SKIP_EXIT; exit 77"), ("tests-a/tests", "true")])
        r = subprocess.run(["bash", "-c", s], capture_output=True, text=True)
        self.assertEqual((r.returncode, r.stdout.splitlines()[0]), (0, "77"))
        self.assertEqual([x["exit"] for x in mc.parse_steps(r.stdout)], [77, 0])
        # 77 of a step that cannot be skipped is a failure
        self.assertEqual(subprocess.run(["bash", "-c", mc.script([("tests-a/tests", "exit 77")])], capture_output=True).returncode, 1)
        self.assertEqual(self.verdict({"m": self.result("m", ("tests-a/tests", 77), exit=1)}), 1)
        # Node tests: what needs no Node.js runs there, and its failure is one
        for cmd, want in (("true", 77), ("false", 1)):
            s = mc.step_command("tests-a/web-light", cmd)
            self.assertEqual(subprocess.run(["/bin/bash", "-c", s], env={"PATH": "/nowhere"}, capture_output=True).returncode, want)

    def verdict(self, results):
        return mc.verdict(mc.part_rows(results), results)[0]

    def test_every_need_has_its_step_and_hosts(self):
        self.assertEqual(set(mc.NEEDS) - {n for n, _ in mc.EXTRA_A + mc.EXTRA_B}, set())
        self.assertEqual(set(mc.NEEDS.values()), set(mc.NEED_HOSTS) & set(mc.NEED_TEXT))

    def test_the_step_runs_again_on_a_machine_that_can(self):
        res = {"leela": self.result("leela", ("tests-a/tests", 0), ("tests-a/web-junction", 77), ("tests-a/web-light", 0)),
               "macos": self.result("macos", ("lint/fmt", 0))}
        self.assertEqual(self.verdict(res), mc.EXIT_MACHINE, "a skip alone is no pass")
        ran = self.rerun(res, {"macos": 0}, self.status(marge=2, macos=0, leela=1))
        self.assertEqual(ran, [("macos", [("web-junction", "J")])], "the least busy one, only that step")
        self.assertEqual(self.verdict(res), 0)
        rows = {(r["part"], r["machine"]): r["exit"] for r in mc.part_rows(res)}
        self.assertEqual(rows, {("tests-a", "leela"): 0, ("lint", "macos"): 0, (mc.RERUN_PART, "macos"): 0})
        self.assertIn("log of macos\n\nlog of macos", Path(res["macos"]["log"]).read_text())

    def test_a_failure_there_is_a_failure(self):
        res = {"leela": self.result("leela", ("tests-a/web-junction", 77))}
        self.rerun(res, {"marge": 1}, self.status(marge=0))
        self.assertEqual(self.verdict(res), 1)

    def test_nobody_can_is_never_a_pass(self):
        res = {"paris": self.result("paris", ("tests-a/web-junction", 77), ("tests-a/web-light", 77))}
        ran = self.rerun(res, {"marge": None, "macos": 77, "leela": 0}, self.status(marge=0, macos=0, leela=3))
        self.assertEqual([(m, [n for n, _ in s]) for m, s in ran],
                         [("marge", ["web-junction"]), ("macos", ["web-junction"]), ("marge", ["web-light"]), ("leela", ["web-light"])])
        self.assertEqual(mc.skipped_steps(res), {"web-junction": ["paris", "macos"]})
        self.assertEqual(self.verdict(res), mc.EXIT_MACHINE)
        self.assertEqual(self.rerun({"paris": self.result("paris", ("tests-a/web-junction", 77))}, {}, self.status(paris=0)), [])
        # a test that failed elsewhere in the check stays a failure
        res["marge"] = self.result("marge", ("tests-b/tests", 101), exit=1)
        self.assertEqual(self.verdict(res), 1)

    def test_disabled_and_offline_machines_are_not_asked(self):
        st = self.status(marge=0, macos=0)
        st["marge"]["enabled"] = False
        self.assertEqual(mc.rerun_hosts("browser", st, set(), lambda n: True), ["macos"])
        st["macos"]["online"] = False
        self.assertEqual(mc.rerun_hosts("browser", st, set(), lambda n: True), [])

    def test_the_browser_tests_say_what_is_missing(self):
        import web_browser as wb
        said = "BrowserType.launch: \n║ Host system is missing dependencies to run browsers. ║\n║     sudo playwright install-deps ║"
        self.assertEqual(wb.not_here(said), "the system lacks its libraries")
        self.assertEqual(wb.not_here("BrowserType.launch: Executable doesn't exist at ~/x"), "it is not installed")
        self.assertIsNone(wb.not_here("Timeout 30000ms exceeded"))
        for env, want in (({}, 0), ({"OCW_SKIP_EXIT": "77"}, 77), ({"OCW_SKIP_EXIT": "77", "OCW_NEED_PLAYWRIGHT": "1"}, 1)):
            with mock.patch.dict(os.environ, env, clear=True), mock.patch("builtins.print") as p:
                self.assertEqual(wb.skipped("t", "why"), want)
                self.assertIn("SKIPPED", p.call_args[0][0])


class LandingSlotTest(unittest.TestCase):
    """A merge's docs-only landing check takes the merge slot (batch 28 waited 2 h for one of
    marge's normal slots and held the merge queue) but never sweeps the warm target/."""

    def test_spec_lint_of_a_merge_takes_the_merge_slot_on_linux_only(self):
        self.assertTrue(mc.spec_lint_merge_slot(True, "marge"))
        self.assertFalse(mc.spec_lint_merge_slot(True, mc.MAC))
        self.assertFalse(mc.spec_lint_merge_slot(False, "marge"))

    def test_landing_run_sets_the_merge_slot_without_a_sweep(self):
        seen = {}

        class Done:
            returncode = 0

        def fake_run(cmd, env=None, stdout=None, **kw):
            seen["cmd"], seen["env"] = cmd, env
            return Done()

        with tempfile.TemporaryDirectory() as d:
            orig = mc.subprocess.run
            mc.subprocess.run = fake_run
            try:
                mc.run_machine("marge", ["spec-lint"], {"spec-lint": [("spec-lint", "true")]}, False,
                               Path(d), "t", {}, None, True)
            finally:
                mc.subprocess.run = orig
        self.assertEqual(seen["env"].get("OCW_REMOTE_MERGE"), "1")
        self.assertNotIn("sweep_target", seen["cmd"][-1])


if __name__ == "__main__":
    unittest.main()
