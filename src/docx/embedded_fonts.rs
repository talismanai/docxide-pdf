use std::collections::HashMap;
use std::io::{Read, Seek};

use crate::model::{FontFamily, FontTable, FontTableEntry};
use crate::part_cache::{self, Part, PartUse};

use super::relationships::parse_part_relationships;
use super::{REL_NS, WML_NS, part_path, read_zip_bytes, read_zip_text, wml, wml_attr};

const EMBED_VARIANTS: &[(&str, bool, bool)] = &[
    ("embedRegular", false, false),
    ("embedBold", true, false),
    ("embedItalic", false, true),
    ("embedBoldItalic", true, true),
];

/// The ODTTF key of a `w:fontKey` GUID: its 32 hex digits read as 16 bytes
/// in the order they are written, reversed (ECMA-376 Part 4 §17.8.1). The
/// last byte of the string decodes the file's first byte; the GUID's fields
/// are not byte-swapped first, as Word and LibreOffice read it.
fn parse_guid_to_bytes(guid: &str) -> Option<[u8; 16]> {
    let hex: String = guid.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 32 {
        return None;
    }
    let mut bytes = [0u8; 16];
    for i in 0..16 {
        bytes[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    bytes.reverse();
    Some(bytes)
}

/// XOR the first 32 bytes with the key (its own inverse).
fn deobfuscate_font(data: &mut [u8], key: &[u8; 16]) {
    for (i, byte) in data.iter_mut().take(32).enumerate() {
        *byte ^= key[i % 16];
    }
}

/// Whether `data` is a font the converter can draw: it parses, and has
/// outlines and a character map.
fn is_usable_font(data: &[u8]) -> bool {
    ttf_parser::Face::parse(data, 0).is_ok_and(|face| {
        let has = |tag: &[u8; 4]| {
            face.raw_face()
                .table(ttf_parser::Tag::from_bytes(tag))
                .is_some()
        };
        (has(b"glyf") || has(b"CFF ") || has(b"CFF2")) && has(b"cmap")
    })
}

/// The font program of an embedded font part, deobfuscated with `font_key`
/// when it has one. Some writers store the font plain and still write a
/// key: the part is kept as stored when only that is usable. `None` when
/// neither is: a face the converter cannot draw (a key it misread used to
/// leave the outline table nameless) is left out, so the family resolves
/// like any font the document does not embed and is reported missing.
fn usable_font_program(mut data: Vec<u8>, font_key: Option<&str>) -> Option<Vec<u8>> {
    if let Some(key) = font_key.and_then(parse_guid_to_bytes) {
        deobfuscate_font(&mut data, &key);
        if is_usable_font(&data) {
            return Some(data);
        }
        deobfuscate_font(&mut data, &key);
    }
    is_usable_font(&data).then_some(data)
}

struct EmbedInfo {
    font_name: String,
    bold: bool,
    italic: bool,
    rel_id: String,
    font_key: Option<String>,
}

pub(super) struct FontTableResult {
    pub embedded_fonts: HashMap<(String, bool, bool), std::sync::Arc<Vec<u8>>>,
    pub font_table: FontTable,
}

fn empty_result(font_table: FontTable) -> FontTableResult {
    FontTableResult {
        embedded_fonts: HashMap::new(),
        font_table,
    }
}

fn parse_font_family(val: &str) -> FontFamily {
    match val {
        "roman" => FontFamily::Roman,
        "swiss" => FontFamily::Swiss,
        "modern" => FontFamily::Modern,
        "script" => FontFamily::Script,
        "decorative" => FontFamily::Decorative,
        _ => FontFamily::Auto,
    }
}

pub(super) fn parse_font_table<R: Read + Seek>(zip: &mut zip::ZipArchive<R>) -> FontTableResult {
    let mut font_table = FontTable::new();

    let embeds = {
        let Some(xml_content) = read_zip_text(zip, "word/fontTable.xml") else {
            return empty_result(font_table);
        };
        let Ok(xml) = roxmltree::Document::parse(&xml_content) else {
            return empty_result(font_table);
        };

        let mut embeds = Vec::new();
        for font_node in xml.root_element().children() {
            if !font_node.has_tag_name((WML_NS, "font")) {
                continue;
            }
            let Some(font_name) = font_node.attribute((WML_NS, "name")) else {
                continue;
            };

            let alt_name = wml_attr(font_node, "altName").map(|s| s.to_string());
            let family = wml_attr(font_node, "family")
                .map(parse_font_family)
                .unwrap_or(FontFamily::Auto);
            let charset =
                wml_attr(font_node, "charset").and_then(|v| u8::from_str_radix(v, 16).ok());
            font_table.insert(
                font_name.to_string(),
                FontTableEntry {
                    alt_name,
                    family,
                    charset,
                },
            );

            for &(embed_tag, bold, italic) in EMBED_VARIANTS {
                let Some(embed_node) = wml(font_node, embed_tag) else {
                    continue;
                };
                let Some(r_id) = embed_node.attribute((REL_NS, "id")) else {
                    continue;
                };

                embeds.push(EmbedInfo {
                    font_name: font_name.to_string(),
                    bold,
                    italic,
                    rel_id: r_id.to_string(),
                    font_key: embed_node
                        .attribute((WML_NS, "fontKey"))
                        .map(|s| s.to_string()),
                });
            }
        }
        embeds
    };

    if embeds.is_empty() {
        return empty_result(font_table);
    }

    // Phase 2: resolve relationships and extract font data
    let font_rels = parse_part_relationships(zip, "word/fontTable.xml");
    let mut embedded_fonts = HashMap::new();

    for info in embeds {
        let Some(target) = font_rels.get(&info.rel_id) else {
            continue;
        };

        let path = part_path(target);
        let usage = PartUse::Font(info.font_key.clone());
        let Part::Font(program) = part_cache::part(zip, &path, usage, |zip| {
            let program = read_zip_bytes(zip, &path)
                .and_then(|data| usable_font_program(data, info.font_key.as_deref()));
            Part::Font(program.map(std::sync::Arc::new))
        }) else {
            unreachable!("a font part is cached as a font");
        };
        let Some(data) = program else {
            log::warn!(
                "Ignoring an embedded font that cannot be read or drawn: {} bold={} italic={}",
                info.font_name,
                info.bold,
                info.italic
            );
            continue;
        };

        log::info!(
            "Extracted embedded font: {} bold={} italic={} ({} bytes)",
            info.font_name,
            info.bold,
            info.italic,
            data.len()
        );
        embedded_fonts.insert(
            (info.font_name.to_lowercase(), info.bold, info.italic),
            data,
        );
    }

    FontTableResult {
        embedded_fonts,
        font_table,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FONT: &[u8] = include_bytes!("../fonts/testdata/nb-hyphen-ascii.ttf");
    const GUID: &str = "{6B8B4567-327B-23C6-643C-986966334873}";

    #[test]
    fn the_key_is_the_guid_digits_reversed() {
        // Last byte of the string first; no field is byte-swapped.
        assert_eq!(
            parse_guid_to_bytes("{00112233-4455-6677-8899-AABBCCDDEEFF}"),
            Some([
                0xFF, 0xEE, 0xDD, 0xCC, 0xBB, 0xAA, 0x99, 0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22,
                0x11, 0x00
            ])
        );
        assert_eq!(parse_guid_to_bytes("{0011}"), None);
    }

    /// `FONT` obfuscated as Word writes it under `GUID`.
    fn obfuscated() -> Vec<u8> {
        let mut key: Vec<u8> = (0..16)
            .map(|i| u8::from_str_radix(&GUID.replace(['{', '}', '-'], "")[2 * i..2 * i + 2], 16))
            .collect::<Result<_, _>>()
            .unwrap();
        key.reverse();
        let mut data = FONT.to_vec();
        for (i, byte) in data.iter_mut().take(32).enumerate() {
            *byte ^= key[i % 16];
        }
        data
    }

    #[test]
    fn embedded_programs_decode_or_are_left_out() {
        assert_eq!(usable_font_program(obfuscated(), Some(GUID)).unwrap(), FONT);
        // Stored plain under a key, and without a key.
        assert_eq!(
            usable_font_program(FONT.to_vec(), Some(GUID)).unwrap(),
            FONT
        );
        assert_eq!(usable_font_program(FONT.to_vec(), None).unwrap(), FONT);
        // Obfuscated under another key, or not a font at all.
        let other = "{6B8B4567-327B-23C6-643C-986966334874}";
        assert!(usable_font_program(obfuscated(), Some(other)).is_none());
        assert!(usable_font_program(b"not a font".to_vec(), None).is_none());
    }

    #[test]
    fn a_font_without_outlines_is_unusable() {
        assert!(is_usable_font(FONT));
        // The same file with its `glyf` record renamed, as a misread key leaves it.
        let mut broken = FONT.to_vec();
        let records = u16::from_be_bytes([broken[4], broken[5]]) as usize;
        let glyf = (0..records)
            .map(|i| 12 + 16 * i)
            .find(|&at| &broken[at..at + 4] == b"glyf")
            .unwrap();
        broken[glyf..glyf + 4].copy_from_slice(b"glyg");
        assert!(!is_usable_font(&broken));
    }
}
