//! The part cache (`ConvertOptions::part_cache`) changes the work, never the
//! PDF: synthetic fonts and pictures only.
use std::io::{Cursor, Write};

use docxide_pdf::{Compression, ConvertOptions};

const FONT: &[u8] = include_bytes!("../../src/fonts/testdata/embed-fixture-tt.ttf");
const FAMILY: &str = "Embed Fixture TT";
const GUID: &str = "6B8B4567-327B-23C6-643C-986966334873";

/// A `width`×`height` PNG of one colour.
fn png(width: u32, height: u32, colour: [u8; 3]) -> Vec<u8> {
    let picture = image::RgbImage::from_pixel(width, height, image::Rgb(colour));
    let mut out = Vec::new();
    picture
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

/// `text` in the embedded `FONT` (obfuscated under `GUID`), then `picture`
/// as `word/media/image1.png`, 100×50pt.
fn document(text: &str, picture: &[u8]) -> Vec<u8> {
    const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PR: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let digits = GUID.replace('-', "");
    let mut font = FONT.to_vec();
    for (i, byte) in font.iter_mut().take(32).enumerate() {
        let k = 15 - i % 16;
        *byte ^= u8::from_str_radix(&digits[2 * k..2 * k + 2], 16).unwrap();
    }
    let drawing = r#"<w:drawing><wp:inline><wp:extent cx="1270000" cy="635000"/><wp:docPr id="1" name="p"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="p"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="635000"/></a:xfrm></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#;
    let document = format!(
        r#"<w:document xmlns:w="{W}" xmlns:r="{R}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><w:body><w:p><w:r><w:rPr><w:rFonts w:ascii="{FAMILY}" w:hAnsi="{FAMILY}"/></w:rPr><w:t>{text}</w:t></w:r></w:p><w:p><w:r>{drawing}</w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:bottom="1440" w:left="1440" w:right="1440"/></w:sectPr></w:body></w:document>"#
    );
    let font_table = format!(
        r#"<w:fonts xmlns:w="{W}" xmlns:r="{R}"><w:font w:name="{FAMILY}"><w:embedRegular r:id="rId1" w:fontKey="{{{GUID}}}"/></w:font></w:fonts>"#
    );
    let rels = |target: &str, kind: &str| {
        format!(
            r#"<Relationships xmlns="{PR}"><Relationship Id="rId1" Type="{R}/{kind}" Target="{target}"/></Relationships>"#
        )
    };
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, data) in [
        ("word/document.xml", document.as_bytes()),
        (
            "word/_rels/document.xml.rels",
            rels("media/image1.png", "image").as_bytes(),
        ),
        ("word/media/image1.png", picture),
        ("word/fontTable.xml", font_table.as_bytes()),
        (
            "word/_rels/fontTable.xml.rels",
            rels("fonts/font1.odttf", "font").as_bytes(),
        ),
        ("word/fonts/font1.odttf", &font),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn pdf(docx: &[u8], options: &ConvertOptions) -> Vec<u8> {
    docxide_pdf::convert(docx, options).unwrap().pdf
}

#[test]
fn the_part_cache_changes_nothing_but_the_work() {
    let plain = ConvertOptions::new().font_cache(false).system_fonts(false);
    let preview = plain
        .clone()
        .compression(Compression::Fast)
        .picture_cache(true);
    // Edits: the text (new glyphs for the same font), then the picture under
    // the same part name, then the same picture in another size.
    let edits = [
        document("Abc", &png(40, 20, [200, 30, 30])),
        document("Abc", &png(40, 20, [200, 30, 30])),
        document("Abcxyz", &png(40, 20, [200, 30, 30])),
        document("Abcxyz", &png(40, 20, [30, 30, 200])),
        document("Abcxyz", &png(80, 40, [30, 30, 200])),
        document("Abc", &png(40, 20, [200, 30, 30])),
    ];
    for options in [plain, preview] {
        let cached = options.clone().part_cache(true);
        let expected: Vec<Vec<u8>> = edits.iter().map(|docx| pdf(docx, &options)).collect();
        assert!(expected[2] != expected[1] && expected[3] != expected[2]);
        assert!(expected[4] != expected[3]);
        for round in 0..2 {
            for (i, docx) in edits.iter().enumerate() {
                assert!(pdf(docx, &cached) == expected[i], "edit {i}, round {round}");
            }
        }
    }
}
