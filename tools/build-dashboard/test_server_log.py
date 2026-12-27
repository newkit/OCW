#!/usr/bin/env python3
"""The build log's servers.jsonl: small lines, nothing lost, the readers'
fields on every line (server_log.py)."""

import contextlib
import io
import json
import os
import random
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

import dashboard as d
import server_log as sl

MB = 1_000_000
# A day of 1,440 lines stays under this (it was 1.1 GB), and so does what a
# line adds on average: the guard against a new big part of the status.
DAY_MAX = 50 * MB
LINE_MAX = DAY_MAX // 1440


def worlds(n=6, tiles=7000):
    return {"worlds": [{"world": "world-%d" % w, "level": 98.5, "measured": "2026-12-20",
                        "tiles": [[w, t, 1000 + t, 3, 0.25] for t in range(tiles)]} for w in range(n)]}


def job(i, minute):
    return {"checkout": "OCW-worktree-agent-%08x" % i, "command": "cargo test --workspace --part %d " % i + "x" * 250,
            "description": "Checking part %d" % i, "description_detail": "why this job runs " * 25,
            "started": 1000 + i, "elapsed": 60 * minute, "cpu": (minute * 37 + i) % 800 / 10, "state": "running",
            "kinds": [{"kind": "rustc", "count": 3, "rss": 10 ** 9 + minute * 4096, "example": "rustc --crate " * 6}]}


def status(minute, jobs=8, quality=None):
    """A status of the real one's shape and size (about 800 KB, a tenth of
    it without the worlds)."""
    machines = []
    for i, name in enumerate(("marge", "leela", "macos", "paris")):
        m = {"name": name, "os": "linux", "online": not (name == "paris" and minute % 50 > 45),
             "disks": [{"name": "home", "pct": 40.0 + minute % 60, "free": 10 ** 12 - minute * 4096, "used": 5}],
             "load": [minute % 7, 1.5, 2.5], "uptime": 1000 + 60 * minute, "roles": ["build", "test"],
             "tasks": [job(100 * i + k, minute) for k in range(minute // 40, minute // 40 + jobs)],
             "queue": {"queued": [job(900 + i, 0)], "slots": 2}}
        if not m["online"]:
            m["error"] = "ssh timed out"
        machines.append(m)
    return {"machines": machines, "generated_at": 1.8e9 + 60 * minute, "world_quality": quality or worlds(),
            "merge_queue": {"age_s": minute * 60, "landed": [{"branch": "b%d" % k, "sha": "%040x" % k, "log": "l" * 150}
                                                             for k in range(minute // 90, minute // 90 + 30)]}}


def readers_view(line):
    """What OCW-ART reads of a line, the way it does (json.loads, then
    incidents.build_log_incidents and journal.builds_of)."""
    r = json.loads(line)
    return (str(r.get("time", ""))[11:19],
            [(m.get("name", "?"), bool(m.get("online")), m.get("error"),
              [(k.get("name"), k.get("pct")) for k in m.get("disks") or []])
             for m in (r.get("status") or {}).get("machines", []) or []])


class SmallLinesTest(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.dir = Path(t.name)

    def test_a_day_with_unchanged_worlds_stays_small(self):
        # Steps of half an hour stand for those of a minute: they change more.
        enc, q, sizes = sl.Encoder(), worlds(), []
        for minute in range(0, 1440, 30):
            sizes.append(len(enc.line("t", status(minute, quality=q))))
        self.assertGreater(sizes[0], 700_000, "the sample is as big as the real status")
        self.assertLess(max(sizes[1:]), LINE_MAX)
        self.assertLess(sizes[0] + 1440 * sum(sizes[1:]) / len(sizes[1:]), DAY_MAX)

    def test_changed_worlds_are_written_once(self):
        enc, a, b = sl.Encoder(), worlds(), worlds()
        b["worlds"][2]["tiles"][7][2] = -1
        n = [len(enc.line("t", status(1, quality=q))) for q in (a, a, b, b)]
        self.assertLess(n[1], 5_000)
        self.assertGreater(n[2], 100_000)
        self.assertLess(n[2], 250_000, "one world of six")
        self.assertLess(n[3], 5_000)

    def test_every_line_has_the_readers_fields(self):
        enc, q = sl.Encoder(), worlds(2, 10)
        for minute in range(0, 120):
            st = status(minute, 2, q)
            whole = sl.dumps({"time": "2026-12-26T10:00:00+01:00", "status": st})
            self.assertEqual(readers_view(enc.line("2026-12-26T10:00:00+01:00", st)), readers_view(whole))

    def test_the_dashboards_loop_writes_small_lines_that_lose_nothing(self):
        made = []

        class Dash:
            class stop:
                @staticmethod
                def wait(_):
                    return len(made) >= 20

            @staticmethod
            def snapshot():
                st = status(len(made))
                made.append(json.loads(json.dumps(st)))
                st["coordinator"] = {"big": "x" * 1000}
                st["machines"][0]["battery"] = {"pct": 5, "history": [1, 2]}
                made[-1]["machines"][0]["battery"] = {"pct": 5}
                return st
        d.record_loop(Dash, self.dir, 0)
        files = list(self.dir.glob("*/servers.jsonl"))
        self.assertEqual(sum(len(f.read_bytes().splitlines()) for f in files), 20)
        self.assertLess(sum(f.stat().st_size for f in files), 2 * MB + 20 * LINE_MAX)
        got = [r["status"] for f in sorted(files) for r in sl.rows(f)]
        self.assertEqual([sl.dumps(x) for x in got], [sl.dumps(x) for x in made])


class DeltaTest(unittest.TestCase):
    def test_random_changes_come_back_exactly(self):
        rnd = random.Random(5)

        def value(depth):
            kind = rnd.randrange(9 if depth else 6)
            if kind < 6:
                return [None, True, 1, 1.0, "text", 0][kind]
            if kind == 6:
                return {rnd.choice("abcdlspvx"): value(depth - 1) for _ in range(rnd.randrange(4))}
            if kind == 7:
                return [value(depth - 1) for _ in range(rnd.randrange(4))]
            return [{"name": rnd.randrange(5), "t": "same text " * 5, "v": value(depth - 1)}
                    for _ in range(rnd.randrange(5))]
        old = {}
        for _ in range(3000):
            new = dict(old)
            for k in rnd.sample("abcdlspvx", 3):
                new[k] = value(3)
            new.pop(rnd.choice("abcdlspvx"), None)
            before = sl.dumps(old)
            delta = json.loads(json.dumps(sl.diff(old, new)))
            self.assertEqual(sl.dumps(sl.patch(old, delta)), sl.dumps(new))
            self.assertEqual(sl.dumps(old), before, "the old status stays as it was")
            old = new

    def test_a_list_item_that_moves_keeps_its_long_text_unwritten(self):
        a = {"tasks": [job(i, 1) for i in range(5)]}
        b = {"tasks": [job(9, 2)] + [job(i, 2) for i in range(1, 5)]}
        text = sl.dumps(sl.diff(a, b))
        self.assertIn("--part 9 ", text)
        self.assertNotIn("--part 3 ", text)

    def test_a_broken_line_costs_only_the_lines_up_to_the_next_whole_one(self):
        enc, dec = sl.Encoder(), sl.Decoder()
        lines = [enc.line(str(i), {"a": i}) for i in range(4)]
        enc.reset()
        lines += [enc.line(str(i), {"a": i}) for i in range(4, 6)]
        del lines[1]  # lost: line 2 must not be put on top of line 0
        got = [dec.row(x) for x in lines[:1] + ["{half"] + lines[1:]]
        self.assertEqual([r and r["status"]["a"] for r in got], [0, None, None, None, 4, 5])


class LogTest(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.dir = Path(t.name)

    def test_each_day_and_each_start_begins_with_a_whole_line(self):
        a, b, log = self.dir / "1" / "servers.jsonl", self.dir / "2" / "servers.jsonl", sl.Log()
        for p in (a, a, b, b):
            log.append(p, {"x": 1})
        sl.Log().append(b, {"x": 2})
        self.assertEqual(["delta" in json.loads(x) for x in a.read_text().splitlines()], [False, True])
        self.assertEqual(["delta" in json.loads(x) for x in b.read_text().splitlines()], [False, True, False])
        self.assertEqual([r["status"]["x"] for r in sl.rows(b)], [1, 1, 2])
        self.assertRegex(next(sl.rows(a))["time"], r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d[+-]\d\d:\d\d$")

    def test_a_full_disk_leaves_no_half_line(self):
        p, log = self.dir / "servers.jsonl", sl.Log()
        log.append(p, {"x": 1})
        real = open

        class Full:
            def __init__(self, f):
                self.f = f

            def __enter__(self):
                return self

            def __exit__(self, *a):
                self.f.close()

            def __getattr__(self, k):
                return getattr(self.f, k)

            def write(self, data):
                self.f.write(data[:5])
                raise OSError(28, "No space left on device")
        with mock.patch.object(sl, "open", lambda *a, **k: Full(real(*a, **k)), create=True):
            with self.assertRaises(OSError):
                log.append(p, {"x": 2})
        log.append(p, {"x": 3})
        self.assertEqual([r["status"]["x"] for r in sl.rows(p)], [1, 3])
        self.assertEqual(len(p.read_text().splitlines()), 2)

    def test_a_line_cut_off_by_a_crash_does_not_spoil_the_next(self):
        p = self.dir / "servers.jsonl"
        p.write_text('{"time":"t","sta')
        sl.Log().append(p, {"x": 1})
        self.assertEqual([r["status"]["x"] for r in sl.rows(p)], [1])


class ShrinkTest(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.path = Path(t.name) / "servers.jsonl"
        q = worlds(2, 500)
        lines = [sl.dumps({"time": "2026-12-20T10:%02d:00+01:00" % i, "status": status(i, 2, q)}) for i in range(30)]
        lines.insert(10, '{"time": broken')
        self.path.write_text("\n".join(lines) + "\n")
        old = time.time() - 86400
        os.utime(self.path, (old, old))
        self.before = self.path.read_bytes()

    def names(self):
        return sorted(p.name for p in self.path.parent.iterdir())

    def test_the_default_only_counts(self):
        with contextlib.redirect_stdout(io.StringIO()) as out:
            self.assertEqual(sl.main(["shrink", str(self.path)]), 0)
        self.assertIn("nothing written", out.getvalue())
        self.assertEqual(self.names(), ["servers.jsonl"])
        self.assertEqual(self.path.read_bytes(), self.before)

    def test_write_leaves_the_old_file_and_replace_swaps_it(self):
        dry = sl.shrink(self.path)
        r = sl.shrink(self.path, write=True)
        self.assertEqual(self.names(), ["servers.jsonl", "servers.jsonl.small"])
        self.assertEqual(self.path.read_bytes(), self.before)
        self.assertEqual((r["new"], r["lines"]), (dry["new"], 31))
        self.assertLess(r["new"], r["old"] / 5)
        with self.assertRaises(OSError):  # a .small that is there is not overwritten
            sl.shrink(self.path, replace=True)
        self.path.with_name("servers.jsonl.small").unlink()
        want = [sl.dumps(x) for x in sl.rows(self.path)]
        mtime = self.path.stat().st_mtime
        views = [readers_view(x) for x in self.before.splitlines() if b"broken" not in x]
        sl.shrink(self.path, replace=True)
        self.assertEqual(self.names(), ["servers.jsonl"])
        self.assertEqual([sl.dumps(x) for x in sl.rows(self.path)], want)
        now = self.path.read_bytes().splitlines()
        self.assertEqual(now[10], b'{"time": broken')
        self.assertEqual([readers_view(x) for x in now if b"broken" not in x], views)
        self.assertAlmostEqual(self.path.stat().st_mtime, mtime, places=3)
        self.assertEqual(sl.shrink(self.path, replace=True)["done"], "small already, left alone")

    def test_a_difference_keeps_the_old_file(self):
        real = sl.shrunk_lines

        def wrong(path):
            for i, x in enumerate(real(path)):
                yield x.replace(b'"online":true', b'"online":false') if i == 5 else x
        with mock.patch.object(sl, "shrunk_lines", wrong), self.assertRaisesRegex(ValueError, "line 6"):
            sl.shrink(self.path, replace=True)
        self.assertEqual(self.names(), ["servers.jsonl"])
        self.assertEqual(self.path.read_bytes(), self.before)

    def test_the_file_of_the_day_is_left_alone(self):
        os.utime(self.path)
        with self.assertRaisesRegex(ValueError, "written to"):
            sl.shrink(self.path, replace=True)
        self.assertEqual(self.names(), ["servers.jsonl"])


if __name__ == "__main__":
    unittest.main()
