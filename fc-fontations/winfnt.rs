/*
 * fontconfig/fc-fontations/winfnt.rs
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

//! Parser for Windows FNT and FON bitmap fonts.

use std::collections::HashSet;
use std::path::Path;

use fontconfig_bindings::{
    FC_SLANT_ITALIC, FC_SLANT_ROMAN, FC_SPACING_MONO, FC_WEIGHT_BOLD, FC_WEIGHT_MEDIUM,
    FC_WIDTH_NORMAL,
};

use crate::bitmap::{build_bitmap_pattern, file_stem_or_unknown, BitmapPatternInfo};
use crate::pattern_bindings::fc_wrapper::{FcCharSetWrapper, FcPatternWrapper};

const RT_FONT: u16 = 0x8008;

fn read_u16_le(data: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    data.get(offset..end)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn read_u32_le(data: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    data.get(offset..end)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

#[derive(Debug)]
#[allow(dead_code)]
struct WinFntHeader<'a> {
    version: u16,
    file_size: u32,
    nominal_point_size: u16,
    vertical_resolution: u16,
    italic: bool,
    weight: u16,
    pixel_height: u16,
    face_name: &'a [u8],
}

impl<'a> WinFntHeader<'a> {
    fn parse(data: &'a [u8]) -> Option<Self> {
        if data.len() < 118 {
            return None;
        }

        let version = read_u16_le(data, 0)?;
        if version != 0x200 && version != 0x300 {
            return None;
        }

        let file_size = read_u32_le(data, 2)?;
        let min_size = if version == 0x300 { 148 } else { 118 };
        if (file_size as usize) < min_size {
            return None;
        }

        let file_type = read_u16_le(data, 66)?;
        if file_type & 1 != 0 {
            // Vector FNT fonts are not supported
            return None;
        }

        let nominal_point_size = read_u16_le(data, 68)?;
        let vertical_resolution = read_u16_le(data, 70)?;
        let italic = data[80] != 0;
        let weight = read_u16_le(data, 83)?;
        let pixel_height = read_u16_le(data, 88)?;
        if pixel_height == 0 {
            return None;
        }

        let face_name_offset = read_u32_le(data, 105)? as usize;
        if face_name_offset >= data.len() {
            return None;
        }

        // Preserve raw face name bytes (e.g., Windows-1252 / Latin-1) as FreeType does.
        let name_bytes = &data[face_name_offset..];
        let null_pos = name_bytes
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(name_bytes.len());
        let face_name = name_bytes[..null_pos].trim_ascii();

        Some(WinFntHeader {
            version,
            file_size,
            nominal_point_size,
            vertical_resolution,
            italic,
            weight,
            pixel_height,
            face_name,
        })
    }
}

/// Extract FNT resources from a 16-bit NE (New Executable) file.
fn extract_ne_fnts<'a>(data: &'a [u8], ne_offset: usize) -> Vec<&'a [u8]> {
    let mut fnts = Vec::new();
    let rsrc_tab_rel = match ne_offset
        .checked_add(0x24)
        .and_then(|off| read_u16_le(data, off))
    {
        Some(off) => off as usize,
        None => return fnts,
    };
    let Some(rsrc_offset) = ne_offset.checked_add(rsrc_tab_rel) else {
        return fnts;
    };
    let align_shift = match read_u16_le(data, rsrc_offset) {
        Some(s) if s <= 16 => u32::from(s),
        _ => return fnts,
    };

    let Some(mut pos) = rsrc_offset.checked_add(2) else {
        return fnts;
    };
    while pos.checked_add(8).is_some_and(|end| end <= data.len()) {
        let type_id = match read_u16_le(data, pos) {
            Some(0) | None => break,
            Some(t) => t,
        };
        let count = match read_u16_le(data, pos + 2) {
            Some(c) => c as usize,
            None => break,
        };
        pos += 8;

        let Some(next_pos) = count.checked_mul(12).and_then(|len| pos.checked_add(len)) else {
            break;
        };
        if next_pos > data.len() {
            break;
        }

        if type_id == RT_FONT {
            for i in 0..count {
                let entry_pos = pos + i * 12;
                let rn_offset = match read_u16_le(data, entry_pos)
                    .and_then(|off| (off as usize).checked_shl(align_shift))
                {
                    Some(off) => off,
                    None => continue,
                };
                let rn_length = match read_u16_le(data, entry_pos + 2)
                    .and_then(|len| (len as usize).checked_shl(align_shift))
                {
                    Some(len) => len,
                    None => continue,
                };

                if rn_offset < data.len() {
                    let end = rn_offset.saturating_add(rn_length).min(data.len());
                    fnts.push(&data[rn_offset..end]);
                }
            }
        }
        pos = next_pos;
    }

    fnts
}

/// Validates and reads a PE `IMAGE_RESOURCE_DIRECTORY` header, returning
/// `(entries_start_offset, entry_count)` when all entries fit within `data`.
fn read_pe_resource_dir(data: &[u8], dir_offset: usize) -> Option<(usize, usize)> {
    let entries_start = dir_offset.checked_add(16)?;
    if entries_start > data.len() {
        return None;
    }
    let num_named = read_u16_le(data, dir_offset + 12)? as usize;
    let num_id = read_u16_le(data, dir_offset + 14)? as usize;
    let total = num_named.checked_add(num_id)?;
    if total > (data.len() - entries_start) / 8 {
        return None;
    }
    Some((entries_start, total))
}

/// Extract FNT resources from a 32-bit PE (Portable Executable) file.
fn extract_pe_fnts<'a>(data: &'a [u8], pe_offset: usize) -> Vec<&'a [u8]> {
    let mut fnts = Vec::new();
    let num_sections = match pe_offset
        .checked_add(6)
        .and_then(|off| read_u16_le(data, off))
    {
        Some(n) => n as usize,
        None => return fnts,
    };
    let opt_hdr_size = match pe_offset
        .checked_add(20)
        .and_then(|off| read_u16_le(data, off))
    {
        Some(s) => s as usize,
        None => return fnts,
    };

    if opt_hdr_size < 2 {
        return fnts;
    }
    let Some(opt_hdr_offset) = pe_offset.checked_add(24) else {
        return fnts;
    };
    let opt_magic = match read_u16_le(data, opt_hdr_offset) {
        Some(m) => m,
        None => return fnts,
    };

    let rsrc_dir_rel = if opt_magic == 0x10b {
        96 + 16 // PE32: data directory entry 2 (Resource Table)
    } else if opt_magic == 0x20b {
        112 + 16 // PE32+
    } else {
        return fnts;
    };
    if opt_hdr_size < rsrc_dir_rel + 8 {
        return fnts;
    }
    let Some(rsrc_dir_entry_offset) = opt_hdr_offset.checked_add(rsrc_dir_rel) else {
        return fnts;
    };

    let rsrc_va = match read_u32_le(data, rsrc_dir_entry_offset) {
        Some(va) if va != 0 => va as usize,
        _ => return fnts,
    };

    let Some(section_headers_offset) = opt_hdr_offset.checked_add(opt_hdr_size) else {
        return fnts;
    };
    let mut rsrc_section: Option<(usize, usize, usize)> = None; // (va, raw_data_ptr, raw_data_size)

    for i in 0..num_sections {
        let Some(sec_offset) = i
            .checked_mul(40)
            .and_then(|off| section_headers_offset.checked_add(off))
        else {
            break;
        };
        if !sec_offset
            .checked_add(40)
            .is_some_and(|end| end <= data.len())
        {
            break;
        }
        let (Some(va), Some(raw_size), Some(raw_ptr)) = (
            read_u32_le(data, sec_offset + 12).map(|v| v as usize),
            read_u32_le(data, sec_offset + 16).map(|s| s as usize),
            read_u32_le(data, sec_offset + 20).map(|p| p as usize),
        ) else {
            break;
        };

        if rsrc_va >= va && rsrc_va - va < raw_size {
            rsrc_section = Some((va, raw_ptr, raw_size));
            break;
        }
    }

    let (sec_va, sec_raw_ptr, sec_raw_size) = match rsrc_section {
        Some(sec) => sec,
        None => return fnts,
    };

    let Some(rsrc_root_offset) = sec_raw_ptr.checked_add(rsrc_va - sec_va) else {
        return fnts;
    };

    // Parse resource tree:
    // Root level: Resource Types
    let Some((root_entries, total_types)) = read_pe_resource_dir(data, rsrc_root_offset) else {
        return fnts;
    };

    // Track visited subdirectories and bound total entries inspected to prevent
    // cycles or overlapping directory tables from causing O(N^3) traversal.
    let mut visited_dirs = HashSet::new();
    visited_dirs.insert(rsrc_root_offset);
    let mut remaining_entries = (data.len() - rsrc_root_offset) / 8;

    'outer: for i in 0..total_types {
        if remaining_entries == 0 {
            break;
        }
        remaining_entries -= 1;
        let entry_offset = root_entries + i * 8;
        let type_id = read_u32_le(data, entry_offset).unwrap_or(0);
        let type_dir_offset = read_u32_le(data, entry_offset + 4).unwrap_or(0);

        if (type_id == 8 || type_id == RT_FONT as u32) && (type_dir_offset & 0x8000_0000 != 0) {
            let Some(name_dir_offset) =
                rsrc_root_offset.checked_add((type_dir_offset & 0x7FFF_FFFF) as usize)
            else {
                continue;
            };
            if !visited_dirs.insert(name_dir_offset) {
                continue;
            }
            let Some((name_entries, total_names)) = read_pe_resource_dir(data, name_dir_offset)
            else {
                continue;
            };

            for j in 0..total_names {
                if remaining_entries == 0 {
                    break 'outer;
                }
                remaining_entries -= 1;
                let name_entry_offset = name_entries + j * 8;
                let lang_dir_offset = read_u32_le(data, name_entry_offset + 4).unwrap_or(0);

                if lang_dir_offset & 0x8000_0000 != 0 {
                    let Some(lang_offset) =
                        rsrc_root_offset.checked_add((lang_dir_offset & 0x7FFF_FFFF) as usize)
                    else {
                        continue;
                    };
                    if !visited_dirs.insert(lang_offset) {
                        continue;
                    }
                    let Some((lang_entries, total_langs)) = read_pe_resource_dir(data, lang_offset)
                    else {
                        continue;
                    };

                    for k in 0..total_langs {
                        if remaining_entries == 0 {
                            break 'outer;
                        }
                        remaining_entries -= 1;
                        let lang_entry_offset = lang_entries + k * 8;
                        let data_leaf_offset =
                            read_u32_le(data, lang_entry_offset + 4).unwrap_or(0);
                        if data_leaf_offset & 0x8000_0000 == 0 {
                            let Some(data_entry) =
                                rsrc_root_offset.checked_add(data_leaf_offset as usize)
                            else {
                                continue;
                            };
                            let (Some(data_rva), Some(data_size)) = (
                                read_u32_le(data, data_entry).map(|v| v as usize),
                                data_entry
                                    .checked_add(4)
                                    .and_then(|off| read_u32_le(data, off))
                                    .map(|v| v as usize),
                            ) else {
                                continue;
                            };

                            if data_rva >= sec_va && data_rva - sec_va < sec_raw_size {
                                if let Some(file_offset) =
                                    sec_raw_ptr.checked_add(data_rva - sec_va)
                                {
                                    if file_offset < data.len() {
                                        let end =
                                            file_offset.saturating_add(data_size).min(data.len());
                                        fnts.push(&data[file_offset..end]);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fnts
}

/// Extract all FNT slices from `data` (either standalone FNT or NE/PE FON).
fn extract_fnts<'a>(data: &'a [u8]) -> Vec<&'a [u8]> {
    if data.len() < 118 {
        return Vec::new();
    }

    // Standalone FNT
    let version = u16::from_le_bytes([data[0], data[1]]);
    if (version == 0x200 || version == 0x300) && (data[66] & 1 == 0) {
        return vec![data];
    }

    // MZ Executable (NE or PE)
    if data.starts_with(b"MZ") && data.len() >= 0x40 {
        if let Some(e_lfanew) = read_u32_le(data, 0x3c).map(|v| v as usize) {
            if let Some(end2) = e_lfanew.checked_add(2) {
                if data.get(e_lfanew..end2) == Some(b"NE") {
                    return extract_ne_fnts(data, e_lfanew);
                }
            }
            if let Some(end4) = e_lfanew.checked_add(4) {
                if data.get(e_lfanew..end4) == Some(b"PE\0\0") {
                    return extract_pe_fnts(data, e_lfanew);
                }
            }
        }
    }

    Vec::new()
}

/// Checks if `data` is a Windows FNT or FON bitmap font.
pub fn is_winfnt(data: &[u8]) -> bool {
    !extract_fnts(data).is_empty()
}

fn build_pattern_for_face(
    fnt_data: &[u8],
    index: usize,
    font_file: &Path,
) -> Option<FcPatternWrapper> {
    let header = WinFntHeader::parse(fnt_data)?;
    let index = i32::try_from(index).ok()?;

    let is_bold = header.weight >= 800;
    let is_italic = header.italic;

    let style = match (is_bold, is_italic) {
        (true, true) => "Bold Italic",
        (true, false) => "Bold",
        (false, true) => "Italic",
        (false, false) => "Regular",
    };

    let weight = crate::style_consts::contains_weight(style).unwrap_or(if is_bold {
        FC_WEIGHT_BOLD as f64
    } else {
        FC_WEIGHT_MEDIUM as f64
    });

    let slant = if is_italic {
        FC_SLANT_ITALIC as i32
    } else {
        FC_SLANT_ROMAN as i32
    };

    let width = FC_WIDTH_NORMAL as f64;

    // Compute pixel size exactly matching FreeType's logic
    let nominal_pt = header.nominal_point_size as i64;
    let y_res = if header.vertical_resolution != 0 {
        header.vertical_resolution as i64
    } else {
        72
    };
    let size = nominal_pt << 6;
    let mut y_ppem = (size * y_res + 36) / 72;
    y_ppem = (y_ppem + 32) & !63;
    let max_y_ppem = (header.pixel_height as i64) << 6;
    if y_ppem > max_y_ppem {
        y_ppem = max_y_ppem;
    }
    let pixelsize = (y_ppem as f64) / 64.0;

    let family = if !header.face_name.is_empty() {
        header.face_name
    } else {
        file_stem_or_unknown(font_file).as_bytes()
    };

    let charset = FcCharSetWrapper::new()?;

    // FreeType defaults to FC_SPACING_MONO when charmap selection fails for winfnt.
    build_bitmap_pattern(BitmapPatternInfo {
        font_file,
        index,
        font_format: "Windows FNT",
        family,
        style,
        foundry: "unknown",
        slant,
        weight,
        width,
        pixelsize,
        spacing: FC_SPACING_MONO as i32,
        charset,
    })
}

/// Builds Fontconfig patterns for all faces (or a single face when `face_index` is given)
/// in a Windows FNT/FON font file, returning the total face count alongside the patterns.
pub fn build_patterns_for_winfnt(
    data: &[u8],
    font_file: &Path,
    face_index: Option<usize>,
) -> Option<(usize, Vec<FcPatternWrapper>)> {
    let fnt_slices = extract_fnts(data);
    let num_faces = fnt_slices.len();
    if num_faces == 0 {
        return None;
    }

    if let Some(index) = face_index {
        let slice = fnt_slices.get(index)?;
        let pattern = build_pattern_for_face(slice, index, font_file)?;
        return Some((num_faces, vec![pattern]));
    }

    let mut patterns = Vec::new();
    for (index, slice) in fnt_slices.into_iter().enumerate() {
        if let Some(pattern) = build_pattern_for_face(slice, index, font_file) {
            patterns.push(pattern);
        }
    }

    if patterns.is_empty() {
        None
    } else {
        Some((num_faces, patterns))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitmap::sanitize_ps_name_bytes;

    fn make_synthetic_fnt(face_name: &[u8]) -> Vec<u8> {
        let mut data = vec![0u8; 200];
        // version 0x300
        data[0] = 0x00;
        data[1] = 0x03;
        // file_size = 200
        data[2] = 200;
        // file_type = 0 (raster)
        data[66] = 0;
        // nominal_point_size = 10
        data[68] = 10;
        // vertical_resolution = 96
        data[70] = 96;
        // italic = 0
        data[80] = 0;
        // weight = 400
        data[83] = 0x90;
        data[84] = 0x01;
        // pixel_height = 13
        data[88] = 13;
        // face_name_offset = 150
        data[105] = 150;
        data[150..150 + face_name.len()].copy_from_slice(face_name);
        data
    }

    #[test]
    fn test_is_winfnt() {
        assert!(!is_winfnt(b"OTTO"));
        assert!(!is_winfnt(b"STARTFONT 2.1"));
        assert!(!is_winfnt(b"\x01fcp"));
    }

    #[test]
    fn test_sanitize_ps_name() {
        assert_eq!(sanitize_ps_name_bytes(b"Fixedsys"), b"Fixedsys");
        assert_eq!(sanitize_ps_name_bytes(b"MS Sans Serif"), b"MS-Sans-Serif");
    }

    #[test]
    fn test_parse_synthetic_fnt() {
        let data = make_synthetic_fnt(b"Courier\0");
        assert!(is_winfnt(&data));
        let header = WinFntHeader::parse(&data).expect("header parse failed");
        assert_eq!(header.face_name, b"Courier");
        assert_eq!(header.nominal_point_size, 10);
        assert_eq!(header.pixel_height, 13);
        assert!(!header.italic);
    }

    #[test]
    fn test_parse_non_utf8_face_name() {
        let data = make_synthetic_fnt(b"Caf\xe9\0");
        let header = WinFntHeader::parse(&data).expect("non-UTF-8 face name should parse");
        assert_eq!(header.face_name, b"Caf\xe9");
        let (num_faces, patterns) = build_patterns_for_winfnt(&data, Path::new("cafe.fnt"), None)
            .expect("pattern should build for non-UTF-8 face name");
        assert_eq!(num_faces, 1);
        assert_eq!(patterns.len(), 1);
        assert!(build_patterns_for_winfnt(&data, Path::new("cafe.fnt"), Some(1)).is_none());
    }

    #[test]
    fn test_offset_overflow_and_cyclic_pe_resources() {
        assert_eq!(read_u16_le(&[0, 1, 2, 3], usize::MAX), None);
        assert_eq!(read_u32_le(&[0, 1, 2, 3], usize::MAX), None);

        // MZ header with e_lfanew = u32::MAX
        let mut mz = vec![0u8; 128];
        mz[0..2].copy_from_slice(b"MZ");
        mz[0x3c..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(extract_fnts(&mz).is_empty());

        // Minimal PE32 with resource section pointing to a cyclic / oversized directory
        let mut pe = vec![0u8; 512];
        pe[0..2].copy_from_slice(b"MZ");
        let pe_off = 0x40usize;
        pe[0x3c..0x40].copy_from_slice(&(pe_off as u32).to_le_bytes());
        pe[pe_off..pe_off + 4].copy_from_slice(b"PE\0\0");
        pe[pe_off + 6..pe_off + 8].copy_from_slice(&1u16.to_le_bytes()); // 1 section
        let opt_size = 128u16;
        pe[pe_off + 20..pe_off + 22].copy_from_slice(&opt_size.to_le_bytes());
        let opt_off = pe_off + 24;
        pe[opt_off..opt_off + 2].copy_from_slice(&0x10bu16.to_le_bytes()); // PE32
        pe[opt_off + 112..opt_off + 116].copy_from_slice(&0x1000u32.to_le_bytes()); // rsrc VA
        let sec_off = opt_off + opt_size as usize;
        pe[sec_off + 12..sec_off + 16].copy_from_slice(&0x1000u32.to_le_bytes()); // sec VA
        pe[sec_off + 16..sec_off + 20].copy_from_slice(&128u32.to_le_bytes()); // raw size
        let rsrc_off = 320usize;
        pe[sec_off + 20..sec_off + 24].copy_from_slice(&(rsrc_off as u32).to_le_bytes());

        // Case 1: self-referential cycle (type_id = 8, subdir offset = 0)
        pe[rsrc_off + 14..rsrc_off + 16].copy_from_slice(&1u16.to_le_bytes());
        pe[rsrc_off + 16..rsrc_off + 20].copy_from_slice(&8u32.to_le_bytes());
        pe[rsrc_off + 20..rsrc_off + 24].copy_from_slice(&0x8000_0000u32.to_le_bytes());
        assert!(extract_fnts(&pe).is_empty());

        // Case 2: huge num_named/num_id = 0xffff
        pe[rsrc_off + 12..rsrc_off + 14].copy_from_slice(&0xffffu16.to_le_bytes());
        pe[rsrc_off + 14..rsrc_off + 16].copy_from_slice(&0xffffu16.to_le_bytes());
        assert!(extract_fnts(&pe).is_empty());

        // Case 3: opt_hdr_size too small to hold resource data directory entry
        pe[pe_off + 20..pe_off + 22].copy_from_slice(&112u16.to_le_bytes());
        assert!(extract_fnts(&pe).is_empty());
    }

    #[test]
    fn test_extract_valid_pe32_fnt() {
        let fnt = make_synthetic_fnt(b"PeTest\0");
        let rsrc_off = 320usize;
        // Layout inside .rsrc (relative to rsrc_off):
        //   0..24:  root dir (16B) + 1 entry (8B) -> name dir at +24
        //   24..48: name dir (16B) + 1 entry (8B) -> lang dir at +48
        //   48..72: lang dir (16B) + 1 entry (8B) -> data entry at +72
        //   72..88: IMAGE_RESOURCE_DATA_ENTRY (rva = 0x1000 + 88, size = fnt.len())
        //   88..:   FNT bytes
        let rsrc_size = 88 + fnt.len();
        let mut pe = vec![0u8; rsrc_off + rsrc_size];
        pe[0..2].copy_from_slice(b"MZ");
        let pe_off = 0x40usize;
        pe[0x3c..0x40].copy_from_slice(&(pe_off as u32).to_le_bytes());
        pe[pe_off..pe_off + 4].copy_from_slice(b"PE\0\0");
        pe[pe_off + 6..pe_off + 8].copy_from_slice(&1u16.to_le_bytes());
        let opt_size = 128u16;
        pe[pe_off + 20..pe_off + 22].copy_from_slice(&opt_size.to_le_bytes());
        let opt_off = pe_off + 24;
        pe[opt_off..opt_off + 2].copy_from_slice(&0x10bu16.to_le_bytes());
        pe[opt_off + 112..opt_off + 116].copy_from_slice(&0x1000u32.to_le_bytes());
        let sec_off = opt_off + opt_size as usize;
        pe[sec_off + 12..sec_off + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        pe[sec_off + 16..sec_off + 20].copy_from_slice(&(rsrc_size as u32).to_le_bytes());
        pe[sec_off + 20..sec_off + 24].copy_from_slice(&(rsrc_off as u32).to_le_bytes());

        // Root dir -> RT_FONT (8) -> +24
        pe[rsrc_off + 14..rsrc_off + 16].copy_from_slice(&1u16.to_le_bytes());
        pe[rsrc_off + 16..rsrc_off + 20].copy_from_slice(&8u32.to_le_bytes());
        pe[rsrc_off + 20..rsrc_off + 24].copy_from_slice(&(0x8000_0000u32 | 24).to_le_bytes());
        // Name dir -> id 1 -> +48
        pe[rsrc_off + 24 + 14..rsrc_off + 24 + 16].copy_from_slice(&1u16.to_le_bytes());
        pe[rsrc_off + 24 + 16..rsrc_off + 24 + 20].copy_from_slice(&1u32.to_le_bytes());
        pe[rsrc_off + 24 + 20..rsrc_off + 24 + 24].copy_from_slice(&(0x8000_0000u32 | 48).to_le_bytes());
        // Lang dir -> id 0x0409 -> leaf +72
        pe[rsrc_off + 48 + 14..rsrc_off + 48 + 16].copy_from_slice(&1u16.to_le_bytes());
        pe[rsrc_off + 48 + 16..rsrc_off + 48 + 20].copy_from_slice(&0x0409u32.to_le_bytes());
        pe[rsrc_off + 48 + 20..rsrc_off + 48 + 24].copy_from_slice(&72u32.to_le_bytes());
        // Data entry -> RVA 0x1000 + 88, size fnt.len()
        pe[rsrc_off + 72..rsrc_off + 76].copy_from_slice(&(0x1000u32 + 88).to_le_bytes());
        pe[rsrc_off + 76..rsrc_off + 80].copy_from_slice(&(fnt.len() as u32).to_le_bytes());
        pe[rsrc_off + 88..rsrc_off + 88 + fnt.len()].copy_from_slice(&fnt);

        let extracted = extract_fnts(&pe);
        assert_eq!(extracted.len(), 1);
        let hdr = WinFntHeader::parse(extracted[0]).expect("extracted PE FNT should parse");
        assert_eq!(hdr.face_name, b"PeTest");
    }

    #[test]
    fn test_extract_valid_ne_fnt() {
        let fnt = make_synthetic_fnt(b"NeTest\0");
        let fnt_off = 0x100usize; // 16 << 4
        let aligned_len = 208usize; // 13 << 4 >= fnt.len() (200)
        let mut ne = vec![0u8; fnt_off + aligned_len];
        ne[0..2].copy_from_slice(b"MZ");
        let ne_off = 0x40usize;
        ne[0x3c..0x40].copy_from_slice(&(ne_off as u32).to_le_bytes());
        ne[ne_off..ne_off + 2].copy_from_slice(b"NE");
        // Resource table at ne_off + 0x40 = 0x80
        ne[ne_off + 0x24..ne_off + 0x26].copy_from_slice(&0x40u16.to_le_bytes());
        let rsrc_off = ne_off + 0x40;
        ne[rsrc_off..rsrc_off + 2].copy_from_slice(&4u16.to_le_bytes()); // align_shift = 4
        ne[rsrc_off + 2..rsrc_off + 4].copy_from_slice(&RT_FONT.to_le_bytes());
        ne[rsrc_off + 4..rsrc_off + 6].copy_from_slice(&1u16.to_le_bytes()); // count = 1
        let entry = rsrc_off + 10;
        ne[entry..entry + 2].copy_from_slice(&16u16.to_le_bytes()); // rn_offset
        ne[entry + 2..entry + 4].copy_from_slice(&13u16.to_le_bytes()); // rn_length
        ne[fnt_off..fnt_off + fnt.len()].copy_from_slice(&fnt);

        let extracted = extract_fnts(&ne);
        assert_eq!(extracted.len(), 1);
        let hdr = WinFntHeader::parse(extracted[0]).expect("extracted NE FNT should parse");
        assert_eq!(hdr.face_name, b"NeTest");
    }
}
