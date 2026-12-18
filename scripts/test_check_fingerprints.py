#!/usr/bin/env python3
"""Unit tests of scripts/check_fingerprints.py and the fingerprint plan of
scripts/merge_check.py (spec 11.2 *Only what changed*): crate fingerprints
and what a change runs, against a scratch workspace in a temporary git
repository; the records of passes; the real repository's inputs file. No
cargo, no machine, no network. Run: python3 scripts/test_check_fingerprints.py
(make test-merge-check)."""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_fingerprints as cf  # noqa: E402
import merge_check as mc  # noqa: E402

if cf.tomllib is None:
    print("test_check_fingerprints.py: skipped, needs Python 3.11 or newer (tomllib)")
    sys.exit(0)

INPUTS = """
[global]
paths = ["Cargo.lock", "Cargo.toml", "**/build.rs", "Makefile", "tools/checks/**"]
[untested]
paths = ["*.md", "docs/**", "scripts/**"]
[inputs]
leaf = ["assets/leaf.toml"]
[[always]]
crate = "other"
filter = "binary(loopback)"
why = "timing"
"""


def crate_toml(name, deps="", dev="", build=""):
    return ('[package]\nname = "%s"\nversion = "0.1.0"\n\n[dependencies]\n%s\n[dev-dependencies]\n%s\n'
            '[build-dependencies]\n%s\n' % (name, deps, dev, build))


class Workspace(unittest.TestCase):
    """core <- mid <- leaf (leaf also reads assets/leaf.toml); core
    dev-depends on other (not inherited by mid); web depends on leaf;
    other stands alone."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="ocw-fp-test-", dir=os.environ.get("TMPDIR")))
        self.addCleanup(subprocess.run, ["rm", "-rf", str(self.tmp)])
        self.repo = self.tmp / "repo"
        self.rdir = self.tmp / "checks"
        files = {
            "Cargo.toml": '[workspace]\nresolver = "3"\nmembers = ["crates/core", "crates/mid", "crates/leaf", '
                          '"crates/other", "apps/web"]\n\n[workspace.dependencies]\n'
                          'core = { path = "crates/core" }\nmid = { path = "crates/mid" }\n',
            "Cargo.lock": "# lock 1\n",
            "Makefile": "WASM_CRATES := -p core -p mid\n\ntest-wasm:\n\tcargo check $(WASM_CRATES)\n",
            "tools/checks/test-inputs.toml": INPUTS,
            "crates/core/Cargo.toml": crate_toml("core", dev='other = { path = "../other" }\n'),
            "crates/core/src/lib.rs": "pub fn core() {}\n",
            "crates/mid/Cargo.toml": crate_toml("mid", deps="core.workspace = true\n"),
            "crates/mid/src/lib.rs": "pub fn mid() {}\n",
            "crates/leaf/Cargo.toml": crate_toml("leaf", deps='mid = { path = "../mid" }\n'),
            "crates/leaf/src/lib.rs": 'pub const X: &str = include_str!("../../../assets/leaf.toml");\n',
            "crates/other/Cargo.toml": crate_toml("other"),
            "crates/other/src/lib.rs": "pub fn other() {}\n",
            "apps/web/Cargo.toml": crate_toml("web", deps='renamed = { package = "leaf", path = "../../crates/leaf" }\n'),
            "apps/web/src/main.rs": "fn main() {}\n",
            "assets/leaf.toml": "a = 1\n",
            "assets/unlisted.toml": "b = 1\n",
            "SPECIFICATION.md": "spec\n",
            "scripts/tool.sh": "echo\n",
        }
        for p, t in files.items():
            self.write(p, t)
        self.g("init", "-q", "-b", "main")
        self.g("add", "-A")
        self.g("commit", "-q", "-m", "one")

    def write(self, path, text):
        p = self.repo / path
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)

    def g(self, *a):
        return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", *a], cwd=self.repo,
                              capture_output=True, text=True, check=True).stdout.strip()

    def fps(self):
        return cf.Fingerprints(cf.Snapshot(mc.tree_hash(self.repo), self.repo))

    def changed_after(self, path, text):
        """The units (kind, name) whose fingerprint changes with this edit."""
        a = cf.units(self.fps())
        self.write(path, text)
        b = cf.units(self.fps())
        return {(k, n) for k in b for n in b[k] if a[k][n][0] != b[k][n][0]}


class FingerprintTest(Workspace):
    def test_the_graph(self):
        snap = cf.Snapshot(mc.tree_hash(self.repo), self.repo)
        self.assertEqual(set(snap.crates), {"core", "mid", "leaf", "other", "web"})
        self.assertEqual(cf.closure(snap, "leaf"), {"leaf", "mid", "core"})
        self.assertEqual(cf.closure(snap, "core"), {"core", "other"}, "its own dev-dependency")
        self.assertEqual(cf.closure(snap, "mid"), {"mid", "core"}, "a dependency's dev-dependency does not reach it")
        self.assertEqual(cf.closure(snap, "web"), {"web", "leaf", "mid", "core"}, "renamed with package =")
        self.assertEqual(cf.wasm_crates(snap), ["core", "mid"])

    def test_a_leaf_change_runs_only_that_crate(self):
        ch = self.changed_after("crates/leaf/src/lib.rs", "pub fn leaf2() {}\n")
        tests = {n for k, n in ch if k == "tests"}
        self.assertEqual(tests, {"leaf", "web"}, "the leaf and the app that depends on it")
        self.assertNotIn(("wasm", "wasm"), ch, "the wasm crates do not depend on the leaf")

    def test_the_app_alone(self):
        ch = self.changed_after("apps/web/src/main.rs", "fn main() { let _ = 1; }\n")
        self.assertEqual({n for k, n in ch if k == "tests"}, {"web"})

    def test_a_core_change_runs_its_dependents(self):
        ch = self.changed_after("crates/core/src/lib.rs", "pub fn core2() {}\n")
        self.assertEqual({n for k, n in ch if k == "tests"}, {"core", "mid", "leaf", "web"})
        self.assertNotIn(("tests", "other"), ch)
        self.assertIn(("wasm", "wasm"), ch)

    def test_a_dev_dependency_reaches_only_its_crate(self):
        ch = self.changed_after("crates/other/src/lib.rs", "pub fn other2() {}\n")
        self.assertEqual({n for k, n in ch if k == "tests"}, {"other", "core"})

    def test_a_lockfile_change_runs_all(self):
        ch = self.changed_after("Cargo.lock", "# lock 2\n")
        self.assertEqual({n for k, n in ch if k == "tests"}, {"core", "mid", "leaf", "other", "web"})
        self.assertIn(("wasm", "wasm"), ch)

    def test_a_build_script_or_the_inputs_file_runs_all(self):
        ch = self.changed_after("crates/other/build.rs", "fn main() {}\n")
        self.assertEqual({n for k, n in ch if k == "tests"}, {"core", "mid", "leaf", "other", "web"})
        ch = self.changed_after("tools/checks/test-inputs.toml", INPUTS + "\n# comment\n")
        self.assertEqual(len({n for k, n in ch if k == "tests"}), 5)

    def test_an_inputs_entry_triggers_its_crate(self):
        ch = self.changed_after("assets/leaf.toml", "a = 2\n")
        self.assertEqual({n for k, n in ch if k == "tests"}, {"leaf", "web"})

    def test_untested_files_run_nothing_and_unlisted_files_run_all(self):
        self.assertEqual(self.changed_after("SPECIFICATION.md", "spec 2\n"), set())
        self.assertEqual(self.changed_after("scripts/tool.sh", "echo 2\n"), set())
        ch = self.changed_after("assets/unlisted.toml", "b = 2\n")
        self.assertEqual({n for k, n in ch if k == "tests"}, {"core", "mid", "leaf", "other", "web"})
        ch = self.changed_after("assets/new-file.toml", "c = 1\n")  # untracked files count too
        self.assertEqual(len({n for k, n in ch if k == "tests"}), 5)

    def test_bad_inputs_file_fails(self):
        self.write("tools/checks/test-inputs.toml", INPUTS + '\n[inputs.nosuch]\n')
        with self.assertRaises(Exception):
            self.fps()

    def test_lint_inputs(self):
        fps = self.fps()
        self.assertEqual(cf.lint_inputs(fps.snap, fps), [])
        self.write("crates/mid/src/lib.rs", 'pub const Y: &str = include_str!("../../../assets/unlisted.toml");\n')
        fps = self.fps()
        self.assertEqual(cf.lint_inputs(fps.snap, fps), [("mid", "crates/mid/src/lib.rs", "assets/unlisted.toml")])
        # inside a crate it depends on: covered by that crate's fingerprint
        self.write("crates/mid/src/lib.rs", 'pub const Y: &str = include_str!("../../core/src/lib.rs");\n')
        fps = self.fps()
        self.assertEqual(cf.lint_inputs(fps.snap, fps), [])


class RecordTest(Workspace):
    def test_a_pass_is_reused_only_for_the_same_fingerprint_and_platform(self):
        fps = self.fps()
        us = cf.units(fps)
        lin = lambda k, n: "linux"  # noqa: E731
        sel = cf.select(fps, us, self.rdir, lin)
        self.assertTrue(all(r[1] == "run" for rows in sel.values() for r in rows))
        for k, e in us.items():
            for n, (fp, cs) in e.items():
                cf.write_pass(self.rdir, "linux", k, n, fp, fps.parts(cs), {"time": "t1", "branch": "b"})
        sel = cf.select(fps, us, self.rdir, lin)
        self.assertTrue(all(r[1] == "skip" for rows in sel.values() for r in rows))
        sel = cf.select(fps, us, self.rdir, lambda k, n: "macos")
        self.assertTrue(all(r[1] == "run" for rows in sel.values() for r in rows), "another platform")
        self.write("crates/mid/src/lib.rs", "pub fn mid2() {}\n")
        fps2 = self.fps()
        sel = cf.select(fps2, cf.units(fps2), self.rdir, lin)
        run = {r[0]: r[2] for r in sel["tests"] if r[1] == "run"}
        self.assertEqual(set(run), {"mid", "leaf", "web"})
        self.assertIn("changed: mid", run["leaf"])
        # back to the checked content: reused again
        self.write("crates/mid/src/lib.rs", "pub fn mid() {}\n")
        sel = cf.select(self.fps(), us, self.rdir, lin)
        self.assertTrue(all(r[1] == "skip" for r in sel["tests"]))

    def test_a_forged_record_is_not_reused(self):
        fps = self.fps()
        fp = fps.fp["core"]
        p = cf.write_pass(self.rdir, "linux", "tests", "core", fp, fps.parts({"core"}), {})
        p.write_text(p.read_text().replace('"linux"', '"macos"'))
        self.assertIsNone(cf.find_pass(self.rdir, "linux", "tests", "core", fp))


class PlanTest(Workspace):
    def plan(self, force=False):
        members = mc.workspace_members(self.repo)
        pl = {"marge": ["lint", "tests-a", "voice"], "leela": ["wasm", "tests-b"]}
        return mc.fingerprint_plan(mc.tree_hash(self.repo), members, pl, self.rdir, root=self.repo, force=force)

    def record_all(self, covers, fps, parts):
        rows = [{"part": p, "machine": "marge", "steps": [{"step": s, "exit": 0, "seconds": 1} for s, _ in st]}
                for p, st in parts.items()]
        return mc.record_passes(rows, covers, self.rdir, fps, {"time": "t", "branch": "b"})

    def test_first_run_everything_then_only_what_changed(self):
        parts, covers, sel, fps = self.plan()
        steps = {p: dict(st) for p, st in parts.items()}
        self.assertIn("clippy", steps["lint"])
        self.assertIn("fmt", steps["lint"])
        self.assertIn("spec-lint", steps["lint"])
        self.assertIn("test-wasm", steps["wasm"])
        # the test crates are not in TESTS_A / TESTS_B: all in tests-b, all run (no filter)
        self.assertIn("-p core -p leaf -p mid -p other -p web", steps["tests-b"]["tests"])
        self.assertNotIn("-E", steps["tests-b"]["tests"])
        self.assertGreater(self.record_all(covers, fps, parts), 5)

        self.write("crates/leaf/src/lib.rs", "pub fn leaf2() {}\n")
        parts, covers, sel, fps = self.plan()
        steps = {p: dict(st) for p, st in parts.items()}
        t = steps["tests-b"]["tests"]
        self.assertIn("-p core -p leaf -p mid -p other -p web", t, "the half is built as in the full check")
        self.assertIn("-E 'package(leaf) | package(web) | (package(other) & (binary(loopback)))'", t)
        self.assertIn("--no-tests=warn", t)
        self.assertIn("cargo test --doc --no-fail-fast -p leaf", t)
        self.assertIn("clippy", steps["lint"], "a crate changed: the workspace is linted")
        self.assertEqual(steps["wasm"], {}, "the wasm crates did not change")
        self.assertEqual([n for n, a, *_ in sel["tests"] if a == "run"], ["leaf", "web"])
        self.assertEqual([c[1] for c in covers["tests-b/tests"]], ["leaf", "web"], "only what ran is recorded")
        self.record_all(covers, fps, parts)

        # nothing changed but a doc: only fmt, the spec lint and the always tests
        self.write("SPECIFICATION.md", "spec 2\n")
        parts, covers, sel, fps = self.plan()
        steps = {p: dict(st) for p, st in parts.items()}
        self.assertEqual(sorted(steps["lint"]), ["fmt", "spec-lint"])
        self.assertIn("-E '(package(other) & (binary(loopback)))'", steps["tests-b"]["tests"])
        self.assertIn("cargo test --no-fail-fast -p other", steps["tests-b"]["tests"], "the fallback without nextest")
        self.assertNotIn("--doc", steps["tests-b"]["tests"])

    def test_force_runs_everything(self):
        parts, covers, sel, fps = self.plan()
        self.record_all(covers, fps, parts)
        parts, covers, sel, fps = self.plan(force=True)
        self.assertTrue(all(r[1] == "run" for rows in sel.values() for r in rows))
        self.assertNotIn("-E", dict(parts["tests-b"])["tests"])

    def test_a_failed_step_records_nothing(self):
        parts, covers, sel, fps = self.plan()
        rows = [{"part": "tests-b", "machine": "leela", "steps": [{"step": "tests", "exit": 1, "seconds": 1}]}]
        self.assertEqual(mc.record_passes(rows, covers, self.rdir, fps, {}), 0)

    def test_platforms(self):
        half_of = {"x": "tests-a", "y": "tests-b"}
        pm = {"tests-a": "macos", "tests-b": "marge", "lint": "macos", "wasm": "leela"}
        self.assertEqual(mc.kind_platform("tests", "x", pm, half_of), "macos")
        self.assertEqual(mc.kind_platform("tests", "y", pm, half_of), "linux")
        self.assertEqual(mc.kind_platform("clippy", "y", pm, half_of), "macos")
        self.assertEqual(mc.kind_platform("wasm", "wasm", pm, half_of), "wasm32")
        self.assertIsNone(mc.kind_platform("clippy-voice", "voice", pm, half_of), "voice not planned")


class RealRepositoryTest(unittest.TestCase):
    def test_the_inputs_file_and_the_literal_paths(self):
        if subprocess.run(["git", "rev-parse", "--git-dir"], cwd=cf.ROOT, capture_output=True).returncode != 0:
            self.skipTest("not a git checkout (a build machine's synced copy)")
        snap = cf.Snapshot(mc.tree_hash(), cf.ROOT)
        fps = cf.Fingerprints(snap)
        self.assertEqual(cf.lint_inputs(snap, fps), [],
                         "a crate reads a file outside its folder: add it to [inputs] in tools/checks/test-inputs.toml")
        us = cf.units(fps)
        self.assertEqual(set(us), {"tests", "clippy", "clippy-voice", "wasm", "web-build", "webxr"})
        self.assertIn("ocw-desktop", us["clippy-voice"]["voice"][1])
        self.assertIn("ocw-voice", us["clippy-voice"]["voice"][1])
        self.assertIn("ocw-core", us["wasm"]["wasm"][1])
        self.assertIn("ocw-server", us["wasm"]["wasm"][1], "make test-wasm checks the server lib too")
        for p in ("Cargo.lock", "rust-toolchain.toml", "Cargo.toml", "crates/ocw-protocol/build.rs",
                  "proto/ocw/v1/messages.proto", ".cargo/config.toml", "scripts/merge_check.py",
                  "scripts/check_fingerprints.py", "tools/checks/test-inputs.toml", "Makefile"):
            self.assertTrue(snap.cfg["global"].match(p), p)
        self.assertTrue(snap.cfg["untested"].match("SPECIFICATION.md"))
        self.assertFalse(snap.cfg["untested"].match("crates/x/README.md"))


if __name__ == "__main__":
    unittest.main()
