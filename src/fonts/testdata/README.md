# Synthetic test fonts

## Non-breaking hyphen fonts

These tiny fonts contain only generated geometric outlines; no system or third-party font data is used. They are test fixtures under the library license.

- `ascii`: only U+002D, advance 400.
- `unicode`: U+002D and U+2010, advance 500 for U+2010.
- `native`: also U+2011, advance 700, to detect accidental replacement.
- `none`: none of these hyphens, an unsupported-character negative control.

All widths use 1000 units/em.

## Embedded font fixtures

`embed-fixture-cff.otf` (family "Embed Fixture CFF", CFF outlines) and
`embed-fixture-tt.ttf` ("Embed Fixture TT", TrueType outlines), written by
`embed_fixture.py` (`uv run --with fonttools python src/fonts/testdata/embed_fixture.py`).
Space, A–Z and a–z, every glyph a generated box with its own advance and
height. The integration tests embed them obfuscated in a DOCX
(`tests/suite/embedded_fonts.rs`).
