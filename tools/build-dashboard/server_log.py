#!/usr/bin/env python3
"""The build log's status lines, `test-output/build-log/DAY/servers.jsonl`
(dashboard 1.34.0; spec 11.2.1 *Build log and art project*).

The dashboard adds its masked status once a minute. Written whole, a line
was about 800 KB (over 90 % of it the worlds' tiles, the same every minute)
and a day 1.1 GB. Now the first line of a day, and the first after a start
of the dashboard, is whole, and every other line holds

    time      when it was taken
    status    only what the log's readers use (OCW-ART's incidents and
              journal): `machines` with `name`, `online`, `error` and the
              disks' `name` and `pct`
    delta     what changed in the whole status since the line before
    n         the line's number since the last whole one

Nothing is lost: `rows(path)` (or `server_log.py cat FILE`) gives every line
with its whole status again. Old logs, whole lines only, read the same way.

A delta of an object: `s` {key: new value}, `p` {key: delta}, `x` [keys that
are gone]. A delta of a list of objects: `l`, one entry per item: `i` (the
old item i as it was), `[i, delta]` (the old item i, changed), `{"v": item}`
(a new one).

    server_log.py cat FILE             every line with its whole status
    server_log.py shrink FILE…         how much smaller the files would get
                                       (reads only, writes nothing)
    server_log.py shrink --write FILE… writes FILE.small beside each file and
                                       checks it against the old one
    server_log.py shrink --replace FILE… the same, then puts it in FILE's place
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import sys
import time
from pathlib import Path

# Lists longer than this are written whole when they change (matching their
# items costs the square of the length).
MAX_MATCH = 300
# `shrink --write` needs this much free disk, and leaves files alone that were
# written to within the last minutes (the dashboard's file of the day).
MIN_FREE = 1 << 30
QUIET_S = 600.0


def dumps(o) -> str:
    return json.dumps(o, separators=(",", ":"), sort_keys=True)


def stamp(now: float | None = None) -> str:
    """Local time with its offset, 2026-12-26T18:54:00+01:00."""
    t = time.localtime(now if now is not None else time.time())
    off = time.strftime("%z", t)
    return time.strftime("%Y-%m-%dT%H:%M:%S", t) + (off[:3] + ":" + off[3:] if off else "")


def brief(status: dict) -> dict:
    """The part of the status every line holds: the fields the log's readers
    use (OCW-ART: ocwart/incidents.py, ocwart/journal.py). A reader that
    needs another field from each line adds it here, or reads `rows`."""
    out = []
    for m in status.get("machines") or []:
        b = {k: m[k] for k in ("name", "online", "error") if k in m}
        if m.get("disks"):
            b["disks"] = [{k: d[k] for k in ("name", "pct") if k in d} for d in m["disks"]]
        out.append(b)
    return {"machines": out}


def _same(a, b) -> bool:
    # == alone takes 1, 1.0 and True for the same.
    return a == b and dumps(a) == dumps(b)


def _objects(v) -> bool:
    return isinstance(v, list) and 0 < len(v) <= MAX_MATCH and all(isinstance(x, dict) for x in v)


def _likeness(a: dict, b: dict) -> int:
    """How much text two objects share, in their top-level values."""
    return sum(len(k) + len(dumps(v)) for k, v in b.items() if k in a and a[k] == v)


def _diff_list(old: list, new: list) -> dict:
    at = {}
    for i, o in enumerate(old):
        at.setdefault(dumps(o), i)
    out = [at.get(dumps(x)) for x in new]
    free = [i for i in range(len(old)) if i not in set(out)]
    for j, x in enumerate(new):
        if out[j] is not None:
            continue
        best = max(free, key=lambda i: (_likeness(old[i], x), i == j), default=None)
        if best is None or not _likeness(old[best], x):
            out[j] = {"v": x}
            continue
        d = _diff_dict(old[best], x)
        if len(dumps(d)) < len(dumps(x)):
            free.remove(best)
            out[j] = [best, d]
        else:
            out[j] = {"v": x}
    return {"l": out}


def _diff_dict(old: dict, new: dict) -> dict:
    s, p = {}, {}
    for k, v in new.items():
        if k not in old:
            s[k] = v
            continue
        o = old[k]
        if _same(o, v):
            continue
        d = None
        if isinstance(o, dict) and isinstance(v, dict):
            d = _diff_dict(o, v)
        elif _objects(o) and _objects(v):
            d = _diff_list(o, v)
        if d is not None and len(dumps(d)) < len(dumps(v)):
            p[k] = d
        else:
            s[k] = v
    x = sorted(k for k in old if k not in new)
    return {k: v for k, v in (("s", s), ("p", p), ("x", x)) if v}


def diff(old: dict, new: dict) -> dict:
    """What changed from old to new (both plain JSON objects)."""
    return _diff_dict(old, new)


def patch(old, d: dict):
    """old with the delta d; old itself stays as it is."""
    if "l" in d:
        return [old[e] if isinstance(e, int) else e["v"] if isinstance(e, dict) else patch(old[e[0]], e[1])
                for e in d["l"]]
    gone = set(d.get("x") or ())
    out = {k: v for k, v in old.items() if k not in gone}
    out.update(d.get("s") or {})
    for k, v in (d.get("p") or {}).items():
        out[k] = patch(old[k], v)
    return out


class Encoder:
    """Turns statuses into the log's lines (without the newline)."""

    def __init__(self):
        self.reset()

    def reset(self):
        """The next line is a whole one."""
        self.last, self.n = None, 0

    def line(self, when: str, status: dict) -> str:
        # A plain JSON copy: later changes of the caller's objects do not count.
        status = json.loads(json.dumps(status))
        last, self.last = self.last, status
        if last is None:
            self.n = 0
            return dumps({"time": when, "status": status})
        self.n += 1
        return dumps({"time": when, "status": brief(status), "delta": diff(last, status), "n": self.n})


class Decoder:
    """The log's lines back into {"time", "status"} with the whole status."""

    def __init__(self):
        self.last, self.n = None, 0

    def row(self, line) -> dict | None:
        """None for a broken line, and for the deltas after one up to the
        next whole line."""
        try:
            r = json.loads(line)
            if "delta" not in r:
                self.last, self.n = r["status"], 0
                return r
            if self.last is None or r["n"] != self.n + 1:
                raise ValueError("a line is missing")
            self.last, self.n = patch(self.last, r["delta"]), r["n"]
            return {"time": r["time"], "status": self.last}
        except (ValueError, KeyError, TypeError, IndexError, AttributeError):
            self.last = None
            return None


def rows(path: Path):
    """Every readable line of a log, old or new, with its whole status."""
    dec = Decoder()
    with open(path, "rb") as f:
        for line in f:
            r = dec.row(line)
            if r is not None:
                yield r


class Log:
    """The dashboard's writer: one file per day, whole lines at its start and
    after a failure."""

    def __init__(self):
        self.enc, self.path = Encoder(), None

    def append(self, path: Path, status: dict, now: float | None = None):
        if path != self.path:
            self.enc.reset()
            self.path = path
        try:
            data = (self.enc.line(stamp(now), status) + "\n").encode()
            path.parent.mkdir(parents=True, exist_ok=True)
            with open(path, "a+b", buffering=0) as f:
                size = f.seek(0, os.SEEK_END)
                if size:
                    f.seek(size - 1)
                    if f.read(1) != b"\n":  # a line cut off by a crash
                        data = b"\n" + data
                try:
                    done = 0
                    while done < len(data):
                        done += f.write(data[done:])
                except OSError:  # a full disk: no half line stays
                    f.truncate(size)
                    raise
        except Exception:
            self.enc.reset()
            raise


# ------------------------------------------------------------ old logs


def shrunk_lines(path: Path):
    """The file's lines in the small form, one for one. Lines that cannot be
    read, or that hold more than a time and a status, stay as they are."""
    dec, enc = Decoder(), Encoder()
    with open(path, "rb") as f:
        for raw in f:
            r = dec.row(raw)
            if r is None or set(r) != {"time", "status"} or not isinstance(r["status"], dict):
                enc.reset()
                yield raw if raw.endswith(b"\n") else raw + b"\n"
            else:
                yield (enc.line(r["time"], r["status"]) + "\n").encode()


def compare(old: Path, new: Path) -> int:
    """The number of lines; ValueError when a line's whole content, or a field
    the log's readers take from the line itself, differs."""
    a, b, n = Decoder(), Decoder(), 0
    with open(old, "rb") as fa, open(new, "rb") as fb:
        while True:
            la, lb = fa.readline(), fb.readline()
            if not la and not lb:
                return n
            n += 1
            if not la or not lb:
                raise ValueError("line %d is in one file only" % n)
            ra, rb = a.row(la), b.row(lb)
            if ra is None or rb is None:
                if la.rstrip(b"\n") != lb.rstrip(b"\n"):
                    raise ValueError("line %d differs (not readable)" % n)
                continue
            if dumps(ra) != dumps(rb):
                raise ValueError("line %d: the whole status differs" % n)
            xa, xb = json.loads(la), json.loads(lb)
            if xa["time"] != xb["time"] or dumps(brief(xa["status"])) != dumps(brief(xb["status"])):
                raise ValueError("line %d: a field the readers use differs" % n)


def shrink(path: Path, write: bool = False, replace: bool = False, now: float | None = None) -> dict:
    """{"old", "new", "lines", "done"} in bytes and lines. Writes nothing
    unless write or replace; the old file goes only with replace, after the
    new one was compared with it."""
    path = Path(path).resolve()
    st = path.stat()
    out = {"path": str(path), "old": st.st_size, "new": 0, "lines": 0, "done": "nothing written"}
    if not (write or replace):
        for line in shrunk_lines(path):
            out["new"] += len(line)
            out["lines"] += 1
        return out
    if (now if now is not None else time.time()) - st.st_mtime < QUIET_S:
        raise ValueError("written to within the last %d minutes, left alone" % (QUIET_S / 60))
    if shutil.disk_usage(path.parent).free < MIN_FREE:
        raise ValueError("less than 1 GB free on its disk")
    small = path.with_name(path.name + ".small")
    keep = False
    # "x": a file that is there already is somebody's, never overwritten.
    f = open(small, "xb")
    try:
        with f:
            for line in shrunk_lines(path):
                f.write(line)
            f.flush()
            os.fsync(f.fileno())
        out["lines"] = compare(path, small)
        out["new"] = small.stat().st_size
        if out["new"] >= out["old"]:
            out["done"] = "small already, left alone"
            return out
        shutil.copystat(path, small)
        if replace:
            s2 = path.stat()
            if (s2.st_size, s2.st_mtime_ns) != (st.st_size, st.st_mtime_ns):
                raise ValueError("changed meanwhile, left alone")
            os.replace(small, path)
            out["done"] = "checked and replaced"
        else:
            out["done"] = "checked, written to " + small.name
        keep = True
        return out
    finally:
        if not keep:
            small.unlink(missing_ok=True)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="The build log's servers.jsonl: read it, make old files small")
    sub = ap.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("cat", help="print every line with its whole status")
    c.add_argument("file", type=Path)
    s = sub.add_parser("shrink", help="make old files small (without an option: only says how much it would save)")
    s.add_argument("files", type=Path, nargs="+", metavar="FILE")
    g = s.add_mutually_exclusive_group()
    g.add_argument("--write", action="store_true", help="write FILE.small beside each file and compare the two")
    g.add_argument("--replace", action="store_true", help="the same, then replace FILE by it")
    a = ap.parse_args(argv)
    if a.cmd == "cat":
        for r in rows(a.file):
            print(dumps(r))
        return 0
    bad, old, new = 0, 0, 0
    for f in a.files:
        try:
            r = shrink(f, a.write, a.replace)
        except (OSError, ValueError) as e:
            bad += 1
            print("%s: %s" % (f, e), file=sys.stderr)
            continue
        old, new = old + r["old"], new + r["new"]
        print("%s: %d lines, %.1f MB -> %.1f MB (%s)" % (f, r["lines"], r["old"] / 1e6, r["new"] / 1e6, r["done"]),
              flush=True)
    print("together: %.1f MB -> %.1f MB, %.1f MB less%s" % (
        old / 1e6, new / 1e6, (old - new) / 1e6, "" if a.write or a.replace else " (dry run, nothing written)"))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
