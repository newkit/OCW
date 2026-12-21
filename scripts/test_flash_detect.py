#!/usr/bin/env python3
"""Unit tests of scripts/flash_detect.py (spec 11.4 *Flash check*)."""

import math
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import flash_detect as fd  # noqa: E402

CLIPS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "tests", "flash-clips")
W, H = 40, 24


def textured(shift=0.0, base=0):
    """A frame with a smooth but structured picture, moved `shift` cells right."""
    out = bytearray(W * H)
    for y in range(H):
        for x in range(W):
            u = x - shift
            v = 120 + 50 * math.sin(u * 0.4) + 30 * math.cos(y * 0.5 + u * 0.1) + base
            out[y * W + x] = max(0, min(255, round(v)))
    return out


def paint(frame, x0, y0, x1, y1, value):
    f = bytearray(frame)
    for y in range(y0, y1):
        for x in range(x0, x1):
            f[y * W + x] = value
    return bytes(f)


def clip(frames):
    return fd.Clip(W, H, [bytes(f) for f in frames])


class Synthetic(unittest.TestCase):
    def test_one_frame_blink_is_found(self):
        still = textured()
        frames = [still] * 10
        frames[5] = paint(still, 10, 8, 14, 12, 230)
        found = fd.find_flashes(clip(frames))
        self.assertEqual(len(found), 1, found)
        f = found[0]
        self.assertEqual((f["frame"], f["length"], f["cells"]), (5, 1, 16))
        self.assertEqual(f["cell_box"], [10, 8, 13, 11])
        self.assertTrue(f["brighter"])
        self.assertGreater(f["strength"], 100)

    def test_two_frame_blink_and_a_dark_one_are_found(self):
        still = textured()
        frames = [still] * 12
        frames[4] = frames[5] = paint(still, 2, 2, 6, 5, 5)
        found = fd.find_flashes(clip(frames))
        self.assertEqual([(f["frame"], f["length"], f["brighter"]) for f in found],
                         [(4, 2, False)])

    def test_a_lighting_flash_over_moving_ground_is_found(self):
        # The ground moves a quarter cell a frame; for one frame a part of
        # it is lit (the Andorra flash: the shadow casters missing).
        frames = [textured(0.1 * t) for t in range(12)]
        lit = bytearray(frames[6])
        for y in range(14, 20):
            for x in range(5, 15):
                lit[y * W + x] = min(255, lit[y * W + x] + 45)
        frames[6] = bytes(lit)
        found = fd.find_flashes(clip(frames))
        lit = sum(f["cells"] for f in found if f["frame"] == 6 and f["brighter"])
        self.assertGreaterEqual(lit, 20, found)
        self.assertEqual({f["frame"] for f in found}, {6}, found)

    def test_smooth_motion_is_not_a_flash(self):
        frames = [textured(0.6 * t) for t in range(20)]
        self.assertEqual(fd.find_flashes(clip(frames)), [])

    def test_a_fast_pan_is_not_a_flash(self):
        frames = [textured(2.5 * t) for t in range(20)]
        self.assertEqual(fd.find_flashes(clip(frames)), [])

    def test_a_fade_is_not_a_flash(self):
        frames = [textured(base=-40 + 8 * t) for t in range(15)]
        self.assertEqual(fd.find_flashes(clip(frames)), [])

    def test_something_that_comes_and_stays_is_not_a_flash(self):
        still = textured()
        frames = [still] * 5 + [paint(still, 10, 8, 14, 12, 230)] * 6
        self.assertEqual(fd.find_flashes(clip(frames)), [])

    def test_a_bar_moving_through_is_not_a_flash(self):
        # A dark trunk crossing the picture two cells a frame.
        still = textured()
        frames = [paint(still, 2 * t, 3, 2 * t + 2, 20, 20) for t in range(16)]
        self.assertEqual(fd.find_flashes(clip(frames)), [])

    def test_a_tiny_blink_is_left_out(self):
        still = textured()
        frames = [still] * 8
        frames[4] = paint(still, 30, 2, 31, 4, 250)  # two cells: a HUD digit
        self.assertEqual(fd.find_flashes(clip(frames)), [])

    def test_cells_round_trip(self):
        frames = [textured(t) for t in range(5)]
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "c.cells.gz")
            fd.save_cells(p, clip(frames), 1, 4)
            back = fd.load_cells(p)
        self.assertEqual((back.w, back.h, len(back)), (W, H, 3))
        self.assertEqual(back.frames[0], bytes(frames[1]))


class RealClips(unittest.TestCase):
    """Cells of the same Andorra ride before and after the fix of the
    terrain shadow's casters (2026-12-21; spec 4.5 *Terrain shadows*)."""

    def flashes(self, name):
        return fd.find_flashes(fd.load_cells(os.path.join(CLIPS, name)))

    def test_the_flash_before_the_fix_is_found(self):
        found = self.flashes("andorra-before.cells.gz")
        self.assertTrue(found)
        self.assertGreaterEqual(max(f["cells"] for f in found), 20, found)

    def test_the_same_ride_after_the_fix_is_clean(self):
        self.assertEqual(self.flashes("andorra-after.cells.gz"), [])


if __name__ == "__main__":
    unittest.main()
