#!/usr/bin/env python3
"""The full check of a tree, split across the build machines and run in
parallel (spec 11.2 *Faster merges*, decided 2026-12-15). Run from deb by
scripts/merge-check.sh in the checkout (worktree) to check.

Parts (each a sequence of steps; every step runs even if one before failed):
  lint     cargo fmt --check, clippy (plain and with the voice feature), the
           spec lint (spec_questions.py lint)
  tests-a  the unit tests of half of the workspace's crates (TESTS_A) and
           scripts/test-world-patches.sh
  tests-b  the other half (TESTS_B) and the browser app's WebXR module
  wasm     make test-wasm, make test-web-build
Tests run with `cargo nextest run` where it is installed (`make deps-nextest`)
plus `cargo test --doc` (nextest skips doctests), else `cargo test`.

Machines: the Mac takes lint and wasm when it is online, enabled and its
build slot is free (CLAUDE.md: platform-independent checks on the Mac).
The Linux machines are not chosen at the start (decision 2026-12-18): a
merge check (--merge) waits for a free merge slot and takes the Linux
machine (marge, leela, ct5000 or ocw-ibg-build, enabled and online; leela's battery guard
applies; ct5000 and ocw-ibg-build have a slow link to deb, but only the tree delta goes
there and a small summary comes back)
whose slot frees first for BOTH test halves; lint and wasm, when the Mac is
not free, take the next free merge slot of another machine (a single Linux
machine runs them after the tests). The check polls the dashboard's queue
(no ssh) every POLL_S = 30 s and shows as waiting (kind merge, state waiting
task marker) on every candidate machine until each part has its machine;
other waiting checks go first in the order they started. Without the
dashboard, and for non-merge runs, the plan is made at the start (the
machines least busy first). Parts on one machine run one after the other in
one remote.sh run.

--merge (merge agents): the runs use the warm checkout REPO-merge and the
merge slot (OCW_REMOTE_MERGE=1) at normal priority on Linux; the Mac keeps
the priority of its dashboard card (the user's computer; normal since
2026-12-18). Without --merge the
runs use the branch's own checkouts and slots, like any remote.sh run.

Records (the skip rule): every result is written to the main checkout's
test-output/checks/<tree>.json, keyed by the git tree hash of the checked
tree (the working tree with uncommitted and untracked, not ignored files).
Before running, the script looks there:
  * the same tree passed before (the branch's own check, a fast-forward or
    a merge whose tree is the checked branch's tree): nothing to run;
  * a parent of HEAD (the merged branch, main) or --base REF passed and the
    tree differs from it only in documentation (DOC_PATHS): only the spec
    lint runs;
  * else the check of what changed (spec 11.2 *Only what changed*,
    scripts/check_fingerprints.py): every crate has a fingerprint (its
    sources, its workspace dependencies' sources, the extra files of
    tools/checks/test-inputs.toml, the global files); a crate's tests run
    only if its fingerprint has no pass on the part's platform, clippy (the
    whole workspace, as before) only if a crate's clippy fingerprint has
    none, the voice clippy, the wasm check, the web build and the WebXR test
    only if their crates' fingerprint has none. fmt, the spec lint, the
    world-patches test and the [[always]] tests run every time. Every pass
    is recorded per fingerprint, kind and platform in
    test-output/checks/passes/. --force runs everything (and records it).
Exit 0 only if every part passed (or the tree was already checked).

Full disks (spec 11.2 *No new jobs on a full disk*, scripts/disk_room.py): a
machine whose checkouts' disk is low gets no part and is not the merge lane
while another has room (--machines is taken as given). A failed check whose
every failed part ran out of disk space exits 75 (a machine problem, not a
test failure; the merge queue runs it once more elsewhere).

A step its machine cannot run (NEEDS: a browser that does not start there,
no Node.js) counts as not run, never as passed: it is said, and the step runs
again on a machine that can (marge, the Mac or leela; rerun_skipped). Where
none can, the check ends with 75 and records no pass of the tree.

--nightly (stage 2, P2 (c); scripts/check-nightly.sh runs it at origin/main):
the full check without skipping, on the least busy of marge, leela and
ocw-ibg-build (on equal load the `heavy = true` machine; both test halves there) plus the Mac's parts (lint, wasm) when it is online, in
the warm checkouts REPO-nightly; passes are recorded as usual. The skip-bug
alarm (every run): a unit that fails while a pass of the same fingerprint,
kind and platform is recorded – a skipping run would have reused that pass –
is written to test-output/checks/skip-bugs.jsonl (shown on the build
dashboard) and its pass is dropped, so the next check runs it. Same tree:
flaky or machine data; another tree: an input the fingerprint misses (or
flaky). The result of a nightly run is in test-output/checks/nightly/.
"""

import argparse
import datetime
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_fingerprints as cf  # noqa: E402
import disk_room  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent

# The split of the workspace's crates for the two test halves, balanced by
# what they build: each half has some of the Bevy apps. A crate missing here
# (a new workspace member) is tested in tests-b and named in the output;
# test_merge_check.py fails until it is added to one of the lists.
TESTS_A = [
    "ocw-desktop", "ocw-render", "ocw-portrait", "ocw-spike", "world-builder", "ocw-worldgen",
    "ocw-assets", "ocw-fit", "ocw-voice", "ocw-xr-openxr", "ocw-winres", "ocw-bridge",
    "ocw-test-issuer", "ocw-auth", "ocw-account-api", "ocw-map", "ocw-diagnostics", "ocw-heap-map",
]
TESTS_B = [
    "ocw-web", "ocw-workshop", "ocw-studio", "ocw-ui", "ocw-client", "ocw-server", "ocw-bot",
    "ocw-world", "ocw-sim", "ocw-core", "ocw-protocol", "ocw-devices", "ocw-worldstore",
    "ocw-sky", "ocw-weather", "ocw-audio", "ocw-edit", "ocw-xr", "ocw-notices", "ocw-uninstall",
]
# Extra steps of `make test-unit` besides `cargo test --workspace`.
# The script tests of `make test-unit` run in every check (they are in no
# crate, so no fingerprint skips them).
EXTRA_A = [("world-patches", "scripts/test-world-patches.sh"), ("two-pass", "python3 scripts/test_two_pass.py"),
           ("kiosk-macos", "python3 scripts/test_ocw_kiosk_macos.py"),
           ("flash-detect", "python3 scripts/test_flash_detect.py"),
           ("workshop-scene-check", "python3 scripts/test_workshop_scene_check.py"),
           ("hdr-shot", "python3 scripts/test_hdr_shot.py"),
           ("colour-grade", "python3 scripts/test_colour_grade.py"),
           ("colour-fit", "python3 scripts/test_colour_fit.py"),
           ("compare-looks", "python3 scripts/test_compare_looks.py"),
           ("look-diff", "python3 scripts/test_look_diff.py"),
           ("earth-place", "python3 scripts/test_earth_place.py"),
           ("web-xr-start", "python3 scripts/test_web_xr_start.py"),
           ("web-junction", "python3 scripts/test_web_junction.py"),
           ("web-old-maps", "python3 scripts/test_web_old_maps.py"),
           ("web-light", "python3 scripts/test_web_light_rules.py"),
           ("web-log-store", "python3 scripts/test_web_log_store.py"),
           ("web-first-vertex", "python3 scripts/test_web_first_vertex.py"),
           ("ocw-profile", "python3 scripts/test_ocw_profile.py"),
           ("ocw-monitor", "python3 scripts/test_ocw_monitor.py"),
           ("windows-installer", "python3 scripts/test_windows_installer.py"),
           ("spec-version", "python3 scripts/test_spec_version.py"),
           ("merge-queue", "python3 scripts/test_merge_queue.py && python3 tools/build-dashboard/test_merge_queue_runner.py")]
# Steps that need something not every machine has. Without it the step ends
# with SKIPPED (scripts/web_browser.py, OCW_SKIP_EXIT): that is no pass, and
# rerun_skipped() runs the step again on a machine that has it.
NEEDS = {"web-junction": "browser", "web-old-maps": "browser", "web-xr-start": "node", "web-light": "node",
         "web-log-store": "node", "web-first-vertex": "node"}
NEED_TEXT = {"browser": "a browser that starts (Playwright with WebKit, the pinned Chromium)", "node": "Node.js"}
# Who has it: Playwright's WebKit does not start on leela (missing system
# libraries), the Mac has no Node.js, the small and the headless builders neither.
NEED_HOSTS = {"browser": ("marge", "macos"), "node": ("marge", "leela")}
SKIPPED = 77
RERUN_PART = "elsewhere"
EXTRA_B = [("webxr", "cargo test -p ocw-web --features webxr --lib webxr")]

# A tree that differs from a checked one only here needs only the spec lint:
# the top-level Markdown files and docs/ (no build or test reads them; the
# CREDITS.md / README.md files elsewhere can be read by tests and are not
# in it).
DOC_PATHS = re.compile(r"^(?:[^/]+\.md|docs/.+)$")

# The Linux build machines, in the fixed order that breaks ties (after marge and
# leela the big builders with a slow link to deb: a merge check only ever sends
# them the tree delta and gets a small summary back; ct5000 before ocw-ibg-build,
# whose world builds it takes over; paris, 8 threads and 16 GB without a GPU,
# comes last on equal load).
LINUX = ("marge", "leela", "ct5000", "ocw-ibg-build", "paris")
MAC = "macos"
PLATFORMS = {MAC: "macos", "marge": "linux", "leela": "linux", "ct5000": "linux", "ocw-ibg-build": "linux", "paris": "linux"}


def platform(machine: str) -> str:
    return PLATFORMS.get(machine, "linux")
DASHBOARD = os.environ.get("OCW_DASHBOARD_URL", "http://127.0.0.1:8765")

# A check that failed only because a disk was full (EX_TEMPFAIL).
EXIT_MACHINE = 75
# os error 112 is Windows' ERROR_DISK_FULL; on Linux it is "Host is down".
DISK_FULL = re.compile(r"No space left on device|not enough space on the disk|(?<!Host is down )\(os error 112\)")
# remote.sh gave a run up because the machine stayed short of memory (spec 11.2
# *Memory guard*): nothing was run, so no test result either. A job ended for
# passing its ceiling is a failure (the change may need too much memory).
MEMORY_SHORT = re.compile(r"^remote\.sh: gave up: still short of memory", re.M)
# The line the merge queue reads the full machines from.
MACHINE_PROBLEM = "merge-check: machine-problem disk-full:"
# The line it reads the steps from that no machine could run (exit 75 too).
NOT_RUN = "merge-check: machine-problem not-run:"

SPEC_LINT = ("python3 tools/build-dashboard/spec_questions.py lint SPECIFICATION.md"
             " && python3 scripts/spec_version.py lint SPECIFICATION.md")
# The landed tree of a merge and main (the nightly run): no `| next |` row left
# (spec 11.2 *The merge queue*, stage 1).
SPEC_LINT_STRICT = SPEC_LINT + " --strict"
VOICE_CARGO = "cargo clippy --workspace --all-targets --features ocw-desktop/voice -- -D warnings"
# scripts/find-clang.sh finds clang / clang++ >= 21 (or Apple clang) and checks it compiles <algorithm>;
# without one it exits 1 with what to install.
VOICE_CLIPPY = 'cc=$(scripts/find-clang.sh) || exit 1; env $cc ' + VOICE_CARGO
# Windows (PowerShell, for remote.sh runs there; not part of merge checks): LLVM's bin as LIBCLANG_PATH.
VOICE_CLIPPY_WIN = (
    "$llvm = 'C:\\Program Files\\LLVM\\bin'; "
    "if (-not (Test-Path \"$llvm\\libclang.dll\")) { Write-Error 'voice: needs LLVM (winget install --id LLVM.LLVM -e)'; exit 1 }; "
    "$env:LIBCLANG_PATH = $llvm; " + VOICE_CARGO
)


# ---------------------------------------------------------------------------
# Workspace
# ---------------------------------------------------------------------------


def git(*args, cwd=ROOT, env=None, check=True) -> str:
    r = subprocess.run(["git", *args], cwd=cwd, env=env, capture_output=True, text=True)
    if check and r.returncode != 0:
        raise RuntimeError("git %s: %s" % (" ".join(args), r.stderr.strip()))
    return r.stdout.strip()


def workspace_members(root: Path = ROOT) -> dict:
    """package name -> {"dir", "lib"} of every member of the workspace."""
    text = (root / "Cargo.toml").read_text()
    m = re.search(r"^\[workspace\].*?^members\s*=\s*\[(.*?)\]", text, re.S | re.M)
    if not m:
        raise RuntimeError("no [workspace] members in Cargo.toml")
    out = {}
    for d in re.findall(r'"([^"]+)"', re.sub(r"#.*", "", m.group(1))):
        toml = (root / d / "Cargo.toml").read_text()
        pkg = re.search(r"^\[package\][^\[]*?^name\s*=\s*\"([^\"]+)\"", toml, re.S | re.M)
        if not pkg:
            raise RuntimeError("no package name in %s/Cargo.toml" % d)
        lib = (root / d / "src" / "lib.rs").is_file() or re.search(r"^\[lib\]", toml, re.M) is not None
        out[pkg.group(1)] = {"dir": d, "lib": lib}
    return out


def halves(members: dict):
    """(tests-a crates, tests-b crates, crates in neither list)."""
    a = [c for c in TESTS_A if c in members]
    b = [c for c in TESTS_B if c in members]
    new = sorted(set(members) - set(TESTS_A) - set(TESTS_B))
    return a, b + new, new


def tests_steps(crates: list, members: dict, extra: list) -> list:
    """The steps of a test half: nextest + doctests where nextest is
    installed, else cargo test (doctests included); then the extra steps."""
    ps = " ".join("-p " + c for c in crates)
    libs = " ".join("-p " + c for c in crates if members[c]["lib"])
    doc = ("cargo test --doc --no-fail-fast %s" % libs) if libs else "true"
    run = ("if cargo nextest --version >/dev/null 2>&1; then "
           "cargo nextest run --no-fail-fast %s; ocw_t=$?; %s || ocw_t=1; exit $ocw_t; "
           "else echo 'merge-check: cargo-nextest not installed here, cargo test instead (make deps-nextest)' >&2; "
           "cargo test --no-fail-fast %s; fi" % (ps, doc, ps))
    return [("tests", run)] + list(extra)


def selective_tests_steps(half: list, run: list, always: list, members: dict, extra: list) -> list:
    """The steps of a test half that runs only some crates: the half's
    crates are built as in the full check (the same feature unification,
    so a warm checkout's builds are reused), nextest runs the tests of the
    crates in `run` and the [[always]] filters (crate, filterset); doctests
    of the `run` crates. Without nextest: cargo test of those crates."""
    run = [c for c in half if c in run]
    always = [(c, f) for c, f in always if c in half and c not in run]
    if not run and not always:
        return list(extra)
    ps = " ".join("-p " + c for c in half)
    if set(run) == set(half):
        flt = ""
    else:
        expr = " | ".join(["package(%s)" % c for c in run] + ["(package(%s) & (%s))" % (c, f) for c, f in always])
        flt = " -E '%s'" % expr
    libs = " ".join("-p " + c for c in run if members[c]["lib"])
    doc = ("cargo test --doc --no-fail-fast %s" % libs) if libs else "true"
    some = " ".join("-p " + c for c in sorted(set(run) | {c for c, _ in always}))
    cmd = ("if cargo nextest --version >/dev/null 2>&1; then "
           "cargo nextest run --no-fail-fast --no-tests=warn %s%s; ocw_t=$?; %s || ocw_t=1; exit $ocw_t; "
           "else echo 'merge-check: cargo-nextest not installed here, cargo test instead (make deps-nextest)' >&2; "
           "cargo test --no-fail-fast %s; fi" % (ps, flt, doc, some))
    return [("tests", cmd)] + list(extra)


def parts(members: dict) -> dict:
    a, b, _ = halves(members)
    return {
        "lint": [("fmt", "cargo fmt --all -- --check"),
                 ("clippy", "cargo clippy --workspace --all-targets -- -D warnings"),
                 ("spec-lint", SPEC_LINT)],
        # the voice build needs clang-21 (marge, the Mac): its own part, planned there
        "voice": [("clippy-voice", VOICE_CLIPPY)],
        "tests-a": tests_steps(a, members, EXTRA_A),
        "tests-b": tests_steps(b, members, EXTRA_B),
        "wasm": [("test-wasm", "make test-wasm"), ("test-web-build", "make test-web-build")],
    }


SWEEP = "scripts/sweep_target.py"
# What the dashboard shows for this check's jobs (OCW_REMOTE_LABEL): "merge check BRANCH" etc., set by main().
LABEL = {"prefix": "check"}


def task_label(parts: list, prefix=None) -> str:
    """"merge check BRANCH: tests-a + tests-b" – the label of one machine's run."""
    return "%s: %s" % (prefix or LABEL["prefix"], " + ".join(parts))


def profile_step(name: str) -> str:
    """The shell snippet after a step that prints "@@profile PART/NAME {json}":
    the step's compile times and test times (scripts/build_profile.py profile,
    spec 11.2 *Every run records its profile*). Never changes the exit code."""
    return ("{ command -v python3 >/dev/null 2>&1 && python3 scripts/build_profile.py profile "
            "\"${CARGO_TARGET_DIR:-target}\" $ocw_s %s; } 2>/dev/null || true" % name)


def step_command(name: str, cmd: str) -> str:
    """The step's command; one with NEEDS says SKIPPED where it cannot run
    (a step of node tests runs what needs no Node.js there all the same)."""
    need = NEEDS.get(name.rsplit("/", 1)[-1])
    if need == "browser":
        return "export OCW_SKIP_EXIT=%d; %s" % (SKIPPED, cmd)
    if need == "node":
        return ("%s || exit 1; command -v node >/dev/null 2>&1 || command -v nodejs >/dev/null 2>&1 || "
                "{ echo 'merge-check: no Node.js on this machine: not tested here'; exit %d; }" % (cmd, SKIPPED))
    return cmd


def script(steps: list, sweep: bool = False) -> str:
    """One POSIX shell command (bash on Linux, zsh on the Mac) running the
    steps in order, each in a subshell (so `exit` ends only the step),
    printing "@@step PART/NAME RC SECONDS" after each; exit 1 if one failed
    (a step with NEEDS that ended with SKIPPED did not: part_rows() has it).
    sweep (a warm checkout, spec 11.2 *Warm checkouts stay small*): a stamp
    before the first step, and after the last one (all parts of this
    machine are done, a failed step too) the artifacts of target/ that none
    of the steps touched are deleted; the sweep never changes the exit code."""
    out = ["ocw_rc=0"]
    if sweep:
        out.append("{ command -v python3 >/dev/null 2>&1 && python3 %s stamp target; } || true" % SWEEP)
    for name, cmd in steps:
        out.append("ocw_s=$(date +%%s); ( %s ); ocw_x=$?; echo \"@@step %s $ocw_x $(($(date +%%s) - ocw_s))\"; "
                   "[ $ocw_x = 0 ] %s|| ocw_rc=1; %s"
                   % (step_command(name, cmd), name,
                      "|| [ $ocw_x = %d ] " % SKIPPED if name.rsplit("/", 1)[-1] in NEEDS else "", profile_step(name)))
    if sweep:
        out.append("{ command -v python3 >/dev/null 2>&1 && python3 %s sweep target; } || true" % SWEEP)
    out.append("exit $ocw_rc")
    return "; ".join(out)


# ---------------------------------------------------------------------------
# Tree hashes and records
# ---------------------------------------------------------------------------


def tree_hash(root: Path = ROOT) -> str:
    """The git tree of the working tree as remote.sh syncs it: tracked and
    untracked files, git-ignored ones left out (written with a scratch
    index; the real index is not touched)."""
    idx = Path(git("rev-parse", "--git-path", "index", cwd=root))
    if not idx.is_absolute():
        idx = root / idx
    with tempfile.TemporaryDirectory(prefix="ocw-check-") as t:
        tmp = Path(t) / "index"
        if idx.is_file():
            shutil.copy2(idx, tmp)  # keeps its mtime: git's racy-clean check needs it
        env = dict(os.environ, GIT_INDEX_FILE=str(tmp))
        git("add", "-A", cwd=root, env=env)
        return git("write-tree", cwd=root, env=env)


def main_checkout(root: Path = ROOT) -> Path:
    common = Path(git("rev-parse", "--path-format=absolute", "--git-common-dir", cwd=root))
    return common.parent


def records_dir(root: Path = ROOT) -> Path:
    return Path(os.environ.get("OCW_CHECK_RECORDS") or (main_checkout(root) / "test-output" / "checks"))


def read_record(tree: str, rdir: Path):
    try:
        return json.loads((rdir / (tree + ".json")).read_text())
    except (OSError, ValueError):
        return None


def passed(tree: str, rdir: Path) -> bool:
    r = read_record(tree, rdir)
    return bool(r) and r.get("exit") == 0 and r.get("tree") == tree


def changed_paths(a: str, b: str, root: Path = ROOT) -> list:
    return [p for p in git("diff-tree", "-r", "--name-only", "--no-renames", a, b, cwd=root).splitlines() if p]


def docs_only(paths: list) -> bool:
    return bool(paths) and all(DOC_PATHS.match(p) for p in paths)


def decide(tree: str, bases: list, rdir: Path, root: Path = ROOT, force: bool = False):
    """("skip" | "spec-lint" | "full", the checked tree it relies on or None,
    why). bases: (label, tree) of the trees to compare with."""
    if force:
        return "full", None, "--force"
    if passed(tree, rdir):
        return "skip", tree, "this tree passed its check before (%s)" % read_record(tree, rdir).get("time", "?")
    for label, base in bases:
        if base and base != tree and passed(base, rdir):
            paths = changed_paths(base, tree, root)
            if docs_only(paths):
                return "spec-lint", base, "only documentation changed since the checked tree of %s (%d file(s): %s)" % (
                    label, len(paths), ", ".join(paths[:5]))
    return "full", None, "no passing check of this tree"


def head_bases(root: Path = ROOT, extra=()) -> list:
    """(label, tree) of HEAD's parents (a merge: main and the merged branch)
    and of the --base refs."""
    out = []
    for ref in extra:
        out.append((ref, git("rev-parse", ref + "^{tree}", cwd=root)))
    parents = git("rev-list", "--parents", "-n", "1", "HEAD", cwd=root).split()[1:]
    for i, p in enumerate(parents):
        out.append(("HEAD^%d" % (i + 1), git("rev-parse", p + "^{tree}", cwd=root)))
    out.append(("HEAD", git("rev-parse", "HEAD^{tree}", cwd=root)))
    return out


def write_record(rec: dict, rdir: Path) -> Path:
    rdir.mkdir(parents=True, exist_ok=True)
    p = rdir / (rec["tree"] + ".json")
    tmp = p.with_suffix(".tmp")
    tmp.write_text(json.dumps(rec, indent=1) + "\n")
    tmp.replace(p)
    return p


# ---------------------------------------------------------------------------
# Only what changed: the fingerprint plan
# ---------------------------------------------------------------------------

# check kind -> the part that runs it
KIND_PART = {"clippy": "lint", "clippy-voice": "voice", "wasm": "wasm", "web-build": "wasm", "webxr": "tests-b"}


def kind_platform(kind: str, name: str, part_machine: dict, half_of: dict):
    """The platform a unit's run has in this plan (None: its part is not
    planned)."""
    if kind in ("wasm", "web-build"):
        return "wasm32" if "wasm" in part_machine else None
    part = half_of.get(name) if kind == "tests" else KIND_PART[kind]
    m = part_machine.get(part)
    return platform(m) if m else None


def fingerprint_plan(tree: str, members: dict, pl: dict, rdir: Path, root: Path = ROOT, force: bool = False):
    """(parts with the steps to run, covers, selection rows) for the machine
    plan pl. covers: "part/step" -> [(kind, name, platform, fp, crates)] –
    the units a passing step records. With force everything runs."""
    snap = cf.Snapshot(tree, root)
    fps = cf.Fingerprints(snap)
    us = cf.units(fps)
    a, b, _ = halves(members)
    half_of = {c: "tests-a" for c in a}
    half_of.update({c: "tests-b" for c in b})
    part_machine = {p: m for m, ps in pl.items() for p in ps}
    plat = lambda kind, name: kind_platform(kind, name, part_machine, half_of)  # noqa: E731
    if force:
        sel = {k: [(n, "run", "--force", fp, cs) for n, (fp, cs) in sorted(e.items())] for k, e in us.items()}
    else:
        sel = cf.select(fps, us, rdir, plat)
    runs = {k: [n for n, act, *_ in rows if act == "run"] for k, rows in sel.items()}
    always = [(x["crate"], x.get("filter", "")) for x in snap.cfg["always"]]
    full = parts(members)
    out = {
        "lint": [full["lint"][0]] + ([full["lint"][1]] if runs.get("clippy") else []) + [full["lint"][2]],
        "voice": full["voice"] if runs.get("clippy-voice") else [],
        "tests-a": selective_tests_steps(a, runs.get("tests", []), always, members, EXTRA_A),
        "tests-b": selective_tests_steps(b, runs.get("tests", []), always, members,
                                         EXTRA_B if runs.get("webxr") else []),
        "wasm": ([full["wasm"][0]] if runs.get("wasm") else []) + ([full["wasm"][1]] if runs.get("web-build") else []),
    }
    unit = lambda kind, names: [(kind, n, plat(kind, n), us[kind][n][0], sorted(us[kind][n][1]))  # noqa: E731
                                for n in names if plat(kind, n)]
    covers = {
        "lint/clippy": unit("clippy", sorted(us["clippy"])),  # the whole workspace is linted
        "voice/clippy-voice": unit("clippy-voice", runs.get("clippy-voice", [])),
        "tests-a/tests": unit("tests", [c for c in runs.get("tests", []) if half_of.get(c) == "tests-a"]),
        "tests-b/tests": unit("tests", [c for c in runs.get("tests", []) if half_of.get(c) == "tests-b"]),
        "tests-b/webxr": unit("webxr", runs.get("webxr", [])),
        "wasm/test-wasm": unit("wasm", runs.get("wasm", [])),
        "wasm/test-web-build": unit("web-build", runs.get("web-build", [])),
    }
    return out, covers, sel, fps


def print_selection(sel: dict, always: list) -> None:
    for kind, rows in sel.items():
        n = sum(1 for r in rows if r[1] == "run")
        whys = {(r[1], r[2]) for r in rows}
        if len(whys) == 1:
            act, why = whys.pop()
            print("merge-check: %s: %s %s– %s" % (kind, act, "all %d " % len(rows) if len(rows) > 1 else "", why))
            continue
        print("merge-check: %s: run %d of %d" % (kind, n, len(rows)))
        for name, act, why, *_ in rows:
            print("merge-check:   %-4s %-18s %s" % (act, name, why))
    for c, f in always:
        print("merge-check: always %-18s %s" % (c, f))


def record_passes(results_rows: list, covers: dict, rdir: Path, fps, meta: dict) -> int:
    """Write a pass record for every unit of every passing step."""
    n = 0
    for r in results_rows:
        for st in r["steps"]:
            key = "%s/%s" % (r["part"], st["step"])
            if st["exit"] != 0 or key not in covers:
                continue
            for kind, name, plat, fp, crates in covers[key]:
                cf.write_pass(rdir, plat, kind, name, fp, fps.parts(crates), dict(meta, machine=r["machine"],
                                                                                    seconds=st["seconds"]))
                n += 1
    return n


# ---------------------------------------------------------------------------
# Machines
# ---------------------------------------------------------------------------


def dashboard_status():
    return disk_room.dashboard_status(DASHBOARD)


def remote_enabled(machine: str) -> bool:
    r = subprocess.run([str(ROOT / "scripts" / "remote.sh"), machine, "enabled"], capture_output=True, text=True)
    return r.returncode == 0


def load(m: dict) -> int:
    q = m.get("queue") or {}
    return int(q.get("used", 0)) + int(q.get("waiting", 0)) + len(q.get("merge") or [])


def config_flag(machine: str, key: str) -> bool:
    """`key = true` of the machine in machines.toml (remote.sh MACHINE field KEY)."""
    r = subprocess.run([str(ROOT / "scripts" / "remote.sh"), machine, "field", key], capture_output=True, text=True)
    return r.stdout.strip() == "true"


def heavy_machines(names=LINUX, flag=config_flag) -> tuple:
    """The machines with `heavy = true` (the big builder for CPU-heavy runs)."""
    return tuple(n for n in names if flag(n, "heavy"))


def available(status, enabled=remote_enabled, heavy=()):
    """(Mac usable or not, Linux machines least busy first; on equal load a
    `heavy` machine first, else the fixed order). Without the dashboard: the
    enabled machines, the Mac only if it answers. Machines with a low disk
    are left out while another has room; if all Linux ones are low, only the
    one with the most free space. The Mac with a low disk takes parts only
    when there is no Linux machine."""
    lin = []
    for n in LINUX:
        m = (status or {}).get(n)
        if status is not None and (not m or not m.get("online") or m.get("enabled") is False):
            continue
        if enabled(n):
            lin.append((load(m) if m else 0, 0 if n in heavy else 1, LINUX.index(n), n))
    mac = False
    m = (status or {}).get(MAC)
    if status is not None and m and m.get("online") and m.get("enabled") is not False and enabled(MAC):
        mac = load(m) == 0  # its slot is free (the Mac takes one build at a time)
    names = [n for *_, n in sorted(lin)]
    if names:
        names = disk_room.with_room(names, status)[0]
        mac = mac and not disk_room.low(MAC, status)
    return mac, names


VOICE_HOSTS = ["marge", "ct5000", "ocw-ibg-build", "paris"]  # machines with the voice toolchain (clang-21, on paris since 2026-12-22, on ct5000 since 2026-12-24; ocw-ibg-build passed find-clang and the voice clippy 2026-12-19); the Mac cannot build voice yet


def plan(mac: bool, linux: list) -> dict:
    """machine -> [part, ...]; the voice clippy part runs only where the
    voice toolchain is (marge); without marge it goes to the first Linux
    machine, where it fails clearly (never silently passes)."""
    pl = plan_base(mac, linux)
    # The voice clippy stays on marge's group (the Mac cannot build voice
    # right now: its C++ headers are missing; leela has no clang-21). The Mac
    # can take it back (host = MAC first) once its toolchain is fixed.
    host = next((h for h in VOICE_HOSTS if h in pl), next((m for m in pl if m != MAC), next(iter(pl))))
    pl[host] = pl[host] + ["voice"]
    return pl


def plan_base(mac: bool, linux: list) -> dict:
    if not linux and not mac:
        raise RuntimeError("no build machine available (marge, leela, ct5000, ocw-ibg-build, paris, macos)")
    if not linux:
        return {MAC: ["lint", "wasm", "tests-a", "tests-b"]}
    # One Linux machine (the least busy, linux[0]) takes both test halves;
    # the Mac takes lint and wasm only if it is free right now, else the
    # other Linux machine (if any) does, else the same one after the tests.
    if mac:
        return {MAC: ["lint", "wasm"], linux[0]: ["tests-a", "tests-b"]}
    if len(linux) >= 2:
        return {linux[0]: ["tests-a", "tests-b"], linux[1]: ["lint", "wasm"]}
    return {linux[0]: ["tests-a", "tests-b", "lint", "wasm"]}


# ---------------------------------------------------------------------------
# Running
# ---------------------------------------------------------------------------


def parse_steps(text: str) -> list:
    out = []
    for l in text.splitlines():
        m = re.match(r"^@@step (\S+) (\d+) (\d+)\s*$", l.strip())
        if m:
            out.append({"step": m.group(1), "exit": int(m.group(2)), "seconds": int(m.group(3))})
    return out


POLL_S = 30  # how often a waiting merge check looks at the merge slots again


def linux_candidates(status, enabled=remote_enabled) -> list:
    """The Linux machines a merge check may take, in the fixed order marge,
    leela: enabled in the dashboard (leela's battery guard disables it) and
    online. Without the dashboard: the enabled ones."""
    out = []
    for n in LINUX:
        m = (status or {}).get(n)
        if status is not None and (not m or not m.get("online") or m.get("enabled") is False):
            continue
        if enabled(n):
            out.append(n)
    return out


def merge_busy(status, machine: str) -> bool:
    ms = (((status or {}).get(machine) or {}).get("queue") or {}).get("merge_slot") or {}
    return bool(ms.get("busy"))


def merge_lane(status, enabled=remote_enabled) -> list:
    """The one machine whose merge slot every merge check uses (decision
    2026-12-20, "yes" to one merge at a time; spec 11.2 *One merge lane*):
    marge, or leela while marge is disabled or offline. One lane means one
    merge checks at a time: parallel merge checks made each other merge main
    again and check again (31 checks for 5 landings on 2026-12-20).
    While marge's disk is low the lane is the next machine with room (all
    low: the most free one). A busy merge slot keeps the lane where it is,
    so a change of the disks never starts a second merge check beside a
    running one."""
    cands = linux_candidates(status, enabled)
    if not any(disk_room.low(n, status) for n in cands):
        return cands[:1]
    busy = [n for n in cands if merge_busy(status, n)]
    return busy[:1] or disk_room.with_room(cands, status)[0][:1]


def lane_note(status, lane: list, enabled=remote_enabled):
    """What to say when a low disk decides the lane (None: it does not)."""
    cands = linux_candidates(status, enabled)
    if not lane or not cands or not disk_room.low(cands[0], status):
        return None
    head = cands[0]
    said = "%s's disk is low (%s, %s)" % (head, disk_room.gb(head, status), disk_room.under())
    if lane[0] != head:
        return "%s: the merge lane falls back to %s (%s)" % (said, lane[0], disk_room.gb(lane[0], status))
    why = "its merge check still runs" if merge_busy(status, head) else "no other machine has more room – free space there"
    return "%s: the merge lane stays there, %s" % (said, why)


def merge_slot_free(status, candidates, me: str, exclude=()) -> list:
    """The candidates whose merge slot this merge check (branch `me`) may
    take now, best first: not busy, not claimed (exclude), and fair to older
    waiters: the other merge checks waiting on a candidate (by branch, oldest
    first) take the first free slots before us, so with k older waiters we
    get the free slot number k + 1."""
    free, older = [], set()
    mine = None
    for n in candidates:
        ms = (((status or {}).get(n) or {}).get("queue") or {}).get("merge_slot") or {}
        for w in ms.get("waiting") or []:
            if w.get("branch") == me:
                mine = min(mine, w.get("since") or 0) if mine is not None else (w.get("since") or 0)
        if not ms.get("busy") and n not in exclude:
            free.append(n)
    for n in candidates:
        ms = (((status or {}).get(n) or {}).get("queue") or {}).get("merge_slot") or {}
        for w in ms.get("waiting") or []:
            if w.get("branch") != me and (mine is None or (w.get("since") or 0) <= mine):
                older.add(w.get("branch"))
    return free[len(older):]


def tasks_sh() -> str:
    """Where the task files are: the functions remote.sh uses, in one line."""
    lines = (ROOT / "scripts" / "remote-tasks.sh").read_text().splitlines()
    return "ocw_tmp=/tmp; " + " ".join(l for l in lines if l and not l.startswith("#"))


WAIT_MARKER_SH = tasks_sh() + (
    " d=$(ocw_tasks_dir) || exit 0; umask 022; set -o noclobber; t=$(date +%s); f=$d/$$-$t.json; trap 'rm -f $f $f.tmp' EXIT HUP TERM INT; "
    "printf '{\"v\":1,\"pid\":%s,\"state\":\"waiting\",\"slot\":null,\"start\":%s,\"since\":%s,\"hold\":\"\","
    "\"slots\":0,\"checkout\":\"merge-check-wait\",\"branch\":\"BRANCH\",\"command\":\"merge-check: waits for the first free "
    "merge slot of CANDS\",\"label\":\"merge check BRANCH: waiting for the merge lane\",\"kind\":\"merge\",\"q\":\"merge\",\"share\":1,\"os\":\"linux\"}\n' $$ $t $t >$f; "
    "cat >/dev/null")  # ends (and the trap removes the marker) when the local ssh closes its stdin


class Waiting:
    """The waiting merge check as the dashboard sees it: one task marker
    (kind merge, state waiting) on every candidate machine, kept alive by one
    ssh each (remote.sh MACHINE ssh): the marker is removed when the ssh ends.
    Dropped per machine when a part takes it, all when the check starts."""

    def __init__(self, branch: str, candidates: list, spawn=None):
        self.branch = re.sub(r"[^A-Za-z0-9._/-]", "_", branch)
        self.procs = {}
        spawn = spawn or self._spawn
        for n in candidates:
            try:
                self.procs[n] = spawn(n, WAIT_MARKER_SH.replace("BRANCH", self.branch).replace("CANDS", " or ".join(candidates)))
            except OSError:
                pass

    @staticmethod
    def _spawn(machine, snippet):
        return subprocess.Popen([str(ROOT / "scripts" / "remote.sh"), machine, "ssh", snippet],
                                stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def drop(self, machine=None):
        for n in ([machine] if machine else list(self.procs)):
            p = self.procs.pop(n, None)
            if p is not None:
                try:
                    if getattr(p, "stdin", None):
                        p.stdin.close()  # EOF: the remote marker ends and removes itself
                except OSError:
                    pass
                p.terminate()


class Claims:
    """The Linux machines the parts of one merge check take, each when its
    merge slot frees first (a lock: the test halves choose first, then lint
    and wasm choose another one; spec 11.2 *Faster merges*, 2026-12-18)."""

    def __init__(self, branch, candidates, status_fn, waiting=None, sleep=time.sleep, poll=None, lane=None):
        self.lane = lane or merge_lane  # status -> the machines a merge check may take (tests: without remote.sh)
        self.branch, self.candidates = branch, list(candidates)
        self.status_fn, self.waiting, self.sleep = status_fn, waiting, sleep
        self.poll = POLL_S if poll is None else poll
        self.lock = threading.Lock()
        self.taken = {}
        self.expected = None
        self.noted = None  # the last lane_note() said

    def close(self):
        if self.waiting:
            self.waiting.drop()

    def take(self, who: str, only=None):
        """Block until a machine's merge slot is free; returns its name.
        only: restrict to these machines. Without the dashboard (status
        None): the first candidate not taken."""
        said = 0.0
        while True:
            with self.lock:
                status = self.status_fn()
                lane = self.lane(status) if status is not None else self.candidates
                cands = [c for c in lane if (not only or c in only)]
                note = lane_note(status, lane, lambda n: True) if status is not None else None
                if note and note != self.noted:
                    self.noted = note
                    print("merge-check: " + note, flush=True)
                if status is None:
                    free = [c for c in cands if c not in self.taken.values()]
                else:
                    free = merge_slot_free(status, cands, self.branch, exclude=set(self.taken.values()))
                pick = free[0] if free else None
                if pick:
                    self.taken[who] = pick
                    if self.waiting:
                        self.waiting.drop(pick)
                        if self.expected is not None and len(self.taken) >= self.expected:
                            self.waiting.drop()
                    return pick
            if time.time() - said > 300:
                said = time.time()
                print("merge-check: %s waits for the first free merge slot on %s" % (who, " or ".join(cands or ["(no machine)"])), flush=True)
            self.sleep(self.poll)


def run_machine(machine: str, names: list, all_parts: dict, merge: bool, logdir: Path, tag: str, results: dict,
                checkout=None, merge_slot=None, sweep=None):
    """`merge`: a merge check (merge slot, warm checkout, target sweep). `merge_slot` overrides only
    the slot: True for a merge's docs-only landing check, which takes the merge slot but must not
    sweep the warm checkout's target/ (it builds nothing, so the sweep would empty it).
    `sweep` overrides only the sweep."""
    steps = [("%s/%s" % (p, n), c) for p in names for n, c in all_parts[p]]
    env = dict(os.environ)
    env.pop("OCW_REMOTE_DIR", None)
    env["OCW_REMOTE_LABEL"] = task_label(names)
    if checkout:
        env["OCW_REMOTE_CHECKOUT"] = checkout
    if merge if merge_slot is None else merge_slot:
        env["OCW_REMOTE_MERGE"] = "1"
        if machine != MAC:
            env["OCW_REMOTE_PRIORITY"] = "normal"  # the Mac keeps its dashboard card's priority
    log = logdir / ("%s-%s.log" % (tag, machine))
    t0 = time.time()
    with open(log, "w") as f:
        rc = subprocess.run([str(ROOT / "scripts" / "remote.sh"), machine, "run", script(steps, sweep=bool(merge or checkout) if sweep is None else sweep)],
                            cwd=ROOT, env=env, stdout=f, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL).returncode
    secs = round(time.time() - t0)
    text = log.read_text(errors="replace")
    got = parse_steps(text)
    profs = parse_profiles(text)
    for st in got:
        if st["step"] in profs:
            st["profile"] = profs[st["step"]]
    results[machine] = {"machine": machine, "parts": names, "exit": rc, "seconds": secs, "steps": got,
                        "log": str(log), "texts": step_texts(text),
                        "runner": "nextest" if "merge-check: cargo-nextest not installed" not in text
                        and any(p.startswith("tests") for p in names) else None}
    print("merge-check: %s finished (%s) in %s: exit %d" % (machine, ", ".join(names), fmt(secs), rc), flush=True)


def skipped_steps(results: dict) -> dict:
    """"PART/STEP" -> the machines that skipped it, of the steps that ran on none."""
    skip, ran = {}, set()
    for m, r in results.items():
        for st in r["steps"]:
            step = st["step"].split("/", 1)[1]
            if step in NEEDS and st["exit"] == SKIPPED:
                skip.setdefault(step, []).append(m)
            else:
                ran.add(step)
    return {s: ms for s, ms in skip.items() if s not in ran}


def rerun_hosts(need: str, status, tried, enabled=remote_enabled) -> list:
    """The machines that have `need`, least busy first: enabled, online, not
    tried yet; one with a low disk only when no other is left."""
    out = []
    for i, n in enumerate(NEED_HOSTS[need]):
        m = (status or {}).get(n)
        if n in tried or status is not None and (not m or not m.get("online") or m.get("enabled") is False):
            continue
        if enabled(n):
            out.append((disk_room.low(n, status), load(m) if m else 0, i, n))
    return [n for *_, n in sorted(out)]


def rerun_skipped(results: dict, all_parts: dict, run, status_fn=None, enabled=remote_enabled) -> None:
    """Run every step again that its machine had to skip (NEEDS), on one that
    can: run(machine, part name, {part name: steps}) -> that run's result, added
    to `results`. What is skipped there too goes to the next; what nobody can
    run stays skipped (unrun_steps(), verdict())."""
    commands = {n: c for steps in all_parts.values() for n, c in steps}
    tried = {}
    while True:
        todo = skipped_steps(results)
        for s, ms in todo.items():
            tried.setdefault(NEEDS[s], set()).update(ms)
        status = (status_fn or dashboard_status)() if todo else None
        for need in sorted({NEEDS[s] for s in todo}):
            hosts = rerun_hosts(need, status, tried[need], enabled)
            if hosts:
                break
        else:
            return
        host, names = hosts[0], sorted(s for s in todo if NEEDS[s] == need)
        tried[need].add(host)
        print("merge-check: %s could not run on %s (it needs %s): running it on %s"
              % (", ".join(names), ", ".join(sorted({m for s in names for m in todo[s]})), NEED_TEXT[need], host), flush=True)
        got = run(host, RERUN_PART, {RERUN_PART: [(s, commands[s]) for s in names]})
        if got["steps"]:
            add_result(results, got)
        else:  # not reachable, short of memory, …: no test result
            print("merge-check: nothing was run on %s (exit %s), log %s" % (host, got["exit"], got["log"]), flush=True)


def add_result(results: dict, new: dict) -> None:
    """A second run's result on a machine that may already have one."""
    old = results.get(new["machine"])
    if old is None:
        results[new["machine"]] = new
        return
    old["parts"] = old["parts"] + [p for p in new["parts"] if p not in old["parts"]]
    # a step run there again (a flaky connection) replaces nothing: each step runs once per machine
    old["steps"] = old["steps"] + new["steps"]
    old["texts"] = {**(old.get("texts") or {}), **(new.get("texts") or {})}
    old["seconds"] = (old["seconds"] or 0) + (new["seconds"] or 0)
    old["exit"] = old["exit"] or new["exit"]
    try:
        with open(old["log"], "a") as f:
            f.write("\n" + Path(new["log"]).read_text(errors="replace"))
    except (KeyError, OSError):
        pass


def dynamic_threads(pl: dict, linux: list, branch: str, status, all_parts, logdir, tag, results, claims=None) -> tuple:
    """(threads, claims) of a merge check that takes its Linux machines when their
    merge slots free (decision 2026-12-18; spec 11.2 *Faster merges*): the
    Mac's group (if any) starts at once; the group with the test halves waits
    for the first free merge slot of marge or leela, the lint and wasm group
    (when the Mac is not free) for the next one. With one group (the one merge
    lane) the voice clippy goes with it. pl is the provisional
    plan (machine -> parts, Linux names are placeholders)."""
    cands = merge_lane(status)
    waiting = Waiting(branch, cands) if cands else None
    branch = waiting.branch if waiting else branch
    claims = claims or Claims(branch, cands, dashboard_status, waiting)
    lin_groups = [[p for p in ps if p != "voice"] for m, ps in pl.items() if m != MAC]
    lin_groups.sort(key=lambda ps: "tests-a" not in ps)  # the test halves choose first
    voice = any("voice" in ps for ps in pl.values())
    first_done = threading.Event()
    threads = []

    def linux_group(i, parts):
        try:
            only = None
            hosts = [h for h in VOICE_HOSTS if h in cands]
            if i > 0 and voice and hosts and not any(h in claims.taken.values() for h in VOICE_HOSTS):
                only = hosts  # the voice clippy needs a voice host
            m = claims.take("part group %d" % (i + 1), only=only)
        finally:
            if i == 0:
                first_done.set()
        # one group (the one merge lane): the voice clippy goes wherever that group lands,
        # also when the lane moved off marge while this check waited
        names = parts + (["voice"] if voice and (len(lin_groups) == 1 or m in VOICE_HOSTS
                                                 or i == 0 and not any(h in cands for h in VOICE_HOSTS)) else [])
        print("merge-check: %s takes %s (first free merge slot)" % (m, " + ".join(names)), flush=True)
        run_machine(m, names, all_parts, True, logdir, tag, results)

    def after_first(i, parts):
        first_done.wait()
        linux_group(i, parts)

    for i, parts in enumerate(lin_groups):
        threads.append(threading.Thread(target=linux_group if i == 0 else after_first, args=(i, parts)))
    if MAC in pl:
        threads.append(threading.Thread(target=run_machine, args=(MAC, pl[MAC], all_parts, True, logdir, tag, results)))
    claims.expected = len(lin_groups)  # the waiting markers go when every group has its machine
    return threads, claims


def parse_profiles(text: str) -> dict:
    """"PART/STEP" -> {"timings": …, "tests": …} from the "@@profile STEP json"
    lines of profile_step (a line that is not valid JSON is skipped)."""
    out = {}
    for l in text.splitlines():
        m = re.match(r"^@@profile (\S+) (\{.*\})\s*$", l.strip())
        if m:
            try:
                out[m.group(1)] = json.loads(m.group(2))
            except ValueError:
                pass
    return out


def step_texts(text: str) -> dict:
    """"PART/STEP" -> the output the step printed (the lines before its
    @@step line, after the one before)."""
    out, cur = {}, []
    for l in text.splitlines():
        m = re.match(r"^@@step (\S+) (\d+) (\d+)\s*$", l.strip())
        if m:
            out[m.group(1)] = "\n".join(cur)
            cur = []
        elif l.startswith("@@profile "):
            continue
        else:
            cur.append(l)
    return out


# ---------------------------------------------------------------------------
# The skip-bug alarm (stage 2)
# ---------------------------------------------------------------------------

# nextest: "FAIL [ 0.004s] ( 3/16) ocw-world::loopback some::test"
NEXTEST_FAIL = re.compile(r"^\s*(?:FAIL|TIMEOUT|SIGSEGV|SIGABRT|SIGBUS|SIGILL|SIGKILL|SIGTERM|ABORT|LEAK-FAIL)\s+"
                          r"\[[^\]]*\]\s+(?:\(\s*\d+/\d+\)\s+)?([A-Za-z0-9_-]+)(?:::\S+)?\s+(\S+)")
COMPILE_FAIL = re.compile(r"error: could not compile `([^`]+)`")
CARGO_RUNNING = re.compile(r"^\s*Running .*\((?:.*[/\\])?deps[/\\]([A-Za-z0-9_]+)-[0-9a-f]+(?:\.exe)?\)")
DOC_TESTS = re.compile(r"^\s*Doc-tests (\S+)")


def failed_crates(text: str, names) -> dict:
    """crate -> [failed tests] named in a step's output: nextest's FAIL /
    TIMEOUT / signal lines, cargo's "could not compile", and cargo test's
    "test result: FAILED" after its "Running …deps/CRATE-hash" or
    "Doc-tests CRATE" line. Only crates of `names`."""
    by_lib = {n.replace("-", "_"): n for n in names}
    out, cur = {}, None
    for l in text.splitlines():
        m = NEXTEST_FAIL.match(l)
        if m and m.group(1) in names:
            t = out.setdefault(m.group(1), [])
            if m.group(2) not in t:
                t.append(m.group(2))
            continue
        m = COMPILE_FAIL.search(l)
        if m and m.group(1) in names:
            out.setdefault(m.group(1), [])
            continue
        m = CARGO_RUNNING.match(l) or DOC_TESTS.match(l)
        if m:
            cur = by_lib.get(m.group(1).replace("-", "_"))
            continue
        if "test result: FAILED" in l and cur:
            out.setdefault(cur, [])
    return out


def failed_units(units: list, text: str) -> list:
    """[(unit, tests)] of a failed step's units that failed: for the crate
    kinds (tests, clippy) the crates its output names (none named: none –
    the step's failure is not pinned on a crate), for the one-unit kinds
    the unit."""
    crate_units = [u for u in units if u[0] in cf.CRATE_KINDS]
    out = [(u, []) for u in units if u[0] not in cf.CRATE_KINDS]
    if crate_units:
        named = failed_crates(text or "", {u[1] for u in crate_units})
        out += [(u, named[u[1]]) for u in crate_units if u[1] in named]
    return out


def skip_bugs(rows: list, covers: dict, texts: dict, rdir: Path, meta: dict, drop: bool = True) -> list:
    """The skip-bug entries of a run: every unit of a failed step that has
    a recorded pass of the same fingerprint, kind and platform (a skipping
    run would have reused it). With drop the pass is deleted, so the next
    check runs the unit. texts: (machine, "part/step") -> output."""
    out = []
    for r in rows:
        for st in r["steps"]:
            key = "%s/%s" % (r["part"], st["step"])
            if st["exit"] == 0 or key not in covers:
                continue
            for (kind, name, plat, fp, crates), tests in failed_units(covers[key], texts.get((r["machine"], key), "")):
                hit = cf.find_pass(rdir, plat, kind, name, fp)
                if not hit:
                    continue
                same = hit.get("tree") == meta.get("tree")
                out.append({
                    "time": meta.get("time"), "kind": kind, "name": name, "platform": plat, "fp": fp,
                    "tests": tests[:20], "same_tree": same,
                    "cause": "same tree: a flaky test or machine data" if same
                    else "another tree, same fingerprint: an input the fingerprint misses, or a flaky test",
                    "pass": {k: hit.get(k) for k in ("tree", "head", "branch", "time", "machine")},
                    "run": {"tree": meta.get("tree"), "head": meta.get("head"), "branch": meta.get("branch"),
                            "kind": meta.get("kind"), "machine": r["machine"], "step": key, "log": meta.get("logs", {}).get(r["machine"])},
                })
                if drop:
                    cf.drop_pass(rdir, plat, kind, name, fp)
    return out


def append_skip_bugs(entries: list, rdir: Path) -> Path:
    p = rdir / "skip-bugs.jsonl"
    if entries:
        rdir.mkdir(parents=True, exist_ok=True)
        with open(p, "a") as f:
            for e in entries:
                f.write(json.dumps(e, sort_keys=True) + "\n")
    return p


def nightly_plan(mac: bool, linux: list) -> dict:
    """The nightly full run (P2 (c)): the least busy Linux machine takes
    both test halves (and lint and wasm without the Mac); the Mac its parts
    when it is online."""
    return plan(mac, linux[:1])


def fmt(s) -> str:
    s = int(s or 0)
    return "%d:%02d:%02d" % (s // 3600, s % 3600 // 60, s % 60) if s >= 3600 else "%d:%02d" % (s // 60, s % 60)


def step_skipped(st: dict) -> bool:
    return st["exit"] == SKIPPED and st["step"].rsplit("/", 1)[-1] in NEEDS


def part_rows(results: dict) -> list:
    """(part, machine, exit, seconds) per part from the step lines; a part
    without step lines (sync failed, run killed) takes the run's exit. A
    skipped step keeps its exit (SKIPPED) and does not fail its part."""
    rows = []
    for m, r in results.items():
        for p in r["parts"]:
            st = [s for s in r["steps"] if s["step"].split("/")[0] == p]
            if st:
                rows.append({"part": p, "machine": m, "exit": max(0 if step_skipped(s) else s["exit"] for s in st),
                             "seconds": sum(s["seconds"] for s in st),
                             "steps": [dict(s, step=s["step"].split("/", 1)[1]) for s in st]})
            else:
                rows.append({"part": p, "machine": m, "exit": r["exit"] or 1, "seconds": None, "steps": []})
    return rows


def disk_full_parts(rows: list, results: dict) -> set:
    """{(part, machine)} of the failed parts that ran out of disk space (or
    never started, MEMORY_SHORT): a
    failed step's output says so, or, for a part without a failed step line
    (the sync failed, the run was killed), the run's log."""
    out = set()
    for r in rows:
        if r["exit"] == 0:
            continue
        res = results[r["machine"]]
        failed = ["%s/%s" % (r["part"], s["step"]) for s in r["steps"] if s["exit"] != 0 and not step_skipped(s)]
        text = "\n".join((res.get("texts") or {}).get(k, "") for k in failed) if failed else run_log(res)
        if DISK_FULL.search(text) or not r["steps"] and MEMORY_SHORT.search(text):
            out.add((r["part"], r["machine"]))
    return out


def run_log(res: dict) -> str:
    try:
        return Path(res["log"]).read_text(errors="replace")
    except (KeyError, OSError):
        return ""


def verdict(rows: list, results: dict):
    """(exit code, full parts, full machines): 0 passed, EXIT_MACHINE when
    every failure is a full disk or a machine short of memory, or nothing
    failed and a step ran on no machine (skipped_steps), else 1."""
    full = disk_full_parts(rows, results)
    failed = {(r["part"], r["machine"]) for r in rows if r["exit"] != 0}
    # a run that failed although its parts passed counts on its own
    lone = {m for m, r in results.items() if r["exit"] != 0 and not any(f[1] == m for f in failed)}
    lone_full = {m for m in lone if DISK_FULL.search(run_log(results[m]))}
    machines = sorted({m for _, m in full} | lone_full)
    if rows and not failed and not lone:
        return EXIT_MACHINE if skipped_steps(results) else 0, full, machines
    if machines and failed == full and lone == lone_full:
        return EXIT_MACHINE, full, machines
    return 1, full, machines


def spec_lint_merge_slot(merging: bool, machine: str) -> bool:
    """Whether a docs-only (spec lint) run takes the machine's merge slot: yes for a merge on a
    Linux machine (the Mac has no merge slot), no for a branch's own check."""
    return bool(merging and machine != MAC)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0],
                                 formatter_class=argparse.RawDescriptionHelpFormatter, epilog=__doc__)
    ap.add_argument("--merge", action="store_true", help="a merge check: warm REPO-merge checkout, merge slot, normal priority")
    ap.add_argument("--force", action="store_true", help="run the full check even if a record says it is not needed")
    ap.add_argument("--base", action="append", default=[], help="a checked ref to compare with (besides HEAD's parents)")
    ap.add_argument("--plan", action="store_true", help="print the decision and the machine plan, run nothing")
    ap.add_argument("--only", help="run only these parts (comma-separated: lint,voice,tests-a,tests-b,wasm); not recorded")
    ap.add_argument("--machines", help="use these machines (comma-separated) instead of asking the dashboard")
    ap.add_argument("--nightly", action="store_true",
                    help="the nightly full run (implies --force): one Linux machine + the Mac, warm REPO-nightly checkouts")
    ap.add_argument("--landed", action="store_true", help=argparse.SUPPRESS)  # the check after land_spec()
    a = ap.parse_args(argv)
    if a.nightly:
        a.force = True
        if a.merge:
            ap.error("--nightly and --merge do not go together")
    rc = check(a)
    if rc == 0 and a.merge and not (a.only or a.plan or a.landed):
        checked = tree_hash()  # the tree just checked (with uncommitted files, if any)
        given = land_spec()
        if given:
            # the landing commit changes only SPECIFICATION.md: by the skip rule spec lint only, strict
            print("merge-check: version numbers given at landing (%s), committed; the landed tree:" % ", ".join(given),
                  flush=True)
            again = ["--merge", "--landed", "--base", checked] + (["--machines", a.machines] if a.machines else [])
            return main(again)
    return rc


def land_spec(root: Path = ROOT) -> list:
    """Spec numbers given at landing (spec 11.2 *The merge queue*): the
    `| next |` rows of SPECIFICATION.md get their numbers and are committed
    (only that file). The numbers given, or [] when there was nothing to do."""
    sys.path.insert(0, str(root / "scripts"))
    import spec_version
    spec = root / "SPECIFICATION.md"
    text = spec.read_text(encoding="utf-8")
    out, given = spec_version.renumber(text)
    if out == text:
        return []
    given = given or ["no new row"]  # only rows that landed with another branch: dropped
    spec.write_text(out, encoding="utf-8")
    git("commit", "-q", "-m", "Spec: version numbers at landing (%s)" % ", ".join(given), "--", "SPECIFICATION.md",
        cwd=root)
    return given


def with_spec_lint(all_parts: dict, strict: bool) -> dict:
    if not strict:
        return all_parts
    return {p: [(n, SPEC_LINT_STRICT if c == SPEC_LINT else c) for n, c in steps] for p, steps in all_parts.items()}


def check(a) -> int:
    members = workspace_members()
    _, _, new = halves(members)
    if new:
        print("merge-check: crates in neither test half (tested in tests-b; add them to TESTS_A / TESTS_B): %s"
              % ", ".join(new), file=sys.stderr)
    rdir = records_dir()
    tree = tree_hash()
    head = git("rev-parse", "HEAD")
    branch = git("rev-parse", "--abbrev-ref", "HEAD")
    dirty = tree != git("rev-parse", "HEAD^{tree}")
    kind, base, why = decide(tree, [] if a.only else head_bases(extra=a.base), rdir, force=a.force or bool(a.only))
    print("merge-check: tree %s (%s %s%s): %s – %s" % (tree[:12], branch, head[:10], ", uncommitted changes" if dirty else "",
                                                     {"skip": "nothing to run", "spec-lint": "spec lint only",
                                                      "full": "the check of what changed (fingerprints)"
                                                      if not (a.force or a.only) else "full check"}[kind], why), flush=True)
    if kind == "skip":
        return 0

    covers, fps = {}, None
    status = dashboard_status()
    if a.machines:
        names = a.machines.split(",")
        mac = MAC in names
        linux = [n for n in names if n != MAC]
    else:
        mac, linux = available(status, heavy=heavy_machines() if a.nightly else ())
        for n in (linux_candidates(status) + [MAC]) if status else []:
            if disk_room.low(n, status):
                taken = n in linux or n == MAC and mac
                print("merge-check: %s's disk is low (%s, %s): %s" % (n, disk_room.gb(n, status), disk_room.under(),
                      "the most free one, taken although low – free space there" if taken else "gets no part"), flush=True)
        if a.merge and not a.nightly and status is not None:
            # one merge lane: the test halves, the voice clippy and (when the Mac
            # is not free) lint and wasm all go to the lane's machine
            lane = merge_lane(status)
            linux = [n for n in linux if n in lane] or linux[:1]
            note = lane_note(status, lane)
            if note:
                print("merge-check: " + note, flush=True)
    all_parts = parts(members)
    if kind == "spec-lint":
        machine = MAC if mac else (linux[0] if linux else None)
        if not machine:
            print("merge-check: no build machine available", file=sys.stderr)
            return 2
        all_parts = {"spec-lint": [("spec-lint", SPEC_LINT)]}
        pl = {machine: ["spec-lint"]}
        merge = False  # a few seconds: no merge lane planning, no target sweep
        # ...but a merge's landing check keeps the machine's merge slot: in the normal queue of a
        # busy machine it held the whole merge queue (batch 28 waited 2 h behind marge's one slot)
        landing_slot = spec_lint_merge_slot(a.merge, machine)
    else:
        pl = nightly_plan(mac, linux) if a.nightly else plan(mac, linux)
        if not a.only:
            sel_parts, covers, sel, fps = fingerprint_plan(tree, members, pl, rdir, force=a.force)
            all_parts = sel_parts
            pl = {m: [p for p in ps if all_parts.get(p)] for m, ps in pl.items()}
            pl = {m: ps for m, ps in pl.items() if ps}
            skipped = sum(1 for rows in sel.values() for r in rows if r[1] == "skip")
            if skipped:
                kind = "partial"
            print_selection(sel, [(x["crate"], x.get("filter", "")) for x in fps.snap.cfg["always"]])
        if a.only:
            want = a.only.split(",")
            unknown = [w for w in want if w not in all_parts]
            if unknown:
                print("merge-check: unknown part(s) %s" % ", ".join(unknown), file=sys.stderr)
                return 2
            pl = {m: [p for p in ps if p in want] for m, ps in pl.items()}
            pl = {m: ps for m, ps in pl.items() if ps}
        merge = a.merge
        landing_slot = None
    all_parts = with_spec_lint(all_parts, a.nightly or a.landed)
    for m, ps in pl.items():
        print("merge-check:   %-12s %s" % (m, " + ".join(ps)))
    if a.plan:
        return 0

    tag = "%s-%s" % (time.strftime("%Y%m%d-%H%M%S"), tree[:12])
    logdir = rdir / "logs"
    logdir.mkdir(parents=True, exist_ok=True)
    results: dict = {}
    t0 = time.time()
    checkout = "nightly" if a.nightly else None
    LABEL["prefix"] = "nightly check" if a.nightly else "%s %s" % ("merge check" if merge else "check", branch)
    dynamic = merge and not (a.nightly or a.only or a.machines) and status is not None and bool(linux)
    if dynamic:
        threads, claims = dynamic_threads(pl, linux, branch, status, all_parts, logdir, tag, results)
    else:
        claims = None
        threads = [threading.Thread(target=run_machine, args=(m, ps, all_parts, merge, logdir, tag, results, checkout,
                                                                  landing_slot))
                   for m, ps in pl.items()]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    if claims:
        claims.close()
    def again(machine, name, steps):
        # in the same kind of checkout and slot as the rest; no sweep: it builds
        # nothing, so the sweep would empty a warm target/
        got = {}
        run_machine(machine, [name], steps, merge, logdir, tag + "-again", got, checkout, sweep=False)
        return got[machine]

    rerun_skipped(results, all_parts, again)
    wall = round(time.time() - t0)
    rows = part_rows(results)
    rc, full, full_machines = verdict(rows, results)

    print("\nmerge-check summary (tree %s, %s):" % (tree[:12], kind))
    for r in rows:
        state = "ok" if r["exit"] == 0 else "MACH" if (r["part"], r["machine"]) in full else "FAIL"
        print("  %-9s %-12s %-5s %8s   %s" % (r["part"], r["machine"], state,
                                             fmt(r["seconds"]) if r["seconds"] is not None else "?",
                                             "  ".join("%s %s%s" % (s["step"], fmt(s["seconds"]), "" if s["exit"] == 0 else
                                                                      " NOT RUN HERE" if step_skipped(s) else " FAIL")
                                                       for s in r["steps"])))
    for m, r in results.items():
        if r["exit"] != 0:
            print("  %s: exit %d, log %s" % (m, r["exit"], r["log"]))
    for m in full_machines:
        parts_full = sorted(p for p, n in full if n == m)
        if MEMORY_SHORT.search(run_log(results[m])):
            print("  MACHINE PROBLEM: %s stayed short of memory: nothing was run there, not a test failure" % m)
            continue
        print("  MACHINE PROBLEM: %s's disk is full (no space left)%s: not a test failure – free space there"
              % (m, " in " + ", ".join(parts_full) if parts_full else ""))
    unrun = skipped_steps(results)
    for s in sorted(unrun):
        print("  NOT RUN: %s ran on no machine: it needs %s; %s cannot, and none of %s is available and can"
              % (s, NEED_TEXT[NEEDS[s]], ", ".join(unrun[s]), ", ".join(NEED_HOSTS[NEEDS[s]])))
    if unrun:
        print("%s %s" % (NOT_RUN, " ".join(sorted(unrun))))
    if rc == EXIT_MACHINE and full_machines:
        print("%s %s" % (MACHINE_PROBLEM, " ".join(full_machines)))
    print("  wall time %s: %s" % (fmt(wall), "PASS" if rc == 0 else
                                  "NOT CHECKED (machine problem, exit %d)" % rc if rc == EXIT_MACHINE else "FAIL"))

    if a.nightly:
        kind = "nightly"
    now = datetime.datetime.now().astimezone().isoformat(timespec="seconds")
    bugs = []
    if fps is not None:
        texts = {(m, k): t for m, r in results.items() for k, t in (r.get("texts") or {}).items()}
        # a full disk is no test result: no skip bug, no dropped pass
        tested = [r for r in rows if (r["part"], r["machine"]) not in full]
        bugs = skip_bugs(tested, covers, texts, rdir, {"tree": tree, "head": head, "branch": branch, "time": now,
                                                     "kind": kind, "logs": {m: r["log"] for m, r in results.items()}})
        if bugs:
            p = append_skip_bugs(bugs, rdir)
            print("  SKIP BUG: %d unit(s) failed with the fingerprint of a recorded pass (%s); their passes are dropped:"
                  % (len(bugs), p))
            for b in bugs:
                print("    %s %s on %s: %s (passed %s on %s)" % (b["kind"], b["name"], b["platform"], b["cause"],
                                                            b["pass"].get("time"), b["pass"].get("branch")))
        n = record_passes(rows, covers, rdir, fps, {"tree": tree, "head": head, "branch": branch, "time": now})
        print("  passes recorded: %d (test-output/checks/passes/)" % n)
    if a.nightly:
        nd = rdir / "nightly"
        nd.mkdir(parents=True, exist_ok=True)
        res = {"time": now, "tree": tree, "head": head, "branch": branch, "exit": rc, "seconds": wall,
               "machines": {m: r["parts"] for m, r in results.items()},
               "parts": [{k: v for k, v in r.items() if k != "steps"} for r in rows],
               "failed": [r["part"] for r in rows if r["exit"] != 0], "skip_bugs": len(bugs)}
        (nd / ("%s.json" % tag)).write_text(json.dumps(res, indent=1) + "\n")
        (nd / "latest.json").write_text(json.dumps(res, indent=1) + "\n")
    if not a.only:
        rec = {"tree": tree, "exit": rc, "kind": kind, "base": base, "why": why, "head": head, "branch": branch,
               "dirty": dirty, "merge": merge, "time": now,
               "seconds": wall, "parts": rows, "disk_full": full_machines, "not_run": sorted(unrun),
               "runs": [{k: v for k, v in r.items() if k not in ("steps", "texts")} for r in results.values()]}
        print("  record: %s" % write_record(rec, rdir))
    return rc


if __name__ == "__main__":
    sys.exit(main())
