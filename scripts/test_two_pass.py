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
    "bf-32km": (4, 4, 32),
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
    KNOWN_POST = {"calibrate", "tunnels", "vegetation", "plants-check", "walls-check", "buildings-check", "check", "verify"}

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

    def test_water_detail_reaches_the_package_step(self):
        # WATER_DETAIL=1 in the config, or OCW_TP_WATER_DETAIL for one run
        # (1 or 0, it wins), adds --water-detail to every piece's package.
        step = (CONFS / "step.sh").read_text(encoding="utf-8")
        line = [x for x in step.splitlines() if "--water-detail)" in x]
        self.assertEqual(len(line), 1)
        self.assertGreater(step.index(line[0]), step.index("\nsources\n"), "after the config's sources()")
        self.assertIn('"${PIECE_ARGS[@]}"', step)
        for env, want in [
            ("", ""),
            ("WATER_DETAIL=0", ""),
            ("WATER_DETAIL=1", "--water-detail"),
            ("WATER_DETAIL=1 OCW_TP_WATER_DETAIL=0", ""),
            ("OCW_TP_WATER_DETAIL=1", "--water-detail"),
        ]:
            script = f"set -euo pipefail\nPIECE_ARGS=()\n{env}\n{line[0]}\necho ${{PIECE_ARGS[*]:-}}"
            clean = {k: v for k, v in os.environ.items() if not k.endswith("WATER_DETAIL")}
            p = subprocess.run(["bash", "-c", script], capture_output=True, text=True, env=clean)
            self.assertEqual((p.returncode, p.stdout.strip()), (0, want), f"{env}: {p.stderr}")
        driver = (HERE / "two-pass-build.sh").read_text(encoding="utf-8")
        self.assertIn("${OCW_TP_WATER_DETAIL:+OCW_TP_WATER_DETAIL=$OCW_TP_WATER_DETAIL }", driver)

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


class StepCapsTest(unittest.TestCase):
    """Per-step memory caps (2026-12-20: the package of Black Forest north
    with the solved roads peaked at 27 - 28.5 GB and the 14 GB cap killed it;
    a grid step on marge must not wait for the package's 28 GB)."""

    def test_package_and_tunnels_have_their_own_caps_and_the_grid_keeps_the_small_one(self):
        step = (CONFS / "step.sh").read_text()
        self.assertIn('step "$D" package "${CAP_PACKAGE:-$CAP_PIECE}"', step)
        self.assertIn('step "$D" tunnels "${CAP_TUNNELS:-$CAP_PIECE}"', step)
        self.assertIn('step "$D" grid "$CAP_PIECE"', step)

    def test_black_forest_north_caps_fit_the_measured_peaks(self):
        c = conf("blackforest-north")
        self.assertGreaterEqual(int(c["CAP_PACKAGE"]), 28)
        self.assertGreaterEqual(int(c["CAP_TUNNELS"]), 20)
        self.assertLessEqual(int(c["CAP_PIECE"]), 14)
        self.assertGreaterEqual(int(c["NEED_PIECE"]), int(c["CAP_PACKAGE"]) - 2)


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


def bash_function(script, name):
    """The text of shell function NAME in scripts/SCRIPT (up to its '}')."""
    lines = (HERE / script).read_text(encoding="utf-8").splitlines()
    start = lines.index(f"{name}() {{")
    end = lines.index("}", start)
    return "\n".join(lines[start:end + 1])


class PublishEachTest(unittest.TestCase):
    """The publish-each mode (spec 4.7 *One build driver*, 2026-12-18):
    the far view first, then a version after every finished piece."""

    def test_far_view_centres_cover_the_pieces(self):
        for name in REGIONS:
            c = conf(name)
            pts = plan.around(c)
            pieces, _ = plan.plan(c)
            s = min(b[0] for b in pieces.values())
            w = min(b[1] for b in pieces.values())
            n = max(b[2] for b in pieces.values())
            e = max(b[3] for b in pieces.values())
            lats = sorted({p[0] for p in pts})
            lons = sorted({p[1] for p in pts})
            # The lattice reaches the pieces' outer corners …
            self.assertAlmostEqual(lats[0], s, places=4, msg=name)
            self.assertAlmostEqual(lats[-1], n, places=4, msg=name)
            self.assertAlmostEqual(lons[0], w, places=4, msg=name)
            self.assertAlmostEqual(lons[-1], e, places=4, msg=name)
            self.assertEqual(len(pts), len(lats) * len(lons), name)
            # … with no step longer than the far view's L1 square (4 km).
            for a, b in zip(lats, lats[1:]):
                self.assertLessEqual((b - a) * 111.2, plan.AROUND_KM + 1e-6, name)
            k = 111.2 * __import__("math").cos(__import__("math").radians((s + n) / 2))
            for a, b in zip(lons, lons[1:]):
                self.assertLessEqual((b - a) * k, plan.AROUND_KM + 1e-6, name)

    def test_cli_around(self):
        p = subprocess.run([sys.executable, str(CONFS / "plan.py"), str(CONFS / "bf-proof.conf"), "around"],
                           capture_output=True, text=True, check=True)
        first = p.stdout.splitlines()[0]
        self.assertEqual(first, "48.70000,8.33000")

    def test_configs(self):
        bf = conf("blackforest-north")
        self.assertEqual(bf.get("PUBLISH_EACH"), "1")
        self.assertEqual(bf.get("PUBLISH_BASE"), "bf-north")
        self.assertEqual(bf.get("LOD"), "1")
        self.assertTrue(bf.get("SIGN_KEY"))
        self.assertFalse(bf.get("PUBLISH_CMD"), "the ping until the coordinator names a command")
        # The trial: off unless OCW_TP_PUBLISH_EACH=1, but ready for it.
        pr = conf("bf-proof")
        self.assertEqual(pr.get("PUBLISH_EACH"), "0")
        self.assertEqual(pr.get("LOD"), "1")
        self.assertTrue(pr.get("SIGN_KEY"))
        for name in REGIONS:
            self.assertIn(conf(name).get("PUBLISH_EACH", "0"), ("0", "1"), name)

    def run_bash(self, code):
        p = subprocess.run(["bash", "-c", "set -euo pipefail\n" + code], capture_output=True, text=True)
        self.assertEqual(p.returncode, 0, p.stderr)
        return p.stdout

    def test_version_names_and_the_last_published(self):
        with tempfile.TemporaryDirectory() as d:
            os.makedirs(os.path.join(d, "state"))
            code = f"""RUN={d}; BASE=bf-north-20261218
version_of() {{ printf '%s-p%02d' "$BASE" "$1"; }}
{bash_function("two-pass-build.sh", "last_published")}
last_published; echo
version_of 0; echo; version_of 9; echo; version_of 12; echo
printf 'bf-north-20261218-p00\nbf-north-20261218-p03\nbf-north-20261218-p09\nother-p11\n' >"$RUN/state/published.txt"
last_published"""
            self.assertEqual(self.run_bash(code).split(),
                             ["-1", "bf-north-20261218-p00", "bf-north-20261218-p09",
                              "bf-north-20261218-p12", "9"])

    def test_last_published_without_publish_each(self):
        # Without publish-each the driver sets no BASE: no "unbound variable".
        with tempfile.TemporaryDirectory() as d:
            code = f"""RUN={d}
{bash_function("two-pass-build.sh", "last_published")}
last_published"""
            p = subprocess.run(["bash", "-c", "set -euo pipefail\n" + code], capture_output=True, text=True)
            self.assertEqual((p.returncode, p.stdout.strip(), p.stderr), (0, "-1", ""))

    def test_grid_of_the_pieces_done(self):
        code = f"""pieces() {{ printf 'r0c0 1,2,3,4\nr0c1 5,6,7,8\nr1c0 9,10,11,12\nr1c1 a,b,c,d\n'; }}
{bash_function("two-pass/step.sh", "grid_pieces")}
OCW_TP_PIECES="r1c1 r0c0" grid_pieces; echo --; grid_pieces"""
        out = self.run_bash(code).split("--\n")
        self.assertEqual(out[0], "r0c0 1,2,3,4\nr1c1 a,b,c,d\n")
        self.assertEqual(len(out[1].splitlines()), 4)

    def test_driver_orders_the_far_view_first(self):
        text = (HERE / "two-pass-build.sh").read_text(encoding="utf-8")
        self.assertIn("set -- plan far data roads pieces collect grid seams lod sign publish summary", text)
        self.assertIn("set -- plan data roads pieces collect grid seams lod sign summary", text)
        # The driver uploads nothing itself: PUBLISH_CMD or the ping.
        self.assertIn('echo "publish-ready $v $dir"', text)
        self.assertNotIn("deploy-server.sh", "\n".join(
            l for l in text.splitlines() if not l.lstrip().startswith("#")))


if __name__ == "__main__":
    unittest.main()
