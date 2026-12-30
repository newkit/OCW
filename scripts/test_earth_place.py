#!/usr/bin/env python3
"""The places of the picture and memory tests on the published earth (spec
11.4 *Places on the earth*): scripts/earth_place.py, the scene files, and
that a run whose map did not load fails.

    python3 scripts/test_earth_place.py
"""
import glob
import importlib.util
import json
import math
import os
import re
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


ep = load("earth_place", "earth_place.py")
LISTS = sorted(glob.glob(os.path.join(HERE, "*.toml")) + glob.glob(os.path.join(HERE, "*-shots.json")))


def apart_m(a, b):
    return math.hypot((a[0] - b[0]) * 111200, (a[1] - b[1]) * 111320 * math.cos(math.radians(a[0])))


class Places(unittest.TestCase):
    def test_the_origins_are_those_of_the_builds(self):
        # `origin` of each region's zone, as its build wrote it.
        for region, origin in {"liechtenstein": (47.159158697363125, 9.554093872287124),
                               "andorra": (42.54283610457849, 1.599452405584115),
                               "blackforest": (48.8772490158103, 8.372629477389404),
                               "tenerife": (28.287615004267433, -16.519375550847528)}.items():
            self.assertLess(apart_m(ep.degrees(region, 0, 0), origin), 0.01, region)

    def test_a_place_is_an_address_on_the_earth(self):
        self.assertRegex(ep.world("tenerife", "-10919,5333"), r"/worlds/earth/root\.json#28\.\d{5},-16\.\d{5}$")
        self.assertTrue(ep.world("liechtenstein", route="Vaduz - Malbun").endswith("#47.13956,9.52156"))
        with self.assertRaises(KeyError):
            ep.world("tenerife", route="nowhere")

    def test_no_list_names_a_map_that_is_gone(self):
        # Published per-region grids answer 404 (spec 4.7.5).
        for path in LISTS + glob.glob(os.path.join(HERE, "*shots*.py")):
            with open(path) as f:
                self.assertNotRegex(f.read(), r"https://[^/\"]+/worlds/grid", path)

    def test_the_scenes_open_the_earth_where_they_start(self):
        seen = 0
        for path in LISTS:
            with open(path) as f:
                text = f.read()
            # One place per `world`: the start beside it (metres) is the
            # same place in one of the regions.
            for m in re.finditer(r'worlds/earth/root\.json#([-\d.]+),([-\d.]+)"(?:, "--free-ride")?'
                                 r'(?:, "--start(?:=|", ")|\nstart = ")([-\d.]+),([-\d.]+)"', text):
                at, near = (float(m[1]), float(m[2])), (float(m[3]), float(m[4]))
                best = min(apart_m(at, ep.degrees(r, *near)) for r in ep.FRAMES)
                self.assertLess(best, 2, f"{path}: {m[0]}")
                seen += 1
        self.assertGreater(seen, 90)

    def test_the_lists_places_are_known(self):
        for name in ("material-web-shots", "sky-dome-shots", "sky-atmosphere-shots"):
            with open(os.path.join(HERE, f"{name}.json")) as f:
                conf = json.load(f)
            for s in conf.get("scenes") or conf["places"]:
                self.assertIn("/worlds/earth/", ep.world(s["world"], s.get("near"), s.get("route")))


class Failing(unittest.TestCase):
    def test_a_picture_run_without_its_map_fails(self):
        with open(os.path.join(HERE, "../.claude/skills/run-ocw/drive.sh")) as f:
            drive = f.read()
        at = drive.index("world_check() {")
        check = drive[at:drive.index("\n}\n", at) + 3]
        # Of a screenshot and of a video.
        self.assertEqual(drive.count("\n  world_check\n"), 2)
        # The app's own words, or the check would pass or fail for all.
        for file, words in (("apps/desktop/src/world_stream.rs", ("world package {line}", "world: a lean ride from",
                                                                 "world streaming: started with")),
                            ("apps/desktop/src/main.rs", ("--world: {why}",))):
            with open(os.path.join(HERE, "..", file)) as f:
                app = f.read()
            for w in words:
                self.assertIn(w, app)
        earth = ep.world("liechtenstein", "0,0")
        gone = "--world: This map is no longer available; choose the place on the globe\n"
        there = "\x1b[32mINFO\x1b[0m ocw_desktop: world: a lean ride from -2430, 2220: 4 blocks\n"
        # A long video can log much more than a pipe holds after startup.
        long_log = there + "INFO frame recorded\n" * 100_000
        with tempfile.TemporaryDirectory() as d:
            for text, args, code in ((there, ["--world", earth], 0), (gone, ["--world", earth], 1),
                                     (long_log, [f"--world={earth}"], 0),
                                     (gone, [f"--world={earth}"], 1), ("", ["--world", earth, "--join", "x"], 0),
                                     ("", ["--route", "hills"], 0), ("", ["--world", "a.ocwpkg"], 0)):
                log = os.path.join(d, "a.log")
                with open(log, "w") as f:
                    f.write(text)
                r = subprocess.run(["bash", "-c", f'set -euo pipefail; log=$1; shift; APP_ARGS=("$@")\n{check}world_check',
                                    "-", log, *args], capture_output=True, text=True)
                self.assertEqual(r.returncode, code, (args, r.stderr))
                self.assertEqual("was not loaded" in r.stderr, code == 1)

    def test_a_phone_ride_without_its_map_fails(self):
        phone = load("ride_phone", "test-ride-phone-memory.py")
        self.assertTrue(phone.map_verdict([{"tiles": 0}, {"tiles": 12}])[0])
        self.assertFalse(phone.map_verdict([{"tiles": 0}, {"tiles": None}, {}])[0])
        ok, text = phone.map_verdict([{"tiles": 9}], "This map is no longer available")
        self.assertFalse(ok)
        self.assertIn("no longer available", text)
        for region in phone.REGION_START:
            self.assertIn("%2Fworlds%2Fearth%2F", phone.region_query(region, "on"))


class LookSuite(unittest.TestCase):
    def test_both_trees_ride_one_version_of_the_earth(self):
        try:
            import tomllib  # noqa: F401, PLC0415
        except ModuleNotFoundError:
            self.skipTest("Python 3.11+")
        ls = load("look_suite", "look_suite.py")
        os.environ["OCW_LOOK_EARTH"] = "2026.12.22.2"
        try:
            worlds = [r["world"] for r in ls.load()["region"]]
        finally:
            del os.environ["OCW_LOOK_EARTH"]
        self.assertTrue(all("/earth/versions/2026.12.22.2.json#" in w for w in worlds), worlds)


if __name__ == "__main__":
    unittest.main()
