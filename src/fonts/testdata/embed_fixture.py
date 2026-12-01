"""Writes the synthetic embedded-font fixtures: embed-fixture-cff.otf (CFF
outlines) and embed-fixture-tt.ttf (TrueType outlines).

    uv run --with fonttools python src/fonts/testdata/embed_fixture.py

Every glyph is a generated box with an advance and a height of its own, so a
code that draws the wrong glyph shows in the widths and in the outlines. The
table directory is sorted by tag, so the first two records are `CFF `/`OS/2`
and `OS/2`/`cmap`: exactly the records a misread ODTTF key destroys.
"""
import io
import os

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.t2CharStringPen import T2CharStringPen
from fontTools.pens.ttGlyphPen import TTGlyphPen

HERE = os.path.dirname(os.path.abspath(__file__))
CHARS = " " + "".join(map(chr, range(ord("A"), ord("Z") + 1))) + "".join(
    map(chr, range(ord("a"), ord("z") + 1))
)
NAMES = [".notdef", "space"] + [f"uni{ord(c):04X}" for c in CHARS[1:]]


def box(pen, advance: int, height: int) -> None:
    pen.moveTo((50, 0))
    pen.lineTo((50, height))
    pen.lineTo((advance - 50, height))
    pen.lineTo((advance - 50, 0))
    pen.closePath()


def build(family: str, cff: bool) -> bytes:
    advance = {name: 300 + 10 * i for i, name in enumerate(NAMES)}
    height = {name: 200 + 8 * i for i, name in enumerate(NAMES)}
    fb = FontBuilder(1000, isTTF=not cff)
    fb.setupGlyphOrder(NAMES)
    fb.setupCharacterMap({ord(c): n for c, n in zip(CHARS, NAMES[1:])})
    if cff:
        charstrings = {}
        for name in NAMES:
            pen = T2CharStringPen(advance[name], None)
            if name != "space":
                box(pen, advance[name], height[name])
            charstrings[name] = pen.getCharString()
        ps_name = family.replace(" ", "") + "-Regular"
        fb.setupCFF(ps_name, {"FullName": family}, charstrings, {})
    else:
        glyphs = {}
        for name in NAMES:
            pen = TTGlyphPen(None)
            if name != "space":
                box(pen, advance[name], height[name])
            glyphs[name] = pen.glyph()
        fb.setupGlyf(glyphs)
    fb.setupHorizontalMetrics({name: (advance[name], 50) for name in NAMES})
    fb.setupHorizontalHeader(ascent=800, descent=-200)
    fb.setupNameTable({"familyName": family, "styleName": "Regular"})
    fb.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200)
    fb.setupPost()
    out = io.BytesIO()
    fb.save(out)
    return out.getvalue()


for file, family, cff in [
    ("embed-fixture-cff.otf", "Embed Fixture CFF", True),
    ("embed-fixture-tt.ttf", "Embed Fixture TT", False),
]:
    data = build(family, cff)
    with open(os.path.join(HERE, file), "wb") as f:
        f.write(data)
    print(file, len(data), "bytes")
