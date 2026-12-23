# Run with fontTools: python3 scripts/fonts/make_test_deltas.py crates/cranpose-text/tests/fonts/CranposeTestDeltas.ttf
"""Builds Cranpose Test Deltas: a variable font whose four letters draw one
box, 300 wide at weight 400 and 500 at 900, and advance 500 and 700. `gvar`
names the points each letter moves in a way of its own:

a: every point, in the point numbers the letter's tuples share;
b: two corners and the advance, in shared point numbers;
c: a tuple that takes the shared numbers of b and one that states every point;
d: a tuple that takes the shared numbers of a and one that states its corners.
"""

import sys

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib.tables.TupleVariation import TupleVariation

UPEM = 1000


def box():
    pen = TTGlyphPen(None)
    pen.moveTo((100, 0))
    pen.lineTo((100, 700))
    pen.lineTo((400, 700))
    pen.lineTo((400, 0))
    pen.closePath()
    return pen.glyph()


def every_point(wider):
    left, right, still = (0, 0), (wider, 0), (0, 0)
    corners = [left, left, right, right]
    return TupleVariation({"wght": (0, 1, 1)}, corners + [still, (wider, 0), still, still])


def two_corners(wider):
    corners = [(0, 0), None, (wider, 0), None]
    return TupleVariation({"wght": (0, 1, 1)}, corners + [None, (wider, 0), None, None])


letters = {
    "a": [every_point(200)],
    "b": [two_corners(200)],
    "c": [two_corners(100), every_point(100)],
    "d": [every_point(100), two_corners(100)],
}
names = [".notdef", *letters]

builder = FontBuilder(UPEM, isTTF=True)
builder.setupGlyphOrder(names)
builder.setupCharacterMap({ord(letter): letter for letter in letters})
builder.setupGlyf({name: box() for name in names})
builder.setupHorizontalMetrics({name: (500, 100) for name in names})
builder.setupHorizontalHeader(ascent=800, descent=-200, lineGap=0)
builder.setupNameTable({"familyName": "Cranpose Test Deltas", "styleName": "Regular"})
builder.setupOS2(sTypoAscender=800, sTypoDescender=-200, sTypoLineGap=0, usWinAscent=800,
                 usWinDescent=200, usWeightClass=400, achVendID="CRNP")
builder.setupFvar([("wght", 400, 400, 900, "Weight")], [])
builder.setupGvar(letters)
builder.setupPost()
builder.save(sys.argv[1])
