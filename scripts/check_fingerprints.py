#!/usr/bin/env python3
"""Fingerprints of the workspace's crates and the record of passed checks
per fingerprint (spec 11.2 *Only what changed*, decided 2026-12-18), used by
scripts/merge_check.py to run only the crates whose fingerprint has no pass
yet. Pure logic on git objects: no cargo, no machine, no network.

A crate's fingerprint covers
  * its own folder (the git tree hash of the checked tree),
  * the folders of every workspace crate it depends on (its normal, dev and
    build dependencies, then their normal and build dependencies, read from
    the Cargo.toml files of the tree),
  * the extra files tools/checks/test-inputs.toml lists for it and for those
    crates ([inputs]),
  * the [global] files (Cargo.lock, rust-toolchain.toml, the workspace
    Cargo.toml, every build.rs, proto/, .cargo/, the Makefile, vendor/, the
    check scripts and the inputs file): a change there changes every
    fingerprint,
  * the "rest": every file of the tree in no crate folder, no [inputs] entry
    and not [untested] – an unlisted file changes every fingerprint, so a
    file no list knows never skips a test.
A pass is recorded per fingerprint, check kind (tests, clippy,
clippy-voice, wasm, web-build, webxr – the kind carries the feature set)
and platform (linux, macos, windows; wasm32 for the wasm builds) in the
main checkout's test-output/checks/passes/PLATFORM/KIND/NAME/FP.json and
reused only for the same three. The [[always]] tests (timing, tree scans,
machine data) never reuse a pass.

  scripts/check_fingerprints.py show [TREE]     the fingerprints of a tree
  scripts/check_fingerprints.py lint-inputs     literal paths outside a crate
                                                that no list covers
  scripts/check_fingerprints.py diff A B        the units whose fingerprint
                                                differs between two commits or
                                                trees (with this checkout's
                                                inputs file: what a check of B
                                                runs after a pass of A)
"""

import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11 (the Mac's system Python): the planner runs on deb
    tomllib = None

ROOT = Path(__file__).resolve().parent.parent
INPUTS_FILE = "tools/checks/test-inputs.toml"
VERSION = "ocw-check-fp/1"

# Check kinds whose units are crates (one record per crate) and the ones
# that are one unit over a set of crates.
CRATE_KINDS = ("tests", "clippy")
# The browser app's builds (Makefile test-web-build) and the WebXR module
# test (make test-unit).
WEB_CRATES = ("ocw-web", "ocw-workshop")
WEBXR_CRATES = ("ocw-web",)
VOICE_FEATURE = ("ocw-desktop", "voice")


def git(*args, cwd=ROOT) -> str:
    r = subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True, errors="replace")
    if r.returncode != 0:
        raise RuntimeError("git %s: %s" % (" ".join(args), r.stderr.strip()))
    return r.stdout


def h(*parts) -> str:
    d = hashlib.sha256()
    for p in parts:
        d.update(str(p).encode())
        d.update(b"\0")
    return d.hexdigest()


def glob_re(pat: str):
    """`*` within a segment, `**` across segments, `?` one character; a
    pattern without `/` matches top-level files only."""
    out, i = "", 0
    while i < len(pat):
        if pat.startswith("**/", i):
            out += "(?:.*/)?"
            i += 3
        elif pat.startswith("**", i):
            out += ".*"
            i += 2
        elif pat[i] == "*":
            out += "[^/]*"
            i += 1
        elif pat[i] == "?":
            out += "[^/]"
            i += 1
        else:
            out += re.escape(pat[i])
            i += 1
    return re.compile("^" + out + "$")


class Patterns:
    def __init__(self, pats):
        self.pats = list(pats)
        self.res = [glob_re(p) for p in self.pats]

    def match(self, path: str) -> bool:
        return any(r.match(path) for r in self.res)


# ---------------------------------------------------------------------------
# The tree: files, crates, dependencies
# ---------------------------------------------------------------------------


def need_tomllib():
    if tomllib is None:
        raise RuntimeError("check_fingerprints.py needs Python 3.11 or newer (tomllib)")


class Snapshot:
    """A git tree: its blobs and subtrees, the workspace's crates with their
    dependencies, and the inputs file – all read from git objects, so it is
    exactly the tree that is checked."""

    def __init__(self, tree: str, root: Path = ROOT, inputs_text=None):
        need_tomllib()
        self.tree, self.root = tree, root
        self.inputs_text = inputs_text
        self.blobs, self.trees = {}, {}
        out = git("ls-tree", "-r", "-t", "-z", "--full-tree", tree, cwd=root)
        for e in out.split("\0"):
            if not e:
                continue
            meta, path = e.split("\t", 1)
            _, typ, sha = meta.split()
            (self.blobs if typ == "blob" else self.trees if typ == "tree" else {})[path] = sha
        self._cache = {}
        self.crates = self._crates()
        self.cfg = self._inputs()

    def read(self, path: str) -> str:
        if path not in self._cache:
            sha = self.blobs.get(path)
            self._cache[path] = git("cat-file", "blob", sha, cwd=self.root) if sha else None
        return self._cache[path]

    def toml(self, path: str) -> dict:
        t = self.read(path)
        if t is None:
            raise RuntimeError("%s is not in tree %s" % (path, self.tree[:12]))
        return tomllib.loads(t)

    def _crates(self) -> dict:
        ws = self.toml("Cargo.toml").get("workspace", {})
        out = {}
        for d in ws.get("members", []):
            if any(c in d for c in "*?["):
                raise RuntimeError("workspace member globs are not supported: %s" % d)
            t = self.toml(d + "/Cargo.toml")
            out[t["package"]["name"]] = {"dir": d, "toml": t,
                                         "lib": (d + "/src/lib.rs") in self.blobs or "lib" in t}
        names = set(out)
        for c in out.values():
            c["deps"] = deps_of(c.pop("toml"), names)
        return out

    def _inputs(self) -> dict:
        t = tomllib.loads(self.inputs_text if self.inputs_text is not None else (self.read(INPUTS_FILE) or ""))
        inputs = t.get("inputs", {})
        unknown = sorted(set(inputs) - set(self.crates))
        if unknown:
            raise RuntimeError("%s: [inputs] of unknown crates: %s" % (INPUTS_FILE, ", ".join(unknown)))
        always = t.get("always", [])
        for a in always:
            if a.get("crate") not in self.crates:
                raise RuntimeError("%s: [[always]] of an unknown crate: %s" % (INPUTS_FILE, a.get("crate")))
        return {"global": Patterns(t.get("global", {}).get("paths", [])),
                "untested": Patterns(t.get("untested", {}).get("paths", [])),
                "inputs": {c: Patterns(p) for c, p in inputs.items()},
                "always": always}

    def crate_of(self, path: str):
        best = None
        for n, c in self.crates.items():
            d = c["dir"] + "/"
            if path.startswith(d) and (best is None or len(d) > len(self.crates[best]["dir"]) + 1):
                best = n
        return best


def deps_of(toml: dict, names: set) -> dict:
    """{"normal": set, "dev": set, "build": set} of the workspace crates a
    Cargo.toml depends on (also under [target.*], renamed ones by
    `package = …`)."""
    out = {"normal": set(), "dev": set(), "build": set()}
    tables = [toml] + list(toml.get("target", {}).values())
    for t in tables:
        for sec, kind in (("dependencies", "normal"), ("dev-dependencies", "dev"), ("build-dependencies", "build")):
            for key, val in (t.get(sec) or {}).items():
                name = val.get("package", key) if isinstance(val, dict) else key
                if name in names:
                    out[kind].add(name)
    return out


def closure(snap: Snapshot, crate: str) -> set:
    """The crate, its direct dependencies of every kind and their normal and
    build dependencies (a dependency's dev-dependencies do not reach it)."""
    c = snap.crates[crate]
    seen = {crate}
    todo = sorted(c["deps"]["normal"] | c["deps"]["dev"] | c["deps"]["build"])
    while todo:
        d = todo.pop()
        if d in seen:
            continue
        seen.add(d)
        dd = snap.crates[d]["deps"]
        todo.extend(sorted((dd["normal"] | dd["build"]) - seen))
    return seen


def dependents(snap: Snapshot, crates) -> set:
    """Every crate whose closure contains one of these."""
    crates = set(crates)
    return {c for c in snap.crates if closure(snap, c) & crates}


# ---------------------------------------------------------------------------
# Fingerprints
# ---------------------------------------------------------------------------


class Fingerprints:
    def __init__(self, snap: Snapshot):
        self.snap = snap
        cfg = snap.cfg
        glob, rest, ignored = [], [], []
        inputs = {c: [] for c in snap.crates}
        for path, sha in sorted(snap.blobs.items()):
            if cfg["global"].match(path):
                glob.append((path, sha))
                continue
            claimed = False
            for c, pats in cfg["inputs"].items():
                if pats.match(path):
                    inputs[c].append((path, sha))
                    claimed = True
            if snap.crate_of(path):
                claimed = True
            if claimed:
                continue
            if cfg["untested"].match(path):
                ignored.append(path)
            else:
                rest.append((path, sha))
        self.global_files, self.rest_files, self.untested_files = glob, rest, ignored
        self.global_hash = h("global", *("%s %s" % x for x in glob))
        self.rest_hash = h("rest", *("%s %s" % x for x in rest))
        self.own = {c: h("own", c, snap.trees.get(snap.crates[c]["dir"], "-"), *("%s %s" % x for x in inputs[c]))
                    for c in snap.crates}
        self.inputs = inputs
        self._closure = {c: closure(snap, c) for c in snap.crates}
        self.fp = {c: self.of(self._closure[c]) for c in snap.crates}

    def of(self, crates) -> str:
        return h(VERSION, self.global_hash, self.rest_hash, *("%s %s" % (d, self.own[d]) for d in sorted(crates)))

    def closure(self, crates) -> set:
        out = set()
        for c in crates:
            out |= self._closure[c]
        return out

    def parts(self, crates) -> dict:
        """What a record keeps to explain a later difference."""
        return {"global": self.global_hash, "rest": self.rest_hash,
                "own": {d: self.own[d] for d in sorted(self.closure(crates))}}


def units(fps: Fingerprints, makefile_wasm=None) -> dict:
    """kind -> {name: (fingerprint, crates of the unit)}. Crate kinds have one
    unit per crate; clippy-voice, wasm, web-build and webxr one unit each."""
    snap = fps.snap
    out = {k: {c: (fps.fp[c], {c}) for c in snap.crates} for k in CRATE_KINDS}
    vc, vf = VOICE_FEATURE
    if vc in snap.crates:
        feats = tomllib.loads(snap.read(snap.crates[vc]["dir"] + "/Cargo.toml")).get("features", {}).get(vf, [])
        touched = {vc} | {f.split("/")[0].removeprefix("dep:").rstrip("?") for f in feats
                          if f.split("/")[0].removeprefix("dep:").rstrip("?") in snap.crates}
        voice = dependents(snap, touched)
        out["clippy-voice"] = {"voice": (fps.of(fps.closure(voice)), voice)}
    wasm = set(makefile_wasm if makefile_wasm is not None else wasm_crates(snap)) & set(snap.crates)
    if wasm:
        out["wasm"] = {"wasm": (fps.of(fps.closure(wasm)), wasm)}
    for kind, names in (("web-build", WEB_CRATES), ("webxr", WEBXR_CRATES)):
        cs = set(names) & set(snap.crates)
        if cs:
            out[kind] = {kind: (fps.of(fps.closure(cs)), cs)}
    return out


def wasm_crates(snap: Snapshot) -> list:
    """The crates of `make test-wasm`: WASM_CRATES and the server lib."""
    mk = snap.read("Makefile") or ""
    m = re.search(r"^WASM_CRATES\s*:?=\s*(.*)$", mk, re.M)
    out = re.findall(r"-p\s+(\S+)", m.group(1)) if m else []
    body = mk.split("\ntest-wasm:", 1)[1].split("\n\n", 1)[0] if "\ntest-wasm:" in mk else ""
    out += [c for c in re.findall(r"-p\s+(\S+)", body) if not c.startswith("$")]
    return sorted(set(out))


# ---------------------------------------------------------------------------
# Records of passes
# ---------------------------------------------------------------------------


def record_path(rdir: Path, platform: str, kind: str, name: str, fp: str) -> Path:
    return rdir / "passes" / platform / kind / name / (fp + ".json")


def find_pass(rdir: Path, platform: str, kind: str, name: str, fp: str):
    try:
        r = json.loads(record_path(rdir, platform, kind, name, fp).read_text())
    except (OSError, ValueError):
        return None
    return r if r.get("fp") == fp and r.get("platform") == platform and r.get("kind") == kind else None


def latest_pass(rdir: Path, platform: str, kind: str, name: str):
    d = rdir / "passes" / platform / kind / name
    try:
        files = sorted(d.glob("*.json"), key=lambda p: p.stat().st_mtime, reverse=True)
    except OSError:
        return None
    for f in files[:1]:
        try:
            return json.loads(f.read_text())
        except (OSError, ValueError):
            return None
    return None


def write_pass(rdir: Path, platform: str, kind: str, name: str, fp: str, parts: dict, meta: dict) -> Path:
    p = record_path(rdir, platform, kind, name, fp)
    p.parent.mkdir(parents=True, exist_ok=True)
    rec = dict(meta, kind=kind, name=name, platform=platform, fp=fp, parts=parts)
    tmp = p.with_suffix(".tmp")
    tmp.write_text(json.dumps(rec, indent=1) + "\n")
    tmp.replace(p)
    return p


def drop_pass(rdir: Path, platform: str, kind: str, name: str, fp: str) -> bool:
    """Delete a pass record (the skip-bug alarm: the unit failed with this
    fingerprint, so the next check must run it)."""
    try:
        record_path(rdir, platform, kind, name, fp).unlink()
        return True
    except OSError:
        return False


def explain(old, parts: dict) -> str:
    """Why a unit runs: what differs from its latest pass on the platform."""
    if not old:
        return "no pass recorded on this platform"
    op = old.get("parts") or {}
    why = []
    if op.get("global") != parts["global"]:
        why.append("global files (Cargo.lock, toolchain, build.rs, check scripts …)")
    if op.get("rest") != parts["rest"]:
        why.append("files no list knows")
    oo, no = op.get("own") or {}, parts["own"]
    changed = sorted(c for c in no if oo.get(c) != no[c])
    if changed:
        why.append("changed: " + ", ".join(changed[:6]) + (" …" if len(changed) > 6 else ""))
    return "; ".join(why) or "fingerprint differs from the last pass"


def select(fps: Fingerprints, us: dict, rdir: Path, platform_of) -> dict:
    """kind -> [(name, "run" | "skip", why, fp, crates)]. platform_of(kind,
    name) is the platform the unit's run would have (None: its part is not
    planned; it runs)."""
    out = {}
    for kind, entries in us.items():
        rows = []
        for name, (fp, crates) in sorted(entries.items()):
            plat = platform_of(kind, name)
            hit = find_pass(rdir, plat, kind, name, fp) if plat else None
            if hit:
                rows.append((name, "skip", "passed on %s %s (%s)" % (plat, hit.get("time", "?"), hit.get("branch", "?")),
                             fp, crates))
            else:
                rows.append((name, "run", explain(latest_pass(rdir, plat, kind, name) if plat else None,
                                                  fps.parts(crates)), fp, crates))
        out[kind] = rows
    return out


# ---------------------------------------------------------------------------
# lint-inputs: literal paths outside a crate that no list covers
# ---------------------------------------------------------------------------

INCLUDE = re.compile(r'include_(?:str|bytes)!\(\s*"([^"]+)"\s*\)')
MANIFEST = re.compile(r'(?:concat!\(\s*env!\("CARGO_MANIFEST_DIR"\)\s*,\s*"([^"]+)"'
                      r'|env!\("CARGO_MANIFEST_DIR"\)\)?\s*\.join\(\s*"([^"]+)"\s*\))')


def norm(p: str) -> str:
    return os.path.normpath(p).replace(os.sep, "/")


def lint_inputs(snap: Snapshot, fps: Fingerprints) -> list:
    """(crate, source file, path) of every literal include_str!/include_bytes!
    path and CARGO_MANIFEST_DIR path outside the crate's folder that is not
    in its closure's folders, its [inputs], [global] or a folder of the tree
    git does not track (data/, test-output/: machine data)."""
    bad = []
    for path in snap.blobs:
        if not path.endswith(".rs"):
            continue
        crate = snap.crate_of(path)
        if not crate:
            continue
        text = snap.read(path) or ""
        base = snap.crates[crate]["dir"]
        refs = [norm(str(Path(path).parent / m)) for m in INCLUDE.findall(text)]
        for a, b in MANIFEST.findall(text):
            refs.append(norm(base + "/" + (a or b).lstrip("/")))
        clos = fps.closure([crate])
        dirs = [snap.crates[c]["dir"] + "/" for c in clos]
        for r in refs:
            if r.startswith("..") or any(r.startswith(d) or r + "/" == d for d in dirs):
                continue
            if snap.cfg["global"].match(r) or any(snap.cfg["inputs"].get(c) and snap.cfg["inputs"][c].match(r)
                                                  for c in clos):
                continue
            if not any(b.startswith(r.rstrip("/") + "/") or b == r for b in snap.blobs):
                continue  # not tracked (data/, test-output/): machine data or written by the test
            if r in snap.trees and any(snap.cfg["inputs"].get(c) and any(snap.cfg["inputs"][c].match(b)
                                       for b in snap.blobs if b.startswith(r + "/")) for c in clos):
                continue
            bad.append((crate, path, r))
    return sorted(set(bad))


def main(argv=None) -> int:
    argv = list(sys.argv[1:] if argv is None else argv)
    cmd = argv.pop(0) if argv else "show"
    if cmd in ("-h", "--help"):
        print(__doc__)
        return 0
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import merge_check as mc  # the working tree's hash, the records' folder
    if cmd == "diff":
        if len(argv) != 2:
            print("diff A B", file=sys.stderr)
            return 2
        text = (ROOT / INPUTS_FILE).read_text()
        f = [Fingerprints(Snapshot(git("rev-parse", r + "^{tree}").strip(), inputs_text=text)) for r in argv]
        ua, ub = units(f[0]), units(f[1])
        for kind in ub:
            run = sorted(n for n in ub[kind] if ua.get(kind, {}).get(n, (None,))[0] != ub[kind][n][0])
            print("%-13s run %2d of %2d: %s" % (kind, len(run), len(ub[kind]), ", ".join(run) or "-"))
        return 0
    tree = argv[0] if argv else mc.tree_hash()
    snap = Snapshot(tree)
    fps = Fingerprints(snap)
    if cmd == "show":
        print("tree %s: %d crates, %d global, %d rest, %d untested files" % (
            tree[:12], len(snap.crates), len(fps.global_files), len(fps.rest_files), len(fps.untested_files)))
        for p, _ in fps.rest_files[:20]:
            print("  rest: %s" % p)
        for c in sorted(snap.crates):
            print("  %-18s %s  (%d crates)" % (c, fps.fp[c][:16], len(fps._closure[c])))
        for k, e in units(fps).items():
            if k not in CRATE_KINDS:
                for n, (fp, cs) in e.items():
                    print("  %-18s %s  (%d crates)" % (k, fp[:16], len(cs)))
        return 0
    if cmd == "lint-inputs":
        bad = lint_inputs(snap, fps)
        for c, f, r in bad:
            print("%s: %s reads %s – add it to [inputs] %s in %s" % (c, f, r, c, INPUTS_FILE))
        return 1 if bad else 0
    print("unknown command %s (show, lint-inputs)" % cmd, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
