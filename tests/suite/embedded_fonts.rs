//! Fonts the document embeds (`w:embedRegular`, obfuscated per ECMA-376
//! Part 4 §17.8.1), with synthetic fonts only: no installed fonts, external
//! PDF tools or private fixtures.
use std::collections::BTreeMap;
use std::io::{Cursor, Write};

use docxide_pdf::{Conversion, ConvertOptions};

/// CFF outlines; its first two table records are `CFF ` and `OS/2`.
const CFF: &[u8] = include_bytes!("../../src/fonts/testdata/embed-fixture-cff.otf");
/// TrueType outlines; its first two table records are `OS/2` and `cmap`.
const TRUETYPE: &[u8] = include_bytes!("../../src/fonts/testdata/embed-fixture-tt.ttf");
/// No field reads the same byte-swapped, so a key built from the GUID's
/// in-memory layout instead of its digits decodes garbage.
const GUID: &str = "6B8B4567-327B-23C6-643C-986966334873";
const TEXT: &str = "The Quick Brown Fox Jumps Over A Lazy Dog";

/// `font` with its first 32 bytes XORed with the reversed GUID digits.
fn obfuscated(font: &[u8]) -> Vec<u8> {
    let digits = GUID.replace('-', "");
    let key: Vec<u8> = (0..16)
        .rev()
        .map(|i| u8::from_str_radix(&digits[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    let mut data = font.to_vec();
    for (i, byte) in data.iter_mut().take(32).enumerate() {
        *byte ^= key[i % 16];
    }
    data
}

/// One paragraph of `TEXT` in `family`, which the document embeds as
/// `program` under `GUID`.
fn document(family: &str, program: &[u8], text: &str) -> Vec<u8> {
    const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PR: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let document = format!(
        r#"<w:document xmlns:w="{W}"><w:body><w:p><w:r><w:rPr><w:rFonts w:ascii="{family}" w:hAnsi="{family}"/><w:sz w:val="48"/></w:rPr><w:t>{text}</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:bottom="1440" w:left="1440" w:right="1440"/></w:sectPr></w:body></w:document>"#
    );
    let font_table = format!(
        r#"<w:fonts xmlns:w="{W}" xmlns:r="{R}"><w:font w:name="{family}"><w:family w:val="roman"/><w:embedRegular r:id="rId1" w:fontKey="{{{GUID}}}"/></w:font></w:fonts>"#
    );
    let font_rels = format!(
        r#"<Relationships xmlns="{PR}"><Relationship Id="rId1" Type="{R}/font" Target="fonts/font1.odttf"/></Relationships>"#
    );
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, data) in [
        ("word/document.xml", document.as_bytes()),
        ("word/fontTable.xml", font_table.as_bytes()),
        ("word/_rels/fontTable.xml.rels", font_rels.as_bytes()),
        ("word/fonts/font1.odttf", program),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Only what the document embeds: no installed or supplied fonts.
fn convert(docx: &[u8]) -> Conversion {
    let options = ConvertOptions::new().font_cache(false).system_fonts(false);
    docxide_pdf::convert(docx, &options).unwrap()
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn number_after(text: &str, key: &str) -> Option<usize> {
    let rest = &text[text.find(key)? + key.len()..];
    rest.trim_start()
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// Every object of a docxide PDF by number (plain or in an object stream):
/// its dictionary and its stream's data, inflated.
fn objects(pdf: &[u8]) -> BTreeMap<usize, (String, Vec<u8>)> {
    let inflate = |data: &[u8]| {
        let data = &data[..find(data, b"\nendstream").unwrap()];
        miniz_oxide::inflate::decompress_to_vec_zlib(data).unwrap_or_else(|_| data.to_vec())
    };
    let mut objects = BTreeMap::new();
    let mut at = 0;
    while let Some(start) = find(&pdf[at..], b" 0 obj\n").map(|i| at + i) {
        let number_start = pdf[..start]
            .iter()
            .rposition(|b| !b.is_ascii_digit())
            .map_or(0, |i| i + 1);
        let number: usize = std::str::from_utf8(&pdf[number_start..start])
            .unwrap()
            .parse()
            .unwrap();
        let body_start = start + 7;
        let end = find(&pdf[body_start..], b"endobj").unwrap() + body_start;
        let body = &pdf[body_start..end];
        let dict_end = find(body, b"stream\n").unwrap_or(body.len());
        let dict = String::from_utf8_lossy(&body[..dict_end]).into_owned();
        let stream = if dict_end < body.len() {
            inflate(&body[dict_end + 7..])
        } else {
            Vec::new()
        };
        if dict.contains("/Type /ObjStm") {
            let count = number_after(&dict, "/N").unwrap();
            let first = number_after(&dict, "/First").unwrap();
            let header: Vec<usize> = String::from_utf8_lossy(&stream[..first])
                .split_whitespace()
                .map(|n| n.parse().unwrap())
                .collect();
            for i in 0..count {
                let offset = first + header[2 * i + 1];
                let next = header.get(2 * i + 3).map_or(stream.len(), |o| first + o);
                let object = String::from_utf8_lossy(&stream[offset..next]).into_owned();
                objects.insert(header[2 * i], (object, Vec::new()));
            }
        } else {
            objects.insert(number, (dict, stream));
        }
        at = end;
    }
    objects
}

/// What the PDF embeds for one font.
struct EmbeddedFont {
    /// The font program (`/FontFile2`).
    program: Vec<u8>,
    /// Code → glyph id in the program.
    glyphs: BTreeMap<u16, u16>,
    /// Code → `/W` width.
    widths: BTreeMap<u16, f32>,
    /// Code → the character `/ToUnicode` reads it as.
    text: BTreeMap<u16, char>,
}

fn hex_u16(text: &str) -> u16 {
    u16::from_str_radix(text.trim_matches(['<', '>']), 16).unwrap()
}

/// The Type 0 font whose descendant is named `base_font`, if the PDF has one.
fn embedded_font(pdf: &[u8], base_font: &str) -> Option<EmbeddedFont> {
    let objects = objects(pdf);
    let (cid_number, (cid, _)) = objects.iter().find(|(_, (d, _))| {
        d.contains("/CIDFontType2") && d.contains(&format!("/BaseFont /{base_font}"))
    })?;
    let stream = |key: &str, dict: &str| &objects[&number_after(dict, key).unwrap()];
    let descriptor = &stream("/FontDescriptor", cid).0;
    let program = stream("/FontFile2", descriptor).1.clone();
    let (_, (type0, _)) = objects
        .iter()
        .find(|(_, (d, _))| d.contains(&format!("/DescendantFonts [{cid_number} 0 R]")))
        .expect("the Type 0 font of the CIDFont");

    let map = &stream("/CIDToGIDMap", cid).1;
    let widths_list = cid[cid.find("/W [").unwrap() + 4..].replace(['[', ']'], " ");
    let tokens: Vec<&str> = widths_list
        .split_whitespace()
        .take_while(|t| !t.starts_with('/') && !t.starts_with('>'))
        .collect();
    let mut widths = BTreeMap::new();
    for pair in tokens.chunks(2) {
        widths.insert(pair[0].parse().unwrap(), pair[1].parse().unwrap());
    }
    let glyphs = widths
        .keys()
        .map(|&code: &u16| {
            let at = 2 * usize::from(code);
            (code, u16::from_be_bytes([map[at], map[at + 1]]))
        })
        .collect();

    let cmap = String::from_utf8_lossy(&stream("/ToUnicode", type0).1).into_owned();
    let mut text = BTreeMap::new();
    for block in cmap.split("beginbfchar").skip(1) {
        let block = &block[..block.find("endbfchar").unwrap()];
        let tokens: Vec<&str> = block.split_whitespace().collect();
        for pair in tokens.chunks(2) {
            let ch = char::from_u32(u32::from(hex_u16(pair[1]))).unwrap();
            text.insert(hex_u16(pair[0]), ch);
        }
    }
    Some(EmbeddedFont {
        program,
        glyphs,
        widths,
        text,
    })
}

/// The embedded font draws `source`'s glyphs: a subset with outlines, whose
/// glyph for every code is the source glyph of that code's character (each
/// fixture glyph has its own advance and height), at the `/W` width.
fn assert_embeds_subset_of(font: &EmbeddedFont, source: &[u8]) {
    let source = ttf_parser::Face::parse(source, 0).unwrap();
    let subset = ttf_parser::Face::parse(&font.program, 0).expect("the program parses");
    let has = |tag: &[u8; 4]| {
        subset
            .raw_face()
            .table(ttf_parser::Tag::from_bytes(tag))
            .is_some()
    };
    assert!(has(b"glyf") || has(b"CFF "), "the program has outlines");
    assert!(
        subset.number_of_glyphs() < source.number_of_glyphs(),
        "a subset, not the whole font"
    );
    let drawn: String = font.text.values().collect();
    for ch in TEXT.chars().filter(|c| !c.is_whitespace()) {
        assert!(drawn.contains(ch), "{ch} is drawn with the embedded font");
    }
    for (code, &ch) in &font.text {
        let glyph = ttf_parser::GlyphId(font.glyphs[code]);
        let original = source.glyph_index(ch).unwrap();
        let advance = subset.glyph_hor_advance(glyph).unwrap();
        assert_eq!(advance, source.glyph_hor_advance(original).unwrap(), "{ch}");
        assert_eq!(font.widths[code], f32::from(advance), "/W of {ch}");
        if ch != ' ' {
            let bounds = subset.glyph_bounding_box(glyph).expect("an outline");
            assert_eq!(bounds, source.glyph_bounding_box(original).unwrap(), "{ch}");
        }
    }
}

#[test]
fn an_embedded_cff_font_is_decoded_and_subset() {
    let out = convert(&document("Embed Fixture CFF", &obfuscated(CFF), TEXT));
    let font = embedded_font(&out.pdf, "EmbedFixtureCFF").expect("the embedded font is used");
    assert_embeds_subset_of(&font, CFF);
    assert!(out.missing_fonts.is_empty());
}

#[test]
fn an_embedded_truetype_font_keeps_its_family() {
    let out = convert(&document("Embed Fixture TT", &obfuscated(TRUETYPE), TEXT));
    let font = embedded_font(&out.pdf, "EmbedFixtureTT").expect("the embedded font is used");
    assert_embeds_subset_of(&font, TRUETYPE);
    assert!(out.missing_fonts.is_empty());
}

#[test]
fn an_embedded_font_stored_plain_under_a_key_is_used_as_stored() {
    let out = convert(&document("Embed Fixture TT", TRUETYPE, TEXT));
    let font = embedded_font(&out.pdf, "EmbedFixtureTT").expect("the stored font is used");
    assert_embeds_subset_of(&font, TRUETYPE);
}

#[test]
fn an_embedded_font_that_cannot_be_read_is_requested_from_the_host() {
    // Obfuscated under another key: neither the decoded nor the stored bytes
    // are a font, so the family is missing like one the document lacks.
    let mut garbled = obfuscated(CFF);
    garbled[0] ^= 0xFF;
    let out = convert(&document("Embed Fixture CFF", &garbled, TEXT));
    assert!(embedded_font(&out.pdf, "EmbedFixtureCFF").is_none());
    assert!(
        out.missing_fonts
            .iter()
            .any(|m| m.name == "Embed Fixture CFF" && !m.bold && !m.italic)
    );
}
