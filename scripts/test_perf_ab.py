"""Unit tests of perf_ab.py: the cost of a state from one run's frames."""

import unittest

import perf_ab


def run(cost, drift):
    """A run's frames: 5 ms, `drift(t)` times as slow, plus the states' cost."""
    frames, gpu = [], []
    state_at = perf_ab.stretches()
    end = state_at[-1][0] + perf_ab.STRETCH_S
    i, t = 0, 0.0
    while t < end:
        state = next((s for u, s in reversed(state_at) if u <= t), "real")
        frames.append([i, t])
        gpu.append([i, (5.0 + cost[state]) * drift(t)])
        i, t = i + 1, t + 0.05
    return {
        "frame_columns": ["index", "t_s"],
        "frames": frames,
        "gpu": {"columns": ["frame", "total"], "frames": gpu},
    }


class PerfAb(unittest.TestCase):
    cost = {"real": 0.5, "simple": 0.2, "none": 0.0}

    def test_the_costs_come_out(self):
        per_state, diffs = perf_ab.compare(run(self.cost, lambda t: 1.0))
        self.assertAlmostEqual(per_state["real"], 5.5)
        self.assertAlmostEqual(diffs["real - simple"][0], 0.3)
        self.assertAlmostEqual(diffs["simple - none"][0], 0.2)
        self.assertEqual(diffs["real - simple"][2], perf_ab.ROUNDS)

    def test_a_slower_second_half_does_not_hide_them(self):
        _, diffs = perf_ab.compare(run(self.cost, lambda t: 1.4 if t > 70 else 1.0))
        self.assertAlmostEqual(diffs["real - simple"][0], 0.36, delta=0.07)

    def test_a_jumping_clock_is_taken_out(self):
        # The clock falls to 1 / 1.6 in half of the stretches.
        def slow(t):
            return 1.6 if int((t - perf_ab.START_S) // perf_ab.STRETCH_S) % 5 in (1, 2) else 1.0

        frames = run(self.cost, slow)
        frames["gpu"]["columns"].append("sky")
        for g, (_, t) in zip(frames["gpu"]["frames"], frames["frames"]):
            g.append(0.96 * slow(t))
        _, diffs = perf_ab.compare(perf_ab.at_one_clock(frames))
        self.assertAlmostEqual(diffs["real - simple"][0], 0.3)
        self.assertAlmostEqual(diffs["real - simple"][1], 0.0)
        self.assertIsNone(perf_ab.at_one_clock(run(self.cost, slow)))

    def test_the_commands_fit_the_stretches(self):
        args = perf_ab.at_args()
        self.assertEqual(args[:2], ["--at", "24=ground_detail auto"])
        self.assertEqual(sum(a.endswith("ground_detail off") for a in args), perf_ab.ROUNDS)

    def test_another_set_has_its_own_states(self):
        before = perf_ab.STATES, perf_ab.START_S, perf_ab.ROUNDS
        try:
            self.assertEqual(perf_ab.main(["--set", "riders-light", "--at"]), 0)
            args = perf_ab.at_args()
            self.assertEqual(args[:4], ["--at", "44=light.grid on", "--at", "48=light.grid world"])
            self.assertEqual(len(args), 2 * 2 * 12)
        finally:
            perf_ab.STATES, perf_ab.START_S, perf_ab.ROUNDS = before

    def test_the_bikes_levels_are_a_set(self):
        before = perf_ab.STATES, perf_ab.START_S, perf_ab.ROUNDS
        try:
            self.assertEqual(perf_ab.main(["--set", "bikes", "--at"]), 0)
            args = perf_ab.at_args()
            self.assertEqual(args[:6], ["--at", "24=riders.bike_level close", "--at", "28=riders.bike_level auto",
                                        "--at", "32=riders.bike_level group"])
            self.assertEqual(len(args), 2 * 3 * 8)
        finally:
            perf_ab.STATES, perf_ab.START_S, perf_ab.ROUNDS = before

    def test_the_bikes_cap_is_a_set(self):
        before = perf_ab.STATES, perf_ab.START_S, perf_ab.ROUNDS
        try:
            self.assertEqual(perf_ab.main(["--set", "bikes-cap", "--at"]), 0)
            args = perf_ab.at_args()
            self.assertEqual(args[1::2][:4], ["24=riders.bike_level auto --cap 5", "28=riders.bike_level auto --cap 4",
                                              "32=riders.bike_level auto --cap 3", "36=riders.bike_level group"])
            self.assertEqual(len(args), 2 * 4 * 8)
        finally:
            perf_ab.STATES, perf_ab.START_S, perf_ab.ROUNDS = before


if __name__ == "__main__":
    unittest.main()
