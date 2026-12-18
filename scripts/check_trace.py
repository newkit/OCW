#!/usr/bin/env python3
"""The traced full test run (spec 11.2 *Only what changed*, stage 2;
decided 2026-12-18, P3 (a)): which files outside its own folder does each
crate's test run read, and does tools/checks/test-inputs.toml know them?

A crate's tests are skipped by the merge check when the crate's fingerprint
has a pass (scripts/check_fingerprints.py); a file a test reads that the
fingerprint does not cover could change without the test running. Once a
week (the coordinator starts it, `make check-trace`) every crate's tests run
on a Linux build machine under strace (scripts/check-trace-runner.sh as the
cargo target runner: one trace per test process, with the crate that ran
it); every path opened, stat'ed or listed inside the checkout is mapped back
to the crate whose tests touched it. Ignored: the crate's own folder, the
folders of the crates its fingerprint covers, target/, files git does not
track (data/, test-output/: machine data, covered by [[always]]) and
everything outside the checkout (toolchain, /proc, /sys, /dev, temp dirs,
caches in $HOME). A tracked file that no [global] or [inputs] pattern of the
crate's closure covers and that is not part of the fingerprint's "rest" is
an **unknown read**: the run fails and prints a ready-to-paste [inputs]
entry; `--update` writes it into the inputs file (for a reviewed commit). A
listed directory (open with O_DIRECTORY, read_dir) counts as reading every
file in it (`DIR/**`). The [[always]] tests are not traced (they run in
every check anyway); doctests are not traced (rustdoc has no runner).

  scripts/check_trace.py run [--machine M] [--update] [--plan]
        from the coordinator, in the checkout to trace (scripts/check-nightly.sh
        trace runs it at origin/main): remote.sh run on M (default: the
        least busy Linux machine, scripts/pick-machine.sh) in the warm
        checkout REPO-trace; the result in test-output/checks/trace/
  scripts/check_trace.py collect TRACE_DIR --root DIR
        on the build machine: summarise the traces (printed as one
        "@@trace-json" line) and delete them
  scripts/check_trace.py compare RESULT.json|latest [--update]
        compare a saved result (test-output/checks/trace/) with this
        checkout's inputs file; --update writes the missing entries into it
Exit 0: every read is known; 1: unknown reads or failed tests (a failed test
may stop before it reads its files); 2: the run did not finish.
"""

import argparse
import codecs
import datetime
import json
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

ROOT = Path(__file__).resolve().parent.parent
INPUTS_FILE = "tools/checks/test-inputs.toml"
RUNNER = "scripts/check-trace-runner.sh"
CHECKOUT = "trace"  # remote.sh OCW_REMOTE_CHECKOUT: REPO-trace, kept warm
MARK = "@@trace-json "

# ---------------------------------------------------------------------------
# strace output (build machine side, pure)
# ---------------------------------------------------------------------------

# Calls whose path argument is read (or probed); writes (unlink, mkdir,
# rename, …) are not inputs. open / openat only count without O_WRONLY.
READ_CALLS = {"open", "openat", "openat2", "stat", "lstat", "newfstatat", "fstatat64", "statx", "access",
              "faccessat", "faccessat2", "readlink", "readlinkat", "execve", "execveat", "statfs",
              "getxattr", "lgetxattr", "listxattr", "llistxattr"}
OPEN_CALLS = {"open", "openat", "openat2"}
# "PID call(args" – the rest of the line follows; "<... call resumed>" lines
# carry no path and are skipped.
CALL = re.compile(r"^(?:\[pid\s+)?(\d+)\]?\s+([a-z_0-9]+)\((.*)$")
# The first argument: a dirfd (AT_FDCWD or a number, with -y its path in
# angle brackets) and then a quoted path, or the quoted path alone.
DIRFD = re.compile(r'^(AT_FDCWD|-?\d+)(?:<((?:[^>\\]|\\.)*)>)?\s*,\s*')
QSTR = re.compile(r'^"((?:[^"\\]|\\.)*)"')


def unescape(s: str) -> str:
    """strace's C-style escapes (\\", \\\\, \\n, \\ooo, \\xHH) to text."""
    if "\\" not in s:
        return s
    try:
        return codecs.escape_decode(s.encode("latin-1", "backslashreplace"))[0].decode("utf-8", "replace")
    except ValueError:
        return s


def parse_trace(text: str, cwd: str):
    """Yield (absolute path, call, listing) for every read-like call of an
    strace -f -y log. listing: an open with O_DIRECTORY (a directory read).
    Relative paths resolve against the dirfd's path, else the process's
    working directory (taken from AT_FDCWD<…> annotations and chdir)."""
    cwds = {}
    for line in text.splitlines():
        m = CALL.match(line)
        if not m:
            continue
        pid, call, rest = m.group(1), m.group(2), m.group(3)
        here = cwds.get(pid, cwd)
        base = None
        d = DIRFD.match(rest)
        if d:
            if d.group(2) is not None:
                p = unescape(d.group(2))
                if d.group(1) == "AT_FDCWD":
                    cwds[pid] = here = p
                base = p
            rest = rest[d.end():]
        if call == "fchdir":
            f = re.match(r"^-?\d+<((?:[^>\\]|\\.)*)>", rest)
            if f:
                cwds[pid] = unescape(f.group(1))
            continue
        q = QSTR.match(rest)
        if not q:
            continue
        path = unescape(q.group(1))
        if not path:
            continue  # AT_EMPTY_PATH: the fd itself
        full = os.path.normpath(path if path.startswith("/") else os.path.join(base or here, path))
        if call == "chdir":
            if " = 0" in rest:
                cwds[pid] = full
            continue
        if call not in READ_CALLS:
            continue
        flags = rest[q.end():]
        if call in OPEN_CALLS and "O_WRONLY" in flags.split(")")[0]:
            continue
        listing = call in OPEN_CALLS and "O_DIRECTORY" in flags
        yield full, call, listing


def parse_meta(text: str) -> dict:
    out = {"args": []}
    for line in text.splitlines():
        k, _, v = line.partition("=")
        if k == "arg":
            out["args"].append(v)
        elif k:
            out[k] = v
    return out


SKIP_TOP = ("target", ".git", ".ocw-sync")


def relative(path: str, roots) -> str | None:
    """The path relative to the checkout (one of its spellings), or None
    when it is outside, the checkout itself, or in target/ or .git/."""
    for r in roots:
        if path == r:
            return None
        if path.startswith(r + "/"):
            rel = path[len(r) + 1:]
            return None if rel.split("/", 1)[0] in SKIP_TOP else rel
    return None


def summarise(trace_dir: Path, root: str) -> dict:
    """{"crates": {crate: {rel: "read" | "list"}}, "processes": n} of every
    .meta / .trace pair; the crate's own folder (its manifest directory) is
    left out. A process without CARGO_PKG_NAME is keyed "?cwd:REL"."""
    roots = sorted({root.rstrip("/"), os.path.realpath(root).rstrip("/")}, key=len, reverse=True)
    crates, n = {}, 0
    for meta_f in sorted(trace_dir.glob("*.meta")):
        meta = parse_meta(meta_f.read_text(errors="replace"))
        tf = meta_f.with_suffix(".trace")
        if not tf.exists():
            continue
        n += 1
        own = relative(os.path.normpath(meta.get("manifest") or meta.get("cwd") or ""), roots)
        key = meta.get("crate") or "?cwd:%s" % (relative(meta.get("cwd", ""), roots) or "")
        reads = crates.setdefault(key, {})
        for full, _call, listing in parse_trace(tf.read_text(errors="replace"), meta.get("cwd") or root):
            rel = relative(full, roots)
            if rel is None or (own and (rel == own or rel.startswith(own + "/"))):
                continue
            if listing:
                reads[rel] = "list"
            else:
                reads.setdefault(rel, "read")
    return {"crates": crates, "processes": n}


# ---------------------------------------------------------------------------
# Comparing with the inputs file (coordinator side, pure)
# ---------------------------------------------------------------------------


def resolve_crate(snap, key: str):
    if key in snap.crates:
        return key
    if key.startswith("?cwd:"):
        return snap.crate_of(key[5:] + "/")
    return None


def unknown_reads(snap, fps, summary: dict) -> dict:
    """{crate: [(pattern, [paths read])]} of the reads the crate's
    fingerprint does not cover. Covered: a file in a folder of the crate's
    closure, a [global] file, an [inputs] pattern of a crate in the closure,
    a file of the fingerprint's rest (any change there runs everything);
    files git does not track are machine data and not compared. A listed
    directory is covered when every tracked file in it is."""
    cfg = snap.cfg
    rest = {p for p, _ in fps.rest_files}
    out = {}

    def covered(crate, dirs, rel):
        if any(rel.startswith(d) for d in dirs) or cfg["global"].match(rel) or rel in rest:
            return True
        return any(cfg["inputs"].get(c) and cfg["inputs"][c].match(rel) for c in fps.closure([crate]))

    for key, reads in sorted(summary.get("crates", {}).items()):
        crate = resolve_crate(snap, key)
        if crate is None:
            continue
        dirs = [snap.crates[c]["dir"] + "/" for c in fps.closure([crate])]
        found = {}
        for rel, how in sorted(reads.items()):
            rel = rel.rstrip("/")
            if rel in snap.blobs:
                if not covered(crate, dirs, rel):
                    found.setdefault(rel, []).append(rel)
            elif how == "list" and rel in snap.trees:
                files = [b for b in snap.blobs if b.startswith(rel + "/")]
                missing = [b for b in files if not covered(crate, dirs, b)]
                if missing:
                    found.setdefault(rel + "/**", []).extend(missing)
        # a file inside a suggested DIR/** needs no entry of its own
        globs = [p[:-3] for p in found if p.endswith("/**")]
        for p in list(found):
            if not p.endswith("/**") and any(p.startswith(g + "/") for g in globs):
                del found[p]
        if found:
            out.setdefault(crate, []).extend(sorted(found.items()))
    return out


def toml_str(s: str) -> str:
    return json.dumps(s)


def entry_text(crate: str, existing: list, new: list) -> str:
    """A ready-to-paste [inputs] line: the crate's list with the new
    patterns added."""
    items = list(existing) + [p for p in new if p not in existing]
    key = crate if re.match(r"^[A-Za-z0-9_-]+$", crate) else toml_str(crate)
    return "%s = [%s]" % (key, ", ".join(toml_str(p) for p in items))


def suggestion(snap, unknown: dict) -> str:
    lines = ["[inputs]"]
    for crate, items in sorted(unknown.items()):
        lines.append(entry_text(crate, snap.cfg["inputs"][crate].pats if crate in snap.cfg["inputs"] else [],
                                [p for p, _ in items]))
    return "\n".join(lines)


def update_inputs(text: str, additions: dict) -> str:
    """The inputs file's text with the patterns of additions ({crate:
    [pattern]}) added to [inputs]: into the crate's array (before its
    closing bracket, one line each in a multi-line array), or as a new line
    after the last entry of the section. Comments and layout stay."""
    lines = text.split("\n")
    try:
        start = next(i for i, l in enumerate(lines) if l.strip() == "[inputs]")
    except StopIteration:
        lines += ["", "[inputs]"]
        start = len(lines) - 1
    end = next((i for i in range(start + 1, len(lines)) if lines[i].startswith("[")), len(lines))
    for crate, pats in sorted(additions.items()):
        key = re.compile(r"^\s*(?:%s|\"%s\")\s*=\s*\[" % (re.escape(crate), re.escape(crate)))
        at = next((i for i in range(start + 1, end) if key.match(lines[i])), None)
        if at is not None:
            close = next(i for i in range(at, end) if "]" in lines[i].split("#", 1)[0])
            have = re.findall(r'"((?:[^"\\]|\\.)*)"', "\n".join(l.split("#", 1)[0] for l in lines[at:close + 1]))
            new = [p for p in pats if p not in have]
            if not new:
                continue
            if close == at:  # one line: crate = ["a", "b"]
                l = lines[at]
                j = l.index("]", l.index("["))
                inner = l[l.index("[") + 1:j].strip().rstrip(",")
                items = (inner + ", " if inner else "") + ", ".join(toml_str(p) for p in new)
                lines[at] = l[:l.index("[") + 1] + items + l[j:]
            else:
                indent = re.match(r"^(\s*)", lines[at + 1]).group(1) if at + 1 < close else "    "
                k = close - 1
                while k > at and not lines[k].split("#", 1)[0].strip():
                    k -= 1
                body = lines[k].split("#", 1)[0].rstrip()
                if k > at and body and not body.endswith(","):
                    lines[k] = lines[k].replace(body, body + ",", 1)
                lines[close:close] = ["%s%s," % (indent or "    ", toml_str(p)) for p in new]
                end += len(new)
            continue
        # a new entry after the section's last assignment (and its array)
        last = start
        i = start + 1
        while i < end:
            if re.match(r"^\s*[\"A-Za-z0-9_-]+\s*=", lines[i]):
                j = i
                if "[" in lines[i] and "]" not in lines[i].split("#", 1)[0][lines[i].index("["):]:
                    j = next(x for x in range(i, end) if "]" in lines[x].split("#", 1)[0])
                last = j
                i = j
            i += 1
        lines.insert(last + 1, entry_text(crate, [], pats))
        end += 1
    return "\n".join(lines)


def apply_update(path: Path, unknown: dict) -> dict:
    """Write the unknown reads into the inputs file; check that the result
    parses and covers them. Returns {crate: [patterns added]}."""
    import tomllib
    add = {c: [p for p, _ in items] for c, items in unknown.items()}
    old = path.read_text()
    new = update_inputs(old, add)
    t = tomllib.loads(new).get("inputs", {})
    import check_fingerprints as cf
    for c, pats in add.items():
        ps = cf.Patterns(t.get(c, []))
        for p, files in unknown[c]:
            for f in files:
                if not ps.match(f):
                    raise RuntimeError("update: %s does not cover %s for %s" % (p, f, c))
    if new != old:
        path.write_text(new)
    return add


# ---------------------------------------------------------------------------
# The run (coordinator side)
# ---------------------------------------------------------------------------


def exclude_always(always: list) -> str:
    """The nextest filterset of every test but the [[always]] ones."""
    if not always:
        return "all()"
    return "not (%s)" % " | ".join("(package(%s) & (%s))" % (a["crate"], a.get("filter") or "all()")
                                   for a in always)


def remote_command(filterset: str) -> str:
    """The build machine's command (bash): strace (installed when missing),
    every test of the workspace but the [[always]] ones under the runner,
    then the summary."""
    return ("S=$(scripts/deps-strace.sh --print) || exit 2; "
            "D=$(mktemp -d \"${TMPDIR:-/tmp}/ocw-trace.XXXXXX\") || exit 2; "
            "T=$(rustc -vV | sed -n 's/^host: //p' | tr 'a-z-' 'A-Z_'); "
            "export OCW_TRACE_DIR=\"$D\" OCW_STRACE=\"$S\" \"CARGO_TARGET_${T}_RUNNER=$PWD/%s\"; "
            "cargo nextest run --workspace --no-fail-fast -E '%s'; ocw_t=$?; "
            "unset \"CARGO_TARGET_${T}_RUNNER\"; "
            "echo \"@@tests-exit $ocw_t\"; "
            "python3 scripts/check_trace.py collect \"$D\" --root \"$PWD\" || exit 2; "
            "exit $ocw_t" % (RUNNER, filterset))


def swept(cmd: str) -> str:
    """The command between a stamp and a sweep of target/ (scripts/sweep_target.py,
    spec 11.2 *Warm checkouts stay small*): artifacts the run did not touch
    go; the command's exit code stays."""
    sw = "scripts/sweep_target.py"
    return ("{ command -v python3 >/dev/null 2>&1 && python3 %s stamp target; } || true; ( %s ); ocw_rc=$?; "
            "{ command -v python3 >/dev/null 2>&1 && python3 %s sweep target; } || true; exit $ocw_rc" % (sw, cmd, sw))


def parse_output(text: str):
    """(summary or None, tests exit or None) from the run's output."""
    summary, rc = None, None
    for line in text.splitlines():
        if line.startswith(MARK):
            summary = json.loads(line[len(MARK):])
        m = re.match(r"^@@tests-exit (\d+)\s*$", line.strip())
        if m:
            rc = int(m.group(1))
    return summary, rc


def verdict(unknown: dict, tests_exit) -> tuple:
    """(exit code, PASS / FAIL / INCOMPLETE, why)."""
    if tests_exit is None:
        return 2, "INCOMPLETE", "the run did not finish (no test exit; see the log)"
    if unknown:
        n = sum(len(v) for v in unknown.values())
        return 1, "FAIL", "%d unknown read(s) in %d crate(s)" % (n, len(unknown))
    if tests_exit != 0:
        return 1, "FAIL", "tests failed under the trace (exit %d): reads after a failure may be missing" % tests_exit
    return 0, "PASS", "every read is in the inputs file"


def compare_and_report(snap, fps, summary: dict, tests_exit, update: bool, inputs_path: Path, out=sys.stdout):
    unknown = unknown_reads(snap, fps, summary)
    rc, status, why = verdict(unknown, tests_exit)
    print("check-trace: %s – %s (%d processes traced, %d crates)" % (
        status, why, summary.get("processes", 0), len(summary.get("crates", {}))), file=out)
    for crate, items in sorted(unknown.items()):
        for pat, files in items:
            more = "" if files == [pat] else " (%s%s)" % (", ".join(files[:4]), " …" if len(files) > 4 else "")
            print("check-trace:   %-16s reads %s%s" % (crate, pat, more), file=out)
    if unknown:
        print("\nReady to paste into %s (or run with --update):\n\n%s\n" % (INPUTS_FILE, suggestion(snap, unknown)),
              file=out)
        if update:
            added = apply_update(inputs_path, unknown)
            print("check-trace: --update wrote %d pattern(s) into %s – review and commit it" % (
                sum(len(v) for v in added.values()), inputs_path), file=out)
    return rc, status, why, unknown


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0],
                                 formatter_class=argparse.RawDescriptionHelpFormatter, epilog=__doc__)
    sub = ap.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run")
    r.add_argument("--machine")
    r.add_argument("--update", action="store_true")
    r.add_argument("--plan", action="store_true")
    c = sub.add_parser("collect")
    c.add_argument("trace_dir")
    c.add_argument("--root", required=True)
    c.add_argument("--keep", action="store_true")
    k = sub.add_parser("compare")
    k.add_argument("summary")
    k.add_argument("--update", action="store_true")
    a = ap.parse_args(argv)

    if a.cmd == "collect":
        d = Path(a.trace_dir)
        s = summarise(d, a.root)
        print(MARK + json.dumps(s, sort_keys=True, separators=(",", ":")), flush=True)
        if not a.keep and d.name.startswith("ocw-trace."):
            shutil.rmtree(d, ignore_errors=True)
        return 0

    import check_fingerprints as cf
    import merge_check as mc
    if a.cmd == "compare":
        src = Path(a.summary)
        if a.summary == "latest":  # the last traced run's result
            src = Path(json.loads((mc.records_dir() / "trace" / "latest.json").read_text())["file"])
        data = json.loads(src.read_text())
        snap = cf.Snapshot(data.get("tree") or mc.tree_hash(), inputs_text=(ROOT / INPUTS_FILE).read_text())
        fps = cf.Fingerprints(snap)
        rc, *_ = compare_and_report(snap, fps, data.get("summary") or data, data.get("tests_exit", 0), a.update,
                                    ROOT / INPUTS_FILE)
        return rc

    tree = mc.tree_hash()
    head = mc.git("rev-parse", "HEAD")
    snap = cf.Snapshot(tree)
    fps = cf.Fingerprints(snap)
    machine = a.machine or subprocess.run([str(ROOT / "scripts" / "pick-machine.sh"), "--long"], capture_output=True,
                                          text=True).stdout.strip() or "marge"
    cmd = swept(remote_command(exclude_always(snap.cfg["always"])))
    print("check-trace: tree %s (%s), %d crates, on %s (checkout %s)" % (tree[:12], head[:10], len(snap.crates),
                                                                        machine, CHECKOUT), flush=True)
    if a.plan:
        print(cmd)
        return 0
    rdir = mc.records_dir()
    (rdir / "logs").mkdir(parents=True, exist_ok=True)
    tdir = rdir / "trace"
    tdir.mkdir(parents=True, exist_ok=True)
    tag = "%s-%s" % (time.strftime("%Y%m%d-%H%M%S"), tree[:12])
    log = rdir / "logs" / ("trace-%s-%s.log" % (tag, machine))
    env = dict(os.environ, OCW_REMOTE_CHECKOUT=CHECKOUT, OCW_REMOTE_CLASS="long")
    env.pop("OCW_REMOTE_DIR", None)
    t0 = time.time()
    with open(log, "w") as f:
        rc_remote = subprocess.run([str(ROOT / "scripts" / "remote.sh"), machine, "run", cmd], cwd=ROOT, env=env,
                                   stdout=f, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL).returncode
    secs = round(time.time() - t0)
    summary, tests_exit = parse_output(log.read_text(errors="replace"))
    if summary is None:
        summary, tests_exit = {"crates": {}, "processes": 0}, None
    rc, status, why, unknown = compare_and_report(snap, fps, summary, tests_exit, a.update, ROOT / INPUTS_FILE)
    rec = {"time": datetime.datetime.now().astimezone().isoformat(timespec="seconds"), "tree": tree, "head": head,
           "machine": machine, "seconds": secs, "remote_exit": rc_remote, "tests_exit": tests_exit,
           "status": status, "why": why, "exit": rc, "log": str(log),
           "unknown": {c: [{"pattern": p, "files": f} for p, f in items] for c, items in unknown.items()},
           "suggestion": suggestion(snap, unknown) if unknown else None,
           "summary": summary}
    out = tdir / ("%s.json" % tag)
    out.write_text(json.dumps(rec, indent=1) + "\n")
    latest = {k: v for k, v in rec.items() if k != "summary"}
    latest["file"] = str(out)
    (tdir / "latest.json").write_text(json.dumps(latest, indent=1) + "\n")
    print("check-trace: %s in %ds on %s; result %s" % (status, secs, machine, out))
    return rc


if __name__ == "__main__":
    sys.exit(main())
