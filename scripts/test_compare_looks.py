#!/usr/bin/env python3
"""Unit tests of scripts/compare_looks.py and of the scene harness's
OCW_SCENES_CMDS (spec 11.4.5 *Looks in the app*). numpy and Pillow; the
tests that need them are skipped, by name, where they are missing."""

import os
import sys
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import colour_grade as cg  # noqa: E402
import render_scenes  # noqa: E402

try:
    import numpy as np

    import compare_looks as cl
except ImportError:
    np = cl = None

pixels = unittest.skipIf(cl is None, "needs numpy and Pillow")


class Commands(unittest.TestCase):
    def test_extra_commands_come_after_the_scenes_own(self):
        scene = {"args": ["--virtual"], "cmds": ["hud off"], "at": ["3=time pause"]}
        with mock.patch.dict(os.environ, {"OCW_SCENES_CMDS": "look.table a.ktx2 50\nlook.grade off"}):
            args = render_scenes.app_args(scene, None)
        cmds = [b for a, b in zip(args, args[1:]) if a == "--cmd"]
        self.assertEqual(cmds, ["hud off", "look.table a.ktx2 50", "look.grade off"])
        with mock.patch.dict(os.environ):
            os.environ.pop("OCW_SCENES_CMDS", None)
            self.assertNotIn("look.table", " ".join(render_scenes.app_args(scene, None)))


@pixels
class Looks(unittest.TestCase):
    def test_a_look_is_a_name_a_file_and_a_strength(self):
        self.assertEqual(cl.parse_look("today"), ("today", None, 0.0))
        name, file, s = cl.parse_look("tony")
        self.assertEqual((name, os.path.basename(file), s), ("tony", "tony-key0-table-one.json", 100.0))
        self.assertEqual(cl.parse_look("tony@50")[0::2], ("tony50", 50.0))
        self.assertEqual(cl.parse_look("tony@0")[0::2], ("tony0", 0.0))
        self.assertEqual(cl.parse_look("mine=x/y.json"), ("mine", "x/y.json", 100.0))
        for wrong in ("tony@120", "nobody"):
            with self.assertRaises(ValueError):
                cl.parse_look(wrong)

    def test_the_games_own_look_needs_no_file(self):
        self.assertEqual(cl.parse_look("today"), ("today", None, 0.0))
        self.assertEqual(cl.parse_look("vivid"), ("vivid", None, 100.0))
        self.assertEqual(cl.parse_look("vivid@50"), ("vivid50", None, 50.0))

    def test_every_set_has_its_shots(self):
        for name, (scenes, shots, _) in cl.SETS.items():
            self.assertEqual(len(cg.load_scenes(scenes, [shots])), {"dark": 2}.get(name, 7), name)

    def test_the_distance_leaves_the_capture_s_own_texts_out(self):
        a = np.full((1080, 1920, 3), 90, np.uint8)
        b = a.copy()
        b[2:12, -40:] = 255
        b[500, 500] = 95
        d = cl.apart(a, b, cl.corners(1080, 1920))
        self.assertEqual(d["max"], 5)
        self.assertEqual(cl.apart(a, b, np.ones((1080, 1920), bool))["max"], 165)

    def test_pictures_stand_side_by_side_in_rows(self):
        p = np.zeros((90, 160, 3), np.uint8)
        out = cl.side_by_side([("today", p), ("tony", p), ("agx", p)], height=90)
        self.assertEqual(out.shape, (2 * (90 + 28) + 8, 2 * 160 + 8, 3))


if __name__ == "__main__":
    unittest.main()
