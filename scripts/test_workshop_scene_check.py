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
        targets = {"choice:0:0": [0, 0, 100, 90], "choice:0:1": [100, 0, 100, 90],
                   "choice:1:0": [0, 100, 30, 30], "tab:0": [0, 130, 100, 90]}
        # The left card has a wheel on it, the right one only its ground.
        g = picture(200, 240, lambda x, y: 200 if x < 100 and (x // 6 + y // 6) % 2 else 40)
        self.assertEqual(sorted(sc.cards(targets)), ["choice:0:0", "choice:0:1"])
        self.assertEqual(sc.empty_cards(g, targets), ["choice:0:1"])

    def test_a_loading_mark_is_not_a_picture(self):
        targets = {"choice:0:0": [0, 0, 100, 100]}
        dots = picture(100, 100, lambda x, y:
                       36 if any((x - c) ** 2 + (y - 30) ** 2 <= 9 for c in (38, 50, 62)) else 180)
        self.assertEqual(sc.empty_cards(dots, targets), ["choice:0:0"])

    def test_check_the_middle_of_a_narrow_subject_and_stay_inside_the_picture(self):
        targets = {"choice:0:0": [0, 0, 100, 100], "choice:0:1": [0, 100, 100, 100]}
        narrow = picture(100, 120, lambda x, y: 30 if 44 < x < 56 else 180)
        self.assertEqual(list(sc.cards(targets, narrow[:2])), ["choice:0:0"])
        self.assertEqual(sc.empty_cards(narrow, targets), [])

    def test_the_rider_changes_with_the_jersey(self):
        a = picture(100, 100, lambda x, y: 30)
        b = picture(100, 100, lambda x, y: 220 if 40 <= x < 60 else 33)
        self.assertAlmostEqual(sc.changed(a, b, (0, 0, 100, 100)), 0.2)
        self.assertEqual(sc.changed(a, b, (0, 0, 40, 100)), 0.0, "noise is no change")
        self.assertEqual(sc.changed(a, picture(50, 100, lambda x, y: 30), (0, 0, 50, 50)), 0.0)


if __name__ == "__main__":
    unittest.main()
