# Run with fontTools: python3 scripts/fonts/make_test_kern_table.py crates/cranpose-text/tests/fonts/CranposeTestKernTable.ttf
"""Builds Cranpose Test Kern Table: a font of older tools, whose pairs of
letters kern through a `kern` table, with no GPOS table."""

import sys

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import newTable
from fontTools.ttLib.tables._k_e_r_n import KernTable_format_0

UPEM = 1000

letters = ["A", "V", "T", "o"]
names = [".notdef", "space"] + letters
cmap = {0x20: "space"}
cmap.update({ord(letter): letter for letter in letters})

builder = FontBuilder(UPEM, isTTF=True)
builder.setupGlyphOrder(names)
builder.setupCharacterMap(cmap)
builder.setupGlyf({name: TTGlyphPen(None).glyph() for name in names})
builder.setupHorizontalMetrics({name: (500, 0) for name in names})
builder.setupHorizontalHeader(ascent=800, descent=-200, lineGap=0)
builder.setupNameTable({"familyName": "Cranpose Test Kern Table", "styleName": "Regular"})
builder.setupOS2(sTypoAscender=800, sTypoDescender=-200, sTypoLineGap=0, usWinAscent=800,
                 usWinDescent=200, usWeightClass=400, achVendID="CRNP")
builder.setupPost()

pairs = KernTable_format_0()
pairs.version = 0
pairs.format = 0
pairs.coverage = 1
pairs.apple = False
pairs.kernTable = {("A", "V"): -80, ("V", "A"): -60, ("T", "o"): -100}
kern = newTable("kern")
kern.version = 0
kern.kernTables = [pairs]
builder.font["kern"] = kern
builder.save(sys.argv[1])
