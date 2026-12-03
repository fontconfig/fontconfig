/*
 * fontconfig/fc-fontations/fc_woff.c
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

#include "fc_woff.h"

#ifdef HAVE_ZLIB
#  include <limits.h>
#  define ZLIB_CONST
#  include <zlib.h>

bool
fc_woff_uncompress (const uint8_t *in_data,
                    size_t         in_length,
                    uint8_t       *out_data,
                    size_t         out_length)
{
    z_stream strm;
    int      ret;

    if (!in_data || !in_length || !out_data || !out_length)
	return false;
    if (in_length > UINT_MAX || out_length > UINT_MAX)
	return false;

    strm.zalloc = Z_NULL;
    strm.zfree = Z_NULL;
    strm.opaque = Z_NULL;
    strm.next_in = in_data;
    strm.avail_in = (uInt)in_length;
    strm.next_out = out_data;
    strm.avail_out = (uInt)out_length;

    if (inflateInit (&strm) != Z_OK)
	return false;

    ret = inflate (&strm, Z_FINISH);
    inflateEnd (&strm);

    return ret == Z_STREAM_END && strm.total_out == out_length;
}
#endif
