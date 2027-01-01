#!/usr/bin/env python3
"""Checks hot_code.py's reading of list files, its decision on which patterns
an image lost and when it calls a list stale."""

import contextlib
import io
import pathlib
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import hot_code  # noqa: E402

LIST = """SECTIONS
{
  .iram0.text :
  {
    *(.literal._RNvM*NtCs*_4demo5frameNt*5Frame4draw* .text._RNvM*NtCs*_4demo5frameNt*5Frame4draw*)
    *(.literal._RNvNtCs*_4demo4text6layout* .text._RNvNtCs*_4demo4text6layout*)
    . = . + 16;
  }
}
"""


class Lists(unittest.TestCase):
    def test_a_list_gives_each_function_pattern_once(self):
        self.assertEqual(
            hot_code.listed_patterns(LIST + LIST),
            ["_RNvM*NtCs*_4demo5frameNt*5Frame4draw*", "_RNvNtCs*_4demo4text6layout*"],
        )


class Lost(unittest.TestCase):
    def setUp(self):
        self.patterns = hot_code.listed_patterns(LIST)
        self.base = ["_RNvMs0_NtCsabc_4demo5frameNtB5_5Frame4draw", "_RNvNtCsabc_4demo4text6layout", "main"]

    def test_an_image_with_the_same_functions_under_another_hash_loses_none(self):
        names = ["_RNvMs0_NtCsxyz_4demo5frameNtB5_5Frame4draw", "_RNvNtCsxyz_4demo4text6layout"]
        self.assertEqual(hot_code.lost_patterns(self.patterns, self.base, names), [])

    def test_a_function_that_went_is_named(self):
        names = ["_RNvNtCsxyz_4demo4text6layout"]
        self.assertEqual(
            hot_code.lost_patterns(self.patterns, self.base, names),
            ["_RNvM*NtCs*_4demo5frameNt*5Frame4draw*"],
        )

    def test_a_pattern_that_never_matched_the_base_is_not_a_loss(self):
        self.assertEqual(hot_code.lost_patterns(["_RNvNtCs*_4demo4none5never*"], self.base, []), [])


class Stale(unittest.TestCase):
    IMAGES = {
        "demo.elf": ["_RNvMs0_NtCsabc_4demo5frameNtB5_5Frame4draw", "main"],
        "busy.elf": ["_RNvNtCsabc_4demo4text6layout"],
    }

    def stale(self, percent, *images):
        """What --stale prints for LIST against `images`, and how it ends."""
        printed = io.StringIO()
        with (tempfile.TemporaryDirectory() as folder,
              mock.patch.object(hot_code, "functions", lambda elf, demangle: ([], [], self.IMAGES[elf.name])),
              contextlib.redirect_stdout(printed)):
            path = pathlib.Path(folder) / "chip.ld"
            path.write_text(LIST)
            arguments = [str(percent), *(word for image in images for word in ("--image", image)), str(path)]
            try:
                hot_code.stale(arguments)
            except SystemExit as end:
                return printed.getvalue(), str(end)
        return printed.getvalue(), None

    def test_a_pattern_counts_when_no_image_has_its_function(self):
        printed, end = self.stale(0, "demo.elf", "busy.elf")
        self.assertIn("0 of 2 patterns", printed)
        self.assertIsNone(end)

    def test_a_list_past_the_share_is_named_with_its_patterns(self):
        printed, end = self.stale(49, "demo.elf")
        self.assertIn("_RNvNtCs*_4demo4text6layout*", printed)
        self.assertIn("chip.ld", end)

    def test_a_list_at_the_share_passes(self):
        printed, end = self.stale(50, "demo.elf")
        self.assertIn("1 of 2 patterns", printed)
        self.assertIsNone(end)


if __name__ == "__main__":
    unittest.main()
