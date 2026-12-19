#! /usr/bin/env python3
# Copyright (C) 2026 fontconfig Authors
# SPDX-License-Identifier: HPND

from fctest import FcTest
from pathlib import Path
import os
import pytest


@pytest.fixture
def fctest():
    return FcTest()


def compare_validate_backends(fctest, args):
    have_freetype = os.getenv("HAVE_FREETYPE", "1") != "0"

    fctest.with_fontations = have_freetype
    for ret_fontations, stdout_fontations, stderr_fontations in fctest.run_validate(args):
        pass

    if not have_freetype:
        return ret_fontations, stdout_fontations, stderr_fontations

    fctest.with_fontations = False
    for ret_ft, stdout_ft, stderr_ft in fctest.run_validate(args):
        pass

    assert ret_ft == ret_fontations, (
        f"Return codes must match: FreeType={ret_ft} ({stderr_ft}), "
        f"Fontations={ret_fontations} ({stderr_fontations})"
    )
    assert stdout_ft == stdout_fontations, (
        f"stdout must match:\nFreeType:\n{stdout_ft}\nFontations:\n{stdout_fontations}"
    )
    assert stderr_ft == stderr_fontations, (
        f"stderr must match:\nFreeType:\n{stderr_ft}\nFontations:\n{stderr_fontations}"
    )
    return ret_ft, stdout_ft, stderr_ft


def test_validate_satisfy_and_missing(fctest):
    font = fctest.convert_path(str(Path(fctest.srcdir) / "test" / "4x6.pcf"))

    ret, stdout, _ = compare_validate_backends(fctest, ["-l", "en", font])
    assert ret == 0
    assert stdout.strip() == f"{font}:0 Satisfy the coverage for en language"

    ret, stdout, _ = compare_validate_backends(fctest, ["-l", "ja", "-v", font])
    assert ret == 1
    lines = stdout.splitlines()
    assert lines[0].startswith(f"{font}:0 Missing ")
    assert any(line.startswith("  0x") for line in lines[1:])


def test_validate_index_and_errors(fctest):
    font = fctest.convert_path(str(Path(fctest.srcdir) / "test" / "no_family_name.ttf"))

    ret, stdout, _ = compare_validate_backends(fctest, ["-l", "en", "-i", "0", font])
    assert ret == 1
    assert stdout.strip().startswith(f"{font}:0 Missing ")

    ret, _, stderr = compare_validate_backends(fctest, ["-l", "en", "-i", "1", font])
    assert ret == 1
    assert "Unable to open" in stderr

    ret, _, stderr = compare_validate_backends(fctest, ["-l", "en", "-i", "-1", font])
    assert ret == 1
    assert "Unable to open" in stderr

    missing = fctest.convert_path(str(Path(fctest.srcdir) / "test" / "nonexistent.ttf"))
    ret, _, stderr = compare_validate_backends(fctest, ["-l", "en", missing])
    assert ret == 1
    assert "Unable to open" in stderr

    broken = fctest.convert_path(str(Path(fctest.srcdir) / "test" / "broken_cff_major.otf"))
    ret, _, stderr = compare_validate_backends(fctest, ["-l", "en", broken])
    assert ret == 1
    assert "Unable to open" in stderr


@pytest.mark.network
def test_validate_variable_font(fctest):
    roboto_flex = (
        Path(fctest.builddir)
        / "testfonts"
        / "roboto-flex-fonts/fonts/variable/RobotoFlex[GRAD,XOPQ,XTRA,YOPQ,YTAS,YTDE,YTFI,YTLC,YTUC,opsz,slnt,wdth,wght].ttf"
    )
    if not roboto_flex.exists():
        pytest.skip(f"Font file not found: {roboto_flex}")

    font = fctest.convert_path(str(roboto_flex))
    ret, stdout, _ = compare_validate_backends(fctest, ["-l", "en", font])
    assert ret == 0
    lines = stdout.strip().splitlines()
    assert len(lines) == 1, f"Expected single base face, got: {lines}"
    assert lines[0] == f"{font}:0 Satisfy the coverage for en language"


@pytest.mark.network
def test_validate_ttc(fctest):
    ttc = Path(fctest.builddir) / "testfonts" / "noto-cjk-20210501/NotoSansCJK-Regular.ttc"
    if not ttc.exists():
        pytest.skip(f"Font file not found: {ttc}")

    font = fctest.convert_path(str(ttc))
    ret, stdout, _ = compare_validate_backends(fctest, ["-l", "en", font])
    assert ret == 0
    lines = stdout.strip().splitlines()
    assert len(lines) > 1
    assert lines[0] == f"{font}:0 Satisfy the coverage for en language"
    assert lines[1] == f"{font}:1 Satisfy the coverage for en language"

    ret, stdout, _ = compare_validate_backends(fctest, ["-l", "en", "-i", "1", font])
    assert ret == 0
    assert stdout.strip() == f"{font}:1 Satisfy the coverage for en language"

    ret, _, stderr = compare_validate_backends(fctest, ["-l", "en", "-i", "99", font])
    assert ret == 1
    assert "Unable to open" in stderr
