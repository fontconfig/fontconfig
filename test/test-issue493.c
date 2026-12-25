/* Copyright (C) 2026 fontconfig Authors */
/* SPDX-License-Identifier: HPND */
/*
 * Regression test for https://gitlab.freedesktop.org/fontconfig/fontconfig/-/issues/493
 * (and the #573 symptom).
 *
 * A font indexer that cannot decode a font format (e.g. a build without WOFF2
 * support) may still write a cache entry carrying only :fontwrapper=... with no
 * family and no charset.  A pattern with neither a family nor a charset skips
 * every scoring path in FcCompare(), so it scores a perfect 0 and wins as the
 * best match for generic families such as sans-serif -- poisoning every other
 * fontconfig instance that trusts the same-version cache.
 *
 * FcConfigAddCache() must refuse to admit such decode-failed stubs into the
 * font set.  This test builds a real directory cache, injects a
 * family-less/charset-less stub into it, writes it out, then loads it back
 * through the normal config path and asserts that the stub never appears in the
 * system font set while the legitimately-scanned font does.
 */
#ifdef HAVE_CONFIG_H
#  include "config.h"
#endif
#include "fcint.h"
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

/* Does the system font set contain a font whose FC_FILE basename matches? */
static FcBool
set_has_file (FcConfig *config, const char *basename)
{
    FcFontSet *fs = FcConfigGetFonts (config, FcSetSystem);
    int        i;

    if (!fs)
	return FcFalse;
    for (i = 0; i < fs->nfont; i++) {
	FcChar8 *file = NULL;
	if (FcPatternGetString (fs->fonts[i], FC_FILE, 0, &file) == FcResultMatch &&
	    file) {
	    const char *slash = strrchr ((const char *)file, '/');
	    const char *base = slash ? slash + 1 : (const char *)file;
	    if (strcmp (base, basename) == 0)
		return FcTrue;
	}
    }
    return FcFalse;
}

int
main (void)
{
    char       tmpl[] = "/tmp/fcissue493-XXXXXX";
    char      *base;
    FcChar8   *fontdir = NULL, *cachedir = NULL, *seed = NULL, *poison = NULL;
    char       doc[2048];
    FcConfig  *config = NULL;
    FcFontSet *fs = NULL;
    FcStrSet  *dirs = NULL;
    FcCache   *cache = NULL;
    FcPattern *stub = NULL;
    struct stat st;
    int        ret = 1;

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

    /* A real font so the directory has a legitimate, scannable entry. */
    seed = FcStrBuildFilename (fontdir, (const FcChar8 *)"seed.pcf", NULL);
    if (!seed || !copy_file (FONTFILE, (const char *)seed)) {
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

    /* Scan the directory, then inject a decode-failed stub and build a cache
     * that contains both.  The stub references a .woff2 that is never created
     * on disk -- exactly like a cache written by a WOFF2-incapable indexer. */
    fs = FcFontSetCreate();
    dirs = FcStrSetCreateEx (FCSS_GROW_BY_64);
    if (!fs || !dirs)
	goto bail;
    if (FcStatChecksum (fontdir, &st) < 0) {
	fprintf (stderr, "FcStatChecksum failed\n");
	goto bail;
    }
    if (!FcDirScanConfig (fs, dirs, fontdir, FcTrue, config)) {
	fprintf (stderr, "FcDirScanConfig failed\n");
	goto bail;
    }
    if (fs->nfont < 1) {
	fprintf (stderr, "scan produced no fonts\n");
	goto bail;
    }

    poison = FcStrBuildFilename (fontdir, (const FcChar8 *)"poison.woff2", NULL);
    stub = FcPatternCreate();
    if (!poison || !stub)
	goto bail;
    FcPatternAddString (stub, FC_FILE, poison);
    FcPatternAddString (stub, FC_FONT_WRAPPER, (const FcChar8 *)"WOFF2");
    /* deliberately: no FC_FAMILY, no FC_CHARSET */
    if (!FcFontSetAdd (fs, stub)) {
	fprintf (stderr, "failed to add stub\n");
	goto bail;
    }
    stub = NULL; /* owned by fs now */

    cache = FcDirCacheBuild (fs, fontdir, &st, dirs);
    if (!cache || !FcDirCacheWrite (cache, config)) {
	fprintf (stderr, "cache build/write failed\n");
	goto bail;
    }
    FcDirCacheUnload (cache);
    cache = NULL;
    FcFontSetDestroy (fs);
    fs = NULL;
    FcConfigDestroy (config);
    config = NULL;

    /* Load the poisoned cache back through the normal config path. */
    config = FcConfigCreate();
    if (!config || !FcConfigParseAndLoadFromMemory (config, (const FcChar8 *)doc, FcTrue)) {
	fprintf (stderr, "config reload failed\n");
	goto bail;
    }
    if (!FcConfigBuildFonts (config)) {
	fprintf (stderr, "FcConfigBuildFonts failed\n");
	goto bail;
    }

    if (!set_has_file (config, "seed.pcf")) {
	fprintf (stderr, "FAIL: legitimate font was dropped\n");
	goto bail;
    }
    if (set_has_file (config, "poison.woff2")) {
	fprintf (stderr, "FAIL: decode-failed stub was admitted into the font set\n");
	goto bail;
    }

    printf ("PASS\n");
    ret = 0;

bail:
    if (stub) FcPatternDestroy (stub);
    if (cache) FcDirCacheUnload (cache);
    if (fs) FcFontSetDestroy (fs);
    if (dirs) FcStrSetDestroy (dirs);
    if (config) FcConfigDestroy (config);
    if (seed) {
	unlink ((const char *)seed);
	FcStrFree (seed);
    }
    if (poison) FcStrFree (poison);
    if (fontdir) {
	rmdir ((const char *)fontdir);
	FcStrFree (fontdir);
    }
    if (cachedir)
	FcStrFree (cachedir);
    if (base) rmdir (base);
    FcFini();
    return ret;
}
