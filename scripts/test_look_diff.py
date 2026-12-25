#!/usr/bin/env python3
"""Unit tests of the look suite (spec 11.4 *Look suite*, realism plan T3):
scripts/look_diff.py (SSIM, Delta E 2000, the picture statistics, the
verdict against the noise threshold, flashes) on synthetic pictures, and
scripts/look_suite.py (the shot list, the seeded riders, the scene file).

    python3 scripts/test_look_diff.py

The pixel tests need numpy (marge, leela); without it they are skipped
with a note, the shot-list tests still run.
"""

import json
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import look_diff as ld  # noqa: E402

try:
    import numpy as np
except ImportError:  # pragma: no cover - the build machines have it
    np = None

try:
    import tomllib
except ModuleNotFoundError:  # pragma: no cover
    tomllib = None

needs_numpy = unittest.skipIf(np is None, "numpy is not installed here")
W, H = 160, 96


def scene(shift=0, hue=0.0, gain=1.0):
    """A structured synthetic picture (sky, a hill, trees, a road, a rider):
    `shift` moves it right by whole pixels, `gain` scales the colour's
    distance from grey, `hue` rotates red to green to blue (0 - 1)."""
    y, x = np.mgrid[0:H, 0:W].astype(np.float64)
    x = x - shift
    img = np.zeros((H, W, 3))
    sky = y < 40 + 8 * np.sin(x / 17)
    img[sky] = [0.45, 0.62, 0.86]
    ground = ~sky
    g = 0.35 + 0.08 * np.sin(x / 5) * np.cos(y / 7)
    img[ground] = np.stack([g * 0.55, g, g * 0.45], -1)[ground]
    road = ground & (np.abs(x - W / 2 - (y - 40) * 0.6) < 6 + (y - 40) * 0.25)
    img[road] = [0.32, 0.31, 0.30]
    for tx in range(8, W, 23):  # trees
        t = ground & ((x - tx) ** 2 / 9 + (y - 46) ** 2 / 30 < 1)
        img[t] = [0.10, 0.24, 0.08]
    rider = (np.abs(x - 80) < 3) & (np.abs(y - 70) < 7)
    img[rider] = [0.85, 0.12, 0.10]
    img = np.clip(img, 0, 1)
    if gain != 1.0 or hue:
        grey = img.mean(-1, keepdims=True)
        img = grey + (img - grey) * gain
        if hue:
            img = (1 - hue) * img + hue * img[..., [2, 0, 1]]
    return np.clip(img, 0, 1).astype(np.float32)


@needs_numpy
class Colour(unittest.TestCase):
    def test_lab_of_known_colours(self):
        lab = ld.srgb_to_lab(np.array([[1.0, 1.0, 1.0], [0.0, 0.0, 0.0], [1.0, 0.0, 0.0]]))
        np.testing.assert_allclose(lab[0], [100, 0, 0], atol=0.02)
        np.testing.assert_allclose(lab[1], [0, 0, 0], atol=0.02)
        np.testing.assert_allclose(lab[2], [53.24, 80.09, 67.20], atol=0.05)

    def test_lab_round_trip(self):
        img = scene()
        np.testing.assert_allclose(ld.lab_to_srgb(ld.srgb_to_lab(img)), img, atol=1e-4)

    def test_ciede2000_matches_sharmas_table(self):
        # Pairs 1, 7, 13, 19 and 25 of Sharma, Wu, Dalal (2005), table 1.
        pairs = [([50, 2.6772, -79.7751], [50, 0, -82.7485], 2.0425),
                 ([50, 0, 0], [50, -1, 2], 2.3669),
                 ([50, 2.49, -0.001], [50, -2.49, 0.0011], 7.2195),
                 ([50, 2.5, 0], [56, -27, -3], 31.9030),
                 ([60.2574, -34.0099, 36.2677], [60.4626, -34.1751, 39.4387], 1.2644)]
        a = np.array([p[0] for p in pairs], dtype=np.float64)
        b = np.array([p[1] for p in pairs], dtype=np.float64)
        np.testing.assert_allclose(ld.ciede2000(a, b), [p[2] for p in pairs], atol=1e-3)

    def test_a_known_chroma_gain_is_measured_within_two_percent(self):
        # What the colour reference test (C1a) relies on: chroma x 1.5 in
        # Lab, measured back by the statistics.
        lab = ld.srgb_to_lab(scene(gain=0.6))
        more = lab.copy()
        more[..., 1:] *= 1.5
        s0 = ld.image_stats(ld.lab_to_srgb(lab).astype(np.float32))
        s1 = ld.image_stats(ld.lab_to_srgb(more).astype(np.float32))
        self.assertAlmostEqual(s1["mean_chroma"] / s0["mean_chroma"], 1.5, delta=0.03)
        self.assertAlmostEqual(s1["mean_L"], s0["mean_L"], delta=0.5)


@needs_numpy
class Compare(unittest.TestCase):
    noise = dict(ld.NOISE)

    def test_identical_pictures_are_the_same(self):
        n, de = ld.compare_images(scene(), scene())
        self.assertEqual(n["ssim"], 1.0)
        self.assertEqual(n["de_mean"], 0.0)
        self.assertEqual(ld.verdict(n, self.noise), ("same", []))
        self.assertEqual(de.shape, (H, W))

    def test_render_noise_stays_under_the_threshold(self):
        # The noise of two renders of the same tree: a pixel's value off by
        # one or two levels here and there.
        rng = np.random.default_rng(7)
        a = scene()
        b = np.clip(a + rng.integers(-2, 3, a.shape) / 255.0 * (rng.random(a.shape) < 0.3), 0, 1)
        n, _ = ld.compare_images(a, b.astype(np.float32))
        self.assertEqual(ld.verdict(n, self.noise)[0], "same", n)

    def test_a_shifted_picture_changes_the_structure(self):
        n, _ = ld.compare_images(scene(), scene(shift=3))
        v, why = ld.verdict(n, self.noise)
        self.assertEqual(v, "changed")
        self.assertLess(n["ssim"], self.noise["ssim_min"])
        self.assertTrue(any("SSIM" in w for w in why), why)

    def test_a_recoloured_picture_changes_the_colour_not_the_structure(self):
        n, de = ld.compare_images(scene(), scene(gain=1.4))
        v, why = ld.verdict(n, self.noise)
        self.assertEqual(v, "changed")
        self.assertGreater(n["de_mean"], self.noise["de_mean_max"])
        self.assertGreater(n["ssim"], 0.97, "a colour change keeps the structure")
        self.assertGreater(n["delta"]["chroma_ratio"], 1.2)
        # The heat map shows where: the coloured parts, not the grey road.
        self.assertGreater(de[70, 80], de[90, 80])

    def test_a_hue_turn_is_seen(self):
        n, _ = ld.compare_images(scene(), scene(hue=0.15))
        self.assertEqual(ld.verdict(n, self.noise)[0], "changed")

    def test_a_masked_box_does_not_count(self):
        a, b = scene(), scene()
        b[0:10, 0:30] = [1, 0, 1]  # a HUD box
        boxes = [(0, 0, 30, 10)]
        n, _ = ld.compare_images(a, b, ld.make_mask(a.shape, boxes))
        self.assertEqual(ld.verdict(n, self.noise)[0], "same", n)
        n2, _ = ld.compare_images(a, b)
        self.assertEqual(ld.verdict(n2, self.noise)[0], "changed")

    def test_sizes_must_match(self):
        with self.assertRaises(ValueError):
            ld.compare_images(scene(), scene()[:-2])

    def test_heat_map_runs_from_black_to_white(self):
        h = ld.heat_map(np.array([[0.0, ld.HEAT_MAX, 3 * ld.HEAT_MAX]]))
        np.testing.assert_allclose(h[0, 0], [0, 0, 0])
        np.testing.assert_allclose(h[0, 1], [1, 1, 1])
        np.testing.assert_allclose(h[0, 2], [1, 1, 1])

    def test_statistics_of_a_grey_ramp(self):
        ramp = np.repeat(np.linspace(0, 1, 256, dtype=np.float32)[None, :, None], 3, -1)
        s = ld.image_stats(np.repeat(ramp, 4, 0))
        self.assertLess(s["mean_chroma"], 0.01)
        self.assertLess(s["black_point"], 2)
        self.assertGreater(s["white_point"], 98)
        self.assertAlmostEqual(s["neutral_a"], 0, delta=0.01)


@needs_numpy
class Flashes(unittest.TestCase):
    def frames(self, n=10):
        return [scene(shift=0) for _ in range(n)]

    def test_a_flashing_frame_is_found(self):
        f = self.frames()
        lit = f[5].copy()
        lit[48:80, 16:64] = np.clip(lit[48:80, 16:64] + 0.4, 0, 1)
        f[5] = lit
        found = ld.flashes_of(f)
        self.assertEqual([x["frame"] for x in found], [5], found)
        self.assertTrue(found[0]["brighter"])

    def test_still_frames_and_a_slow_pan_have_no_flash(self):
        self.assertEqual(ld.flashes_of(self.frames()), [])
        self.assertEqual(ld.flashes_of([scene(shift=t) for t in range(12)]), [])


@needs_numpy
class Runs(unittest.TestCase):
    """compare on two run folders: the summary, the pictures, the exit."""

    def run_dir(self, root, name, pictures, flashes=None):
        d = os.path.join(root, name)
        os.makedirs(d)
        for shot, img in pictures.items():
            ld.save_rgb(os.path.join(d, f"{shot}.png"), img)
        if flashes is not None:
            with open(os.path.join(d, "ride.flashes.json"), "w") as f:
                json.dump({"flashes": [{"frame": i} for i in flashes]}, f)
            open(os.path.join(d, "ride.mp4"), "w").close()
            ld.save_rgb(os.path.join(d, "ride.jpg"), scene())  # the video's last frame
        with open(os.path.join(d, "run.json"), "w") as f:
            json.dump({"ref": name, "sha": "0123456789abc", "window_system": "wayland"}, f)
        return d

    def compare(self, root, base, head):
        out = os.path.join(root, "diff")
        index = os.path.join(root, "index.md")
        rc = ld.main(["compare", base, head, "--out", out, "--shots", os.devnull,
                      "--index", index, "--label", "test"])
        with open(os.path.join(out, "summary.json")) as f:
            return rc, json.load(f), out, index

    def test_identical_runs_pass(self):
        with tempfile.TemporaryDirectory() as t:
            pics = {"a-noon": scene(), "b-night": scene(gain=0.3) * 0.2}
            rc, s, out, index = self.compare(t, self.run_dir(t, "base", pics, [40, 41]),
                                             self.run_dir(t, "head", pics, [40, 42]))
            self.assertEqual(rc, 0)
            self.assertTrue(s["pass"])
            self.assertEqual(s["shots"], 2)  # the video's last frame is no shot
            for f in ("base.jpg", "head.jpg", "heat.jpg", "joined.jpg", "a-noon.json"):
                self.assertTrue(os.path.exists(os.path.join(out, "a-noon", f)), f)
            with open(index) as f:
                row = f.read().splitlines()[-1]
            self.assertIn("look-diff", row)
            self.assertIn("2 shots, pass", row)

    def test_a_changed_shot_and_new_flashes_fail(self):
        with tempfile.TemporaryDirectory() as t:
            base = self.run_dir(t, "base", {"a-noon": scene(), "b-dawn": scene()}, [40])
            head = self.run_dir(t, "head", {"a-noon": scene(gain=1.5), "b-dawn": scene()},
                                [41, 120, 121])
            rc, s, _, _ = self.compare(t, base, head)
            self.assertEqual(rc, 1)
            self.assertEqual(s["changed"], ["a-noon"])
            # The flash beside the base's is the same one; 120, 121 are new.
            self.assertEqual(s["flashes"]["new"], {"ride": [120, 121]})
            self.assertEqual(s["flashes"]["head"], {"ride": 3})

    def test_joined_picture_is_three_wide(self):
        j = ld.joined(scene(), scene(), scene(), width=W)
        self.assertEqual(j.shape, (H, 3 * W + 12, 3))


class ShotList(unittest.TestCase):
    """The fixed shot list and the scene file made from it."""

    @unittest.skipIf(tomllib is None, "Python 3.11+ (tomllib) needed")
    def test_the_matrix_and_the_video(self):
        import look_suite as ls  # noqa: PLC0415

        data = ls.load()
        scenes = ls.all_scenes(data)
        stills = [s for s in scenes if s.get("still")]
        self.assertGreaterEqual(len(data["region"]), 3)
        self.assertGreaterEqual(len(data["preset"]), 5)
        presets = {p["name"] for p in data["preset"]}
        for r in data["region"]:
            self.assertLessEqual(set(r.get("presets", presets)), presets, r["name"])
        self.assertEqual(len(stills), sum(len(r.get("presets", presets)) for r in data["region"]))
        weathers = {p["weather"] for p in data["preset"]}
        self.assertTrue({"clear", "overcast", "rain"} <= weathers, weathers)
        videos = [s for s in scenes if not s.get("still")]
        self.assertEqual(len(videos), 1)
        self.assertEqual(videos[0]["video"], 20)
        for s in stills:
            # One frame of a stepped capture after the warm-up.
            self.assertAlmostEqual(s["video"], 1 / data["render"]["fps"])
            self.assertGreaterEqual(s["warmup"], 20)
            self.assertIn("hud off", s["cmds"])
            # Pinned grid versions only, never `latest`.
            world = s["args"][s["args"].index("--world") + 1]
            self.assertNotIn("latest", world)
        for k, v in ld.load_noise(str(ls.SHOTS)).items():
            self.assertIsInstance(v, float, k)

    @unittest.skipIf(tomllib is None, "Python 3.11+ (tomllib) needed")
    def test_riders_are_seeded_varied_and_made_up(self):
        import look_suite as ls  # noqa: PLC0415

        a = ls.rider_look(5, "bf-noon")
        self.assertEqual(a, ls.rider_look(5, "bf-noon"), "the same look in both runs")
        looks = {ls.rider_look(5, s["name"]) for s in ls.shots(ls.load())}
        self.assertGreater(len(looks), 12, "a different look per shot")
        for text in looks:
            data = tomllib.loads(text)
            self.assertIn(data["active"], ls.NAMES)
            self.assertEqual(data["rider"][0]["name"], data["active"])

    @unittest.skipIf(tomllib is None, "Python 3.11+ (tomllib) needed")
    def test_the_scene_file_is_what_render_scenes_reads(self):
        import look_suite as ls  # noqa: PLC0415
        import render_scenes as rs  # noqa: PLC0415

        with tempfile.TemporaryDirectory() as t:
            p = os.path.join(t, "scenes.toml")
            with open(p, "w") as f:
                f.write(ls.scenes_toml(ls.all_scenes(ls.load())))
            _, scenes = rs.load_scenes(rs.Path(p))
        by = {s["name"]: s for s in scenes}
        night = by["vaduz-night"]
        self.assertEqual(night["kinds"], ["video"])
        self.assertEqual(night["warmup"], 30)
        self.assertIn("8=time 2026-06-15 23:30", night["at"])
        self.assertIn("5=weather clear", night["at"])
        # A preset comes a second after the date (it is taken from the
        # clock the date has reached by then).
        noon = by["bf-noon"]["at"]
        self.assertIn("4=time 2026-06-15 12:00", noon)
        self.assertIn("5=time noon", noon)
        self.assertNotIn("4=time noon", noon)
        self.assertIn("Ada Rider", "".join(ls.NAMES))
        self.assertIn("active = ", night["riders"])
        args = rs.app_args(night, None)
        self.assertIn("--at", args)
        # A place in metres (`start`) or in degrees (`start_at`).
        data = ls.load()
        self.assertIn("--start", by["bf-noon"]["args"])
        place = {k: v for k, v in data["region"][0].items() if k != "start"}
        scene = ls.scene_for(data, {**place, "start_at": "47.1,9.5"}, data["preset"][0], "x")
        self.assertNotIn("--start", scene["args"])
        self.assertEqual(scene["args"][scene["args"].index("--start-at") + 1], "47.1,9.5")
        self.assertEqual(by["ride-bf"]["kinds"], ["video"])

    def test_a_region_can_be_a_test_route(self):
        import look_suite as ls  # noqa: PLC0415

        data = ls.load(ls.ROOT / "scripts/ground-light-shots.toml")
        by = {s["name"]: s["args"] for s in ls.all_scenes(data)}
        face = by["hills-face-one"]
        self.assertEqual(face[face.index("--route") + 1], "hills")
        self.assertNotIn("--world", face)
        self.assertIn("--world", by["meadow-one"])

    def test_noise_overrides_and_the_label_mask(self):
        import look_suite as ls  # noqa: PLC0415

        data = ld.load_shots(str(ls.SHOTS))
        noise = ld.load_noise(str(ls.SHOTS))
        self.assertEqual(ld.noise_for("vaduz-noon", noise, data.get("noise_override", [])), noise)
        over = [{"shots": "*-rain", "ssim_min": 0.9}]
        self.assertEqual(ld.noise_for("bf-rain", noise, over)["ssim_min"], 0.9)
        self.assertEqual(ld.noise_for("bf-noon", noise, over), noise)
        # The build label's box, bottom right of 1920 x 1080, and the
        # capture's time stamp, top right.
        boxes = [ld.parse_box(m) for m in data["render"]["mask"]]
        self.assertIn((1920, 1080), [(b[2], b[3]) for b in boxes])
        self.assertTrue(any(b[1] == 0 and b[2] == 1920 for b in boxes))

    def test_new_flashes_are_those_the_base_has_not(self):
        self.assertEqual(ld.new_flashes({"r": [10, 50]}, {"r": [11, 49, 56, 90]}), {"r": [90]})
        self.assertEqual(ld.new_flashes({}, {"r": [3]}), {"r": [3]})
        self.assertEqual(ld.new_flashes({"r": [3]}, {"r": []}), {})

    def test_index_line_without_numpy(self):
        s = {"worst": {"ssim": 0.99, "de_mean": 0.1, "de_p95": 0.4}, "shots": 18,
             "changed": [], "pass": True, "label": "a|b",
             "base": {"ref": "main"}, "head": {"ref": "realism", "sha": "abcdef1234"},
             "flashes": {"base": {"ride-bf": 0}, "head": {"ride-bf": 0}}}
        row = ld.index_line(s, "look/x/diff")
        self.assertTrue(row.startswith("| "))
        self.assertIn("main -> realism", row)
        self.assertIn("abcdef1234 |", row)
        self.assertEqual(row.count("|"), 8, "the pipe of the label is escaped")

    def test_the_cli_says_what_is_missing(self):
        r = subprocess.run([sys.executable, os.path.join(HERE, "look_diff.py"), "compare",
                            os.devnull, os.devnull, "--out", os.devnull],
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 2)


if __name__ == "__main__":
    if np is None:
        print("test_look_diff: numpy is not installed – the pixel tests are skipped")
    unittest.main()
