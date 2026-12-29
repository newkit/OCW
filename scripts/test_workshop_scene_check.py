#!/usr/bin/env python3
"""Unit tests of scripts/workshop_scene_check.py (made-up pictures)."""

import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import workshop_scene_check as sc  # noqa: E402


def picture(w, h, f):
    return w, h, bytes(f(x, y) for y in range(h) for x in range(w))


class SceneCheck(unittest.TestCase):
    def test_a_failed_shader_is_found(self):
        lines = ["log: workshop opened", "error: failed to process shader error: wesl: pbr_ambient has no declaration `sky_light`"]
        self.assertEqual(sc.shader_errors(lines), lines[1:])
        self.assertEqual(sc.shader_errors(["log: shaders ready"]), [])

    def test_an_empty_small_picture_is_found(self):
        targets = {"row:0": [0, 0, 100, 90], "row:1": [100, 0, 100, 90],
                   "row:2": [180, 0, 100, 90], "row:3": [0, 100, 100, 30], "swatch:0": [0, 130, 100, 90]}
        panel = (0, 0, 200, 240)
        # The left tile has a wheel on it, the right one only its ground;
        # the third is cut off by the panel's edge, the fourth is a text row.
        # Both have their name below, which is no picture.
        g = picture(200, 240, lambda x, y: 200 if (x < 100 or y > 50) and (x // 6 + y // 6) % 2 else 40)
        self.assertEqual(sorted(sc.cards(targets, panel)), ["row:0", "row:1"])
        self.assertEqual(sc.empty_cards(g, targets, panel), ["row:1"])

    def test_the_rider_changes_with_the_jersey(self):
        a = picture(100, 100, lambda x, y: 30)
        b = picture(100, 100, lambda x, y: 220 if 40 <= x < 60 else 33)
        self.assertAlmostEqual(sc.changed(a, b, (0, 0, 100, 100)), 0.2)
        self.assertEqual(sc.changed(a, b, (0, 0, 40, 100)), 0.0, "noise is no change")
        self.assertEqual(sc.changed(a, picture(50, 100, lambda x, y: 30), (0, 0, 50, 50)), 0.0)


if __name__ == "__main__":
    unittest.main()
