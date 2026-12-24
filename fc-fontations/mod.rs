/*
 * fontconfig/fc-fontations/mod.rs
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

mod attributes;
mod bdf;
mod bitmap;
mod capabilities;
mod charset;
mod foundries;
mod instance_enumerate;
mod lang;
mod name_records;
mod names;
mod pattern_bindings;
mod pcf;
mod postscript;
mod style_consts;
mod type1;
mod winfnt;
#[cfg(have_woff)]
mod woff;
mod zapf;

use attributes::append_style_elements;
use bitmap::add_pixel_size;
use capabilities::make_capabilities;
use foundries::make_foundry;
use lang::exclusive_lang;
use names::add_names;

use fontconfig_bindings::{FcFontSet, FcFontSetAdd, FcPattern};

use fcint_bindings::{
    FcLangSetFromCharSet, FC_CAPABILITY_OBJECT, FC_CHARSET_OBJECT, FC_COLOR_OBJECT, FC_FILE_OBJECT,
    FC_FONTFORMAT_OBJECT, FC_FONTVERSION_OBJECT, FC_FONT_HAS_HINT_OBJECT, FC_FONT_WRAPPER_OBJECT,
    FC_FOUNDRY_OBJECT, FC_LANG_OBJECT, FC_ORDER_OBJECT, FC_OUTLINE_OBJECT, FC_SCALABLE_OBJECT,
    FC_SYMBOL_OBJECT,
};

use font_types::Tag;
use pattern_bindings::{
    fc_wrapper::{FcLangSetWrapper, FcPatternWrapper},
    FcPatternBuilder, PatternElement,
};
use skrifa::{
    bitmap::{BitmapFormat, BitmapStrikes},
    MetadataProvider,
};
use std::str::FromStr;

use read_fonts::{FileRef, FontRef, TableProvider};
use std::path::{self, Path};

use std::{
    cell::Cell,
    ffi::{CStr, CString, OsStr},
    fs::File,
    io::Read,
    iter::IntoIterator,
    os::unix::ffi::OsStrExt,
};

use instance_enumerate::{fonts_for_id, instances_for_font};

/// Path normalization similar to FcStrCanonAbsoluteFilename.
/// # Safety
/// The `font_file` pointer must be a valid, null-terminated C string.
unsafe fn font_path_from_c_str(font_file: *const libc::c_char) -> Option<std::path::PathBuf> {
    unsafe {
        let font_path_os_str = OsStr::from_bytes(CStr::from_ptr(font_file).to_bytes());
        path::absolute(Path::new(font_path_os_str)).ok()
    }
}

#[cfg(have_woff2)]
extern "C" {
    fn fc_woff2_decoded_size(data: *const u8, length: usize) -> usize;
    fn fc_woff2_decode(
        data: *const u8,
        length: usize,
        out_data: *mut u8,
        out_capacity: usize,
        out_length: *mut usize,
    ) -> bool;
}

#[cfg(have_woff2)]
const MAX_WOFF2_DECODE_SIZE: usize = 24 * 1024 * 1024; // 24 MB

#[cfg(have_woff2)]
fn decode_woff2(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.starts_with(b"wOF2") {
        return None;
    }
    let mut needed_size = unsafe { fc_woff2_decoded_size(bytes.as_ptr(), bytes.len()) };
    if needed_size == 0 {
        needed_size = MAX_WOFF2_DECODE_SIZE;
    } else if needed_size > MAX_WOFF2_DECODE_SIZE {
        return None;
    }

    let mut buf = vec![0u8; needed_size];
    let mut out_length: usize = 0;
    let ok = unsafe {
        fc_woff2_decode(
            bytes.as_ptr(),
            bytes.len(),
            buf.as_mut_ptr(),
            buf.len(),
            &mut out_length,
        )
    };
    if ok && out_length > 0 && out_length <= buf.len() {
        buf.truncate(out_length);
        Some(buf)
    } else {
        None
    }
}

#[no_mangle]
/// Externally called in fcfontations.c as the file scanner function
/// similar to the job that FreeType performs.
///
/// # Safety
/// * `font_file` must be null or a valid null-terminated C string.
/// * `count` must be null or a valid writable pointer.
/// * `font_set` must be null or a valid `FcFontSet` pointer.
pub unsafe extern "C" fn add_patterns_to_fontset(
    font_file: *const libc::c_char,
    id: libc::c_uint,
    count: *mut libc::c_int,
    font_set: *mut FcFontSet,
) -> libc::c_uint {
    if !count.is_null() {
        unsafe { *count = 0 };
    }
    if font_file.is_null() {
        return 0;
    }
    let font_path = unsafe { font_path_from_c_str(font_file).unwrap_or_default() };

    // Reuse the allocation across files in a directory scan. An unusually
    // large file should only need the extra storage while it is being parsed.
    const MAX_RETAINED_CAPACITY: usize = 1024 * 1024;
    thread_local! {
        static READ_BUFFER: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
    }
    let mut bytes = READ_BUFFER.take();
    let result = match File::open(&font_path).and_then(|mut file| file.read_to_end(&mut bytes)) {
        Ok(_) => unsafe { add_patterns_from_bytes(&font_path, &bytes, id, count, font_set) },
        Err(_) => 0,
    };
    if bytes.capacity() <= MAX_RETAINED_CAPACITY {
        bytes.clear();
        READ_BUFFER.set(bytes);
    }
    result
}

const QUERY_ALL_ID: u32 = u32::MAX;

unsafe fn add_patterns_to_set(
    font_set: *mut FcFontSet,
    patterns: impl IntoIterator<Item = FcPatternWrapper>,
) -> u32 {
    let mut added: u32 = 0;
    for pattern in patterns {
        if font_set.is_null() {
            added += 1;
        } else if unsafe { FcFontSetAdd(font_set, pattern.as_ptr() as *mut FcPattern) } != 0 {
            let _ = pattern.into_raw();
            added += 1;
        }
    }
    added
}

unsafe fn add_patterns_from_bytes(
    font_path: &Path,
    bytes: &[u8],
    id: u32,
    count: *mut libc::c_int,
    font_set: *mut FcFontSet,
) -> u32 {
    let (face_index, instance_num) = if id == QUERY_ALL_ID {
        (None, None)
    } else {
        (Some(id & 0xFFFF), Some(id >> 16))
    };

    let set_count = |n: usize| {
        if !count.is_null() {
            unsafe { *count = n as libc::c_int };
        }
    };

    let decoded_woff_bytes: Option<Vec<u8>> = if bytes.starts_with(b"wOF2") {
        #[cfg(have_woff2)]
        {
            decode_woff2(bytes)
        }
        #[cfg(not(have_woff2))]
        {
            None
        }
    } else if bytes.starts_with(b"wOFF") {
        #[cfg(have_woff)]
        {
            woff::decode_woff(bytes)
        }
        #[cfg(not(have_woff))]
        {
            None
        }
    } else {
        None
    };

    let font_bytes = decoded_woff_bytes.as_deref().unwrap_or(bytes);
    if let Ok(fileref) = FileRef::new(font_bytes) {
        let (num_faces, fonts) = fonts_for_id(fileref, face_index);
        if fonts.is_empty() {
            return 0;
        }

        let mut patterns_added: u32 = 0;
        let mut any_valid_face = false;
        for (font, ttc_index) in fonts {
            if let Some(patterns) =
                build_patterns_for_font(&font, font_path, bytes, ttc_index, instance_num)
            {
                any_valid_face = true;
                patterns_added += unsafe { add_patterns_to_set(font_set, patterns) };
            }
        }

        if any_valid_face {
            set_count(num_faces);
        }
        return patterns_added;
    }

    if type1::is_type1(bytes) {
        if face_index.is_some_and(|i| i != 0) {
            return 0;
        }
        let Some(pattern) = type1::build_pattern_for_type1(bytes, font_path) else {
            return 0;
        };
        set_count(1);
        if instance_num.is_some_and(|n| n != 0) {
            return 0;
        }
        return unsafe { add_patterns_to_set(font_set, [pattern]) };
    }

    if pcf::is_pcf(bytes) {
        if face_index.is_some_and(|i| i != 0) {
            return 0;
        }
        let Some(patterns) = pcf::build_patterns_for_pcf(bytes, font_path) else {
            return 0;
        };
        set_count(patterns.len());
        if instance_num.is_some_and(|n| n != 0) {
            return 0;
        }
        return unsafe { add_patterns_to_set(font_set, patterns) };
    }

    if bdf::is_bdf(bytes) {
        if face_index.is_some_and(|i| i != 0) {
            return 0;
        }
        let Some(pattern) = bdf::build_pattern_for_bdf(bytes, font_path) else {
            return 0;
        };
        set_count(1);
        if instance_num.is_some_and(|n| n != 0) {
            return 0;
        }
        return unsafe { add_patterns_to_set(font_set, [pattern]) };
    }

    if winfnt::is_winfnt(bytes) {
        let Some((num_faces, patterns)) =
            winfnt::build_patterns_for_winfnt(bytes, font_path, face_index.map(|i| i as usize))
        else {
            return 0;
        };
        set_count(num_faces);
        if instance_num.is_some_and(|n| n != 0) {
            return 0;
        }
        return unsafe { add_patterns_to_set(font_set, patterns) };
    }

    // Fontations does not natively understand WOFF/WOFF2 compressed files;
    // if we are asked to scan one of those, only add wrapper information
    // and filename.
    if face_index.is_some_and(|i| i != 0) || instance_num.is_some_and(|n| n != 0) {
        return 0;
    }
    build_woff_pattern(bytes, font_path).map_or(0, |pattern| {
        set_count(1);
        unsafe { add_patterns_to_set(font_set, [pattern]) }
    })
}

/// Used for controlling FontConfig's behavior per font instance.
///
/// We add one pattern for the default instance, one for each named instance,
/// and one for using the font as a variable font, with ranges of values where applicable.
#[derive(Copy, Clone, Debug, PartialEq)]
#[allow(dead_code)]
enum InstanceMode {
    Default,
    Named(i32),
    Variable,
}

fn build_woff_pattern(bytes: &[u8], font_file: &Path) -> Option<FcPatternWrapper> {
    let wrapper = (match bytes.get(0..4) {
        Some(b"wOFF") => CString::new("WOFF").ok(),
        Some(b"wOF2") => CString::new("WOFF2").ok(),
        _ => None,
    })?;

    let mut pattern = FcPatternBuilder::new();
    pattern.append_element(PatternElement::new(
        FC_FONT_WRAPPER_OBJECT as i32,
        wrapper.into(),
    ));
    add_font_file_name(&mut pattern, font_file);

    pattern.create_fc_pattern()
}

fn has_one_of_tables<I>(font_ref: &FontRef, tags: I) -> bool
where
    I: IntoIterator,
    I::Item: ToString,
{
    tags.into_iter().fold(false, |has_tag, tag| {
        let tag = Tag::from_str(tag.to_string().as_str());
        if let Ok(tag_converted) = tag {
            return has_tag | font_ref.data_for_tag(tag_converted).is_some();
        }
        has_tag
    })
}

fn has_hint(font_ref: &FontRef) -> bool {
    if has_one_of_tables(font_ref, ["fpgm", "cvt "]) {
        return true;
    }

    if let Some(prep_table) = font_ref.data_for_tag(Tag::new(b"prep")) {
        return prep_table.len() > 7;
    }
    false
}

fn add_font_file_name(pattern: &mut FcPatternBuilder, font_file: &Path) {
    let path = font_file.to_string_lossy().into_owned();
    if let Ok(cpath) = CString::new(path) {
        pattern.append_element(PatternElement::new(FC_FILE_OBJECT as i32, cpath.into()));
    }
}

/// Returns true for fonts with EBDT bitmap strikes in which `.notdef` is the
/// only glyph with an outline, such as Wine's bitmap fonts. FreeType does not
/// treat these as scalable either, see tt_check_single_notdef() in ttobjs.c.
fn is_bitmap_only_glyf(font: &FontRef) -> bool {
    if BitmapStrikes::new(font).format() != Some(BitmapFormat::Ebdt) {
        return false;
    }
    let Ok(loca) = font.loca(None) else {
        return false;
    };
    let mut outlines = (0..loca.len()).filter(|&i| loca.get_raw(i) != loca.get_raw(i + 1));
    outlines.next() == Some(0) && outlines.next().is_none()
}

fn build_patterns_for_font(
    font: &FontRef,
    font_file: &Path,
    raw_file_bytes: &[u8],
    ttc_index: Option<i32>,
    instance_num: Option<u32>,
) -> Option<Vec<FcPatternWrapper>> {
    let mut pattern = FcPatternBuilder::new();

    let has_glyf = has_one_of_tables(font, ["glyf"]);
    let has_cff1 = has_one_of_tables(font, ["CFF"]);
    let has_cff2 = has_one_of_tables(font, ["CFF2"]);
    let has_cff = has_cff1 | has_cff2;
    let has_color = has_one_of_tables(font, ["COLR", "SVG ", "CBLC", "SBIX"]);

    // Just like FreeType in cffload.c cff_font_load(), reject CFF fonts with
    // a major version not equal to 1.
    if has_cff1 {
        match font.cff() {
            Ok(cff) => {
                if cff.header().major() != 1 {
                    return None;
                }
            }
            Err(_) => {
                return None;
            }
        }
    }

    let instances: Vec<InstanceMode> = instances_for_font(font, instance_num).collect();
    if instances.is_empty() {
        return Some(vec![]);
    }

    // Color and Outlines
    let has_outlines = (has_glyf && !is_bitmap_only_glyf(font)) | has_cff;

    pattern.append_element(PatternElement::new(
        FC_OUTLINE_OBJECT as i32,
        has_outlines.into(),
    ));
    pattern.append_element(PatternElement::new(
        FC_COLOR_OBJECT as i32,
        has_color.into(),
    ));
    pattern.append_element(PatternElement::new(
        FC_SCALABLE_OBJECT as i32,
        (has_outlines || has_color).into(),
    ));
    pattern.append_element(PatternElement::new(
        FC_FONT_HAS_HINT_OBJECT as i32,
        has_hint(font).into(),
    ));

    match (has_glyf, has_cff) {
        (_, true) => {
            pattern.append_element(PatternElement::new(
                FC_FONTFORMAT_OBJECT as i32,
                CString::new("CFF").unwrap().into(),
            ));
        }
        _ => {
            pattern.append_element(PatternElement::new(
                FC_FONTFORMAT_OBJECT as i32,
                CString::new("TrueType").unwrap().into(),
            ));
        }
    }

    let foundry_string = make_foundry(font).unwrap_or(CString::new("unknown").unwrap());

    pattern.append_element(PatternElement::new(
        FC_FOUNDRY_OBJECT as i32,
        foundry_string.into(),
    ));

    pattern.append_element(PatternElement::new(
        FC_SYMBOL_OBJECT as i32,
        font.charmap().is_symbol().into(),
    ));

    if let Some(capabilities) = make_capabilities(font) {
        pattern.append_element(PatternElement::new(
            FC_CAPABILITY_OBJECT as i32,
            capabilities.into(),
        ));
    };

    // CharSet and Langset.
    if let Some(charset) = charset::make_charset(font) {
        let exclusive_lang = exclusive_lang(font);

        unsafe {
            let langset = FcLangSetWrapper::from_raw(FcLangSetFromCharSet(
                charset.as_ptr(),
                exclusive_lang
                    .as_ref()
                    .map_or(std::ptr::null(), |lang| lang.as_bytes_with_nul().as_ptr()),
            ));

            pattern.append_element(PatternElement::new(
                FC_CHARSET_OBJECT as i32,
                charset.into(),
            ));

            // TODO: Move FcFreeTypeLangSet to a different name, as the function does not actually depend on FreeType.
            if !langset.is_null() {
                pattern.append_element(PatternElement::new(FC_LANG_OBJECT as i32, langset.into()));
            }
        }
    };

    let version = font
        .head()
        .ok()
        .map(|head| head.font_revision())
        .unwrap_or_default()
        .to_bits();

    add_font_file_name(&mut pattern, font_file);

    let wrapper = match raw_file_bytes.get(0..4) {
        Some(b"wOF2") => "WOFF2",
        Some(b"wOFF") => "WOFF",
        _ => "SFNT",
    };

    pattern.append_element(PatternElement::new(
        FC_FONT_WRAPPER_OBJECT as i32,
        CString::new(wrapper).unwrap().into(),
    ));

    pattern.append_element(PatternElement::new(
        FC_FONTVERSION_OBJECT as i32,
        version.into(),
    ));

    add_pixel_size(&mut pattern, font, has_outlines);

    pattern.append_element(PatternElement::new(FC_ORDER_OBJECT as i32, 0.into()));

    // So far the pattern elements applied to te whole font file, in the below,
    // clone the current pattern state and add instance specific
    // attributes. FontConfig for variable fonts produces a pattern for the
    // default instance, each named instance, and a separate one for the
    // "variable instance", which may contain ranges for pattern elements that
    // describe variable aspects, such as weight of the font.
    Some(
        instances
            .into_iter()
            .flat_map(move |instance_mode| {
                let mut instance_pattern = pattern.clone();

                // Family, full name, postscript name, etc.
                // Includes adding style name to the pattern, which is then used by append_style_elements.
                add_names(font, font_file, instance_mode, &mut instance_pattern).ok()?;

                // Style names: fcfreetype adds TT_NAME_ID_WWS_SUBFAMILY, TT_NAME_ID_TYPOGRAPHIC_SUBFAMILY,
                // TT_NAME_ID_FONT_SUBFAMILY as FC_STYLE_OBJECT, FC_STYLE_OBJECT_LANG unless a named instance
                // is added,then the instance's name id is used as FC_STYLE_OBJECT.
                append_style_elements(font, instance_mode, ttc_index, &mut instance_pattern);

                instance_pattern.create_fc_pattern()
            })
            .collect::<Vec<_>>(),
    )
}

#[cfg(test)]
mod test {
    use crate::{add_patterns_to_fontset, QUERY_ALL_ID};
    use fontconfig_bindings::{FcFontSetCreate, FcFontSetDestroy};
    use std::ffi::CString;

    #[test]
    fn empty_filename_pattern_construction() {
        unsafe {
            let font_set = FcFontSetCreate();
            let mut count: libc::c_int = -1;
            let empty = CString::new("").unwrap();
            assert_eq!(
                add_patterns_to_fontset(empty.as_ptr(), QUERY_ALL_ID, &mut count, font_set),
                0
            );
            assert_eq!(count, 0);
            FcFontSetDestroy(font_set);
        }
    }

    #[test]
    fn query_by_id_and_count() {
        let font_path = std::path::Path::new("../test/no_family_name.ttf");
        if !font_path.exists() {
            return;
        }
        let c_path = CString::new(font_path.to_str().unwrap()).unwrap();
        unsafe {
            let font_set = FcFontSetCreate();
            let mut count: libc::c_int = -1;
            assert_eq!(
                add_patterns_to_fontset(c_path.as_ptr(), QUERY_ALL_ID, &mut count, font_set),
                1
            );
            assert_eq!(count, 1);
            assert_eq!((*font_set).nfont, 1);
            FcFontSetDestroy(font_set);

            // Null font_set still counts patterns and sets face count.
            count = -1;
            assert_eq!(
                add_patterns_to_fontset(c_path.as_ptr(), 0, &mut count, std::ptr::null_mut()),
                1
            );
            assert_eq!(count, 1);

            // Out-of-range face index returns 0 with count 0.
            count = -1;
            assert_eq!(
                add_patterns_to_fontset(c_path.as_ptr(), 1, &mut count, std::ptr::null_mut()),
                0
            );
            assert_eq!(count, 0);

            // Out-of-range instance on valid face 0 returns 0 with count 1.
            count = -1;
            assert_eq!(
                add_patterns_to_fontset(c_path.as_ptr(), 0x10000, &mut count, std::ptr::null_mut()),
                0
            );
            assert_eq!(count, 1);
        }
    }

    #[test]
    #[cfg(have_woff2)]
    fn decode_woff2_invalid_bytes() {
        assert!(crate::decode_woff2(b"not a woff2").is_none());
    }
}
