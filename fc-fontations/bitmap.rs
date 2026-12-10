/*
 * fontconfig/fc-fontations/bitmap.rs
 *
 * Copyright 2025 Google LLC.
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

use std::collections::HashMap;
use std::ffi::CString;
use std::path::Path;

use skrifa::bitmap::BitmapStrikes;
use skrifa::{bitmap::BitmapFormat, FontRef};

use crate::pattern_bindings::{
    fc_wrapper::{FcCharSetWrapper, FcLangSetWrapper},
    FcPatternBuilder, PatternElement,
};
use crate::style_consts::{contains_decorative, contains_slant, contains_weight, contains_width};
use fcint_bindings::{
    FcLangSetFromCharSet, FC_ANTIALIAS_OBJECT, FC_CHARSET_OBJECT, FC_COLOR_OBJECT,
    FC_DECORATIVE_OBJECT, FC_FAMILYLANG_OBJECT, FC_FAMILY_OBJECT, FC_FILE_OBJECT,
    FC_FONTFORMAT_OBJECT, FC_FONTVERSION_OBJECT, FC_FONT_HAS_HINT_OBJECT, FC_FOUNDRY_OBJECT,
    FC_FULLNAMELANG_OBJECT, FC_FULLNAME_OBJECT, FC_INDEX_OBJECT, FC_LANG_OBJECT,
    FC_NAMED_INSTANCE_OBJECT, FC_ORDER_OBJECT, FC_OUTLINE_OBJECT, FC_PIXEL_SIZE_OBJECT,
    FC_POSTSCRIPT_NAME_OBJECT, FC_SCALABLE_OBJECT, FC_SLANT_OBJECT, FC_SPACING_OBJECT,
    FC_STYLELANG_OBJECT, FC_STYLE_OBJECT, FC_SYMBOL_OBJECT, FC_VARIABLE_OBJECT,
    FC_WEIGHT_OBJECT, FC_WIDTH_OBJECT,
};
use fontconfig_bindings::{
    FcPattern, FC_SLANT_ITALIC, FC_SLANT_OBLIQUE, FC_SLANT_ROMAN, FC_SPACING_CHARCELL,
    FC_SPACING_MONO, FC_SPACING_PROPORTIONAL, FC_WEIGHT_MEDIUM, FC_WIDTH_CONDENSED,
    FC_WIDTH_EXPANDED, FC_WIDTH_EXTRACONDENSED, FC_WIDTH_EXTRAEXPANDED, FC_WIDTH_NORMAL,
    FC_WIDTH_SEMICONDENSED, FC_WIDTH_SEMIEXPANDED, FC_WIDTH_ULTRACONDENSED, FC_WIDTH_ULTRAEXPANDED,
};

pub fn add_pixel_size(pattern: &mut FcPatternBuilder, font: &FontRef) {
    let strikes = BitmapStrikes::new(font);

    if let Some(BitmapFormat::Ebdt) = strikes.format() {
        return;
    }

    let has_strikes = !strikes.is_empty();

    for strike in strikes.iter() {
        pattern.append_element(PatternElement::new(
            FC_PIXEL_SIZE_OBJECT as i32,
            (strike.ppem() as f64).into(),
        ));
    }

    if has_strikes {
        pattern.append_element(PatternElement::new(
            FC_ANTIALIAS_OBJECT as i32,
            false.into(),
        ));
    }
}

/// Property value in an XLFD-based bitmap font (PCF or BDF).
#[derive(Debug, Clone, Copy)]
pub(crate) enum XlfdProp<'a> {
    Str(&'a str),
    Int(i32),
}

/// Supported Unicode-compatible XLFD character encodings for bitmap fonts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum XlfdEncoding {
    Unicode,
    Latin1,
}

impl XlfdEncoding {
    pub(crate) fn is_valid_code(self, code: u32) -> bool {
        match self {
            Self::Unicode => char::from_u32(code).is_some(),
            Self::Latin1 => code <= 0xff,
        }
    }
}

pub(crate) fn derive_xlfd_foundry<'a>(props: &'a HashMap<&str, XlfdProp<'a>>) -> &'a str {
    match props.get("FOUNDRY") {
        Some(XlfdProp::Str(s)) if !s.trim().is_empty() => s.trim(),
        _ => "unknown",
    }
}

pub(crate) fn file_stem_or_unknown(font_file: &Path) -> &str {
    font_file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
}

pub(crate) fn derive_xlfd_encoding(props: &HashMap<&str, XlfdProp>) -> Option<XlfdEncoding> {
    let (Some(XlfdProp::Str(charset_reg)), Some(XlfdProp::Str(charset_enc))) =
        (props.get("CHARSET_REGISTRY"), props.get("CHARSET_ENCODING"))
    else {
        return None;
    };

    if charset_reg.eq_ignore_ascii_case("ISO10646")
        || (charset_reg.eq_ignore_ascii_case("ISO646.1991") && *charset_enc == "IRV")
    {
        Some(XlfdEncoding::Unicode)
    } else if charset_reg.eq_ignore_ascii_case("ISO8859") && *charset_enc == "1" {
        Some(XlfdEncoding::Latin1)
    } else {
        None
    }
}

pub(crate) fn derive_xlfd_style(props: &HashMap<&str, XlfdProp>) -> String {
    let mut strings: [Option<String>; 4] = [None, None, None, None];

    if let Some(XlfdProp::Str(add_style)) = props.get("ADD_STYLE_NAME") {
        let s = add_style.trim();
        if !s.is_empty() && !s.starts_with('N') && !s.starts_with('n') {
            strings[0] = Some(s.replace(' ', "-"));
        }
    }

    if let Some(XlfdProp::Str(weight)) = props.get("WEIGHT_NAME") {
        let w = weight.trim();
        if w.starts_with('B') || w.starts_with('b') {
            strings[1] = Some("Bold".to_string());
        }
    }

    if let Some(XlfdProp::Str(slant)) = props.get("SLANT") {
        let s = slant.trim();
        if s.starts_with('O') || s.starts_with('o') {
            strings[2] = Some("Oblique".to_string());
        } else if s.starts_with('I') || s.starts_with('i') {
            strings[2] = Some("Italic".to_string());
        }
    }

    if let Some(XlfdProp::Str(setwidth)) = props.get("SETWIDTH_NAME") {
        let s = setwidth.trim();
        if !s.is_empty() && !s.starts_with('N') && !s.starts_with('n') {
            strings[3] = Some(s.replace(' ', "-"));
        }
    }

    let non_empty: Vec<&str> = strings.iter().filter_map(|s| s.as_deref()).collect();
    if non_empty.is_empty() {
        "Regular".to_string()
    } else {
        non_empty.join(" ")
    }
}

pub(crate) fn derive_xlfd_slant(props: &HashMap<&str, XlfdProp>, style: &str) -> i32 {
    if let Some(slant) = contains_slant(style) {
        return slant;
    }
    if let Some(XlfdProp::Str(s)) = props.get("SLANT") {
        match s.trim() {
            "I" | "i" => return FC_SLANT_ITALIC as i32,
            "O" | "o" => return FC_SLANT_OBLIQUE as i32,
            _ => {}
        }
    }
    FC_SLANT_ROMAN as i32
}

pub(crate) fn derive_xlfd_weight(style: &str) -> f64 {
    // Match FcFreeTypeQueryFace: inspect only the synthesized style string and
    // default to FC_WEIGHT_MEDIUM (do not query WEIGHT_NAME separately).
    contains_weight(style).unwrap_or(FC_WEIGHT_MEDIUM as f64)
}

pub(crate) fn derive_xlfd_width(props: &HashMap<&str, XlfdProp>, style: &str) -> f64 {
    if let Some(XlfdProp::Int(setwidth)) = props.get("RELATIVE_SETWIDTH") {
        let val = setwidth.saturating_add(5) / 10;
        match val {
            1 => return FC_WIDTH_ULTRACONDENSED as f64,
            2 => return FC_WIDTH_EXTRACONDENSED as f64,
            3 => return FC_WIDTH_CONDENSED as f64,
            4 => return FC_WIDTH_SEMICONDENSED as f64,
            5 => return FC_WIDTH_NORMAL as f64,
            6 => return FC_WIDTH_SEMIEXPANDED as f64,
            7 => return FC_WIDTH_EXPANDED as f64,
            8 => return FC_WIDTH_EXTRAEXPANDED as f64,
            9 => return FC_WIDTH_ULTRAEXPANDED as f64,
            _ => {}
        }
    }
    if let Some(XlfdProp::Str(setwidth_name)) = props.get("SETWIDTH_NAME") {
        if let Some(w) = contains_width(setwidth_name) {
            return w;
        }
    }
    contains_width(style).unwrap_or(FC_WIDTH_NORMAL as f64)
}

pub(crate) fn derive_xlfd_spacing(props: &HashMap<&str, XlfdProp>) -> Option<i32> {
    if let Some(XlfdProp::Str(sp)) = props.get("SPACING") {
        match sp.trim() {
            "c" | "C" => return Some(FC_SPACING_CHARCELL as i32),
            "m" | "M" => return Some(FC_SPACING_MONO as i32),
            "p" | "P" => return Some(FC_SPACING_PROPORTIONAL as i32),
            _ => {}
        }
    }
    None
}

fn ft_mul_div_nonneg(a: i64, b: i64, c: i64) -> i64 {
    let num = i128::from(a) * i128::from(b) + i128::from(c) / 2;
    i64::try_from(num / i128::from(c)).unwrap_or(i64::MAX)
}

/// Computes `FC_PIXEL_SIZE` for PCF/BDF fonts matching `FcGetPixelSize` and
/// FreeType's `bsize->y_ppem / 64.0` calculation in `pcfread.c`/`bdfdrivr.c`.
/// `size_header` is the optional `(point_size, resolution_y)` from a BDF `SIZE` line.
pub(crate) fn derive_xlfd_pixelsize(
    props: &HashMap<&str, XlfdProp>,
    size_header: Option<(i64, i64)>,
) -> f64 {
    if let Some(XlfdProp::Int(px)) = props.get("PIXEL_SIZE") {
        return f64::from(*px);
    }

    let size = if let Some(XlfdProp::Int(pt)) = props.get("POINT_SIZE") {
        let abs_pt = i64::from(*pt).abs();
        // Convert from 722.7 decipoints to 72 points per inch (26.6 fixed-point).
        if abs_pt > 0x504C2 {
            0x7FFF
        } else {
            ft_mul_div_nonneg(abs_pt, 64 * 7200, 72270)
        }
    } else if let Some((pt, _)) = size_header {
        if pt <= 0 {
            0
        } else if pt > 0x7FFF {
            0x7FFF
        } else {
            pt << 6
        }
    } else {
        0
    };

    let resolution_y = if let Some(XlfdProp::Int(ry)) = props.get("RESOLUTION_Y") {
        i64::from(*ry).abs().min(0x7FFF)
    } else if let Some((_, ry)) = size_header {
        ry.abs().min(0x7FFF)
    } else {
        0
    };

    let y_ppem = if resolution_y != 0 {
        ft_mul_div_nonneg(size, resolution_y, 72)
    } else {
        size
    };
    (y_ppem as f64) / 64.0
}

/// Sanitizes a family name byte slice for use as a PostScript literal name,
/// replacing delimiter and whitespace bytes with hyphens and truncating to 255
/// bytes to match `src/fcfreetype.c`.
pub(crate) fn sanitize_ps_name_bytes(s: &[u8]) -> Vec<u8> {
    s.iter()
        .take(255)
        .map(|&b| match b {
            b'\x04' | b'(' | b')' | b'/' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'\t'
            | b'\x0c' | b'\r' | b'\n' | b' ' => b'-',
            _ => b,
        })
        .collect()
}

pub(crate) struct BitmapPatternInfo<'a> {
    pub font_file: &'a Path,
    pub index: i32,
    pub font_format: &'a str,
    pub family: &'a [u8],
    pub style: &'a str,
    pub foundry: &'a str,
    pub slant: i32,
    pub weight: f64,
    pub width: f64,
    pub pixelsize: f64,
    pub spacing: i32,
    pub charset: FcCharSetWrapper,
}

pub(crate) fn build_bitmap_pattern(info: BitmapPatternInfo<'_>) -> Option<*mut FcPattern> {
    let mut pattern = FcPatternBuilder::new();

    let path_str = info.font_file.to_string_lossy().into_owned();
    if let Ok(cpath) = CString::new(path_str) {
        pattern.append_element(PatternElement::new(FC_FILE_OBJECT as i32, cpath.into()));
    }

    pattern.append_element(PatternElement::new(
        FC_INDEX_OBJECT as i32,
        info.index.into(),
    ));
    pattern.append_element(PatternElement::new(
        FC_FONTFORMAT_OBJECT as i32,
        CString::new(info.font_format).ok()?.into(),
    ));
    pattern.append_element(PatternElement::new(FC_FONTVERSION_OBJECT as i32, 0.into()));
    pattern.append_element(PatternElement::new(FC_OUTLINE_OBJECT as i32, false.into()));
    pattern.append_element(PatternElement::new(FC_COLOR_OBJECT as i32, false.into()));
    pattern.append_element(PatternElement::new(FC_SCALABLE_OBJECT as i32, false.into()));
    pattern.append_element(PatternElement::new(
        FC_FONT_HAS_HINT_OBJECT as i32,
        false.into(),
    ));
    pattern.append_element(PatternElement::new(FC_ORDER_OBJECT as i32, 0.into()));
    pattern.append_element(PatternElement::new(FC_SYMBOL_OBJECT as i32, false.into()));
    pattern.append_element(PatternElement::new(FC_VARIABLE_OBJECT as i32, false.into()));
    pattern.append_element(PatternElement::new(
        FC_NAMED_INSTANCE_OBJECT as i32,
        false.into(),
    ));
    pattern.append_element(PatternElement::new(
        FC_ANTIALIAS_OBJECT as i32,
        false.into(),
    ));

    if let Ok(c_family) = CString::new(info.family) {
        pattern.append_element(PatternElement::new(
            FC_FAMILY_OBJECT as i32,
            c_family.into(),
        ));
        pattern.append_element(PatternElement::new(
            FC_FAMILYLANG_OBJECT as i32,
            CString::new("en").unwrap().into(),
        ));
        crate::names::append_generic_families(&mut pattern);
    }

    if let Ok(c_style) = CString::new(info.style) {
        pattern.append_element(PatternElement::new(FC_STYLE_OBJECT as i32, c_style.into()));
        pattern.append_element(PatternElement::new(
            FC_STYLELANG_OBJECT as i32,
            CString::new("en").unwrap().into(),
        ));
    }

    let trimmed_family = info.family.trim_ascii();
    let trimmed_style = info.style.trim().as_bytes();
    let mut fullname = Vec::with_capacity(trimmed_family.len() + 1 + trimmed_style.len());
    fullname.extend_from_slice(trimmed_family);
    fullname.push(b' ');
    fullname.extend_from_slice(trimmed_style);
    if let Ok(c_fullname) = CString::new(fullname) {
        pattern.append_element(PatternElement::new(
            FC_FULLNAME_OBJECT as i32,
            c_fullname.into(),
        ));
        pattern.append_element(PatternElement::new(
            FC_FULLNAMELANG_OBJECT as i32,
            CString::new("en").unwrap().into(),
        ));
    }

    let psname = sanitize_ps_name_bytes(info.family);
    if let Ok(c_psname) = CString::new(psname) {
        pattern.append_element(PatternElement::new(
            FC_POSTSCRIPT_NAME_OBJECT as i32,
            c_psname.into(),
        ));
    }

    pattern.append_element(PatternElement::new(
        FC_SLANT_OBJECT as i32,
        info.slant.into(),
    ));
    pattern.append_element(PatternElement::new(
        FC_WEIGHT_OBJECT as i32,
        info.weight.into(),
    ));
    pattern.append_element(PatternElement::new(
        FC_WIDTH_OBJECT as i32,
        info.width.into(),
    ));

    pattern.append_element(PatternElement::new(
        FC_PIXEL_SIZE_OBJECT as i32,
        info.pixelsize.into(),
    ));

    if info.spacing != (FC_SPACING_PROPORTIONAL as i32) {
        pattern.append_element(PatternElement::new(
            FC_SPACING_OBJECT as i32,
            info.spacing.into(),
        ));
    }

    if let Ok(c_foundry) = CString::new(info.foundry) {
        pattern.append_element(PatternElement::new(
            FC_FOUNDRY_OBJECT as i32,
            c_foundry.into(),
        ));
    }

    pattern.append_element(PatternElement::new(
        FC_DECORATIVE_OBJECT as i32,
        contains_decorative(info.style).into(),
    ));

    let langset = unsafe {
        FcLangSetWrapper::from_raw(FcLangSetFromCharSet(
            info.charset.as_ptr(),
            std::ptr::null(),
        ))
    };

    pattern.append_element(PatternElement::new(
        FC_CHARSET_OBJECT as i32,
        info.charset.into(),
    ));

    if !langset.is_null() {
        pattern.append_element(PatternElement::new(FC_LANG_OBJECT as i32, langset.into()));
    }

    pattern
        .create_fc_pattern()
        .map(|wrapper| wrapper.into_raw() as *mut FcPattern)
}
