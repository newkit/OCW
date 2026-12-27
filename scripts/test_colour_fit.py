#!/usr/bin/env python3
"""Tests of the grade fitter (colour_fit.py; spec 11.4.5 *Fitting the
grade*). They need numpy, and Bevy's tables from the cargo registry for the
part on real tonemappers; what is missing is skipped."""
import os
import sys
import unittest
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
try:
    import numpy as np

    import colour_fit as cf
    import colour_grade as cg
    import hdr_shot
except ImportError:
    np = None


def tables():
    if np is None:
        return False
    try:
        cf.lut_of("TonyMcMapface")
        return True
    except (OSError, ValueError):
        return False


def samples(look, exposures, n=500):
    """Made-up shots: the light of many surfaces and their picture under a
    known look, as if someone had graded it."""
    rng = np.random.default_rng(4)
    albedo = np.array(list(cf.CHART.values()), np.float32)
    shots = []
    for i, ev in enumerate(exposures):
        shot = {"name": f"shot-{i}", "run": "made-up", "weight": 1.0,
                "block_kind": np.arange(n, dtype=np.uint8) % 3}
        for px, lab, per in (("blocks", "block_lab", 4), ("cells", "cell_lab", 3)):
            c = albedo[rng.integers(0, len(albedo), n)] * np.exp2(rng.uniform(-5, 1.2, (n, 1))).astype(np.float32)
            grey = c.mean(1, keepdims=True)
            c = grey + (c - grey) * rng.uniform(0, 1, (n, 1)).astype(np.float32)
            light = c[:, None] * np.exp2(rng.normal(0, 0.2, (n, per, 1))).astype(np.float32)
            shot[px] = light.astype(np.float16)
            shot[lab] = cg.linear_to_lab(cf.shown(look, light, ev).astype(np.float64).mean(1)).astype(np.float32)
        shots.append(shot)
    return cf.with_stats(shots)


@unittest.skipIf(np is None, "numpy is not installed")
class Curves(unittest.TestCase):
    def test_oklab_round_trips(self):
        rgb = np.random.default_rng(0).random((400, 3)).astype(np.float32)
        np.testing.assert_allclose(cf.from_oklab(cf.to_oklab(rgb)), rgb, atol=2e-5)
        np.testing.assert_allclose(cf.to_oklab(np.ones(3, np.float32)), [1, 0, 0], atol=1e-4)

    def test_a_curve_goes_through_its_points_and_never_past_them(self):
        x, y = [0, 0.2, 0.5, 0.6, 1], [0, 0.1, 0.1, 0.8, 0.9]
        np.testing.assert_allclose(cf.curve(x, y, np.array(x, np.float32)), y, atol=1e-6)
        fine = cf.curve(x, y, np.linspace(0, 1, 500, dtype=np.float32))
        self.assertGreaterEqual(np.diff(fine).min(), -1e-6)

    def test_the_hue_ring_closes(self):
        v = np.random.default_rng(1).normal(size=cf.SECTORS)
        a, b = cf.ring(v, np.float32([1e-4, 2 * np.pi - 1e-4]))
        self.assertAlmostEqual(float(a), float(b), places=3)
        np.testing.assert_allclose(cf.ring(np.full(cf.SECTORS, 0.3), np.linspace(0, 6, 50)), 0.3, atol=1e-6)

    def test_a_neutral_display_grade_changes_nothing(self):
        rgb = np.random.default_rng(3).random((5000, 3)).astype(np.float32)
        np.testing.assert_allclose(cf.display_grade(rgb, cf.neutral_display()), rgb, atol=3e-3)

    def test_more_chroma_stays_in_srgb_and_keeps_hue_and_lightness(self):
        g = cf.neutral_display()
        g["gain_by_lightness"] = [1.0] * len(cf.GAIN_L_KNOTS)
        rgb = np.random.default_rng(5).random((5000, 3)).astype(np.float32) * 0.9 + 0.05
        a, b = cf.to_oklab(rgb), cf.to_oklab(cf.display_grade(rgb, g))
        seen = np.hypot(a[:, 1], a[:, 2]) > 0.04
        turn = np.angle(np.exp(1j * (np.arctan2(b[:, 2], b[:, 1]) - np.arctan2(a[:, 2], a[:, 1]))))
        self.assertLess(np.abs(turn[seen]).max(), 0.03)
        self.assertLess(np.abs(a[:, 0] - b[:, 0]).max(), 0.012)

    def test_hazy_forest_stays_forest(self):
        """A grade that doubles the chroma everywhere: the blue-green of far
        forest gets `BLUE_CAP`, the sky above it and foliage the whole gain."""
        g = {**cf.neutral_display(), "gain_by_hue": [float(np.log(2.0))] * cf.SECTORS}
        def gain(L, C, deg):
            lab = np.array([L, C * np.cos(np.radians(deg)), C * np.sin(np.radians(deg))], np.float32)
            out = cf.to_oklab(cf.display_grade(cf.from_oklab(lab), g))
            return float(np.hypot(out[1], out[2]) / C)
        self.assertAlmostEqual(gain(0.55, 0.045, 225), cf.BLUE_CAP, delta=0.02)
        self.assertGreater(gain(0.85, 0.045, 225), 1.7)  # pale colours get a little less than the whole gain
        self.assertGreater(gain(0.55, 0.045, 135), 1.7)

    def test_skin_stays_skin(self):
        """A grade that doubles the chroma and turns every hue: skin gets
        `SKIN_CAP` and keeps its hue, strong orange, dry grass and red the
        whole gain."""
        g = {**cf.neutral_display(), "gain_by_hue": [float(np.log(2.0))] * cf.SECTORS,
             "turn_by_hue": [0.15] * cf.SECTORS}
        def polar(srgb):
            lin = cg.decode(np.array(srgb) / 255.0).astype(np.float32)
            v = np.stack([cf.to_oklab(lin), cf.to_oklab(cf.display_grade(lin, g))])
            C, h = np.hypot(v[:, 1], v[:, 2]), np.degrees(np.arctan2(v[:, 2], v[:, 1]))
            return C[1] / C[0], abs(h[1] - h[0])
        for skin in ([104, 81, 63], [71, 50, 37], [129, 97, 77], [152, 119, 82], [196, 147, 112]):
            gain, turn = polar(skin)
            self.assertAlmostEqual(gain, cf.SKIN_CAP, delta=0.05)
            self.assertLess(turn, 1.5)
        for other in ([110, 120, 60], [130, 60, 75]):
            self.assertGreater(polar(other)[0], 1.5)

    def test_lost_pixels_take_their_neighbours(self):
        light = np.ones((6, 6, 3), np.float32)
        lost = np.zeros((6, 6), bool)
        lost[2:4, 2:5] = True
        light[lost] = 0
        np.testing.assert_array_equal(cf.patched(light, lost), 1)
        counts = cf.lost_in_target(lost, (0, 0, 1, 1), (12, 12, 3))
        self.assertFalse(counts[5, 6])
        self.assertTrue(counts[0, 0])

    def test_a_kind_of_surface_counts_by_its_weight_not_its_size(self):
        n = 400
        kind = np.full(n, cf.KINDS.index("road"), np.uint8)
        kind[:100] = cf.KINDS.index("sky")
        shot = {"blocks": np.zeros((n, 1, 3)), "block_lab": np.zeros((n, 3)), "block_kind": kind,
                "cell_lab": np.random.default_rng(0).random((500, 3)) * 50}
        w = cf.with_stats([shot])[0]["block_weight"]
        self.assertAlmostEqual(w[100:].sum() / w[:100].sum(), cf.KIND_WEIGHT["road"], places=5)
        self.assertEqual(len(cf.with_stats([shot], ["road"])[0]["blocks"]), 100)

    def test_more_colour_than_the_edit_counts_more_on_vivid_things(self):
        light = np.full((2, 1, 3), 0.2, np.float32) * np.array([0.5, 1.0, 0.2], np.float32)
        lab = cf.lab_of(cf.tonemapped(cf.TODAY, light).mean(1))
        for scale, factor in ((0.5, cf.NEON), (1.5, 1.0)):
            shot = {"blocks": light, "block_lab": lab * [1, scale, scale], "cells": light, "cell_lab": lab,
                    "block_kind": np.array([cf.KINDS.index("foliage"), cf.KINDS.index("vivid")])}
            shot = cf.with_stats([shot])[0]
            r, _ = cf.shot_residuals(shot, cf.look(), 0.0)
            self.assertAlmostEqual(r[1, 1] / r[0, 1], factor, places=5)

    def test_every_reference_says_what_is_where(self):
        for scene in cg.load_scenes():
            ref = scene.get("reference")
            if ref:
                self.assertTrue({"rider", "road"} <= set(ref["areas"]), scene["name"])
                self.assertLessEqual(set(ref["areas"]), set(cf.KINDS))
                self.assertGreater((cf.areas(scene, (360, 640)) > 0).mean(), 0.15, scene["name"])

    def test_the_grading_fields_blend_from_neutral(self):
        lk = cf.Params("Linear", 0.0, "grading").look(np.linspace(-1, 1, 15))
        self.assertEqual(cf.blend_grading(lk["grade"], 1.0)["midtones"]["gain"], lk["grade"]["midtones"]["gain"])
        none = cf.blend_grading(lk["grade"], 0.0)
        self.assertEqual(none["midtones"], hdr_shot.NEUTRAL)
        self.assertEqual({k: v for k, v in none["global"].items() if k != "midtones_range"},
                         {k: v for k, v in cf.neutral_grading()["global"].items() if k != "midtones_range"})


@unittest.skipUnless(tables(), "needs numpy and Bevy's tonemapping tables")
class Fit(unittest.TestCase):
    def test_a_table_of_today_is_todays_picture(self):
        """Carrier B with no grade: the baked table draws plain TonyMcMapface."""
        e = cf.table_error(cf.look())
        self.assertLess(e["mean"], 0.5)
        self.assertLess(e["max"], 3.0)

    def test_strength_goes_from_today_to_the_look(self):
        light = np.exp2(np.random.default_rng(6).uniform(-8, 3, (2000, 3))).astype(np.float32)
        lk = cf.test_look()
        today, full = cf.tonemapped(cf.TODAY, light), cf.shown(lk, light)
        np.testing.assert_array_equal(cf.shown_at(lk, light, 0), today)
        np.testing.assert_array_equal(cf.shown_at(lk, light, 1), full)
        a, b, half = cf.to_oklab(today), cf.to_oklab(full), cf.to_oklab(cf.shown_at(lk, light, 0.5))
        np.testing.assert_allclose(half, (a + b) / 2, atol=5e-3)
        small = np.abs(cg.encode(cf.shown_at(lk, light, 0.01)) - cg.encode(today)).max()
        self.assertLess(small * 255, 2.0)

    def test_the_light_of_a_finished_picture(self):
        """Back through the tonemapper and forward again: the same picture."""
        img = np.random.default_rng(8).integers(4, 240, (40, 40, 3)).astype(np.uint8)
        # Colours the tonemapper makes: it cannot reach every pure one.
        img = cf.picture(cf.tonemapped(cf.TODAY, np.exp2(img / 32.0 - 5)), dithered=False)
        again = cf.picture(cf.tonemapped(cf.TODAY, cf.light_from_picture(img)), dithered=False)
        apart = np.abs(again.astype(int) - img)
        self.assertLess(apart.mean(), 0.2)
        self.assertLessEqual(np.percentile(apart, 99), 1)

    def test_only_surfaces_that_look_alike_count(self):
        light = np.full((64, 64, 3), 0.3, np.float32)
        other = light.copy()
        other[:, 32:] = 0.1
        same = cf.alike(light, (0, 0, 1, 1), other, (0, 0, 1, 1), (64, 64, 3), 8)
        self.assertTrue(same[:, :32].all())
        self.assertFalse(same[:, 32:].any())

    def test_a_known_grade_is_found_again(self):
        """Three made-up pictures under a known grade and exposures: the
        fitted look is within Delta E 2000 of 0.7 of it."""
        truth = cf.look(cf.TODAY, 0.0, "table", {
            "lightness": [0, -0.03, -0.05, -0.03, 0.01, 0.04, 0.05, 0.04, 0.03, 0.01, 0],
            "gain_by_lightness": [0.2, 0.5, 0.6, 0.5, 0.4, 0.2, 0.1, 0],
            "gain_by_chroma": [0.1, 0.1, 0.05, 0, -0.05, -0.1, -0.15],
            "gain_by_hue": [0.0] * cf.SECTORS, "turn_by_hue": [0.08] * cf.SECTORS, "tint": [-0.003, 0.0],
            "blue_cap": cf.BLUE_CAP, "skin_cap": cf.SKIN_CAP})
        found, evs, scores, _ = cf.fit(samples(truth, (0.4, -0.1, -0.3)), cf.TODAY, 0.0, "table", steps=9)
        light = samples(truth, (0.0,), 1500)[0]["blocks"].astype(np.float32)[:, 0]
        de = cg.ciede2000(cf.lab_of(cf.shown(truth, light)), cf.lab_of(cf.shown(found, light)))
        self.assertLess(de.mean(), 0.7)
        self.assertGreater(evs["shot-0"], evs["shot-2"])
        self.assertLess(np.mean(list(scores.values())), 0.8)

    def test_the_committed_looks(self):
        """The looks the app compares (realism plan C2b): plain numbers, a
        grade that keeps greys grey and in order, and today at strength 0."""
        light = np.exp2(np.random.default_rng(4).uniform(-8, 3, (500, 3))).astype(np.float32)
        paths = sorted((Path(cf.__file__).parent / "colour-looks").glob("*.json"))
        self.assertEqual({cf.load_result(p)["look"]["tonemapper"] for p in paths}, set(cf.TONEMAPPERS))
        for path in paths:
            r = cf.load_result(path)
            self.assertEqual((r["format"], r["name"]), (1, path.stem))
            np.testing.assert_array_equal(cf.shown_at(r["look"], light, 0), cf.tonemapped(cf.TODAY, light))
            grey = cf.checks(r["look"])["grey"]
            self.assertGreater(grey["slope_min"], 0.2, path.stem)
            self.assertLess(grey["slope_max"], 2.6, path.stem)
            self.assertLess(grey["tint"], 2.5, path.stem)
            self.assertLess(cf.table_error(r["look"])["dE2000 p99"], 3.5, path.stem)

    def test_the_games_look(self):
        """crates/ocw-render/src/colour/vivid.json has the texels that its
        own look bakes to (the game's test holds its table to the same)."""
        r = cf.load_result(cf.GAME_LOOK)
        self.assertEqual((r["look"]["tonemapper"], r["look"]["carrier"]), (cf.TODAY, "table"))
        self.assertEqual(r["look"]["grade"]["blue_cap"], cf.BLUE_CAP)
        self.assertEqual(r["look"]["grade"]["skin_cap"], cf.SKIN_CAP)
        for want, got in zip(r["check"], cf.vivid_check(r["look"]), strict=True):
            self.assertEqual(want["at"], got["at"])
            np.testing.assert_allclose(got["rgb"], want["rgb"], atol=2e-4)

    def test_the_night_keeps_its_brightness(self):
        look = cf.load_result(cf.GAME_LOOK)["look"]
        light = np.random.default_rng(2).random((200, 3)).astype(np.float32) * 0.1
        now = cf.to_oklab(cf.tonemapped(cf.TODAY, light))
        night = cf.to_oklab(cf.shown_weighted(look, light, 0.0, 0.5))
        np.testing.assert_allclose(night[:, 0], now[:, 0], atol=0.01)

    def test_dark_colours_are_held_back(self):
        """A strong chroma gain in the darks costs, the same gain in the
        mid-tones does not."""
        params = cf.Params(cf.TODAY, 0.0, "table")
        at = len(cf.L_KNOTS) - 1
        dark, mid = np.zeros(params.size), np.zeros(params.size)
        dark[at:at + 2], mid[at + 3:at + 5] = 3, 3

        def cost(p):
            return float((cf.restraints(params.look(p), p, params) ** 2).sum())
        self.assertGreater(cost(dark), 5 * cost(mid))

    def test_the_checks_see_a_crushed_and_a_clean_look(self):
        clean = cf.checks(cf.look())
        self.assertAlmostEqual(clean["grey"]["slope_min"], 1, places=2)
        g = cf.neutral_display()
        g["lightness"] = [0.0, -0.12, -0.2, -0.1] + [0.0] * (len(cf.L_KNOTS) - 4)
        crushed = cf.checks(cf.look(grade=g))
        self.assertLess(crushed["grey"]["slope_min"], 0.2)
        self.assertGreater(crushed["grey"]["black_from"], clean["grey"]["black_from"] + 5)
        g = cf.neutral_display()
        g["lightness"][6] = 0.12
        self.assertGreater(cf.checks(cf.look(grade=g))["sky gradient"]["bend"], 2 * clean["sky gradient"]["bend"])


if __name__ == "__main__":
    unittest.main()
