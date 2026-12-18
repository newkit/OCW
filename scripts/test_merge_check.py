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
        self.assertEqual(mc.plan(True, ["leela", "marge"]), {"macos": ["lint", "wasm", "voice"], "leela": ["tests-a", "tests-b"]})
        self.assertEqual(mc.plan(True, ["marge"]), {"macos": ["lint", "wasm"], "marge": ["tests-a", "tests-b", "voice"]})
        # Mac busy: lint and wasm on the other Linux machine
        self.assertEqual(mc.plan(False, ["marge", "leela"]), {"marge": ["tests-a", "tests-b", "voice"], "leela": ["lint", "wasm"]})
        # leela least busy: the voice clippy still goes to marge, which has clang-21
        self.assertEqual(mc.plan(False, ["leela", "marge"]), {"leela": ["tests-a", "tests-b"], "marge": ["lint", "wasm", "voice"]})
        # one Linux machine only: everything there, tests first
        self.assertEqual(mc.plan(False, ["marge"]), {"marge": ["tests-a", "tests-b", "lint", "wasm", "voice"]})
        # no voice toolchain host: Mac, else the first machine, where it fails clearly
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


if __name__ == "__main__":
    unittest.main()
