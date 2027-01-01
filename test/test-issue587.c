/* Copyright (C) 2027 fontconfig Authors */
/* SPDX-License-Identifier: HPND */
/*
 * Regression test for https://gitlab.freedesktop.org/fontconfig/fontconfig/-/issues/587
 *
 * Match scores became float in 2.19.0.  The scorer uses a large "no match"
 * sentinel (1e99) that exceeds FLT_MAX, so converting it to float raised
 * FE_OVERFLOW.  Most programs keep FP exceptions masked and never notice,
 * but a process that unmasks them crashes with SIGFPE (FPE_FLTOVF) on the
 * very first FcFontSetMatch(), because nearly every font fails the family
 * comparison and hits the sentinel.
 *
 * This unmasks the overflow trap the way such runtimes do, then runs a
 * match against a font set whose families do not match the query.  Before
 * the fix this raises SIGFPE; after it, the match completes normally.
 */
#ifdef HAVE_CONFIG_H
#  include "config.h"
#endif

/* feenableexcept() is a GNU extension declared behind _GNU_SOURCE. */
#ifndef _GNU_SOURCE
#  define _GNU_SOURCE
#endif

#include <fenv.h>
#include <stdio.h>
#include <stdlib.h>
#include <fontconfig/fontconfig.h>

static FcPattern *
make_font (const char *family)
{
    return FcPatternBuild (NULL,
                           FC_FAMILY, FcTypeString, family,
                           (char *)NULL);
}

int
main (void)
{
    FcFontSet *fs = NULL;
    FcFontSet *sets[1];
    FcPattern *pat = NULL;
    FcPattern *match = NULL;
    FcResult   result;
    int        ret = 1;

    if (!FcInit()) {
	fprintf (stderr, "FcInit failed\n");
	return 1;
    }

    /* A small font set; none of these families match the query below, so
     * every font exercises the "no match" family sentinel. */
    fs = FcFontSetCreate();
    if (!fs)
	goto bail;
    FcFontSetAdd (fs, make_font ("Alpha Sans"));
    FcFontSetAdd (fs, make_font ("Beta Serif"));
    FcFontSetAdd (fs, make_font ("Gamma Mono"));

    pat = FcPatternBuild (NULL,
                          FC_FAMILY, FcTypeString, "No Such Family",
                          (char *)NULL);
    if (!pat)
	goto bail;
    FcConfigSubstitute (NULL, pat, FcMatchPattern);
    FcDefaultSubstitute (pat);

    /* Arm FP traps the way e.g. a FreePascal runtime does at startup. */
#ifdef __GLIBC__
    feclearexcept (FE_ALL_EXCEPT);
    feenableexcept (FE_DIVBYZERO | FE_INVALID | FE_OVERFLOW);
#endif

    sets[0] = fs;
    /* Before the fix, the float conversion of the 1e99 sentinel raises
     * FE_OVERFLOW here and the process dies with SIGFPE. */
    match = FcFontSetMatch (NULL, sets, 1, pat, &result);

#ifdef __GLIBC__
    fedisableexcept (FE_DIVBYZERO | FE_INVALID | FE_OVERFLOW);
#endif

    if (!match) {
	fprintf (stderr, "FcFontSetMatch returned NULL\n");
	goto bail;
    }

    printf ("PASS\n");
    ret = 0;

bail:
    if (match)
	FcPatternDestroy (match);
    if (pat)
	FcPatternDestroy (pat);
    if (fs)
	FcFontSetDestroy (fs);
    FcFini();
    return ret;
}
