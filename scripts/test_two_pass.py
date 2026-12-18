#!/usr/bin/env python3
"""Unit tests of the world build driver's helpers (scripts/two-pass-build.sh,
spec 4.7 *One build driver*): the piece plan of every region config
(scripts/two-pass/plan.py), the piece machines (scripts/two-pass/machines.py:
a disabled or offline machine is never used) and the configs themselves
(sourced by bash, the keys the driver and step script read). No machine, no
network. Run: python3 scripts/test_two_pass.py (make test-two-pass-scripts)."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE / "two-pass"))
import machines  # noqa: E402
import plan  # noqa: E402

CONFS = HERE / "two-pass"
REGIONS = {
    # config: (pieces, borders, UTM zone)
    "blackforest-north": (12, 17, 32),
    "bf-proof": (4, 4, 32),
    "liechtenstein": (1, 0, 32),
    "andorra": (1, 0, 31),
    "tenerife": (1, 0, 28),
}


def conf(name):
    return plan.conf_vars(str(CONFS / f"{name}.conf"))


class PlanTest(unittest.TestCase):
    def test_every_region_has_a_config(self):
        have = {p.stem for p in CONFS.glob("*.conf")}
        self.assertEqual(have, set(REGIONS), "a new config needs its row in REGIONS")

    def test_piece_counts(self):
        for name, (n, nb, _) in REGIONS.items():
            pieces, borders = plan.plan(conf(name))
            self.assertEqual(len(pieces), n, name)
            self.assertEqual(len(borders), nb, name)

    def test_pieces_tile_the_box_and_its_outer_margin(self):
        for name in REGIONS:
            c = conf(name)
            pieces, _ = plan.plan(c)
            s, w, n, e = (float(x) for x in c["BOX"].split(","))
            o = float(c.get("OUTER_DEG", "0.05"))
            area = sum((b[2] - b[0]) * (b[3] - b[1]) for b in pieces.values())
            self.assertAlmostEqual(area, (n - s + 2 * o) * (e - w + 2 * o), places=6, msg=name)
            for (r, k), b in pieces.items():
                self.assertLess(b[0], b[2], name)
                self.assertLess(b[1], b[3], name)
                # Neighbours share their border exactly (no gap, no overlap).
                if (r + 1, k) in pieces:
                    self.assertEqual(b[2], pieces[(r + 1, k)][0], name)
                if (r, k + 1) in pieces:
                    self.assertEqual(b[3], pieces[(r, k + 1)][1], name)

    def test_one_piece_plan(self):
        pieces, borders = plan.plan({"BOX": "47.04,9.46,47.28,9.65"})
        self.assertEqual(list(pieces), [(0, 0)])
        self.assertEqual(pieces[(0, 0)], (46.99, 9.41, 47.33, 9.70))
        self.assertEqual(borders, [])

    def test_cli_prints_one_piece_and_no_border(self):
        p = subprocess.run([sys.executable, str(CONFS / "plan.py"), str(CONFS / "tenerife.conf"), "pieces"],
                           capture_output=True, text=True, check=True)
        self.assertEqual(p.stdout, "r0c0 27.93000,-16.99000,28.66000,-16.05000\n")
        p = subprocess.run([sys.executable, str(CONFS / "plan.py"), str(CONFS / "tenerife.conf"), "borders"],
                           capture_output=True, text=True, check=True)
        self.assertEqual(p.stdout, "")

    def test_utm_cuts_lie_on_the_block_lines(self):
        # The Black Forest's cuts are the 32 km block lines of UTM 32N.
        c = conf("blackforest-north")
        pieces, _ = plan.plan(c)
        me, _ = plan.latlon_to_utm(32, 48.875, 8.375)
        lat = pieces[(1, 0)][0]
        _, n = plan.latlon_to_utm(32, lat, plan.utm_to_latlon(32, me, 5392000)[1])
        self.assertAlmostEqual(n / 1000, 5392, delta=0.01)

    def test_the_peak_lies_in_a_piece(self):
        for name in REGIONS:
            c = conf(name)
            if not c.get("PEAK"):
                continue
            la, lo = (float(x) for x in c["PEAK"].split(",")[:2])
            pieces, _ = plan.plan(c)
            inside = [p for p, b in pieces.items() if b[0] <= la < b[2] and b[1] <= lo < b[3]]
            self.assertEqual(len(inside), 1, name)

    def test_the_box_lies_in_its_utm_zone(self):
        for name, (_, _, zone) in REGIONS.items():
            s, w, n, e = (float(x) for x in conf(name)["BOX"].split(","))
            mid = (w + e) / 2
            self.assertEqual(int((mid + 180) // 6) + 1, zone, name)
            self.assertEqual(int(conf(name).get("UTM_ZONE", "32")), zone, name)


class ConfigTest(unittest.TestCase):
    REQUIRED = ["NAME", "TITLE", "BOX", "DATA_HOST", "DATA_REL", "DATA_FILES", "CAP_ROADS", "CAP_PIECE",
                "NEED_PIECE", "POST_STEPS"]
    KNOWN_POST = {"calibrate", "tunnels", "vegetation", "plants-check", "buildings-check", "check", "verify"}

    def sourced(self, name):
        """The config sourced by bash as step.sh does, with DATA set."""
        script = f"""
set -euo pipefail
DATA=/data OUT=/out
ROADS_ARGS=() PIECE_ARGS=() COVER_ARGS=()
. "{CONFS / (name + '.conf')}"
sources
printf 'NAME=%s\\n' "$NAME"
printf 'SRC=%s\\n' "${{SRC[*]}}"
printf 'PBF=%s\\n' "${{PBF[*]}}"
printf 'ATTR=%s\\n' "${{ATTR[*]:-}}"
printf 'ROADS_ARGS=%s\\n' "${{ROADS_ARGS[*]:-}}"
printf 'COVER_ARGS=%s\\n' "${{COVER_ARGS[*]:-}}"
printf 'HOOK=%s\\n' "$(declare -F routes_hook || true)"
"""
        p = subprocess.run(["bash", "-c", script], capture_output=True, text=True)
        self.assertEqual(p.returncode, 0, f"{name}: {p.stderr}")
        return dict(line.split("=", 1) for line in p.stdout.splitlines())

    def test_required_keys_and_known_post_steps(self):
        for name in REGIONS:
            c = conf(name)
            for k in self.REQUIRED:
                self.assertTrue(c.get(k), f"{name}: {k}")
            self.assertLessEqual(set(c["POST_STEPS"].split()), self.KNOWN_POST, name)
            self.assertTrue(c["NAME"].endswith("2pass"), name)

    def test_names_are_unique(self):
        names = [conf(n)["NAME"] for n in REGIONS]
        self.assertEqual(len(names), len(set(names)))

    def test_sources_give_the_build_arguments(self):
        for name in REGIONS:
            v = self.sourced(name)
            self.assertIn("--pbf /data/", v["SRC"], name)
            self.assertTrue(v["PBF"].startswith("--pbf "), name)
            self.assertIn("--poly /data/", v["SRC"], name)
            self.assertIn("--hgt /data/", v["SRC"], name)
            self.assertIn("--dem /data/", v["SRC"], name)
            self.assertIn("--dem-attribution srtm", v["ATTR"], name)

    def test_region_specifics_of_streamed_world(self):
        # What scripts/streamed-world.sh's case carried for each region.
        li, ad, tf = self.sourced("liechtenstein"), self.sourced("andorra"), self.sourced("tenerife")
        self.assertIn("swissalti3d", li["SRC"])
        self.assertIn("mdt05", ad["SRC"])
        self.assertIn("ign-mdt05-pb", ad["ATTR"])
        self.assertEqual(ad["ROADS_ARGS"], "--origin 42.54,1.60")
        self.assertIn("mdt05", tf["SRC"])
        self.assertEqual(tf["ROADS_ARGS"], "--origin 28.29,-16.52")
        self.assertEqual(tf["COVER_ARGS"], "--land-tiles")
        self.assertIn("routes_hook", tf["HOOK"])
        for name in ("liechtenstein", "andorra", "tenerife"):
            c = conf(name)
            self.assertEqual(c.get("ROUTES"), name)
            self.assertTrue((HERE.parent / "routes" / name).is_dir(), name)
            self.assertEqual(c.get("LOD"), "1", name)
            self.assertTrue(c.get("SIGN_KEY"), name)
            self.assertEqual(c.get("PATCHES"), f"{name} {name}", name)

    def test_step_and_driver_parse(self):
        for s in ("two-pass-build.sh", "two-pass/step.sh"):
            p = subprocess.run(["bash", "-n", str(HERE / s)], capture_output=True, text=True)
            self.assertEqual(p.returncode, 0, p.stderr)

    def test_driver_knows_no_machine_names(self):
        # The piece machines come from the dashboard, never a fixed list.
        text = (HERE / "two-pass-build.sh").read_text(encoding="utf-8")
        code = "\n".join(line for line in text.splitlines() if not line.lstrip().startswith("#"))
        for m in ("marge", "leela", "macos", "Weela", "Win11Builder"):
            self.assertNotIn(m, code)


def status(*ms):
    return {"machines": [dict(name=n, os=o, enabled=e, online=on, roles=r) for n, o, e, on, r in ms]}


class MachinesTest(unittest.TestCase):
    S = status(
        ("leela", "linux", False, True, None),   # disabled in the dashboard
        ("marge", "linux", True, True, None),
        ("bender", "linux", True, False, None),  # offline
        ("macos", "macos", True, True, None),
        ("Win11Builder", "windows", True, True, None),
        ("ocw-test", "linux", True, True, ["deploy"]),
    )

    def test_enabled_online_linux_machines_only(self):
        self.assertEqual(machines.usable(self.S), ["marge"])

    def test_a_disabled_machine_is_never_used_also_not_by_override(self):
        self.assertEqual(machines.usable(self.S, only=["marge", "leela"]), ["marge"])
        self.assertEqual(machines.usable(self.S, only=["leela"]), [])
        self.assertEqual(machines.usable(self.S, only=["bender"]), [])

    def test_override_keeps_its_order(self):
        s = status(("marge", "linux", True, True, None), ("leela", "linux", True, True, None))
        self.assertEqual(machines.usable(s), ["marge", "leela"])
        self.assertEqual(machines.usable(s, only=["leela", "marge"]), ["leela", "marge"])

    def test_enabled_again(self):
        s = status(("leela", "linux", True, True, None), ("marge", "linux", True, True, None))
        self.assertEqual(machines.usable(s), ["leela", "marge"])

    def test_no_dashboard(self):
        self.assertEqual(machines.usable(None, fallback=["marge"]), ["marge"])
        self.assertEqual(machines.usable(None, only=["leela"], fallback=["marge"]), ["leela"])

    def test_cli_with_a_status_file(self):
        with tempfile.TemporaryDirectory() as d:
            f = os.path.join(d, "status.json")
            with open(f, "w", encoding="utf-8") as fh:
                json.dump(self.S, fh)
            run = lambda *a: subprocess.run([sys.executable, str(CONFS / "machines.py"), "--status", f, *a],
                                            capture_output=True, text=True, check=True).stdout.split()
            self.assertEqual(run(), ["marge"])
            self.assertEqual(run("--only", "leela marge"), ["marge"])
            self.assertEqual(run("--only", ""), ["marge"])
            missing = subprocess.run([sys.executable, str(CONFS / "machines.py"), "--status", f + ".none",
                                      "--fallback", "marge"], capture_output=True, text=True, check=True)
            self.assertEqual(missing.stdout.split(), ["marge"])


if __name__ == "__main__":
    unittest.main()
