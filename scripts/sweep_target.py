#!/usr/bin/env python3
"""Sweep what a run did not touch out of a warm checkout's target/ (spec 11.2
*Warm checkouts stay small*; cargo-sweep's stamp idea, no install needed).

    sweep_target.py stamp [TARGET]     write TARGET/.ocw-sweep-stamp (now)
    sweep_target.py sweep [TARGET]     delete what the runs since the stamp did not use
    sweep_target.py plan  [TARGET]     the same, list only

Cargo touches `.fingerprint/<unit>/invoked.timestamp` of every unit it
builds or finds fresh, so a fingerprint directory with a file newer than the
stamp belongs to a unit this run used. In every `<target>/**/{deps,build,
.fingerprint,incremental}` directory (debug, release, wasm32-unknown-unknown,
any other target dir) an entry named `NAME-<16 hex>[.ext]` is removed when
its hash is not used by this run and its own mtime is older than the stamp;
`incremental/` entries older than the stamp go whole. Entries without a hash
stay. Only inside TARGET (default ./target, which must be a directory named
`target`); never follows symlinks; run it after ALL commands of the run on
that checkout are done (a parallel cargo run in the same target/ would lose
its units). Pure Python 3, Linux and macOS."""
import os
import re
import shutil
import sys

STAMP = ".ocw-sweep-stamp"
KINDS = ("deps", "build", ".fingerprint", "incremental")
HASH = re.compile(r"-([0-9a-f]{16})(?:\.|$)")


def newest(path: str) -> float:
    """Newest mtime of a file, or of the files below a directory (directory
    mtimes only when it holds no file: they change when entries come and go)."""
    try:
        st = os.lstat(path)
    except OSError:
        return 0.0
    if not os.path.isdir(path) or os.path.islink(path):
        return st.st_mtime
    m = None
    for root, _dirs, files in os.walk(path):
        for n in files:
            try:
                t = os.lstat(os.path.join(root, n)).st_mtime
            except OSError:
                continue
            m = t if m is None else max(m, t)
    return st.st_mtime if m is None else m


def kind_dirs(target: str):
    """Every deps / build / .fingerprint / incremental directory, at most four levels down."""
    base = os.path.abspath(target)
    for root, dirs, _files in os.walk(base):
        depth = os.path.relpath(root, base).count(os.sep) + (0 if root == base else 1)
        if depth >= 4:
            dirs[:] = []
        dirs[:] = [d for d in dirs if not os.path.islink(os.path.join(root, d))]
        if os.path.basename(root) in KINDS and root != base:
            dirs[:] = []
            yield root


def plan(target: str, stamp: float):
    """[(path, bytes)] to delete: what this run did not touch."""
    used, kinds = set(), list(kind_dirs(target))
    for d in kinds:
        if os.path.basename(d) == ".fingerprint":
            for e in os.listdir(d):
                m = HASH.search(e)
                if m and newest(os.path.join(d, e)) >= stamp:
                    used.add(m.group(1))
    out = []
    for d in kinds:
        kind = os.path.basename(d)
        for e in sorted(os.listdir(d)):
            p = os.path.join(d, e)
            if kind == "incremental":
                if newest(p) < stamp:
                    out.append(p)
                continue
            m = HASH.search(e)
            if not m or m.group(1) in used:
                continue
            if newest(p) < stamp:
                out.append(p)
    return out


def size(p: str) -> int:
    try:
        if os.path.isdir(p) and not os.path.islink(p):
            return sum(os.lstat(os.path.join(r, f)).st_size for r, _d, fs in os.walk(p) for f in fs)
        return os.lstat(p).st_size
    except OSError:
        return 0


def remove(p: str) -> None:
    if os.path.isdir(p) and not os.path.islink(p):
        shutil.rmtree(p, ignore_errors=True)
    else:
        try:
            os.remove(p)
        except OSError:
            pass


def main(argv) -> int:
    if len(argv) < 2 or argv[1] not in ("stamp", "sweep", "plan"):
        print(__doc__)
        return 2
    target = os.path.abspath(argv[2] if len(argv) > 2 else "target")
    if os.path.basename(target) != "target" or not os.path.isdir(target) or os.path.islink(target):
        print("sweep_target: %s is not a target directory (skipped)" % target)
        return 0
    sp = os.path.join(target, STAMP)
    if argv[1] == "stamp":
        with open(sp, "w") as f:
            f.write("")
        os.utime(sp)
        return 0
    if not os.path.exists(sp):
        print("sweep_target: no stamp in %s (skipped)" % target)
        return 0
    stamp = os.stat(sp).st_mtime
    gone = plan(target, stamp)
    total = 0
    for p in gone:
        total += size(p)
        if argv[1] == "sweep":
            remove(p)
    print("sweep_target: %s %d entries, %.1f GB (%s)" % ("removed" if argv[1] == "sweep" else "would remove",
                                                        len(gone), total / 1e9, target))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
