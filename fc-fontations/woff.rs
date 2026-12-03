/*
 * fontconfig/fc-fontations/woff.rs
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

extern "C" {
    fn fc_woff_uncompress(
        in_data: *const u8,
        in_length: usize,
        out_data: *mut u8,
        out_length: usize,
    ) -> bool;
}

const WOFF_SIGNATURE: &[u8; 4] = b"wOFF";
const TTC_TAG: u32 = u32::from_be_bytes(*b"ttcf");
const WOFF_HEADER_SIZE: usize = 44;
const WOFF_TABLE_DIR_ENTRY_SIZE: usize = 20;
const SFNT_HEADER_SIZE: usize = 12;
const SFNT_TABLE_DIR_ENTRY_SIZE: usize = 16;
const MAX_WOFF_DECODE_SIZE: usize = 24 * 1024 * 1024; // 24 MB

struct WoffTableEntry {
    tag: u32,
    offset: usize,
    comp_length: usize,
    orig_length: usize,
    orig_checksum: u32,
}

fn read_u16_be(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice: [u8; 2] = bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?;
    Some(u16::from_be_bytes(slice))
}

fn read_u32_be(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice: [u8; 4] = bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_be_bytes(slice))
}

fn align4(len: usize) -> Option<usize> {
    Some(len.checked_add(3)? & !3)
}

/// Decodes a WOFF 1.0 font container into an uncompressed SFNT buffer.
///
/// Validates header fields, table bounds, and decompressed sizes per the
/// W3C WOFF 1.0 specification and returns `None` on invalid or oversized input.
pub fn decode_woff(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < WOFF_HEADER_SIZE || !bytes.starts_with(WOFF_SIGNATURE) {
        return None;
    }

    let flavor = read_u32_be(bytes, 4)?;
    let woff_length = read_u32_be(bytes, 8)? as usize;
    let num_tables = read_u16_be(bytes, 12)?;
    let reserved = read_u16_be(bytes, 14)?;
    let total_sfnt_size = read_u32_be(bytes, 16)? as usize;

    if flavor == TTC_TAG || reserved != 0 || num_tables == 0 {
        return None;
    }
    if woff_length != bytes.len() {
        return None;
    }
    if total_sfnt_size > MAX_WOFF_DECODE_SIZE || total_sfnt_size % 4 != 0 {
        return None;
    }

    let num_tables_usize = num_tables as usize;
    let woff_dir_end =
        WOFF_HEADER_SIZE.checked_add(num_tables_usize.checked_mul(WOFF_TABLE_DIR_ENTRY_SIZE)?)?;
    if woff_dir_end > woff_length {
        return None;
    }

    let sfnt_data_start =
        SFNT_HEADER_SIZE.checked_add(num_tables_usize.checked_mul(SFNT_TABLE_DIR_ENTRY_SIZE)?)?;
    if sfnt_data_start > total_sfnt_size {
        return None;
    }

    let entry_selector = (u16::BITS - 1 - num_tables.leading_zeros()) as u16;
    let max_pow2 = 1u16 << entry_selector;
    let search_range = max_pow2.checked_mul(16)?;
    let range_shift = num_tables.checked_mul(16)?.checked_sub(search_range)?;

    let mut entries = Vec::with_capacity(num_tables_usize);
    let mut expected_sfnt_size = sfnt_data_start;

    for i in 0..num_tables_usize {
        let entry_off = WOFF_HEADER_SIZE + i * WOFF_TABLE_DIR_ENTRY_SIZE;
        let tag = read_u32_be(bytes, entry_off)?;
        let offset = read_u32_be(bytes, entry_off + 4)? as usize;
        let comp_length = read_u32_be(bytes, entry_off + 8)? as usize;
        let orig_length = read_u32_be(bytes, entry_off + 12)? as usize;
        let orig_checksum = read_u32_be(bytes, entry_off + 16)?;

        if comp_length > orig_length {
            return None;
        }
        if offset < woff_dir_end || offset % 4 != 0 {
            return None;
        }
        let comp_end = offset.checked_add(comp_length)?;
        if comp_end > woff_length {
            return None;
        }

        let padded_orig = align4(orig_length)?;
        expected_sfnt_size = expected_sfnt_size.checked_add(padded_orig)?;
        if expected_sfnt_size > total_sfnt_size {
            return None;
        }

        entries.push(WoffTableEntry {
            tag,
            offset,
            comp_length,
            orig_length,
            orig_checksum,
        });
    }

    if expected_sfnt_size != total_sfnt_size {
        return None;
    }

    entries.sort_by_key(|e| e.tag);

    let mut sfnt = vec![0u8; total_sfnt_size];
    sfnt[0..4].copy_from_slice(&flavor.to_be_bytes());
    sfnt[4..6].copy_from_slice(&num_tables.to_be_bytes());
    sfnt[6..8].copy_from_slice(&search_range.to_be_bytes());
    sfnt[8..10].copy_from_slice(&entry_selector.to_be_bytes());
    sfnt[10..12].copy_from_slice(&range_shift.to_be_bytes());

    let mut table_offset = sfnt_data_start;
    for (i, entry) in entries.iter().enumerate() {
        let rec_off = SFNT_HEADER_SIZE + i * SFNT_TABLE_DIR_ENTRY_SIZE;
        let table_offset_u32 = u32::try_from(table_offset).ok()?;
        let orig_length_u32 = u32::try_from(entry.orig_length).ok()?;

        sfnt[rec_off..rec_off + 4].copy_from_slice(&entry.tag.to_be_bytes());
        sfnt[rec_off + 4..rec_off + 8].copy_from_slice(&entry.orig_checksum.to_be_bytes());
        sfnt[rec_off + 8..rec_off + 12].copy_from_slice(&table_offset_u32.to_be_bytes());
        sfnt[rec_off + 12..rec_off + 16].copy_from_slice(&orig_length_u32.to_be_bytes());

        if entry.orig_length > 0 {
            let src = &bytes[entry.offset..entry.offset + entry.comp_length];
            let dst = &mut sfnt[table_offset..table_offset + entry.orig_length];
            if entry.comp_length == entry.orig_length {
                dst.copy_from_slice(src);
            } else {
                let ok = unsafe {
                    fc_woff_uncompress(src.as_ptr(), src.len(), dst.as_mut_ptr(), dst.len())
                };
                if !ok {
                    return None;
                }
            }
        }

        table_offset += align4(entry.orig_length)?;
    }

    Some(sfnt)
}

#[cfg(test)]
mod test {
    use super::*;

    fn build_woff(flavor: u32, tables: &[(&[u8; 4], &[u8], usize, u32)]) -> Vec<u8> {
        let num_tables = tables.len() as u16;
        let dir_end = WOFF_HEADER_SIZE + tables.len() * WOFF_TABLE_DIR_ENTRY_SIZE;
        let mut total_sfnt_size = SFNT_HEADER_SIZE + tables.len() * SFNT_TABLE_DIR_ENTRY_SIZE;
        let mut woff_data = Vec::new();
        let mut dir_entries = Vec::new();

        for (tag, payload, orig_len, checksum) in tables {
            let offset = dir_end + woff_data.len();
            dir_entries.push((tag, offset as u32, payload.len() as u32, *orig_len as u32, *checksum));
            woff_data.extend_from_slice(payload);
            while woff_data.len() % 4 != 0 {
                woff_data.push(0);
            }
            total_sfnt_size += (*orig_len + 3) & !3;
        }

        let total_woff_len = (dir_end + woff_data.len()) as u32;
        let mut out = Vec::with_capacity(total_woff_len as usize);
        out.extend_from_slice(WOFF_SIGNATURE);
        out.extend_from_slice(&flavor.to_be_bytes());
        out.extend_from_slice(&total_woff_len.to_be_bytes());
        out.extend_from_slice(&num_tables.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes()); // reserved
        out.extend_from_slice(&(total_sfnt_size as u32).to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes()); // majorVersion
        out.extend_from_slice(&0u16.to_be_bytes()); // minorVersion
        out.extend_from_slice(&[0u8; 20]); // meta + priv fields

        for (tag, offset, comp_len, orig_len, checksum) in dir_entries {
            out.extend_from_slice(*tag);
            out.extend_from_slice(&offset.to_be_bytes());
            out.extend_from_slice(&comp_len.to_be_bytes());
            out.extend_from_slice(&orig_len.to_be_bytes());
            out.extend_from_slice(&checksum.to_be_bytes());
        }
        out.extend_from_slice(&woff_data);
        out
    }

    #[test]
    fn decode_woff_invalid_bytes() {
        assert!(decode_woff(b"not a woff").is_none());
        assert!(decode_woff(b"wOFF").is_none());
    }

    #[test]
    fn decode_woff_uncompressed_table() {
        let table_data = b"hello";
        let woff = build_woff(0x00010000, &[(b"head", table_data, table_data.len(), 0x12345678)]);
        let sfnt = decode_woff(&woff).expect("valid uncompressed WOFF should decode");

        // 12-byte header + 16-byte directory + 8-byte padded table = 36 bytes
        assert_eq!(sfnt.len(), 36);
        assert_eq!(&sfnt[0..4], &0x00010000u32.to_be_bytes());
        assert_eq!(&sfnt[4..6], &1u16.to_be_bytes()); // numTables
        assert_eq!(&sfnt[6..8], &16u16.to_be_bytes()); // searchRange
        assert_eq!(&sfnt[8..10], &0u16.to_be_bytes()); // entrySelector
        assert_eq!(&sfnt[10..12], &0u16.to_be_bytes()); // rangeShift
        assert_eq!(&sfnt[12..16], b"head");
        assert_eq!(&sfnt[16..20], &0x12345678u32.to_be_bytes());
        assert_eq!(&sfnt[20..24], &28u32.to_be_bytes()); // offset
        assert_eq!(&sfnt[24..28], &5u32.to_be_bytes()); // length
        assert_eq!(&sfnt[28..33], b"hello");
        assert_eq!(&sfnt[33..36], &[0, 0, 0]);
    }

    #[test]
    fn decode_woff_compressed_table() {
        // zlib.compress(b"A" * 64)
        const COMPRESSED_64_A: &[u8] = &[
            0x78, 0x9c, 0x73, 0x74, 0xa4, 0x0c, 0x00, 0x00, 0x10, 0x7e, 0x10, 0x41,
        ];
        let woff = build_woff(
            u32::from_be_bytes(*b"OTTO"),
            &[
                (b"name", b"test", 4, 0x11223344),
                (b"CFF ", COMPRESSED_64_A, 64, 0xdeadbeef),
            ],
        );
        let sfnt = decode_woff(&woff).expect("valid compressed WOFF should decode");

        // Tables should be sorted by tag ("CFF " before "name").
        assert_eq!(sfnt.len(), 12 + 32 + 64 + 4);
        assert_eq!(&sfnt[0..4], b"OTTO");
        assert_eq!(&sfnt[4..6], &2u16.to_be_bytes()); // numTables
        assert_eq!(&sfnt[6..8], &32u16.to_be_bytes()); // searchRange
        assert_eq!(&sfnt[8..10], &1u16.to_be_bytes()); // entrySelector
        assert_eq!(&sfnt[10..12], &0u16.to_be_bytes()); // rangeShift
        assert_eq!(&sfnt[12..16], b"CFF ");
        assert_eq!(&sfnt[28..32], b"name");
        assert_eq!(&sfnt[44..108], &[b'A'; 64]);
        assert_eq!(&sfnt[108..112], b"test");
    }

    #[test]
    fn decode_woff_rejects_malformed_headers() {
        let valid = build_woff(0x00010000, &[(b"head", b"abcd", 4, 0)]);

        // Non-zero reserved field
        let mut bad_reserved = valid.clone();
        bad_reserved[15] = 1;
        assert!(decode_woff(&bad_reserved).is_none());

        // Length mismatch
        let mut bad_length = valid.clone();
        bad_length.push(0);
        assert!(decode_woff(&bad_length).is_none());

        // TTC flavor rejected
        let bad_flavor = build_woff(TTC_TAG, &[(b"head", b"abcd", 4, 0)]);
        assert!(decode_woff(&bad_flavor).is_none());

        // Corrupt compressed payload
        let bad_zlib = build_woff(0x00010000, &[(b"head", b"badzlib", 64, 0)]);
        assert!(decode_woff(&bad_zlib).is_none());

        // Decompressed size shorter than origLength
        const COMPRESSED_64_A: &[u8] = &[
            0x78, 0x9c, 0x73, 0x74, 0xa4, 0x0c, 0x00, 0x00, 0x10, 0x7e, 0x10, 0x41,
        ];
        let short_inflate = build_woff(0x00010000, &[(b"head", COMPRESSED_64_A, 128, 0)]);
        assert!(decode_woff(&short_inflate).is_none());

        // compLength > origLength
        let mut bad_comp = valid.clone();
        bad_comp[44 + 12..44 + 16].copy_from_slice(&2u32.to_be_bytes());
        assert!(decode_woff(&bad_comp).is_none());
    }
}
