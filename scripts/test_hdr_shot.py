#!/usr/bin/env python3
"""Tests of the HDR captures' reader and emulator (hdr_shot.py). They need
numpy; without it (the Mac) they are skipped."""
import json
import os
import struct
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

    def test_what_it_cannot_do_is_refused(self):
        px = np.zeros((1, 1, 4), np.float16)
        h = header(1, 1)
        h["color_grading"]["midtones"]["contrast"] = 1.1
        with self.assertRaisesRegex(NotImplementedError, "midtones.contrast"):
            hdr_shot.emulate(h, px)
        with self.assertRaises(NotImplementedError):
            hdr_shot.emulate(header(1, 1, tonemapping="AgX"), px)

    def test_difference_counts(self):
        a = np.zeros((2, 2, 3), np.uint8)
        b = a.copy()
        b[0, 0] = (1, 3, 0)
        d = hdr_shot.difference(a, b)
        self.assertEqual((d["max"], d["values_above_1"], d["pixels_above_1"]), (3, 1, 1))
        self.assertAlmostEqual(d["share_differing"], 2 / 12)


if __name__ == "__main__":
    unittest.main()
