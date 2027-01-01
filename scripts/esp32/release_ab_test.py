#!/usr/bin/env python3
"""Checks which screens the nightly reports as slower than the release on a
board."""

import pathlib
import sys
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import release_ab  # noqa: E402


class Loses(unittest.TestCase):
    def test_a_loss_lies_above_every_reading_of_the_release(self):
        self.assertTrue(release_ab.loses([1.14, 1.15, 1.14], [0.38, 0.38, 0.39]))
        self.assertFalse(release_ab.loses([0.38, 0.38, 0.39], [1.14, 1.15, 1.14]))

    def test_a_difference_within_the_placements_is_no_loss(self):
        # Above every reading, by less than two images of one commit differ.
        self.assertFalse(release_ab.loses([5.92, 5.93, 5.99], [5.85, 5.90, 5.91]))
        self.assertFalse(release_ab.loses([5.84, 5.93, 5.99], [5.85, 5.86, 5.87]))

    def test_one_step_of_the_timer_is_no_loss(self):
        self.assertFalse(release_ab.loses([3.31, 3.31, 3.31], [3.30, 3.30, 3.30]))


class Compared(unittest.TestCase):
    def test_a_screen_that_one_side_lacks_is_left_out(self):
        readings = {"release": [{"demo": (0.38, 60)}] * 2, "main": [{"demo": (0.39, 61), "rings": (2.0, 90)}] * 2}
        self.assertEqual(release_ab.compared(readings),
                         [{"screen": "demo", "release": {"frame_ms": [0.38, 0.38], "instructions_k": [60, 60]},
                           "main": {"frame_ms": [0.39, 0.39], "instructions_k": [61, 61]}}])
        self.assertEqual(release_ab.compared({**readings, "main": [{"demo": (0.39, 61)}, {}]}), [])


if __name__ == "__main__":
    unittest.main()
