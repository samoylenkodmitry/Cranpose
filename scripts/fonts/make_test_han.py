# Run with fontTools: python3 scripts/fonts/make_test_han.py crates/cranpose-text/tests/fonts
"""Builds the Cranpose Test Han fonts, which map the same characters and
state whose forms they draw in the three ways fonts do: by a family name that
ends in a region, by the design languages of a `meta` table and by one Han
code page."""

import pathlib
import sys

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import newTable

UPEM = 1000
CODE_PAGE_JAPANESE = 1 << 17
CODE_PAGE_SIMPLIFIED = 1 << 18
CODE_PAGE_KOREAN = 1 << 19
CODE_PAGE_TRADITIONAL = 1 << 20

characters = [0x20, *map(ord, "。あ直骨한")]
names = [".notdef"] + [f"uni{character:04X}" for character in characters]


def build(family, code_pages, design_languages=None):
    builder = FontBuilder(UPEM, isTTF=True)
    builder.setupGlyphOrder(names)
    builder.setupCharacterMap(dict(zip(characters, names[1:])))
    builder.setupGlyf({name: TTGlyphPen(None).glyph() for name in names})
    builder.setupHorizontalMetrics({name: (UPEM, 0) for name in names})
    builder.setupHorizontalHeader(ascent=800, descent=-200, lineGap=0)
    builder.setupNameTable({"familyName": family, "styleName": "Regular"})
    builder.setupOS2(sTypoAscender=800, sTypoDescender=-200, sTypoLineGap=0, usWinAscent=800,
                     usWinDescent=200, usWeightClass=400, achVendID="CRNP",
                     ulCodePageRange1=code_pages, ulCodePageRange2=0)
    builder.setupPost()
    if design_languages:
        meta = builder.font["meta"] = newTable("meta")
        meta.data = {"dlng": design_languages, "slng": "Hans, Jpan"}
    builder.save(pathlib.Path(sys.argv[1]) / f"{family.replace(' ', '')}.ttf")


build("Cranpose Test Han SC", CODE_PAGE_JAPANESE | CODE_PAGE_SIMPLIFIED)
build("Cranpose Test Han Design", CODE_PAGE_SIMPLIFIED, "Latn, Jpan")
build("Cranpose Test Han Page", CODE_PAGE_TRADITIONAL)
build("Cranpose Test Han KR", CODE_PAGE_KOREAN | CODE_PAGE_SIMPLIFIED)
