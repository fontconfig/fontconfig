/* Copyright (C) 2026 fontconfig Authors */
/* SPDX-License-Identifier: HPND */
#ifdef HAVE_CONFIG_H
#  include <config.h>
#endif

#include <fontconfig/fontconfig.h>

#include <stdio.h>
#include <stdlib.h>
#include <time.h>

static long long
now_ns (void)
{
    struct timespec ts;
    clock_gettime (CLOCK_MONOTONIC, &ts);
    return (long long)ts.tv_sec * 1000000000LL + ts.tv_nsec;
}

static int
test_correctness (FcPattern *pat)
{
    FcFontSet       *sets[2];
    int              nsets = 0;
    FcResult         result;
    FcFontSet       *sorted;
    FcSortedFontSet *sset;
    FcFontSet       *s;
    int              i;

    s = FcConfigGetFonts (NULL, FcSetSystem);
    if (s)
	sets[nsets++] = s;
    s = FcConfigGetFonts (NULL, FcSetApplication);
    if (s)
	sets[nsets++] = s;

    if (!nsets) {
	fprintf (stderr, "No font sets available\n");
	return 0;
    }

    sorted = FcFontSetSort (NULL, sets, nsets, pat, FcFalse, NULL, &result);
    if (!sorted) {
	fprintf (stderr, "FcFontSetSort returned NULL\n");
	return 0;
    }

    sset = FcSortedFontSetCreate (NULL, sets, nsets, pat);
    if (!sset) {
	fprintf (stderr, "FcSortedFontSetCreate returned NULL\n");
	FcFontSetSortDestroy (sorted);
	return 0;
    }

    for (i = 0; i < sorted->nfont; i++) {
	FcPattern *expected = sorted->fonts[i];
	FcPattern *got = FcSortedFontSetMatch (sset, i);
	FcChar8   *expected_file = NULL, *got_file = NULL;
	int        expected_index = 0, got_index = 0;

	if (!got) {
	    fprintf (stderr, "FcSortedFontSetMatch returned NULL at pos %d\n", i);
	    FcSortedFontSetDestroy (sset);
	    FcFontSetSortDestroy (sorted);
	    return 0;
	}

	FcPatternGetString (expected, FC_FILE, 0, &expected_file);
	FcPatternGetString (got, FC_FILE, 0, &got_file);
	FcPatternGetInteger (expected, FC_INDEX, 0, &expected_index);
	FcPatternGetInteger (got, FC_INDEX, 0, &got_index);

	if (expected != got) {
	    fprintf (stderr,
	             "Mismatch at position %d:\n"
	             "  FcFontSetSort:          %s:%d\n"
	             "  FcSortedFontSetMatch:   %s:%d\n",
	             i,
	             expected_file ? (char *)expected_file : "(none)",
	             expected_index,
	             got_file ? (char *)got_file : "(none)",
	             got_index);
	    FcSortedFontSetDestroy (sset);
	    FcFontSetSortDestroy (sorted);
	    return 0;
	}
    }

    if (FcSortedFontSetMatch (sset, sorted->nfont) != NULL) {
	fprintf (stderr, "FcSortedFontSetMatch should return NULL past end\n");
	FcSortedFontSetDestroy (sset);
	FcFontSetSortDestroy (sorted);
	return 0;
    }

    printf ("  Verified %d positions match FcFontSetSort\n", sorted->nfont);

    FcSortedFontSetDestroy (sset);
    FcFontSetSortDestroy (sorted);

    return 1;
}

static void
test_performance (FcPattern *pat, int npositions)
{
    FcFontSet *sets[2];
    int        nsets = 0;
    long long  t0, t1, t2;
    FcResult   result;
    FcFontSet *s;
    int        i;

    s = FcConfigGetFonts (NULL, FcSetSystem);
    if (s)
	sets[nsets++] = s;
    s = FcConfigGetFonts (NULL, FcSetApplication);
    if (s)
	sets[nsets++] = s;

    if (!nsets)
	return;

    t0 = now_ns();
    for (i = 0; i < 100; i++) {
	FcFontSet *sorted = FcFontSetSort (NULL, sets, nsets, pat,
	                                   FcFalse, NULL, &result);
	if (sorted)
	    FcFontSetSortDestroy (sorted);
    }
    t1 = now_ns();

    for (i = 0; i < 100; i++) {
	FcSortedFontSet *sset = FcSortedFontSetCreate (NULL, sets, nsets, pat);
	if (sset) {
	    int j;
	    for (j = 0; j < npositions; j++)
		FcSortedFontSetMatch (sset, j);
	    FcSortedFontSetDestroy (sset);
	}
    }
    t2 = now_ns();

    printf ("  FcFontSetSort (full):         %8.3f ms\n",
            (t1 - t0) / 100.0 / 1e6);
    printf ("  FcSortedFontSet (%d pos):  %8.3f ms\n",
            npositions, (t2 - t1) / 100.0 / 1e6);

    if (t2 - t1 < t1 - t0)
	printf ("  FcSortedFontSet is %.1fx faster\n",
	        (double)(t1 - t0) / (double)(t2 - t1));
    else
	printf ("  (no speedup observed -- may need more fonts)\n");
}

int
main (void)
{
    FcPattern *pat;

    if (!FcInit()) {
	fprintf (stderr, "FcInit failed\n");
	return 1;
    }

    pat = FcNameParse ((const FcChar8 *)"sans-serif");
    FcConfigSubstitute (NULL, pat, FcMatchPattern);
    FcDefaultSubstitute (pat);

    printf ("Correctness test...\n");
    if (!test_correctness (pat)) {
	fprintf (stderr, "FAIL: correctness\n");
	FcPatternDestroy (pat);
	return 1;
    }
    printf ("  PASS\n");

    printf ("Performance comparison: FcFontMatch...\n");
    {
	long long t0, t1;
	int       i;

	t0 = now_ns();
	for (i = 0; i < 100; i++) {
	    FcResult   result;
	    FcPattern *match = FcFontMatch (NULL, pat, &result);
	    if (match)
		FcPatternDestroy (match);
	}
	t1 = now_ns();
	printf ("  FcFontMatch:                  %8.3f ms\n",
	        (t1 - t0) / 100.0 / 1e6);
    }

    printf ("Performance comparison (1 position)...\n");
    test_performance (pat, 1);

    printf ("Performance comparison (5 positions)...\n");
    test_performance (pat, 5);

    FcPatternDestroy (pat);
    FcFini();

    return 0;
}
