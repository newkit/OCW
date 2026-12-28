#!/usr/bin/env python3
"""Tests of the HDR captures' reader and emulator (hdr_shot.py). They need
numpy; without it (the Mac) they are skipped."""
import json
import os
import struct
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
try:
    import numpy as np

    import hdr_shot
except ImportError:
    np = None


def header(w, h, **more):
    section = {"saturation": 1.0, "contrast": 1.0, "gamma": 1.0, "gain": 1.0, "lift": 0.0}
    return {
        "width": w, "height": h, "tonemapping": "Linear", "deband_dither": False,
        "color_grading": {
            "global": {"exposure": 0.0, "temperature": 0.0, "tint": 0.0, "hue": 0.0,
                       "post_saturation": 1.0, "midtones_range": [0.2, 0.7]},
            "shadows": dict(section), "midtones": dict(section), "highlights": dict(section),
        },
        "picture": {"file": "x.png", "hud": False}, **more,
    }


class Driver(unittest.TestCase):
    """`drive.sh` fails a run whose capture has pixels that are no light."""

    def test_a_run_with_such_pixels_fails(self):
        root = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
        with open(os.path.join(root, ".claude/skills/run-ocw/drive.sh")) as f:
            drive = f.read()
        at = drive.index("hdr_check() {")
        check = drive[at:drive.index("\n}\n", at) + 3]
        # Of a screenshot and of a video, as their last step.
        self.assertEqual(drive.count("\n  hdr_check\n}\n"), 2)
        with open(os.path.join(root, "crates/ocw-render/src/hdr_shot.rs")) as f:
            app = f.read()
        self.assertIn('error!("HDR capture {}: {bad}"', app)
        self.assertIn('"{n} pixels are not finite (', app)
        good = "INFO console: HDR capture saved to a.ocwhdr (its screenshot: a.png)\n"
        bad = ("\x1b[31mERROR\x1b[0m ocw_render::hdr_shot: HDR capture a.ocwhdr: 3 pixels are not finite "
               "(2 NaN, 1 infinite), from 1,1 to 3,2: 1,1 3,1 2,2\n")
        with tempfile.TemporaryDirectory() as d:
            for text, code in ((good, 0), (good + bad, 1)):
                log = os.path.join(d, "a.log")
                with open(log, "w") as f:
                    f.write(text)
                r = subprocess.run(["bash", "-c", f"set -euo pipefail; log=$1\n{check}hdr_check", "-", log],
                                   capture_output=True, text=True)
                self.assertEqual(r.returncode, code, r.stderr)
                self.assertEqual("1,1 3,1 2,2" in r.stderr, code == 1)


@unittest.skipIf(np is None, "numpy is not installed")
class HdrShot(unittest.TestCase):
    def test_reads_what_the_app_writes(self):
        """The layout of `hdr_shot::encode` (Rust)."""
        px = np.array([[[0.5, 2.0, 1234.0, 1.0], [0.01, 0.0, 6e-8, 0.5]]], "<f2")
        text = json.dumps(header(2, 1)).encode()
        text += b" " * (-(12 + len(text)) % 64)
        whole = b"OCWHDR1\n" + struct.pack("<I", len(text)) + text + px.tobytes()
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "x.ocwhdr")
            with open(path, "wb") as f:
                f.write(whole)
            head, got = hdr_shot.read(path)
            self.assertEqual(head["width"], 2)
            np.testing.assert_array_equal(got, px)
            for bad in (whole[:-1], whole[:40], b"\x89PNG" + whole):
                with open(path, "wb") as f:
                    f.write(bad)
                with self.assertRaises(ValueError):
                    hdr_shot.read(path)

    def test_pixels_that_are_no_light_fail_the_check(self):
        px = np.ones((3, 4, 4), "<f2")
        px[0, 0, 3] = np.nan  # alpha is no light
        self.assertIsNone(hdr_shot.not_finite(px))
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "x.ocwhdr")

            def write():
                text = json.dumps(header(4, 3)).encode()
                with open(path, "wb") as f:
                    f.write(b"OCWHDR1\n" + struct.pack("<I", len(text)) + text + px.tobytes())

            write()
            self.assertEqual(hdr_shot.main(["check", path]), 0)
            px[1, 1, 1], px[1, 3, 0], px[2, 2, 2] = np.nan, np.nan, np.inf
            write()
            self.assertEqual(hdr_shot.main(["check", path]), 1)
        self.assertEqual(hdr_shot.not_finite(px), {
            "pixels": 3, "nan": 2, "infinite": 1, "box": [1, 1, 3, 2],
            "first": [[1, 1], [3, 1], [2, 2]]})

    def test_linear_is_the_srgb_curve(self):
        px = np.zeros((1, 4, 4), np.float16)
        px[0, :, :3] = np.array([0.0, 0.18, 1.0, 9.0])[:, None]
        got = hdr_shot.emulate(header(4, 1), px)
        self.assertEqual(got[0, :, 0].tolist(), [0, 118, 255, 255])

    def test_exposure_is_in_stops(self):
        h = header(1, 1)
        h["color_grading"]["global"]["exposure"] = -1.0
        px = np.full((1, 1, 4), 0.36, np.float16)
        self.assertEqual(hdr_shot.emulate(h, px)[0, 0].tolist(), [118] * 3)

    def test_the_table_is_sampled_trilinearly_red_first(self):
        """A table that holds each texel's own coordinate returns the
        coordinate: x / (x + 1), channel by channel."""
        n = 48
        axis = np.arange(n, dtype=np.float32) / (n - 1)
        b, g, r = np.meshgrid(axis, axis, axis, indexing="ij")
        lut = np.stack([r, g, b], -1)
        x = np.array([[0.18, 1.0, 7.0], [0.0, 0.003, 1000.0]], np.float32)
        np.testing.assert_allclose(hdr_shot.tony_mc_mapface(x, lut), x / (x + 1), atol=2e-6)

    def test_dither_stays_within_half_a_step(self):
        d = hdr_shot.dither(40, 60)
        self.assertLessEqual(np.abs(d).max(), 0.5 / 255 + 1e-7)
        self.assertLess(abs(d.mean()), 0.02 / 255)
        # Bevy's formula at pixel (1, 0): (171 · 1.5 + 231 · 0.5) / 103.
        self.assertAlmostEqual(float(d[0, 1, 0]), (372 / 103 % 1 - 0.5) / 255, places=6)

    def test_not_a_number_is_black_as_on_the_gpu(self):
        """Regression: captures of the evening and night rides held a few NaN
        pixels; the emulator stopped at them, the app draws them black."""
        px = np.full((1, 2, 4), np.nan, np.float16)
        px[0, 1, :3] = np.inf
        lut = np.full((48, 48, 48, 3), 0.5, np.float32)
        lut[0, 0, 0] = 0
        got = hdr_shot.emulate(header(2, 1, tonemapping="TonyMcMapface"), px, lut)
        self.assertEqual(got[0].tolist(), [[0] * 3] * 2)

    def test_the_two_divisions_differ_by_a_whole_step_only(self):
        d = np.abs(hdr_shot.dither(1440, 2560) - hdr_shot.dither(1440, 2560, True)) * 255
        far = d > 0.01
        self.assertLess(far.mean(), 0.02)
        self.assertTrue((d[far] > 0.98).all())

    def test_an_unknown_tonemapper_is_refused(self):
        with self.assertRaises(NotImplementedError):
            hdr_shot.emulate(header(1, 1, tonemapping="AcesFitted"), np.zeros((1, 1, 4), np.float16))

    def test_a_neutral_grade_changes_nothing(self):
        rgb = np.exp2(np.random.default_rng(1).uniform(-8, 5, (500, 3))).astype(np.float32)
        g = header(1, 1)["color_grading"]
        np.testing.assert_allclose(hdr_shot.tone_mapping(rgb, g, "Linear"), rgb, rtol=1e-6, atol=2e-5)
        # Each step by itself is neutral at its default too.
        np.testing.assert_allclose(hdr_shot.hue_rotated(rgb, 0.0), rgb, rtol=1e-4, atol=1e-4)
        np.testing.assert_allclose(hdr_shot.balance(0, 0), np.eye(3), atol=1e-3)
        np.testing.assert_allclose(hdr_shot.sectional(rgb, g), rgb, rtol=1e-5, atol=1e-4)

    def test_grading_of_known_values(self):
        g = header(1, 1)["color_grading"]
        # Gain, lift and gamma: (0.5 * 1.2 + 0.04) ^ (1 / 0.5).
        for s in hdr_shot.SECTIONS:
            g[s].update(gain=1.2, lift=0.04, gamma=0.5)
        np.testing.assert_allclose(hdr_shot.sectional(np.full((1, 3), 0.5, np.float32), g), 0.64 ** 2, rtol=1e-5)
        # A third of a turn takes red to green.
        red = np.array([[0.8, 0.1, 0.1]], np.float32)
        np.testing.assert_allclose(hdr_shot.hue_rotated(red, 2 * np.pi / 3), [[0.1, 0.8, 0.1]], atol=1e-5)
        # Warmer: more red, less blue.
        warm = np.ones(3) @ hdr_shot.balance(0.02, 0).T
        self.assertGreater(warm[0], 1.01)
        self.assertLess(warm[2], 0.99)

    def test_the_sections_blend_as_in_bevy(self):
        """The shader's own slip is kept: at the border of the shadows the
        midtones blend with the highlights section."""
        level = np.array([0.05, 0.15, 0.2, 0.45, 0.65, 0.7, 0.9], np.float32)
        want = [[1, 0, 0], [0, 0.25, 0.75], [0, 0.5, 0.5], [0, 1, 0], [0, 0.75, 0.25], [0, 0.5, 0.5], [0, 0, 1]]
        np.testing.assert_allclose(hdr_shot.section_weights(level, [0.2, 0.7]), want, atol=1e-6)

    def test_pbr_neutral(self):
        """Khronos' formula: below the compression a colour only loses its
        toe, white never clips."""
        got = hdr_shot.pbr_neutral(np.array([[0.5, 0.3, 0.2], [0.04, 0.04, 0.04], [50, 50, 50]], np.float32))
        np.testing.assert_allclose(got[0], [0.46, 0.26, 0.16], atol=1e-6)
        np.testing.assert_allclose(got[1], 6.25 * 0.04 ** 2, atol=1e-6)
        self.assertTrue(0.95 < got[2, 0] < 1)

    def test_the_log_tables_are_sampled_at_their_stops(self):
        """A table that holds its texels' own light returns light."""
        n = 64
        v = 0.18 * np.exp2(np.linspace(-11, 12, n))
        b, g, r = np.meshgrid(v, v, v, indexing="ij")
        lut = np.stack([r, g, b], -1).astype(np.float32)
        light = np.stack([v, v[::-1], np.full(n, v[30])], -1).astype(np.float32)
        np.testing.assert_allclose(hdr_shot.blender_filmic(light, lut), light, rtol=2e-3)

    def test_a_table_file_round_trips(self):
        lut = np.random.default_rng(2).random((8, 8, 8, 3)).astype(np.float16).astype(np.float32)
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "t.ktx2")
            hdr_shot.write_lut(path, lut)
            np.testing.assert_array_equal(hdr_shot.read_lut(path), lut)

    def test_difference_counts(self):
        a = np.zeros((2, 2, 3), np.uint8)
        b = a.copy()
        b[0, 0] = (1, 3, 0)
        d = hdr_shot.difference(a, b)
        self.assertEqual((d["max"], d["values_above_1"], d["pixels_above_1"]), (3, 1, 1))
        self.assertAlmostEqual(d["share_differing"], 2 / 12)


if __name__ == "__main__":
    unittest.main()
