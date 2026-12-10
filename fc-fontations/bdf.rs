/*
 * fontconfig/fc-fontations/bdf.rs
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

//! Parser for Adobe Glyph Bitmap Distribution Format (BDF) fonts.

use std::collections::HashMap;
use std::path::Path;

use fontconfig_bindings::{FcPattern, FC_SPACING_PROPORTIONAL};

use crate::attributes::spacing_from_advances;
use crate::bitmap::{
    build_bitmap_pattern, derive_xlfd_encoding, derive_xlfd_foundry, derive_xlfd_pixelsize,
    derive_xlfd_slant, derive_xlfd_spacing, derive_xlfd_style, derive_xlfd_weight,
    derive_xlfd_width, file_stem_or_unknown, BitmapPatternInfo, XlfdProp,
};
use crate::pattern_bindings::fc_wrapper::FcCharSetWrapper;

/// Checks if bytes begin with a BDF header (`STARTFONT`).
pub fn is_bdf(data: &[u8]) -> bool {
    data.starts_with(b"STARTFONT ") || data.starts_with(b"STARTFONT\t")
}

fn parse_quoted_or_raw(s: &str) -> &str {
    let trimmed = s.trim();
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

/// Builds a Fontconfig pattern for a BDF font.
pub fn build_pattern_for_bdf(data: &[u8], font_file: &Path) -> Option<*mut FcPattern> {
    if !is_bdf(data) {
        return None;
    }

    // Use lossy decoding so valid legacy BDF files containing non-UTF-8
    // (e.g., ISO-8859-1) bytes in comments or copyright properties are not rejected.
    let text = String::from_utf8_lossy(data);

    let mut props: HashMap<&str, XlfdProp> = HashMap::new();
    let mut in_properties = false;
    let mut size_header: Option<(i64, i64)> = None;

    let mut glyphs: Vec<(u32, f32)> = Vec::new();
    let mut current_encoding: Option<u32> = None;
    let mut current_dwidth: f32 = 0.0;

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        if in_properties {
            if line == "ENDPROPERTIES" {
                in_properties = false;
                continue;
            }
            if let Some((key, rest)) = line.split_once(char::is_whitespace) {
                let val_str = rest.trim();
                let prop_val = if val_str.starts_with('"') {
                    XlfdProp::Str(parse_quoted_or_raw(val_str))
                } else if let Ok(n) = val_str.parse::<i32>() {
                    XlfdProp::Int(n)
                } else {
                    XlfdProp::Str(val_str)
                };
                props.insert(key, prop_val);
            }
            continue;
        }

        let (keyword, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        match keyword {
            "STARTPROPERTIES" => {
                in_properties = true;
            }
            "SIZE" => {
                let mut parts = rest.split_whitespace();
                if let (Some(pt_str), Some(_xres_str), Some(yres_str)) =
                    (parts.next(), parts.next(), parts.next())
                {
                    if let (Ok(pt), Ok(yres)) = (pt_str.parse::<i64>(), yres_str.parse::<i64>()) {
                        size_header = Some((pt, yres));
                    }
                }
            }
            "STARTCHAR" => {
                if let Some(code) = current_encoding.take() {
                    glyphs.push((code, current_dwidth));
                }
                current_dwidth = 0.0;
            }
            "ENCODING" => {
                let mut parts = rest.split_whitespace();
                let code_int = match (parts.next(), parts.next()) {
                    (Some("-1"), Some(second)) => second.parse::<i64>().ok(),
                    (Some(first), _) => first.parse::<i64>().ok(),
                    _ => None,
                };
                if let Some(c) = code_int {
                    if (0..=0x10ffff).contains(&c) {
                        current_encoding = Some(c as u32);
                    }
                }
            }
            "DWIDTH" => {
                if let Some(wx) = rest.split_whitespace().next().and_then(|s| s.parse::<f32>().ok())
                {
                    current_dwidth = wx;
                }
            }
            "ENDCHAR" => {
                if let Some(code) = current_encoding.take() {
                    glyphs.push((code, current_dwidth));
                }
                current_dwidth = 0.0;
            }
            _ => {}
        }
    }
    if let Some(code) = current_encoding.take() {
        glyphs.push((code, current_dwidth));
    }

    let mut charset = FcCharSetWrapper::new()?;
    let mut encoded_advances: Vec<(u32, f32)> = Vec::new();
    let mut num_added = 0;

    if let Some(encoding) = derive_xlfd_encoding(&props) {
        for (code, dwidth) in glyphs {
            if encoding.is_valid_code(code) && charset.add_char(code).is_ok() {
                num_added += 1;
                encoded_advances.push((code, dwidth));
            }
        }
    }

    // Match FcFreeTypeQueryFace: skip empty-charset bitmap fonts only when
    // the PIXEL_SIZE BDF property is present.
    if num_added == 0 && props.contains_key("PIXEL_SIZE") {
        return None;
    }

    // Match FreeType's BDF_Face_Init + FcFreeTypeQueryFace: use FAMILY_NAME
    // directly (without prepending FOUNDRY), falling back to the filename stem.
    let family = match props.get("FAMILY_NAME") {
        Some(XlfdProp::Str(s)) if !s.trim().is_empty() => s.trim().to_string(),
        _ => file_stem_or_unknown(font_file).to_string(),
    };

    let foundry = derive_xlfd_foundry(&props);

    let style = derive_xlfd_style(&props);
    let slant = derive_xlfd_slant(&props, &style);
    let weight = derive_xlfd_weight(&style);
    let width = derive_xlfd_width(&props, &style);
    let pixelsize = derive_xlfd_pixelsize(&props, size_header);
    let spacing = match derive_xlfd_spacing(&props) {
        Some(s) => s,
        None => {
            encoded_advances.sort_unstable_by_key(|&(cp, _)| cp);
            spacing_from_advances(encoded_advances.into_iter())
                .unwrap_or(FC_SPACING_PROPORTIONAL as i32)
        }
    };

    build_bitmap_pattern(BitmapPatternInfo {
        font_file,
        index: 0,
        font_format: "BDF",
        family: family.as_bytes(),
        style: &style,
        foundry,
        slant,
        weight,
        width,
        pixelsize,
        spacing,
        charset,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_bdf() {
        assert!(is_bdf(b"STARTFONT 2.1\n"));
        assert!(is_bdf(b"STARTFONT\t2.2\n"));
        assert!(!is_bdf(b"\x01fcp"));
        assert!(!is_bdf(b"OTTO"));
    }

    #[test]
    fn test_parse_bdf_latin1_comment_and_tab_properties() {
        let data = b"STARTFONT 2.1\n\
            COMMENT Copyright \xa9 1990 Example\n\
            FONT -Misc-Test-Medium-R-Normal--10-100-75-75-C-60-ISO10646-1\n\
            SIZE\t10 75 75\n\
            STARTPROPERTIES 6\n\
            FAMILY_NAME\t\"TestBdf\"\n\
            PIXEL_SIZE\t10\n\
            CHARSET_REGISTRY\t\"ISO10646\"\n\
            CHARSET_ENCODING\t\"1\"\n\
            COPYRIGHT\t\"Copyright \xa9 1990\"\n\
            RELATIVE_SETWIDTH\t2147483647\n\
            ENDPROPERTIES\n\
            CHARS 1\n\
            STARTCHAR\tA\n\
            ENCODING\t65\n\
            DWIDTH\t6 0\n\
            ENDCHAR\n\
            ENDFONT\n";
        let pat = build_pattern_for_bdf(data, Path::new("test.bdf"))
            .expect("BDF with Latin-1 bytes and tab-separated properties should parse");
        unsafe {
            fcint_bindings::FcPatternDestroy(pat as *mut fcint_bindings::FcPattern);
        }
    }

    #[test]
    fn test_bdf_spacing_from_dwidth_and_charset_rules() {
        // Biwidth BDF without SPACING property -> FC_SPACING_DUAL (90)
        let dual_bdf = b"STARTFONT 2.1\n\
            FONT -Efont-Biwidth-Medium-R-Normal--10-100-75-75-P-50-ISO10646-1\n\
            SIZE 10 75 75\n\
            STARTPROPERTIES 4\n\
            FAMILY_NAME \"Biwidth\"\n\
            PIXEL_SIZE 10\n\
            CHARSET_REGISTRY \"ISO10646\"\n\
            CHARSET_ENCODING \"1\"\n\
            ENDPROPERTIES\n\
            CHARS 2\n\
            STARTCHAR A\n\
            ENCODING 65\n\
            DWIDTH 5 0\n\
            ENDCHAR\n\
            STARTCHAR u4E00\n\
            ENCODING 19968\n\
            DWIDTH 10 0\n\
            ENDCHAR\n\
            ENDFONT\n";
        let pat = build_pattern_for_bdf(dual_bdf, Path::new("b10.bdf"))
            .expect("biwidth BDF should parse");
        unsafe {
            let mut spacing = -1i32;
            let res = fcint_bindings::FcPatternObjectGetInteger(
                pat as *const fcint_bindings::FcPattern,
                fcint_bindings::FC_SPACING_OBJECT as i32,
                0,
                &mut spacing,
            );
            assert_eq!(res, fcint_bindings::_FcResult_FcResultMatch);
            assert_eq!(spacing, fontconfig_bindings::FC_SPACING_DUAL as i32);
            fcint_bindings::FcPatternDestroy(pat as *mut fcint_bindings::FcPattern);
        }

        // ISO646.1991/IRV BDF with uniform DWIDTH -> accepted, FC_SPACING_MONO (100)
        let ascii_bdf = b"STARTFONT 2.1\n\
            FONT -Schumacher-Clean-Medium-R-Normal--10-100-75-75-C-60-ISO646.1991-IRV\n\
            SIZE 10 75 75\n\
            STARTPROPERTIES 4\n\
            FAMILY_NAME \"Clean\"\n\
            PIXEL_SIZE 10\n\
            CHARSET_REGISTRY \"ISO646.1991\"\n\
            CHARSET_ENCODING \"IRV\"\n\
            ENDPROPERTIES\n\
            CHARS 1\n\
            STARTCHAR A\n\
            ENCODING 65\n\
            DWIDTH 6 0\n\
            ENDCHAR\n\
            ENDFONT\n";
        let pat = build_pattern_for_bdf(ascii_bdf, Path::new("clR6x10.bdf"))
            .expect("ISO646.1991/IRV BDF should parse");
        unsafe {
            let mut spacing = -1i32;
            let res = fcint_bindings::FcPatternObjectGetInteger(
                pat as *const fcint_bindings::FcPattern,
                fcint_bindings::FC_SPACING_OBJECT as i32,
                0,
                &mut spacing,
            );
            assert_eq!(res, fcint_bindings::_FcResult_FcResultMatch);
            assert_eq!(spacing, fontconfig_bindings::FC_SPACING_MONO as i32);
            fcint_bindings::FcPatternDestroy(pat as *mut fcint_bindings::FcPattern);
        }

        // Missing charset + no PIXEL_SIZE -> accepted with filename stem as family
        let cursor_bdf = b"STARTFONT 2.1\n\
            FONT DECW$CURSOR\n\
            SIZE 31 78 78\n\
            STARTPROPERTIES 1\n\
            FOUNDRY \"Digital Equipment Corporation\"\n\
            ENDPROPERTIES\n\
            CHARS 1\n\
            STARTCHAR c0\n\
            ENCODING -1 0\n\
            DWIDTH 16 0\n\
            ENDCHAR\n\
            ENDFONT\n";
        let pat = build_pattern_for_bdf(cursor_bdf, Path::new("deccurs.bdf"))
            .expect("BDF without charset or PIXEL_SIZE should parse");
        unsafe {
            let mut fam: *mut fcint_bindings::FcChar8 = std::ptr::null_mut();
            let res = fcint_bindings::FcPatternObjectGetString(
                pat as *const fcint_bindings::FcPattern,
                fcint_bindings::FC_FAMILY_OBJECT as i32,
                0,
                &mut fam,
            );
            assert_eq!(res, fcint_bindings::_FcResult_FcResultMatch);
            assert_eq!(
                std::ffi::CStr::from_ptr(fam as *const libc::c_char)
                    .to_str()
                    .unwrap(),
                "deccurs"
            );
            fcint_bindings::FcPatternDestroy(pat as *mut fcint_bindings::FcPattern);
        }

        // Non-Unicode charset + PIXEL_SIZE -> rejected
        let latin2_bdf = b"STARTFONT 2.1\n\
            FONT test\n\
            SIZE 10 75 75\n\
            STARTPROPERTIES 3\n\
            PIXEL_SIZE 10\n\
            CHARSET_REGISTRY \"ISO8859\"\n\
            CHARSET_ENCODING \"2\"\n\
            ENDPROPERTIES\n\
            CHARS 1\n\
            STARTCHAR A\n\
            ENCODING 65\n\
            ENDCHAR\n\
            ENDFONT\n";
        assert!(build_pattern_for_bdf(latin2_bdf, Path::new("latin2.bdf")).is_none());
    }
}
