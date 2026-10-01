/*
 * fontconfig/fc-fontations/pcf.rs
 *
 * Copyright 2026 Google LLC.
 *
 * Permission to use, copy, modify, distribute, and sell this software and its
 * documentation for any purpose is hereby granted without fee, provided that
 * the above copyright notice appear in all copies and that both that
 * copyright notice and this permission notice appear in supporting
 * documentation, and that the name of the author(s) not be used in
 * advertising or publicity pertaining to distribution of the software without
 * specific, written prior permission.  The authors make no
 * representations about the suitability of this software for any purpose.  It
 * is provided "as is" without express or implied warranty.
 *
 * THE AUTHOR(S) DISCLAIMS ALL WARRANTIES WITH REGARD TO THIS SOFTWARE,
 * INCLUDING ALL IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS, IN NO
 * EVENT SHALL THE AUTHOR(S) BE LIABLE FOR ANY SPECIAL, INDIRECT OR
 * CONSEQUENTIAL DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE,
 * DATA OR PROFITS, WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER
 * TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR
 * PERFORMANCE OF THIS SOFTWARE.
 */

//! Parser for X11 Portable Compiled Format (PCF) bitmap fonts.

use std::collections::HashMap;
use std::path::Path;

use fontconfig_bindings::{FcPattern, FC_SPACING_MONO, FC_SPACING_PROPORTIONAL};

use crate::attributes::spacing_from_advances;
use crate::bitmap::{
    build_bitmap_pattern, derive_xlfd_encoding, derive_xlfd_foundry, derive_xlfd_pixelsize,
    derive_xlfd_slant, derive_xlfd_spacing, derive_xlfd_style, derive_xlfd_weight,
    derive_xlfd_width, file_stem_or_unknown, BitmapPatternInfo, XlfdProp,
};
use crate::pattern_bindings::fc_wrapper::FcCharSetWrapper;

const PCF_PROPERTIES: u32 = 1 << 0;
const PCF_ACCELERATORS: u32 = 1 << 1;
const PCF_METRICS: u32 = 1 << 2;
const PCF_BDF_ENCODINGS: u32 = 1 << 5;
const PCF_BDF_ACCELERATORS: u32 = 1 << 8;

const PCF_FORMAT_MASK: u32 = 0xFFFF_FF00;
const PCF_DEFAULT_FORMAT: u32 = 0x0000_0000;
const PCF_COMPRESSED_METRICS: u32 = 0x0000_0100;
const PCF_BYTE_MASK: u32 = 1 << 2;

/// Checks if bytes begin with the PCF header magic (`\x01fcp`).
pub fn is_pcf(data: &[u8]) -> bool {
    data.starts_with(b"\x01fcp")
}

#[derive(Debug, Clone, Copy)]
struct TableEntry {
    type_: u32,
    _format: u32,
    size: usize,
    offset: usize,
}

fn read_u16(data: &[u8], big_endian: bool) -> u16 {
    if big_endian {
        u16::from_be_bytes(data[..2].try_into().unwrap())
    } else {
        u16::from_le_bytes(data[..2].try_into().unwrap())
    }
}

fn read_u32(data: &[u8], big_endian: bool) -> u32 {
    if big_endian {
        u32::from_be_bytes(data[..4].try_into().unwrap())
    } else {
        u32::from_le_bytes(data[..4].try_into().unwrap())
    }
}

fn read_i32(data: &[u8], big_endian: bool) -> i32 {
    if big_endian {
        i32::from_be_bytes(data[..4].try_into().unwrap())
    } else {
        i32::from_le_bytes(data[..4].try_into().unwrap())
    }
}

fn read_cstring(data: &[u8], offset: usize) -> Option<&str> {
    if offset >= data.len() {
        return None;
    }
    let s = &data[offset..];
    let len = s.iter().position(|&b| b == 0).unwrap_or(s.len());
    std::str::from_utf8(&s[..len]).ok()
}

fn parse_toc(data: &[u8]) -> Option<Vec<TableEntry>> {
    if data.len() < 8 || !is_pcf(data) {
        return None;
    }
    let table_count = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    if table_count > 32 || data.len() < 8 + table_count * 16 {
        return None;
    }
    let mut tables = Vec::with_capacity(table_count);
    for i in 0..table_count {
        let entry_bytes = &data[8 + i * 16..8 + (i + 1) * 16];
        let type_ = u32::from_le_bytes(entry_bytes[0..4].try_into().unwrap());
        let format = u32::from_le_bytes(entry_bytes[4..8].try_into().unwrap());
        let size = u32::from_le_bytes(entry_bytes[8..12].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(entry_bytes[12..16].try_into().unwrap()) as usize;
        if offset >= data.len() {
            return None;
        }
        let available_size = data.len() - offset;
        let actual_size = size.min(available_size);
        tables.push(TableEntry {
            type_,
            _format: format,
            size: actual_size,
            offset,
        });
    }
    Some(tables)
}

fn parse_properties<'a>(
    data: &'a [u8],
    entry: &TableEntry,
) -> Option<HashMap<&'a str, XlfdProp<'a>>> {
    let slice = &data[entry.offset..entry.offset + entry.size];
    if slice.len() < 8 {
        return None;
    }
    let format = u32::from_le_bytes(slice[0..4].try_into().unwrap());
    let big_endian = (format & PCF_BYTE_MASK) != 0;
    let nprops = read_u32(&slice[4..8], big_endian) as usize;

    let props_len = nprops.checked_mul(9)?;
    let props_end = 8usize.checked_add(props_len)?;
    if slice.len() < props_end {
        return None;
    }
    let pad = (4 - (props_len % 4)) % 4;
    let strings_hdr_pos = props_end.checked_add(pad)?;
    let strings_pos = strings_hdr_pos.checked_add(4)?;
    if slice.len() < strings_pos {
        return None;
    }
    let strings_len = read_u32(&slice[strings_hdr_pos..strings_pos], big_endian) as usize;
    let strings_end = strings_pos.checked_add(strings_len)?;
    if slice.len() < strings_end {
        return None;
    }
    let strings_data = &slice[strings_pos..strings_end];

    let mut map = HashMap::with_capacity(nprops);
    for i in 0..nprops {
        let p = 8 + i * 9;
        let name_offset = read_u32(&slice[p..p + 4], big_endian) as usize;
        let is_string = slice[p + 4] != 0;
        let value = read_i32(&slice[p + 5..p + 9], big_endian);

        if let Some(name) = read_cstring(strings_data, name_offset) {
            let val = if is_string {
                let s = usize::try_from(value)
                    .ok()
                    .and_then(|off| read_cstring(strings_data, off))
                    .unwrap_or("");
                XlfdProp::Str(s)
            } else {
                XlfdProp::Int(value)
            };
            map.insert(name, val);
        }
    }
    Some(map)
}

fn parse_metric_widths(data: &[u8], entry: &TableEntry) -> Option<Vec<i16>> {
    let slice = &data[entry.offset..entry.offset + entry.size];
    if slice.len() < 4 {
        return None;
    }
    let format = u32::from_le_bytes(slice[0..4].try_into().unwrap());
    let big_endian = (format & PCF_BYTE_MASK) != 0;

    match format & PCF_FORMAT_MASK {
        PCF_DEFAULT_FORMAT => {
            if slice.len() < 8 {
                return None;
            }
            let orig_nmetrics = read_u32(&slice[4..8], big_endian) as usize;
            if orig_nmetrics == 0 || orig_nmetrics > (slice.len() - 8) / 12 {
                return None;
            }
            let nmetrics = orig_nmetrics.min(65534);
            let mut widths = Vec::with_capacity(nmetrics);
            for chunk in slice[8..8 + nmetrics * 12].chunks_exact(12) {
                let lsb = read_u16(&chunk[0..2], big_endian) as i16;
                let rsb = read_u16(&chunk[2..4], big_endian) as i16;
                let width = read_u16(&chunk[4..6], big_endian) as i16;
                let ascent = read_u16(&chunk[6..8], big_endian) as i16;
                let descent = read_u16(&chunk[8..10], big_endian) as i16;
                if rsb < lsb || i32::from(ascent) < -i32::from(descent) {
                    widths.push(0);
                } else {
                    widths.push(width);
                }
            }
            Some(widths)
        }
        PCF_COMPRESSED_METRICS => {
            if slice.len() < 6 {
                return None;
            }
            let orig_nmetrics = read_u16(&slice[4..6], big_endian) as usize;
            if orig_nmetrics == 0 || orig_nmetrics > (slice.len() - 6) / 5 {
                return None;
            }
            let nmetrics = orig_nmetrics.min(65534);
            let mut widths = Vec::with_capacity(nmetrics);
            for chunk in slice[6..6 + nmetrics * 5].chunks_exact(5) {
                let lsb = i16::from(chunk[0]) - 0x80;
                let rsb = i16::from(chunk[1]) - 0x80;
                let width = i16::from(chunk[2]) - 0x80;
                let ascent = i16::from(chunk[3]) - 0x80;
                let descent = i16::from(chunk[4]) - 0x80;
                if rsb < lsb || ascent < -descent {
                    widths.push(0);
                } else {
                    widths.push(width);
                }
            }
            Some(widths)
        }
        _ => None,
    }
}

fn parse_encodings(
    data: &[u8],
    entry: &TableEntry,
    props: &HashMap<&str, XlfdProp>,
) -> Option<(FcCharSetWrapper, Vec<(u32, u16)>)> {
    let slice = &data[entry.offset..entry.offset + entry.size];
    if slice.len() < 14 {
        return None;
    }
    let format = u32::from_le_bytes(slice[0..4].try_into().unwrap());
    let big_endian = (format & PCF_BYTE_MASK) != 0;
    let min_char_or_byte2 = read_u16(&slice[4..6], big_endian);
    let max_char_or_byte2 = read_u16(&slice[6..8], big_endian);
    let min_byte1 = read_u16(&slice[8..10], big_endian);
    let max_byte1 = read_u16(&slice[10..12], big_endian);

    if max_char_or_byte2 < min_char_or_byte2 || max_byte1 < min_byte1 {
        return None;
    }
    let cols = (usize::from(max_char_or_byte2) - usize::from(min_char_or_byte2)).checked_add(1)?;
    let rows = (usize::from(max_byte1) - usize::from(min_byte1)).checked_add(1)?;
    let n_entries = cols.checked_mul(rows)?;
    let entries_end = n_entries.checked_mul(2)?.checked_add(14)?;
    if slice.len() < entries_end {
        return None;
    }

    let mut cs = FcCharSetWrapper::new()?;
    let mut encoded_glyphs = Vec::new();
    let mut num_added = 0;

    if let Some(encoding) = derive_xlfd_encoding(props) {
        let indices_slice = &slice[14..entries_end];
        for (i, chunk) in indices_slice.chunks_exact(2).enumerate() {
            let glyph_idx = read_u16(chunk, big_endian);
            if glyph_idx == 0xffff {
                continue;
            }
            let b1 = min_byte1 as u32 + (i / cols) as u32;
            let b2 = min_char_or_byte2 as u32 + (i % cols) as u32;
            let code = (b1 << 8) | b2;
            if encoding.is_valid_code(code) && cs.add_char(code).is_ok() {
                num_added += 1;
                encoded_glyphs.push((code, glyph_idx));
            }
        }
    }

    // Match FcFreeTypeQueryFace: skip empty-charset bitmap fonts only when
    // the PIXEL_SIZE BDF property is present.
    if num_added == 0 && props.contains_key("PIXEL_SIZE") {
        return None;
    }
    Some((cs, encoded_glyphs))
}

fn derive_spacing(
    props: &HashMap<&str, XlfdProp>,
    data: &[u8],
    metrics_entry: Option<&TableEntry>,
    accel_entry: Option<&TableEntry>,
    encoded_glyphs: &[(u32, u16)],
) -> i32 {
    if let Some(spacing) = derive_xlfd_spacing(props) {
        return spacing;
    }
    if encoded_glyphs.is_empty() {
        return FC_SPACING_MONO as i32;
    }
    if let Some(widths) = metrics_entry.and_then(|entry| parse_metric_widths(data, entry)) {
        let advances = encoded_glyphs
            .iter()
            .filter_map(|&(cp, gi)| widths.get(gi as usize).map(|&w| (cp, f32::from(w))));
        return spacing_from_advances(advances).unwrap_or(FC_SPACING_PROPORTIONAL as i32);
    }
    if let Some(entry) = accel_entry {
        let slice = &data[entry.offset..entry.offset + entry.size];
        if slice.len() >= 8 && slice[7] != 0 {
            return FC_SPACING_MONO as i32;
        }
    }
    FC_SPACING_PROPORTIONAL as i32
}

fn format_pcf_family(
    props: &HashMap<&str, XlfdProp>,
    font_file: &Path,
    long_family_names: bool,
) -> String {
    match props.get("FAMILY_NAME") {
        Some(XlfdProp::Str(s)) if !s.trim().is_empty() => {
            let raw_family = s.trim();
            if long_family_names {
                // Match FreeType's PCF_CONFIG_OPTION_LONG_FAMILY_NAMES (pcfread.c):
                // unconditionally prepend FOUNDRY if it is a string property, and
                // append " Wide" when AVERAGE_WIDTH >= POINT_SIZE.
                let mut name = match props.get("FOUNDRY") {
                    Some(XlfdProp::Str(f)) => format!("{f} {raw_family}"),
                    _ => raw_family.to_string(),
                };
                if let (Some(XlfdProp::Int(pt)), Some(XlfdProp::Int(avg_w))) =
                    (props.get("POINT_SIZE"), props.get("AVERAGE_WIDTH"))
                {
                    if avg_w >= pt {
                        name.push_str(" Wide");
                    }
                }
                name
            } else {
                raw_family.to_string()
            }
        }
        _ => file_stem_or_unknown(font_file).to_string(),
    }
}

/// Builds Fontconfig patterns for a PCF bitmap font.
pub fn build_patterns_for_pcf(data: &[u8], font_file: &Path) -> Option<Vec<*mut FcPattern>> {
    let tables = parse_toc(data)?;

    let props_entry = tables.iter().find(|t| t.type_ == PCF_PROPERTIES)?;
    let enc_entry = tables.iter().find(|t| t.type_ == PCF_BDF_ENCODINGS)?;
    let metrics_entry = tables.iter().find(|t| t.type_ == PCF_METRICS);
    let accel_entry = tables
        .iter()
        .find(|t| t.type_ == PCF_BDF_ACCELERATORS || t.type_ == PCF_ACCELERATORS);

    let props = parse_properties(data, props_entry)?;
    let (charset, encoded_glyphs) = parse_encodings(data, enc_entry, &props)?;

    let foundry = derive_xlfd_foundry(&props);
    let family = format_pcf_family(&props, font_file, cfg!(freetype_pcf_long_family_names));

    let style = derive_xlfd_style(&props);
    let slant = derive_xlfd_slant(&props, &style);
    let weight = derive_xlfd_weight(&style);
    let width = derive_xlfd_width(&props, &style);
    let pixelsize = derive_xlfd_pixelsize(&props, None);
    let spacing = derive_spacing(&props, data, metrics_entry, accel_entry, &encoded_glyphs);

    let pattern = build_bitmap_pattern(BitmapPatternInfo {
        font_file,
        index: 0,
        font_format: "PCF",
        family: family.as_bytes(),
        style: &style,
        foundry,
        slant,
        weight,
        width,
        pixelsize,
        spacing,
        charset,
    })?;
    Some(vec![pattern])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitmap::XlfdEncoding;
    use fontconfig_bindings::FC_WIDTH_NORMAL;

    #[test]
    fn test_is_pcf() {
        assert!(is_pcf(b"\x01fcp\x00\x00\x00\x00"));
        assert!(!is_pcf(b"OTTO"));
        assert!(!is_pcf(b"STARTFONT"));
    }

    #[test]
    fn test_parse_4x6_pcf() {
        let p = Path::new("../test/4x6.pcf");
        if !p.exists() {
            return;
        }
        let bytes = std::fs::read(p).unwrap();
        assert!(is_pcf(&bytes));
        let patterns = build_patterns_for_pcf(&bytes, p);
        assert!(patterns.is_some(), "Failed to parse 4x6.pcf");
        for pat in patterns.unwrap() {
            unsafe {
                fcint_bindings::FcPatternDestroy(pat as *mut fcint_bindings::FcPattern);
            }
        }
    }

    #[test]
    fn test_parse_encodings_full_u16_range() {
        let mut props = HashMap::new();
        props.insert("CHARSET_REGISTRY", XlfdProp::Str("ISO10646"));
        props.insert("CHARSET_ENCODING", XlfdProp::Str("1"));

        // Truncated buffer claiming 0x0000..=0xffff must return None without u16 overflow.
        let mut hdr = vec![0u8; 14];
        hdr[4..6].copy_from_slice(&0u16.to_le_bytes());
        hdr[6..8].copy_from_slice(&0xffffu16.to_le_bytes());
        hdr[8..10].copy_from_slice(&0u16.to_le_bytes());
        hdr[10..12].copy_from_slice(&0u16.to_le_bytes());
        let short_entry = TableEntry {
            type_: PCF_BDF_ENCODINGS,
            _format: 0,
            size: hdr.len(),
            offset: 0,
        };
        assert!(parse_encodings(&hdr, &short_entry, &props).is_none());

        // Full 65536-entry buffer with a single mapped glyph at 'A' (0x0041) must succeed.
        let mut full = vec![0xffu8; 14 + 65536 * 2];
        full[..14].copy_from_slice(&hdr);
        let a_pos = 14 + 0x41 * 2;
        full[a_pos..a_pos + 2].copy_from_slice(&1u16.to_le_bytes());
        let full_entry = TableEntry {
            type_: PCF_BDF_ENCODINGS,
            _format: 0,
            size: full.len(),
            offset: 0,
        };
        assert!(parse_encodings(&full, &full_entry, &props).is_some());
    }

    #[test]
    fn test_parse_properties_huge_lengths() {
        // nprops = u32::MAX
        let mut buf = vec![0u8; 16];
        buf[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        let entry = TableEntry {
            type_: PCF_PROPERTIES,
            _format: 0,
            size: buf.len(),
            offset: 0,
        };
        assert!(parse_properties(&buf, &entry).is_none());

        // nprops = 0, strings_len = u32::MAX
        buf[4..8].copy_from_slice(&0u32.to_le_bytes());
        buf[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_properties(&buf, &entry).is_none());
    }

    #[test]
    fn test_relative_setwidth_overflow() {
        let mut props = HashMap::new();
        props.insert("RELATIVE_SETWIDTH", XlfdProp::Int(i32::MAX));
        assert_eq!(
            derive_xlfd_width(&props, "Regular"),
            FC_WIDTH_NORMAL as f64
        );
    }

    #[test]
    fn test_format_pcf_family_long_and_short() {
        let path = Path::new("deccurs.pcf");

        // Wide suffix when AVERAGE_WIDTH >= POINT_SIZE
        let mut wide = HashMap::new();
        wide.insert("FOUNDRY", XlfdProp::Str("Efont"));
        wide.insert("FAMILY_NAME", XlfdProp::Str("Fixed"));
        wide.insert("POINT_SIZE", XlfdProp::Int(100));
        wide.insert("AVERAGE_WIDTH", XlfdProp::Int(100));
        assert_eq!(format_pcf_family(&wide, path, true), "Efont Fixed Wide");
        assert_eq!(format_pcf_family(&wide, path, false), "Fixed");

        // String AVERAGE_WIDTH is ignored rather than treated as wide
        wide.insert("AVERAGE_WIDTH", XlfdProp::Str("110"));
        assert_eq!(format_pcf_family(&wide, path, true), "Efont Fixed");

        // FOUNDRY is unconditionally prepended even if FAMILY_NAME starts with it
        let mut dup = HashMap::new();
        dup.insert("FOUNDRY", XlfdProp::Str("WenQuanYi"));
        dup.insert("FAMILY_NAME", XlfdProp::Str("WenQuanYi Bitmap Song"));
        assert_eq!(
            format_pcf_family(&dup, path, true),
            "WenQuanYi WenQuanYi Bitmap Song"
        );
        assert_eq!(
            format_pcf_family(&dup, path, false),
            "WenQuanYi Bitmap Song"
        );

        // Missing FAMILY_NAME falls back to filename stem without FOUNDRY prefix
        let mut no_fam = HashMap::new();
        no_fam.insert("FOUNDRY", XlfdProp::Str("Digital Equipment Corporation"));
        assert_eq!(format_pcf_family(&no_fam, path, true), "deccurs");
    }

    #[test]
    fn test_iso646_irv_and_empty_charset_pixel_size_rule() {
        let mut iso646 = HashMap::new();
        iso646.insert("CHARSET_REGISTRY", XlfdProp::Str("ISO646.1991"));
        iso646.insert("CHARSET_ENCODING", XlfdProp::Str("IRV"));
        assert_eq!(derive_xlfd_encoding(&iso646), Some(XlfdEncoding::Unicode));

        // Minimal 1-entry encodings table (codepoint 0x41 -> glyph 0)
        let mut enc_buf = vec![0u8; 16];
        enc_buf[4..6].copy_from_slice(&0x41u16.to_le_bytes());
        enc_buf[6..8].copy_from_slice(&0x41u16.to_le_bytes());
        let entry = TableEntry {
            type_: PCF_BDF_ENCODINGS,
            _format: 0,
            size: enc_buf.len(),
            offset: 0,
        };

        // Missing charset + PIXEL_SIZE -> rejected
        let mut with_px = HashMap::new();
        with_px.insert("PIXEL_SIZE", XlfdProp::Int(12));
        assert!(parse_encodings(&enc_buf, &entry, &with_px).is_none());

        // Missing charset + no PIXEL_SIZE -> kept with empty encoded_glyphs and MONO spacing
        let no_px = HashMap::new();
        let (_cs, glyphs) =
            parse_encodings(&enc_buf, &entry, &no_px).expect("empty charset without PIXEL_SIZE");
        assert!(glyphs.is_empty());
        assert_eq!(
            derive_spacing(&no_px, &[], None, None, &glyphs),
            FC_SPACING_MONO as i32
        );
    }

    #[test]
    fn test_derive_xlfd_weight_and_pixelsize() {
        let mut props = HashMap::new();
        props.insert("WEIGHT_NAME", XlfdProp::Str("DemiBold"));
        props.insert("SLANT", XlfdProp::Str("I"));
        let style = derive_xlfd_style(&props);
        assert_eq!(style, "Italic");
        assert_eq!(
            derive_xlfd_weight(&style),
            fontconfig_bindings::FC_WEIGHT_MEDIUM as f64
        );

        // PCF decipoint conversion (722.7 decipoints -> 72 dpi, 26.6 fixed-point)
        let mut pcf_sz = HashMap::new();
        pcf_sz.insert("POINT_SIZE", XlfdProp::Int(310));
        pcf_sz.insert("RESOLUTION_Y", XlfdProp::Int(78));
        assert_eq!(derive_xlfd_pixelsize(&pcf_sz, None), 2142.0 / 64.0);

        // BDF SIZE line fallback (point size << 6)
        assert_eq!(
            derive_xlfd_pixelsize(&HashMap::new(), Some((31, 78))),
            2149.0 / 64.0
        );
    }

    #[test]
    fn test_parse_metric_widths_and_spacing_fallback() {
        // Compressed metrics: 2 glyphs with widths 5 and 10 (2:1 biwidth -> DUAL)
        let mut comp = Vec::new();
        comp.extend_from_slice(&PCF_COMPRESSED_METRICS.to_le_bytes());
        comp.extend_from_slice(&2u16.to_le_bytes());
        comp.extend_from_slice(&[0x80, 0x85, 0x85, 0x88, 0x82]); // width = 5
        comp.extend_from_slice(&[0x80, 0x8a, 0x8a, 0x88, 0x82]); // width = 10
        let entry = TableEntry {
            type_: PCF_METRICS,
            _format: PCF_COMPRESSED_METRICS,
            size: comp.len(),
            offset: 0,
        };
        assert_eq!(parse_metric_widths(&comp, &entry), Some(vec![5, 10]));
        assert_eq!(
            derive_spacing(
                &HashMap::new(),
                &comp,
                Some(&entry),
                None,
                &[(0x41, 0), (0x4e00, 1)]
            ),
            fontconfig_bindings::FC_SPACING_DUAL as i32
        );

        // Uncompressed metrics: glyph 0 valid (width 7), glyph 1 invalid (rsb < lsb -> 0)
        let mut uncomp = Vec::new();
        uncomp.extend_from_slice(&PCF_DEFAULT_FORMAT.to_le_bytes());
        uncomp.extend_from_slice(&2u32.to_le_bytes());
        for v in [0i16, 6, 7, 10, 2, 0] {
            uncomp.extend_from_slice(&v.to_le_bytes());
        }
        for v in [5i16, 2, 9, 10, 2, 0] {
            uncomp.extend_from_slice(&v.to_le_bytes());
        }
        let uentry = TableEntry {
            type_: PCF_METRICS,
            _format: PCF_DEFAULT_FORMAT,
            size: uncomp.len(),
            offset: 0,
        };
        assert_eq!(parse_metric_widths(&uncomp, &uentry), Some(vec![7, 0]));

        // Truncated metrics table returns None
        let bad = TableEntry {
            type_: PCF_METRICS,
            _format: PCF_COMPRESSED_METRICS,
            size: comp.len() - 1,
            offset: 0,
        };
        assert!(parse_metric_widths(&comp, &bad).is_none());
    }
}
