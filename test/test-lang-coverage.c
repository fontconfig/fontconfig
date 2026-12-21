/* Copyright (C) 2026 fontconfig Authors */
/* SPDX-License-Identifier: HPND */

#include <fontconfig/fontconfig.h>

#include <stdio.h>

int
main (void)
{
    FcPattern *pat;
    FcLangSet *langs;
    int        ret = 1;

    pat = FcIndexerQuery ((const FcChar8 *)FONTFILE, 0, NULL);
    if (!pat) {
	fprintf (stderr, "failed to query %s\n", FONTFILE);
	return 1;
    }

    /* 4x6.pcf covers French but lacks just U+02BB for Hawaiian. */
    if (FcPatternGetLangSet (pat, FC_LANG, 0, &langs) != FcResultMatch)
	fprintf (stderr, "missing language set\n");
    else if (FcLangSetHasLang (langs, (const FcChar8 *)"fr") != FcLangEqual)
	fprintf (stderr, "expected coverage for fr\n");
    else if (FcLangSetHasLang (langs, (const FcChar8 *)"haw") != FcLangDifferentLang)
	fprintf (stderr, "unexpected coverage for haw\n");
    else
	ret = 0;

    FcPatternDestroy (pat);
    FcFini();

    return ret;
}
