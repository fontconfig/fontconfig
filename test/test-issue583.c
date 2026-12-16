/* Copyright (C) 2026 fontconfig Authors */
/* SPDX-License-Identifier: HPND */
/*
 * Regression test for https://gitlab.freedesktop.org/fontconfig/fontconfig/-/issues/583
 *
 * Patterns read from a cache keep strings, charsets, langsets and ranges as
 * encoded offsets.  FcValueListEqual() used to pass those raw values straight
 * to FcValueEqual(), which dereferenced the offset as a pointer -- any
 * comparison that reached one of those types (e.g. FC_LANG) crashed.
 *
 * This builds a real cache, pulls a cache-backed pattern out of it with
 * FcCacheCopySet(), and compares it (both whole and subset) against a
 * canonicalized duplicate.  It must return equal, not segfault.
 */
#ifdef HAVE_CONFIG_H
#  include "config.h"
#endif
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <unistd.h>
#include <fontconfig/fontconfig.h>

#ifdef HAVE_MKDTEMP
#  define fc_mkdtemp mkdtemp
#else
static char *
fc_mkdtemp (char *t)
{
    if (!mktemp (t) || mkdir (t, 0700))
	return NULL;
    return t;
}
#endif

static FcBool
copy_file (const char *src, const char *dst)
{
    FILE  *in = fopen (src, "rb");
    FILE  *out = in ? fopen (dst, "wb") : NULL;
    char   buf[8192];
    size_t nr;
    FcBool ok = FcTrue;

    if (!in || !out)
	ok = FcFalse;
    else
	while ((nr = fread (buf, 1, sizeof (buf), in)) > 0)
	    if (fwrite (buf, 1, nr, out) != nr) {
		ok = FcFalse;
		break;
	    }
    if (in) fclose (in);
    if (out) fclose (out);
    return ok;
}

int
main (void)
{
    char         tmpl[] = "/tmp/fcissue583-XXXXXX";
    char        *base;
    FcChar8     *fontdir = NULL, *cachedir = NULL, *dst = NULL;
    char         doc[2048];
    FcConfig    *config = NULL;
    FcCache     *cache = NULL;
    FcFontSet   *set = NULL;
    FcPattern   *dup = NULL;
    FcObjectSet *os = NULL;
    int          ret = 1;

    base = fc_mkdtemp (tmpl);
    if (!base) {
	fprintf (stderr, "mkdtemp: %s\n", strerror (errno));
	return 1;
    }
    fontdir = FcStrBuildFilename ((const FcChar8 *)base, (const FcChar8 *)"fonts", NULL);
    cachedir = FcStrBuildFilename ((const FcChar8 *)base, (const FcChar8 *)"cache", NULL);
    if (!fontdir || !cachedir)
	goto bail;
    mkdir ((const char *)fontdir, 0755);
    mkdir ((const char *)cachedir, 0755);

    dst = FcStrBuildFilename (fontdir, (const FcChar8 *)"seed.pcf", NULL);
    if (!dst || !copy_file (FONTFILE, (const char *)dst)) {
	fprintf (stderr, "failed to seed font file\n");
	goto bail;
    }

    snprintf (doc, sizeof (doc),
              "<fontconfig>\n  <dir>%s</dir>\n  <cachedir>%s</cachedir>\n</fontconfig>\n",
              (const char *)fontdir, (const char *)cachedir);

    config = FcConfigCreate();
    if (!config || !FcConfigParseAndLoadFromMemory (config, (const FcChar8 *)doc, FcTrue)) {
	fprintf (stderr, "config setup failed\n");
	goto bail;
    }

    cache = FcDirCacheRead (fontdir, FcTrue, config);
    if (!cache) {
	fprintf (stderr, "FcDirCacheRead failed\n");
	goto bail;
    }
    /* FcCacheCopySet references the cache-backed patterns; their values still
     * carry encoded offsets. */
    set = FcCacheCopySet (cache);
    if (!set || set->nfont < 1) {
	fprintf (stderr, "FcCacheCopySet returned no fonts\n");
	goto bail;
    }

    /* FcPatternDuplicate canonicalizes, so dup holds real pointers while
     * set->fonts[0] holds offsets -- exactly the mix that crashed. */
    dup = FcPatternDuplicate (set->fonts[0]);
    os = FcObjectSetBuild (FC_LANG, (char *)NULL);
    if (!dup || !os) {
	fprintf (stderr, "allocation failed\n");
	goto bail;
    }

    /* These must not segfault and must report equal. */
    if (!FcPatternEqualSubset (set->fonts[0], dup, os)) {
	fprintf (stderr, "FcPatternEqualSubset(FC_LANG) reported not equal\n");
	goto bail;
    }
    if (!FcPatternEqual (set->fonts[0], dup)) {
	fprintf (stderr, "FcPatternEqual reported not equal\n");
	goto bail;
    }

    printf ("PASS\n");
    ret = 0;

bail:
    if (os) FcObjectSetDestroy (os);
    if (dup) FcPatternDestroy (dup);
    if (set) FcFontSetDestroy (set);
    if (cache) FcDirCacheUnload (cache);
    if (config) FcConfigDestroy (config);
    if (dst) {
	unlink ((const char *)dst);
	FcStrFree (dst);
    }
    if (fontdir) {
	rmdir ((const char *)fontdir);
	FcStrFree (fontdir);
    }
    if (cachedir) {
	/* cache files live here; best-effort cleanup */
	FcStrFree (cachedir);
    }
    if (base) rmdir (base);
    FcFini();
    return ret;
}
