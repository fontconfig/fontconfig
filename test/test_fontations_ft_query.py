#! /usr/bin/env python3
# Copyright (C) 2025 Google LLC.
# SPDX-License-Identifier: HPND

from fctest import (
    FcTest,
    FcExternalTestFont,
    FcBrokenFont,
    FcType1TestFont,
    pytest_generate_tests,
)
from pathlib import Path
from enum import Enum
import os
import pytest


class RetCodeBehavior(Enum):
    MUST_BE_ZERO = 1
    MUST_MATCH = 2


@pytest.fixture
def fctest():
    return FcTest()


def compare_fontations_freetype(
    fctest, font_file, ret_code_behavior: RetCodeBehavior, extra_args=None
):
    font_path = Path(font_file)

    if not font_path.exists():
        # Skip if file missing
        pytest.skip(f"Font file not found: {font_file}")

    args = list(extra_args or []) + [font_file]
    have_freetype = os.getenv("HAVE_FREETYPE", "1") != "0"

    fctest.with_fontations = have_freetype
    for ret_fontations, stdout_fontations, stderr_fontations in fctest.run_query(args):
        if ret_code_behavior == RetCodeBehavior.MUST_BE_ZERO:
            assert ret_fontations == 0, stderr_fontations
        result_fontations = stdout_fontations.strip().splitlines()

    if not have_freetype:
        return result_fontations

    fctest.with_fontations = False
    for ret_ft, stdout_ft, stderr_ft in fctest.run_query(args):
        if ret_code_behavior == RetCodeBehavior.MUST_BE_ZERO:
            assert ret_ft == 0, stderr_ft
        result_freetype = stdout_ft.strip().splitlines()

    if ret_code_behavior == RetCodeBehavior.MUST_MATCH:
        assert ret_ft == ret_fontations, (
            f"Return codes must match. "
            f"Fontations: {ret_fontations} (stderr: {stderr_fontations}), "
            f"FreeType: {ret_ft} (stderr: {stderr_ft})"
        )

    assert (
        result_freetype == result_fontations
    ), f"FreeType and Fontations fc-query result must match. Fontations: {result_fontations}, FreeType: {result_freetype}"

    return result_fontations


def test_fontations_freetype_fcquery_equal(fctest, parametrized_external_font):
    fctest.logger.info(f'Testing with: {parametrized_external_font}')
    compare_fontations_freetype(
        fctest, parametrized_external_font, RetCodeBehavior.MUST_BE_ZERO)


@pytest.mark.parametrize("font_file", FcBrokenFont().fonts)
def test_fontations_freetype_fcquery_equal_broken_fonts(fctest, font_file):
    fctest.logger.info(
        f'Testing for FreeType equivalence with intentionally broken font: {font_file}')
    compare_fontations_freetype(fctest, font_file, RetCodeBehavior.MUST_MATCH)


def test_fontations_freetype_fcquery_equal_bitmap_only_truetype(fctest):
    # Has EBDT bitmaps, and .notdef is the only glyph with an outline.
    font_file = str(Path(fctest.srcdir) / "test" / "bitmap_only.ttf")
    result = compare_fontations_freetype(
        fctest, font_file, RetCodeBehavior.MUST_BE_ZERO)
    assert "\tscalable: False(s)" in result


type1_fonts = FcType1TestFont().fonts
@pytest.mark.parametrize(
    "font_file",
    type1_fonts
    if type1_fonts
    else [
        pytest.param(
            None,
            marks=pytest.mark.skip(reason="No Type 1 test fonts found"),
        )
    ],
)
def test_fontations_freetype_fcquery_equal_type1(fctest, font_file):
    if not font_file:
        pytest.skip("No Type 1 test fonts found")
    fctest.logger.info(
        f'Testing for FreeType equivalence with Type 1 font: {font_file}')
    compare_fontations_freetype(fctest, font_file, RetCodeBehavior.MUST_BE_ZERO)


def test_fontations_freetype_fcquery_equal_bitmap(fctest, parametrized_bitmap_font):
    if not parametrized_bitmap_font:
        pytest.skip("No bitmap test fonts found")
    fctest.logger.info(
        f'Testing for FreeType equivalence with bitmap font: {parametrized_bitmap_font}')
    compare_fontations_freetype(
        fctest, parametrized_bitmap_font, RetCodeBehavior.MUST_BE_ZERO)


def _compare_woff_equivalence(
    fctest, parametrized_external_font, suffix, wrapper_name, config_define
):
    config_h = Path(fctest.builddir) / "meson-config.h"
    if not config_h.exists():
        config_h = Path(fctest.builddir) / "config.h"
    if config_h.exists() and f"#define {config_define} 1" not in config_h.read_text():
        pytest.skip(f"{wrapper_name} decoding not enabled in build")

    woff_path = Path(parametrized_external_font).with_suffix(suffix)
    if not woff_path.exists():
        pytest.fail(f"{wrapper_name} font not found: {woff_path}")

    fctest.logger.info(f"Testing {wrapper_name} font equivalence: {woff_path}")
    result_woff = compare_fontations_freetype(
        fctest, str(woff_path), RetCodeBehavior.MUST_BE_ZERO
    )

    # Compare metadata between decoded WOFF/WOFF2 font and the uncompressed original font
    fctest.with_fontations = False
    for _, stdout_ttf, _ in fctest.run_query([parametrized_external_font]):
        result_ttf = stdout_ttf.strip().splitlines()

    wrapper_woff = [l.strip() for l in result_woff if l.strip().startswith("fontwrapper:")]
    wrapper_ttf = [l.strip() for l in result_ttf if l.strip().startswith("fontwrapper:")]
    assert len(wrapper_woff) > 0 and all(
        w == f'fontwrapper: "{wrapper_name}"(s)' for w in wrapper_woff
    ), f"Expected {wrapper_name} fontwrapper for {woff_path}, got: {wrapper_woff}"
    assert len(wrapper_ttf) == len(wrapper_woff) and all(
        t == 'fontwrapper: "SFNT"(s)' for t in wrapper_ttf
    ), f"Expected SFNT fontwrapper for {parametrized_external_font}, got: {wrapper_ttf}"

    filter_meta = lambda lines: [
        l for l in lines if not l.strip().startswith(("file:", "fontwrapper:"))
    ]
    assert filter_meta(result_woff) == filter_meta(result_ttf), (
        f"{wrapper_name} metadata must match uncompressed font metadata for {parametrized_external_font}"
    )


def test_fontations_freetype_fcquery_equal_woff(fctest, parametrized_external_font):
    _compare_woff_equivalence(
        fctest, parametrized_external_font, ".woff", "WOFF", "HAVE_ZLIB"
    )


def test_fontations_freetype_fcquery_equal_woff2(fctest, parametrized_external_font):
    _compare_woff_equivalence(
        fctest, parametrized_external_font, ".woff2", "WOFF2", "HAVE_LIBWOFF2DEC"
    )


@pytest.mark.parametrize(
    "face_id,behavior",
    [
        ("0", RetCodeBehavior.MUST_BE_ZERO),
        ("1", RetCodeBehavior.MUST_MATCH),
        ("0x10000", RetCodeBehavior.MUST_MATCH),
    ],
)
def test_fontations_freetype_fcquery_by_id_opentype(fctest, face_id, behavior):
    font_path = str(Path(fctest.srcdir) / "test" / "no_family_name.ttf")
    compare_fontations_freetype(fctest, font_path, behavior, extra_args=["-i", face_id])


@pytest.mark.network
@pytest.mark.parametrize(
    "face_id,behavior",
    [
        ("0", RetCodeBehavior.MUST_BE_ZERO),
        ("0x10000", RetCodeBehavior.MUST_BE_ZERO),
        ("0x40000", RetCodeBehavior.MUST_MATCH),
        ("0x80000000", RetCodeBehavior.MUST_BE_ZERO),
        ("0x1000000", RetCodeBehavior.MUST_MATCH),
    ],
)
def test_fontations_freetype_fcquery_by_id_variable(fctest, face_id, behavior):
    roboto_flex = str(
        Path(fctest.builddir)
        / "testfonts"
        / "roboto-flex-fonts/fonts/variable/RobotoFlex[GRAD,XOPQ,XTRA,YOPQ,YTAS,YTDE,YTFI,YTLC,YTUC,opsz,slnt,wdth,wght].ttf"
    )
    compare_fontations_freetype(
        fctest, roboto_flex, behavior, extra_args=["-i", face_id]
    )


@pytest.mark.network
@pytest.mark.parametrize(
    "face_id,behavior",
    [
        ("0", RetCodeBehavior.MUST_BE_ZERO),
        ("1", RetCodeBehavior.MUST_BE_ZERO),
        ("99", RetCodeBehavior.MUST_MATCH),
    ],
)
def test_fontations_freetype_fcquery_by_id_ttc(fctest, face_id, behavior):
    ttc_font = str(
        Path(fctest.builddir)
        / "testfonts"
        / "noto-cjk-20210501/NotoSansCJK-Regular.ttc"
    )
    compare_fontations_freetype(
        fctest,
        ttc_font,
        behavior,
        extra_args=["-i", face_id, "-f", "%{index}:%{family[0]}:%{style[0]}\n"],
    )


@pytest.mark.parametrize(
    "face_id,behavior",
    [
        ("0", RetCodeBehavior.MUST_BE_ZERO),
        ("1", RetCodeBehavior.MUST_MATCH),
        ("0x10000", RetCodeBehavior.MUST_MATCH),
    ],
)
def test_fontations_freetype_fcquery_by_id_type1(fctest, face_id, behavior):
    if not type1_fonts:
        pytest.skip("No Type 1 test fonts found")
    compare_fontations_freetype(
        fctest, type1_fonts[0], behavior, extra_args=["-i", face_id]
    )


@pytest.mark.parametrize(
    "face_id,behavior",
    [
        ("0", RetCodeBehavior.MUST_BE_ZERO),
        ("1", RetCodeBehavior.MUST_MATCH),
        ("0x10000", RetCodeBehavior.MUST_MATCH),
    ],
)
def test_fontations_freetype_fcquery_by_id_pcf(fctest, face_id, behavior):
    font_path = str(Path(fctest.srcdir) / "test" / "4x6.pcf")
    compare_fontations_freetype(fctest, font_path, behavior, extra_args=["-i", face_id])


@pytest.mark.network
@pytest.mark.parametrize(
    "face_id,behavior",
    [
        ("0", RetCodeBehavior.MUST_BE_ZERO),
        ("1", RetCodeBehavior.MUST_MATCH),
        ("0x10000", RetCodeBehavior.MUST_MATCH),
    ],
)
def test_fontations_freetype_fcquery_by_id_bdf(fctest, face_id, behavior):
    font_path = str(Path(fctest.builddir) / "bitmaptestfonts" / "4x6.bdf")
    compare_fontations_freetype(fctest, font_path, behavior, extra_args=["-i", face_id])


@pytest.mark.network
@pytest.mark.parametrize(
    "face_id,behavior",
    [
        ("0", RetCodeBehavior.MUST_BE_ZERO),
        ("1", RetCodeBehavior.MUST_MATCH),
        ("0x10000", RetCodeBehavior.MUST_MATCH),
    ],
)
def test_fontations_freetype_fcquery_by_id_winfnt(fctest, face_id, behavior):
    font_path = str(Path(fctest.builddir) / "bitmaptestfonts" / "coure.fon")
    compare_fontations_freetype(fctest, font_path, behavior, extra_args=["-i", face_id])
