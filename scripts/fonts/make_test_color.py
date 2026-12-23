# Run with fontTools: python3 scripts/fonts/make_test_color.py crates/cranpose-render/common/tests/fonts
"""Builds the Cranpose test fonts that draw glyphs in colors of their own, each
glyph on a square of one em on the baseline, advance and all.

CranposeTestPaints.ttf, `COLR` over boxes of its `glyf` table:

A: two layers, the left half in red and the right half in the text's color;
B: a gradient from red at the left edge to blue at the right one;
C: a gradient from red at the middle to blue half an em away;
D: a sweep from red at the right through blue, against the clock;
E: green where the left half and the lower half of the square meet;
F: the left half in red at half its opacity, moved half an em right;
G: the left half in red, moved an em right, past the advance.

CranposeTestStrike.ttf, `CBDT` with no outlines, and CranposeTestSbix.ttf,
`sbix`: A draws a picture of 32 pixels an em, red over blue in the left half
and green over nothing in the right one.
"""

import struct
import sys
import zlib
from pathlib import Path

from fontTools.colorLib.builder import buildCOLR
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import newTable
from fontTools.ttLib.tables.BitmapGlyphMetrics import SmallGlyphMetrics
from fontTools.ttLib.tables.C_B_D_T_ import cbdt_bitmap_format_17
from fontTools.ttLib.tables.E_B_L_C_ import (
    BitmapSizeTable,
    SbitLineMetrics,
    Strike,
    eblc_index_sub_table_1,
)
from fontTools.ttLib.tables.otTables import CompositeMode, PaintFormat
from fontTools.ttLib.tables.sbixGlyph import Glyph as SbixGlyph
from fontTools.ttLib.tables.sbixStrike import Strike as SbixStrike

UPEM = 1000
PPEM = 32
TEXT_COLOR = 0xFFFF
RED, GREEN, BLUE = 0, 1, 2
out = Path(sys.argv[1])


def box(left, bottom, right, top):
    pen = TTGlyphPen(None)
    if right > left:
        pen.moveTo((left, bottom))
        pen.lineTo((left, top))
        pen.lineTo((right, top))
        pen.lineTo((right, bottom))
        pen.closePath()
    return pen.glyph()


def font(family, letters, shapes):
    """A font of `letters` that draw as a space does, with `shapes` beside them."""
    names = [".notdef", *letters, *shapes]
    builder = FontBuilder(UPEM, isTTF=True)
    builder.setupGlyphOrder(names)
    builder.setupCharacterMap({ord(letter): letter for letter in letters})
    if shapes:
        outlines = {name: box(0, 0, 0, 0) for name in names}
        builder.setupGlyf({**outlines, **shapes})
    # A reader moves an outline until its left edge lies at the left bearing.
    bearings = {name: getattr(shape, "xMin", 0) for name, shape in shapes.items()}
    builder.setupHorizontalMetrics({name: (UPEM, bearings.get(name, 0)) for name in names})
    builder.setupHorizontalHeader(ascent=UPEM, descent=0, lineGap=0)
    builder.setupNameTable({"familyName": family, "styleName": "Regular"})
    builder.setupOS2(sTypoAscender=UPEM, sTypoDescender=0, sTypoLineGap=0, usWinAscent=UPEM,
                     usWinDescent=0, usWeightClass=400, achVendID="CRNP")
    builder.setupPost()
    return builder


def solid(color, alpha=1.0):
    return {"Format": PaintFormat.PaintSolid, "PaletteIndex": color, "Alpha": alpha}


def line(*stops):
    return {"ColorStop": [{"StopOffset": at, "PaletteIndex": color} for at, color in stops]}


def filled(shape, paint):
    return {"Format": PaintFormat.PaintGlyph, "Glyph": shape, "Paint": paint}


red_to_blue = line((0, RED), (1, BLUE))
half = UPEM // 2
glyphs = {
    "A": [("left", RED), ("right", TEXT_COLOR)],
    "B": filled("square", {
        "Format": PaintFormat.PaintLinearGradient, "ColorLine": red_to_blue,
        "x0": 0, "y0": 0, "x1": UPEM, "y1": 0, "x2": 0, "y2": UPEM,
    }),
    "C": filled("square", {
        "Format": PaintFormat.PaintRadialGradient, "ColorLine": red_to_blue,
        "x0": half, "y0": half, "r0": 0, "x1": half, "y1": half, "r1": half,
    }),
    "D": filled("square", {
        "Format": PaintFormat.PaintSweepGradient, "ColorLine": red_to_blue,
        "centerX": half, "centerY": half, "startAngle": 0, "endAngle": 360,
    }),
    "E": {
        "Format": PaintFormat.PaintComposite, "CompositeMode": CompositeMode.SRC_IN,
        "SourcePaint": filled("left", solid(GREEN)),
        "BackdropPaint": filled("lower", solid(RED)),
    },
    "F": {
        "Format": PaintFormat.PaintTranslate, "dx": half, "dy": 0,
        "Paint": filled("left", solid(RED, 0.5)),
    },
    "G": {
        "Format": PaintFormat.PaintTranslate, "dx": UPEM, "dy": 0,
        "Paint": filled("left", solid(RED)),
    },
}
shapes = {
    "square": box(0, 0, UPEM, UPEM),
    "left": box(0, 0, half, UPEM),
    "right": box(half, 0, UPEM, UPEM),
    "lower": box(0, 0, UPEM, half),
}
builder = font("Cranpose Test Paints", list(glyphs), shapes)
builder.setupCPAL([[(1, 0, 0, 1), (0, 1, 0, 1), (0, 0, 1, 1)]])
builder.font["COLR"] = buildCOLR(glyphs, glyphMap=builder.font.getReverseGlyphMap())
builder.save(out / "CranposeTestPaints.ttf")


def chunk(tag, data):
    checked = tag + data
    return struct.pack(">I", len(data)) + checked + struct.pack(">I", zlib.crc32(checked))


def picture():
    middle = PPEM // 2
    red, green, blue, none = (255, 0, 0, 255), (0, 255, 0, 255), (0, 0, 255, 255), (0, 0, 0, 0)
    rows = b"".join(
        b"\0" + bytes([*left] * middle + [*right] * middle)
        for left, right in [(red, green)] * middle + [(blue, none)] * middle
    )
    header = struct.pack(">IIBBBBB", PPEM, PPEM, 8, 6, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
            + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b""))


def line_metrics():
    metrics = SbitLineMetrics()
    for name in ("caretSlopeNumerator", "caretSlopeDenominator", "caretOffset", "minOriginSB",
                 "minAdvanceSB", "minAfterBL", "pad1", "pad2", "descender"):
        setattr(metrics, name, 0)
    metrics.ascender = metrics.widthMax = metrics.maxBeforeBL = PPEM
    return metrics


builder = font("Cranpose Test Strike", ["A"], {})
glyph = cbdt_bitmap_format_17(b"", builder.font)
glyph.metrics = SmallGlyphMetrics()
glyph.metrics.height = glyph.metrics.width = glyph.metrics.Advance = PPEM
glyph.metrics.BearingX, glyph.metrics.BearingY = 0, PPEM
glyph.imageData = picture()
data = builder.font["CBDT"] = newTable("CBDT")
data.version, data.strikeData = 3.0, [{"A": glyph}]
index = eblc_index_sub_table_1(b"", builder.font)
index.names, index.indexFormat, index.imageFormat = ["A"], 1, 17
strike = Strike()
strike.indexSubTables = [index]
size = strike.bitmapSizeTable = BitmapSizeTable()
size.colorRef, size.flags, size.bitDepth = 0, 1, 32
size.ppemX = size.ppemY = PPEM
size.startGlyphIndex = size.endGlyphIndex = 1
size.hori, size.vert = line_metrics(), line_metrics()
location = builder.font["CBLC"] = newTable("CBLC")
location.version, location.strikes = 3.0, [strike]
builder.save(out / "CranposeTestStrike.ttf")

# The outline of an sbix glyph gives its picture a place.
builder = font("Cranpose Test Sbix", ["A"], {"square": box(0, 0, UPEM, UPEM)})
table = builder.font["sbix"] = newTable("sbix")
table.version, table.flags = 1, 1
strike = SbixStrike(ppem=PPEM, resolution=72)
strike.glyphs = {
    "A": SbixGlyph(glyphName="A", originOffsetX=0, originOffsetY=0, graphicType="png ",
                   imageData=picture()),
}
table.strikes = {PPEM: strike}
builder.save(out / "CranposeTestSbix.ttf")
