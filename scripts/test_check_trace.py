#!/usr/bin/env python3
"""Unit tests of stage 2 of "merge checks run only what changed" (spec 11.2
*Only what changed*): the traced run's strace parser and crate mapping
(scripts/check_trace.py, from a recorded strace sample), the unknown-read
failure and --update of tools/checks/test-inputs.toml, and the nightly run's
skip-bug alarm (scripts/merge_check.py). No cargo, no machine, no network.
Run: python3 scripts/test_check_trace.py (make test-merge-check)."""

import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import check_fingerprints as cf  # noqa: E402
import check_trace as ct  # noqa: E402
import merge_check as mc  # noqa: E402

if cf.tomllib is None:
    print("test_check_trace.py: skipped, needs Python 3.11 or newer (tomllib)")
    sys.exit(0)

from test_check_fingerprints import Workspace  # noqa: E402

R = "/home/builder/src/OCW-trace"
# Recorded with scripts/check-trace-runner.sh (strace -f -qq -y -s 4096 -e
# trace=%file,chdir,fchdir) on a build machine, paths shortened to the
# checkout R; the lines a parser must handle: AT_FDCWD<cwd>, a dirfd with
# its path, relative paths, O_DIRECTORY listings, writes, unfinished and
# resumed calls of a second thread, chdir, a failed open, a stat without a
# dirfd, AT_EMPTY_PATH, an escaped name.
SAMPLE = r'''3307122 execve("%(R)s/target/debug/deps/ocw_client-4fd71717222c8fde", ["%(R)s/target/debug/deps/ocw_client-4fd7171722"..., "--exact", "kiosk::tests::env", "--nocapture"], 0x7ffd5c1e1c08 /* 41 vars */) = 0
3307122 newfstatat(AT_FDCWD<%(R)s/crates/ocw-client>, "/etc/ld.so.cache", {st_mode=S_IFREG|0644, st_size=101227, ...}, 0) = 0
3307122 openat(AT_FDCWD<%(R)s/crates/ocw-client>, "/etc/ld.so.cache", O_RDONLY|O_CLOEXEC) = 3</etc/ld.so.cache>
3307122 access("/etc/ld.so.preload", R_OK) = -1 ENOENT (No such file or directory)
3307122 openat(AT_FDCWD<%(R)s/crates/ocw-client>, "%(R)s/target/debug/deps/libgcc_s.so.1", O_RDONLY|O_CLOEXEC) = -1 ENOENT (No such file or directory)
3307122 openat(AT_FDCWD<%(R)s/crates/ocw-client>, "/home/builder/.rustup/toolchains/1.99.1-x86_64-unknown-linux-gnu/lib/libstd.so", O_RDONLY|O_CLOEXEC) = -1 ENOENT (No such file or directory)
3307122 readlink("/proc/self/exe", "%(R)s/target/debug/deps/ocw_cl"..., 4096) = 64
3307123 openat(AT_FDCWD<%(R)s/crates/ocw-client>, "../../scripts/kiosk.env", O_RDONLY|O_CLOEXEC <unfinished ...>
3307122 statx(AT_FDCWD<%(R)s/crates/ocw-client>, "tests/data/route.gpx", AT_STATX_SYNC_AS_STAT, STATX_ALL, {stx_mask=STATX_BASIC_STATS, ...}) = 0
3307123 <... openat resumed>) = 4<%(R)s/scripts/kiosk.env>
3307123 openat(AT_FDCWD<%(R)s/crates/ocw-client>, "%(R)s/assets/areas", O_RDONLY|O_NONBLOCK|O_CLOEXEC|O_DIRECTORY) = 5<%(R)s/assets/areas>
3307123 openat(5<%(R)s/assets/areas>, "europe.toml", O_RDONLY|O_CLOEXEC) = 6<%(R)s/assets/areas/europe.toml>
3307123 newfstatat(6<%(R)s/assets/areas/europe.toml>, "", {st_mode=S_IFREG|0644, st_size=812, ...}, AT_EMPTY_PATH) = 0
3307123 openat(AT_FDCWD<%(R)s/crates/ocw-client>, "%(R)s/test-output/client/out.json", O_WRONLY|O_CREAT|O_TRUNC|O_CLOEXEC, 0666) = 7<%(R)s/test-output/client/out.json>
3307123 mkdir("%(R)s/target/tmp/x", 0777) = 0
3307123 unlink("%(R)s/docs/gone.md") = -1 ENOENT (No such file or directory)
3307124 chdir("%(R)s/crates/ocw-sim") = 0
3307124 stat("test-data/ride.fit", 0x7ffc) = 0
3307124 openat(AT_FDCWD<%(R)s/crates/ocw-sim>, "test-data/ride.fit", O_RDONLY|O_CLOEXEC) = 3<%(R)s/crates/ocw-sim/test-data/ride.fit>
3307122 openat(AT_FDCWD<%(R)s/crates/ocw-client>, "%(R)s/docs/odd\"name.md", O_RDONLY|O_CLOEXEC) = -1 ENOENT (No such file or directory)
3307122 openat(AT_FDCWD<%(R)s/crates/ocw-client>, "%(R)s/data/pilot/vaduz.ocwpkg", O_RDONLY|O_CLOEXEC) = 3<%(R)s/data/pilot/vaduz.ocwpkg>
3307122 +++ exited with 0 +++
''' % {"R": R}

META = "crate=ocw-client\nmanifest=%s/crates/ocw-client\ncwd=%s/crates/ocw-client\nbin=%s/target/debug/deps/ocw_client-4fd71717222c8fde\narg=--exact\narg=kiosk::tests::env\narg=--nocapture\n" % (R, R, R)


class ParseTest(unittest.TestCase):
    def test_the_recorded_sample(self):
        got = list(ct.parse_trace(SAMPLE, R + "/crates/ocw-client"))
        paths = [p for p, _, _ in got]
        self.assertIn(R + "/scripts/kiosk.env", paths, "relative to AT_FDCWD's path, from an unfinished call")
        self.assertIn(R + "/crates/ocw-client/tests/data/route.gpx", paths, "statx of a relative path")
        self.assertIn(R + "/assets/areas/europe.toml", paths, "openat relative to a dirfd")
        self.assertIn(R + "/crates/ocw-sim/test-data/ride.fit", paths, "after chdir, also for stat without a dirfd")
        self.assertIn(R + '/docs/odd"name.md', paths, "escaped quote; a failed open still counts")
        self.assertIn("/etc/ld.so.preload", paths)
        self.assertNotIn(R + "/test-output/client/out.json", paths, "a write is no input")
        self.assertNotIn(R + "/target/tmp/x", paths, "mkdir is no read")
        self.assertNotIn(R + "/docs/gone.md", paths, "unlink is no read")
        self.assertNotIn("", paths)
        lists = [p for p, _, l in got if l]
        self.assertEqual(lists, [R + "/assets/areas"])
        self.assertEqual(ct.parse_meta(META)["crate"], "ocw-client")
        self.assertEqual(ct.parse_meta(META)["args"], ["--exact", "kiosk::tests::env", "--nocapture"])

    def test_summary_maps_reads_to_the_crate(self):
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:
            d = Path(t)
            (d / "1-1.meta").write_text(META)
            (d / "1-1.trace").write_text(SAMPLE)
            # a process without CARGO_PKG_NAME is keyed by its directory
            (d / "2-2.meta").write_text("crate=\nmanifest=\ncwd=%s/crates/ocw-sim\nbin=x\n" % R)
            (d / "2-2.trace").write_text('9 openat(AT_FDCWD<%s/crates/ocw-sim>, "../../assets/parts.toml", O_RDONLY) = 3\n' % R)
            (d / "3-3.meta").write_text(META)  # its trace is missing: skipped
            s = ct.summarise(d, R)
        self.assertEqual(s["processes"], 2)
        c = s["crates"]["ocw-client"]
        self.assertEqual(c["scripts/kiosk.env"], "read")
        self.assertEqual(c["assets/areas"], "list")
        self.assertEqual(c["assets/areas/europe.toml"], "read")
        self.assertEqual(c["crates/ocw-sim/test-data/ride.fit"], "read")
        self.assertEqual(c["data/pilot/vaduz.ocwpkg"], "read", "untracked files are dropped later, by the tree")
        self.assertNotIn("crates/ocw-client/tests/data/route.gpx", c, "the crate's own folder")
        self.assertFalse(any(k.startswith("target/") for k in c), "target/")
        self.assertFalse(any(k.startswith("/") or k.startswith("..") for k in c), "outside the checkout")
        self.assertEqual(s["crates"]["?cwd:crates/ocw-sim"], {"assets/parts.toml": "read"})

    def test_output_markers(self):
        s = {"crates": {"a": {"x": "read"}}, "processes": 1}
        text = "Compiling\n@@tests-exit 0\n" + ct.MARK + json.dumps(s) + "\n"
        self.assertEqual(ct.parse_output(text), (s, 0))
        self.assertEqual(ct.parse_output("remote.sh: lost\n"), (None, None))

    def test_the_always_tests_are_not_traced(self):
        f = ct.exclude_always([{"crate": "a", "filter": "binary(x) | test(y)"}, {"crate": "b", "filter": "binary(z)"}])
        self.assertEqual(f, "not ((package(a) & (binary(x) | test(y))) | (package(b) & (binary(z))))")
        self.assertEqual(ct.exclude_always([]), "all()")
        cmd = ct.remote_command(f)
        self.assertIn("RUNNER=$PWD/scripts/check-trace-runner.sh", cmd)
        self.assertIn("cargo nextest run --workspace --no-fail-fast -E '%s'" % f, cmd)
        self.assertIn("@@tests-exit", cmd)
        self.assertIn("check_trace.py collect", cmd)


class CompareTest(Workspace):
    """The scratch workspace of test_check_fingerprints: core <- mid <- leaf
    (leaf also reads assets/leaf.toml); web <- leaf; other alone; scripts/
    and docs/ untested; assets/unlisted.toml is in the rest."""

    def snap(self):
        snap = cf.Snapshot(mc.tree_hash(self.repo), self.repo)
        return snap, cf.Fingerprints(snap)

    def test_known_and_unknown_reads(self):
        self.write("docs/a.md", "a\n")
        self.write("docs/b.md", "b\n")
        snap, fps = self.snap()
        summary = {"crates": {
            "leaf": {
                "assets/leaf.toml": "read",          # its [inputs]
                "crates/core/src/lib.rs": "read",     # a crate of its closure
                "assets/unlisted.toml": "read",       # the rest: any change runs everything
                "Cargo.lock": "read",                 # global
                "data/pilot/x.ocwpkg": "read",        # not tracked: machine data
                "crates/other/src/lib.rs": "read",    # not in its closure
                "scripts/tool.sh": "read",            # untested
                "docs": "list",                       # a listed folder of untested files
                "docs/a.md": "read",                  # inside the listed folder: one entry
                "crates": "read",                     # a folder only stat'ed: nothing
            },
            "web": {"assets/leaf.toml": "read"},      # through leaf, its dependency
            "?cwd:crates/mid": {"scripts/tool.sh": "read"},
            "?cwd:elsewhere": {"scripts/tool.sh": "read"},  # no crate: not compared
        }, "processes": 3}
        u = ct.unknown_reads(snap, fps, summary)
        self.assertEqual(sorted(u), ["leaf", "mid"])
        self.assertEqual(u["leaf"], [("crates/other/src/lib.rs", ["crates/other/src/lib.rs"]),
                                     ("docs/**", ["docs/a.md", "docs/b.md"]),
                                     ("scripts/tool.sh", ["scripts/tool.sh"])])
        self.assertEqual(u["mid"], [("scripts/tool.sh", ["scripts/tool.sh"])])
        self.assertEqual(ct.verdict(u, 0)[:2], (1, "FAIL"))
        sug = ct.suggestion(snap, u)
        self.assertIn('leaf = ["assets/leaf.toml", "crates/other/src/lib.rs", "docs/**", "scripts/tool.sh"]', sug)
        self.assertIn('mid = ["scripts/tool.sh"]', sug)

    def test_verdicts(self):
        self.assertEqual(ct.verdict({}, 0)[:2], (0, "PASS"))
        self.assertEqual(ct.verdict({}, 100)[:2], (1, "FAIL"), "failed tests may not have read their files")
        self.assertEqual(ct.verdict({}, None)[:2], (2, "INCOMPLETE"))

    def test_update_writes_the_file_and_then_everything_is_known(self):
        snap, fps = self.snap()
        summary = {"crates": {"leaf": {"scripts/tool.sh": "read"}, "mid": {"SPECIFICATION.md": "read"}}}
        u = ct.unknown_reads(snap, fps, summary)
        self.assertEqual(sorted(u), ["leaf", "mid"])
        path = self.repo / cf.INPUTS_FILE
        added = ct.apply_update(path, u)
        self.assertEqual(added, {"leaf": ["scripts/tool.sh"], "mid": ["SPECIFICATION.md"]})
        text = path.read_text()
        self.assertIn('leaf = ["assets/leaf.toml", "scripts/tool.sh"]', text)
        self.assertIn('mid = ["SPECIFICATION.md"]', text)
        self.assertIn("[[always]]", text, "the rest of the file stays")
        snap, fps = self.snap()
        self.assertEqual(ct.unknown_reads(snap, fps, summary), {})
        self.assertEqual(ct.apply_update(path, u), added)
        self.assertEqual(path.read_text(), text, "a second update changes nothing")

    def test_update_of_a_multi_line_array_keeps_comments(self):
        text = ('[global]\npaths = ["Cargo.lock"]\n\n# what crates read\n[inputs]\nalpha = [\n    "a/one",\n'
                '    # a comment\n    "a/two"\n]\nbeta = ["b"]\n\n# always tests\n[[always]]\ncrate = "alpha"\n')
        new = ct.update_inputs(text, {"alpha": ["a/three", "a/one"], "beta": ["c"], "gamma": ["g/**"]})
        t = cf.tomllib.loads(new)
        self.assertEqual(t["inputs"]["alpha"], ["a/one", "a/two", "a/three"])
        self.assertEqual(t["inputs"]["beta"], ["b", "c"])
        self.assertEqual(t["inputs"]["gamma"], ["g/**"])
        self.assertEqual(t["always"], [{"crate": "alpha"}])
        self.assertIn("    # a comment\n", new)
        self.assertLess(new.index("gamma"), new.index("# always tests"), "a new entry stays in [inputs]")

    def test_the_real_inputs_file_takes_an_update(self):
        text = (cf.ROOT / cf.INPUTS_FILE).read_text()
        new = ct.update_inputs(text, {"ocw-client": ["docs/x.md"], "ocw-core": ["docs/y.md"]})
        t = cf.tomllib.loads(new)
        self.assertEqual(t["inputs"]["ocw-client"][-1], "docs/x.md")
        self.assertEqual(t["inputs"]["ocw-core"], ["docs/y.md"])
        self.assertEqual(len(t["always"]), len(cf.tomllib.loads(text)["always"]))


NEXTEST_OUT = """    Starting 40 tests across 6 binaries
        PASS [   0.015s] ( 1/40) leaf tests::fine
        FAIL [   0.020s] ( 2/40) leaf::loopback tests::reads_a_file
     SIGSEGV [   0.020s] ( 3/40) web tests::crash
        FAIL [   0.020s] ( 4/40) leaf::loopback tests::reads_a_file
────────────
     Summary [   0.044s] 40 tests run: 37 passed, 3 failed
"""
CARGO_TEST_OUT = """     Running unittests src/lib.rs (target/debug/deps/mid-0123456789abcdef)
test result: ok. 3 passed; 0 failed
     Running tests/x.rs (target/debug/deps/x-0123456789abcdef)
     Running unittests src/lib.rs (target/debug/deps/core-0123456789abcdef)
test result: FAILED. 1 passed; 1 failed
   Doc-tests other
test result: FAILED. 0 passed; 1 failed
"""


class SkipBugTest(Workspace):
    def run_plan(self, force):
        members = mc.workspace_members(self.repo)
        pl = {"marge": ["lint", "tests-a", "voice"], "leela": ["wasm", "tests-b"]}
        return mc.fingerprint_plan(mc.tree_hash(self.repo), members, pl, self.rdir, root=self.repo, force=force)

    def test_failed_crates_from_the_output(self):
        names = {"leaf", "web", "mid", "core", "other"}
        self.assertEqual(mc.failed_crates(NEXTEST_OUT, names), {"leaf": ["tests::reads_a_file"], "web": ["tests::crash"]})
        self.assertEqual(mc.failed_crates(CARGO_TEST_OUT, names), {"core": [], "other": []})
        self.assertEqual(mc.failed_crates("error: could not compile `mid` (lib test) due to 2 errors", names), {"mid": []})
        self.assertEqual(mc.failed_crates("error: could not compile `serde`", names), {})

    def test_step_texts(self):
        t = "sync\nfmt ok\n@@step lint/fmt 0 3\nwarning\nerror: could not compile `mid`\n@@step lint/clippy 101 9\n"
        self.assertEqual(mc.step_texts(t), {"lint/fmt": "sync\nfmt ok", "lint/clippy": "warning\nerror: could not compile `mid`"})

    def test_a_failure_with_the_fingerprint_of_a_pass_is_a_skip_bug(self):
        # a skipping run passed everything (records per fingerprint) ...
        parts, covers, sel, fps = self.run_plan(False)
        rows = [{"part": p, "machine": "leela" if p in ("wasm", "tests-b") else "marge",
                 "steps": [{"step": s, "exit": 0, "seconds": 1} for s, _ in st]} for p, st in parts.items()]
        mc.record_passes(rows, covers, self.rdir, fps, {"tree": "T1", "head": "h1", "branch": "agent-x", "time": "t1"})
        fp_leaf = fps.fp["leaf"]
        self.assertTrue(cf.find_pass(self.rdir, "linux", "tests", "leaf", fp_leaf))
        # ... the nightly full run of the same tree fails in leaf and web, and the wasm check
        parts, covers, sel, fps = self.run_plan(True)
        rows = [{"part": "tests-b", "machine": "leela", "steps": [{"step": "tests", "exit": 100, "seconds": 9}]},
                {"part": "wasm", "machine": "leela", "steps": [{"step": "test-wasm", "exit": 2, "seconds": 1}]},
                {"part": "lint", "machine": "marge", "steps": [{"step": "clippy", "exit": 101, "seconds": 1}]}]
        texts = {("leela", "tests-b/tests"): NEXTEST_OUT, ("marge", "lint/clippy"): "error: something else"}
        bugs = mc.skip_bugs(rows, covers, texts, self.rdir, {"tree": "T2", "head": "h2", "branch": "HEAD",
                                                             "time": "t2", "kind": "nightly", "logs": {}})
        got = sorted((b["kind"], b["name"], b["platform"]) for b in bugs)
        self.assertEqual(got, [("tests", "leaf", "linux"), ("tests", "web", "linux"), ("wasm", "wasm", "wasm32")],
                         "clippy failed without naming a crate: not pinned on one")
        leaf = next(b for b in bugs if b["name"] == "leaf")
        self.assertEqual(leaf["fp"], fp_leaf)
        self.assertEqual(leaf["tests"], ["tests::reads_a_file"])
        self.assertEqual(leaf["pass"]["branch"], "agent-x")
        self.assertFalse(leaf["same_tree"])
        self.assertIn("an input the fingerprint misses", leaf["cause"])
        self.assertEqual(leaf["run"]["kind"], "nightly")
        # their passes are dropped: the next skipping check runs them
        self.assertIsNone(cf.find_pass(self.rdir, "linux", "tests", "leaf", fp_leaf))
        self.assertTrue(cf.find_pass(self.rdir, "linux", "tests", "mid", fps.fp["mid"]), "a crate that passed keeps its pass")
        _, _, sel, _ = self.run_plan(False)
        runs = {n for n, a, *_ in sel["tests"] if a == "run"}
        self.assertEqual(runs, {"leaf", "web"})
        # the alarm file
        p = mc.append_skip_bugs(bugs, self.rdir)
        lines = [json.loads(l) for l in p.read_text().splitlines()]
        self.assertEqual(len(lines), 3)
        # a second failure finds no pass any more: no second alarm
        self.assertEqual(mc.skip_bugs(rows, covers, texts, self.rdir, {"tree": "T2"}), [])

    def test_a_unit_without_a_pass_is_no_skip_bug(self):
        parts, covers, sel, fps = self.run_plan(True)
        rows = [{"part": "tests-b", "machine": "leela", "steps": [{"step": "tests", "exit": 100, "seconds": 9}]}]
        self.assertEqual(mc.skip_bugs(rows, covers, {("leela", "tests-b/tests"): NEXTEST_OUT}, self.rdir, {}), [])


class NightlyTest(unittest.TestCase):
    def test_the_nightly_plan_takes_one_linux_machine_and_the_mac(self):
        # Nightly takes just the first Linux machine. If it lacks the
        # voice toolchain, keep that step visible there so it fails clearly.
        self.assertEqual(mc.nightly_plan(True, ["leela", "marge"]),
                         {"macos": ["lint", "wasm"], "leela": ["tests-a", "tests-b", "voice"]})
        self.assertEqual(mc.nightly_plan(True, ["marge", "leela"]),
                         {"macos": ["lint", "wasm"], "marge": ["tests-a", "tests-b", "voice"]})
        self.assertEqual(mc.nightly_plan(False, ["leela", "marge"]),
                         {"leela": ["tests-a", "tests-b", "lint", "wasm", "voice"]})

    def test_the_script_tests_of_make_test_unit_run_in_every_check(self):
        mk = (mc.ROOT / "Makefile").read_text()
        body = mk.split("\ntest-unit:", 1)[1].split("\n\n", 1)[0]
        extra = " ".join(c for _, c in mc.EXTRA_A + mc.EXTRA_B)
        for line in body.splitlines()[1:]:
            line = line.strip()
            if line.startswith("python3 scripts/") or line.startswith("scripts/"):
                self.assertIn(line, extra, "make test-unit runs %s: add it to EXTRA_A" % line)
        self.assertIn("python3 scripts/test_two_pass.py", extra)
        members = {"x": {"lib": True}}
        steps = dict(mc.selective_tests_steps(["x"], [], [], members, mc.EXTRA_A))
        self.assertIn("two-pass", steps, "runs although no crate does")


if __name__ == "__main__":
    unittest.main()
