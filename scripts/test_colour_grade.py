#!/usr/bin/env python3
"""Unit tests of scripts/colour_grade.py (spec 11.4.5).

The tests of the files need only Python; the pixel tests need numpy and
Pillow and are skipped, by name, where they are missing."""

import json
import os
import re
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import colour_grade as cg  # noqa: E402

try:
    import numpy as np
    from PIL import Image
except ImportError:
    np = None

pixels = unittest.skipIf(np is None, "needs numpy and Pillow")


def picture(w=320, h=200, seed=7, strength=0.35, patches=14, smallest=16):
    """A made-up landscape: smooth coloured patches, light sky to dark road."""
    rng = np.random.default_rng(seed)
    y, x = np.mgrid[0:h, 0:w]
    grey = 0.75 - 0.5 * y / h
    img = np.stack([grey] * 3, axis=-1)
    for _ in range(patches):
        cx, cy, r = rng.uniform(0, w), rng.uniform(0, h), rng.uniform(w / smallest, w * 3.2 / smallest)
        blob = np.exp(-((x - cx) ** 2 + (y - cy) ** 2) / r ** 2)[..., None]
        img = img + blob * rng.uniform(-strength, strength, 3)
    return np.clip(img, 0.02, 0.98)


def to8(img):
    return (np.clip(img, 0, 1) * 255 + 0.5).astype(np.uint8)


def lab_to_srgb(lab):
    fy = (lab[..., 0] + 16) / 116
    f = np.stack([fy + lab[..., 1] / 500, fy, fy - lab[..., 2] / 200], axis=-1)
    xyz = np.where(f ** 3 > 216 / 24389, f ** 3, (116 * f - 16) / (24389 / 27)) * np.array(cg._WHITE)
    return cg.encode(xyz @ np.linalg.inv(np.array(cg._SRGB)).T)


class Files(unittest.TestCase):
    """The reference pictures and the scene file."""

    def test_the_reference_pictures_carry_no_metadata(self):
        files = sorted(cg.REFERENCES.iterdir())
        pictures = [f for f in files if f.suffix == ".jpg"]
        self.assertGreaterEqual(len(pictures), 7)
        # Nothing but the pictures and their README, no phone file name.
        self.assertEqual([f.name for f in files if f not in pictures], ["README.md"])
        for f in pictures:
            with self.subTest(f.name):
                self.assertRegex(f.name, r"^[a-z]+(-[a-z]+)*\.jpg$")
                self.assertEqual(cg.jpeg_metadata(f.read_bytes()), [])

    def test_metadata_is_found(self):
        clean = (cg.REFERENCES / "dry-summit.jpg").read_bytes()
        seg = lambda kind, body: bytes([0xFF, kind]) + (len(body) + 2).to_bytes(2, "big") + body  # noqa: E731
        for kind, body, name in [(0xE1, b"Exif\0\0GPS", "APP1"), (0xE2, b"ICC_PROFILE\0", "APP2"),
                                 (0xED, b"Photoshop 3.0\0", "APP13"), (0xFE, b"IMG_0001", "COM")]:
            self.assertEqual(cg.jpeg_metadata(clean[:2] + seg(kind, body) + clean[2:]), [name])
        self.assertEqual(cg.jpeg_metadata(clean + b"more"), ["4 bytes after the end"])
        with self.assertRaisesRegex(ValueError, "git lfs pull"):
            cg.jpeg_metadata(b"version https://git-lfs.github.com/spec/v1\n")

    @unittest.skipIf(sys.version_info < (3, 11), "needs tomllib")
    def test_every_edit_has_its_scene_and_every_target_its_file(self):
        scenes = cg.load_scenes()
        self.assertEqual(len({s["name"] for s in scenes}), len(scenes))
        with_target = {s["name"]: s["reference"] for s in scenes if "reference" in s}
        self.assertEqual({f"{n}.jpg" for n in with_target}, {f.name for f in cg.REFERENCES.glob("*.jpg")})
        for name, ref in with_target.items():
            with self.subTest(name):
                self.assertLessEqual(set(ref), {"image", "crop", "hud", "original", "areas"})
                self.assertEqual(ref["image"], f"tests/colour-reference/{name}.jpg")
                for box in [ref.get("crop", [0, 0, 1, 1]), *ref.get("hud", [])]:
                    self.assertTrue(0 <= box[0] < box[2] <= 1 and 0 <= box[1] < box[3] <= 1, box)
        for s in scenes:
            # One captured frame at a fixed game time, the HUD off.
            self.assertEqual(s["video"], 0.04, s["name"])
            self.assertIn("warmup", s)
            # Pinned worlds: `latest` would change the picture.
            world = s["args"][s["args"].index("--world") + 1]
            self.assertNotRegex(world, r"latest")

    @unittest.skipIf(sys.version_info < (3, 11), "needs tomllib")
    def test_the_scene_harness_reads_the_file(self):
        import render_scenes

        defaults, scenes = render_scenes.load_scenes(cg.SCENES)
        self.assertIn("hud off", defaults["cmds"])
        self.assertEqual(len(scenes), len(cg.load_scenes()))


@pixels
class Colour(unittest.TestCase):
    def test_display_p3_to_srgb(self):
        def srgb(p3):
            return cg.p3_to_linear_srgb(np.array(p3, dtype=float))

        np.testing.assert_allclose(srgb([1, 1, 1]), [1, 1, 1], atol=2e-3)
        np.testing.assert_allclose(srgb([0, 0, 0]), [0, 0, 0], atol=1e-9)
        # P3's red lies outside sRGB: below 0 in green and blue.
        np.testing.assert_allclose(srgb([1, 0, 0]), [1.2249, -0.0420, -0.0196], atol=1e-3)
        # sRGB's red, green and blue written in Display P3 (CSS Color 4).
        for p3, want in [([0.9175, 0.2003, 0.1386], [1, 0, 0]), ([0.4584, 0.9853, 0.2983], [0, 1, 0]),
                         ([0, 0, 0.9596], [0, 0, 1])]:
            np.testing.assert_allclose(srgb(p3), want, atol=3e-3)

    def test_delta_e_2000_of_the_published_pairs(self):
        # Sharma, Wu, Dalal 2005, table 1.
        for a, b, want in [((50, 2.6772, -79.7751), (50, 0, -82.7485), 2.0425),
                           ((50, -1.3802, -84.2814), (50, 0, -82.7485), 1.0000),
                           ((50, 2.5, 0), (50, 0, -2.5), 4.3065), ((50, 2.5, 0), (73, 25, -18), 27.1492),
                           ((60.2574, -34.0099, 36.2677), (60.4626, -34.1751, 39.4387), 1.2644),
                           ((2.0776, 0.0795, -1.1350), (0.9033, -0.0636, -0.5514), 0.9082)]:
            got = cg.ciede2000(np.array([a], dtype=float), np.array([b], dtype=float))[0]
            self.assertAlmostEqual(got, want, places=3)

    def test_a_phone_export_is_converted_and_leaves_its_metadata_behind(self):
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp, "phone.jpg")
            exif = Image.Exif()
            exif[0x0110] = "Phone"
            Image.fromarray(to8(picture())).save(src, exif=exif, comment=b"IMG_0001")
            self.assertIn("APP1", cg.jpeg_metadata(src.read_bytes()))
            self.assertEqual(cg.main(["import", str(src), "a-road", "--folder", tmp]), 0)
            self.assertEqual(cg.jpeg_metadata(Path(tmp, "a-road.jpg").read_bytes()), [])


@pixels
class Score(unittest.TestCase):
    def test_identical_pictures_are_zero_apart(self):
        p = picture()
        r = cg.score(p, p)
        self.assertEqual((r["score"], r["de2000"]["mean"], r["stats_distance"]), (0, 0, 0))

    def test_two_runs_give_the_same_numbers(self):
        a, b = picture(), picture(strength=0.5)
        self.assertEqual(json.dumps(cg.score(a, b)), json.dumps(cg.score(a, b)))

    def test_bytes_and_floats_are_the_same_picture(self):
        a, b = to8(picture()), to8(picture(strength=0.5))
        self.assertEqual(cg.score(a, b), cg.score(a / 255.0, b / 255.0))

    def test_a_known_chroma_gain_is_measured(self):
        lab = cg.linear_to_lab(cg.decode(0.35 + 0.3 * picture(strength=0.15)))
        more = lab * [1, 1.5, 1.5]
        r = cg.score(lab_to_srgb(lab), lab_to_srgb(more))
        gain = r["target"]["mean_chroma"] / r["render"]["mean_chroma"]
        self.assertAlmostEqual(gain, 1.5, delta=1.5 * 0.02)
        self.assertAlmostEqual(r["to_target"]["mean_L"], 0, delta=0.1)

    def test_a_known_hue_turn_is_measured(self):
        lab = np.zeros((40, 40, 3)) + [55, 45, 25]
        t = np.radians(8)
        turned = np.stack([lab[..., 0], lab[..., 1] * np.cos(t) - lab[..., 2] * np.sin(t),
                           lab[..., 1] * np.sin(t) + lab[..., 2] * np.cos(t)], axis=-1)
        reds = cg.score(lab_to_srgb(lab), lab_to_srgb(turned))["sectors"]["reds"]
        self.assertAlmostEqual(reds["hue_shift"], 8, delta=0.2)

    def test_the_score_falls_all_the_way_to_the_target(self):
        a, b = picture(strength=0.2), picture(strength=0.5)
        steps = [cg.score(a + (b - a) * k, b)["score"] for k in (0, 0.25, 0.5, 0.75, 1)]
        self.assertEqual(steps, sorted(steps, reverse=True))
        self.assertEqual(steps[-1], 0)

    def test_grey_does_not_win_where_the_pictures_do_not_line_up(self):
        # A grade that is right, on a picture a little further on.
        target = picture(strength=0.5)
        right = np.roll(target, 6, axis=1)
        grey = np.repeat(right.mean(axis=2, keepdims=True), 3, axis=2)
        self.assertLess(cg.score(right, target)["score"], cg.score(grey, target)["score"])

    def test_the_mask_leaves_the_hud_out(self):
        p = picture()
        q = p.copy()
        q[:20, 100:200] = [1, 1, 0]
        self.assertGreater(cg.score(q, p)["score"], 0.1)
        mask = cg._mask(p.shape, [(100 / 320, 0, 200 / 320, 20 / 200)])
        self.assertEqual(cg.score(q, p, mask)["score"], 0)
        with self.assertRaises(ValueError):
            cg.score(p, p, np.zeros(p.shape[:2], bool))
        with self.assertRaises(ValueError):
            cg.score(p, p[:-1])

    def test_the_statistics_need_no_target(self):
        grey = np.full((60, 80, 3), 0.5)
        s = cg.picture_stats(grey)
        self.assertAlmostEqual(s["mean_L"], 53.39, delta=0.05)
        self.assertAlmostEqual(s["mean_chroma"], 0, delta=0.05)
        self.assertIsNone(s["chroma_shadows"])


@pixels
class Alignment(unittest.TestCase):
    def setUp(self):
        self.frame = to8(picture(960, 540, seed=3, patches=150, smallest=80))
        self.box = (0.3, 0.1, 0.55, 0.9)
        x0, y0, x1, y1 = (round(v * n) for v, n in zip(self.box, (960, 540, 960, 540)))
        # The edit: a crop, brighter and richer in colour.
        crop = self.frame[y0:y1, x0:x1] / 255.0
        grey = crop.mean(axis=2, keepdims=True)
        self.edit = to8((grey + (crop - grey) * 1.5) * 0.9 + 0.08)

    def test_a_known_crop_is_found_anywhere(self):
        box, ncc = cg.align(self.frame, self.edit)
        self.assertGreater(ncc, 0.95)
        np.testing.assert_allclose(box, self.box, atol=0.01)

    def test_a_render_that_moved_a_little_is_lined_up(self):
        near = (0.31, 0.11, 0.56, 0.91)
        cut, target, mask, box, ncc = cg.aligned_pair(self.frame, self.edit, {"crop": near})
        np.testing.assert_allclose(box, self.box, atol=0.008)
        self.assertEqual(cut.shape, target.shape)
        self.assertEqual(mask.shape, target.shape[:2])
        self.assertGreater(ncc, 0.95)
        self.assertGreater(cg.likeness(cut, target), 0.95)

    def test_another_picture_is_not_aligned(self):
        # Real pictures: the made-up ones all share one sky-to-road gradient.
        # The two edits most like the green hills'.
        frame = cg.load_picture(cg.REFERENCES / "green-hills.jpg")
        for name in ("snow-dusk", "snow-hill"):
            edit = cg.load_picture(cg.REFERENCES / f"{name}.jpg")
            w = edit.shape[1] / edit.shape[0] * frame.shape[0] / frame.shape[1]
            cut, target, _, _, _ = cg.aligned_pair(frame, edit, {"crop": ((1 - w) / 2, 0.0, (1 + w) / 2, 1.0)})
            self.assertLess(cg.likeness(cut, target), cg.MIN_LIKENESS, name)

    def test_a_rider_a_frame_further_on_is_the_same_picture(self):
        # The background moves on by 14 of 1440 pixels' height behind a rider
        # who stays (village-low-sun, 2026-12-22): one correlation over all
        # fell from 0.85 to 0.75.
        edit = cg.load_picture(cg.REFERENCES / "village-low-sun.jpg")
        h, w = edit.shape[:2]
        moved = np.roll(edit, round(h * 14 / 1440), axis=1)
        x0, x1, y0, y1 = round(w * 0.36), round(w * 0.68), round(h * 0.3), round(h * 0.75)
        moved[y0:y1, x0:x1] = edit[y0:y1, x0:x1]
        self.assertGreater(cg.likeness(moved, edit), 0.9)


@pixels
class Runs(unittest.TestCase):
    """`grade` as `make test-colour` calls it, on made-up pictures."""

    def test_a_run_with_before_target_and_a_scene_without_one(self):
        with tempfile.TemporaryDirectory(dir=cg.ROOT) as tmp:
            tmp = Path(tmp)
            target, now, was = picture(640, 360), picture(640, 360, strength=0.28), picture(640, 360, strength=0.2)
            cg.save_picture(tmp / "edit.jpg", to8(target))
            for d, img in (("now", now), ("was", was)):
                (tmp / d).mkdir()
                for name in ("a-road", "no-target"):
                    Image.fromarray(to8(img)).save(tmp / d / f"{name}.png")
            scene = '[[scene]]\nname = "{}"\ndescription = "x"\n'.format
            (tmp / "scenes.toml").write_text(
                scene("a-road") + f'reference = {{ image = "{(tmp / "edit.jpg").relative_to(cg.ROOT)}" }}\n'
                + scene("no-target"))
            args = ["--scenes", str(tmp / "scenes.toml"), "grade", str(tmp / "now"), "--before", str(tmp / "was")]
            self.assertEqual(cg.main(args), 0)
            first = (tmp / "now/grade/colour.json").read_text()
            r = json.loads(first)
            self.assertLess(r["shots"]["a-road"]["score"], r["shots"]["a-road"]["before"]["score"])
            self.assertTrue(r["shots"]["no-target"]["no_target"])
            self.assertEqual(r["mean"]["shots"], 1)
            for kind in ("before", "after", "target", "triptych"):
                self.assertTrue((tmp / f"now/grade/a-road-{kind}.jpg").is_file(), kind)
            self.assertEqual(cg.main(args), 0)
            self.assertEqual((tmp / "now/grade/colour.json").read_text(), first)
            index = tmp / "index.md"
            self.assertEqual(cg.main(["index-line", str(tmp / "now"), "--index", str(index)]), 0)
            self.assertTrue(re.search(r"over 1 shots", index.read_text()))
            # The look suite's folders: statistics of every picture.
            self.assertEqual(cg.main(["stats", str(tmp / "now"), "--json", str(tmp / "s.json")]), 0)
            self.assertEqual(set(json.loads((tmp / "s.json").read_text())["shots"]), {"a-road", "no-target"})
            # A missing render is an error, not a silent hole.
            (tmp / "now/a-road.png").unlink()
            self.assertEqual(cg.main(args), 1)


if __name__ == "__main__":
    unittest.main()
