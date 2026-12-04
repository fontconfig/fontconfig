# Copyright (C) 2026 fontconfig Authors
# SPDX-License-Identifier: HPND

from fctest import FcTest, FcTestFont
from pathlib import Path
from tempfile import TemporaryDirectory
import hashlib
import os
import pytest
import shutil
import sys

pytestmark = pytest.mark.skipif(
    sys.platform == "win32" or bool(os.getenv("EXEEXT")),
    reason="legacy .uuid fallback is not used on Win32",
)


@pytest.fixture
def fctest():
    return FcTest()


@pytest.fixture
def fcfont():
    return FcTestFont()


def _prepare(fctest, fcfont, uuid):
    """Plant a cache for an unrelated directory and point the legacy
    .uuid fallback of an empty font directory at it.

    Returns the path of the empty font directory. Entries of the planted
    cache are reported relative to it, so it only has fonts in fc-list
    when its .uuid file is honored."""
    # The test relies on matching raw directory timestamps and on fontdir
    # not reusing an empty cache created before the test subdirectory exists.
    fctest.env.pop("SOURCE_DATE_EPOCH", None)
    fctest.setup()
    other = TemporaryDirectory(prefix="fontconfig.", suffix=".other")
    for f in fcfont.fonts:
        shutil.copy(f, other.name)
    for ret, stdout, stderr in fctest.run_cache([other.name]):
        assert ret == 0, stderr
    md5 = hashlib.md5(other.name.encode()).hexdigest()
    caches = [
        c
        for c in Path(fctest.cachedir.name).glob(f"{md5}-*.cache-*")
        if not c.is_symlink()
    ]
    assert len(caches) == 1, caches
    other_cache = caches[0]
    # Remove unrelated caches (including the empty fontdir cache written before
    # victim existed) so fc-list always scans fontdir and discovers victim.
    for c in Path(fctest.cachedir.name).glob("*.cache-*"):
        if c != other_cache:
            c.unlink()
    # <md5>-<arch>.cache-<N>; keep "-<arch>.cache-<N>".
    suffix = other_cache.name[32:]

    victim = Path(fctest.fontdir.name) / "victim"
    victim.mkdir()
    (victim / ".uuid").write_text(uuid)
    if "/" in uuid:
        (Path(fctest.cachedir.name) / uuid.split("/")[0]).mkdir()
    shutil.move(other_cache, Path(fctest.cachedir.name) / (uuid + suffix))
    st = Path(other.name).stat()
    os.utime(victim, ns=(st.st_atime_ns, st.st_mtime_ns))
    return victim, other


def _listed_files(fctest):
    files = []
    for ret, stdout, stderr in fctest.run_list(["--format=%{file}\n"]):
        assert ret == 0, stderr
        files += [line for line in stdout.splitlines() if line]
    return files


def test_uuid_fallback_valid_uuid(fctest, fcfont):
    # A well-formed legacy .uuid keeps working.
    victim, other = _prepare(fctest, fcfont, "7b1d5a3e-0c4f-4a2b-9d6e-1f2a3b4c5d6e")
    files = _listed_files(fctest)
    assert any(f.startswith(str(victim)) for f in files), files


@pytest.mark.parametrize(
    "uuid",
    [
        "x/../abcd",
        "x/../7b1d5a3e-0c4f-4a2b-9d6e-1f2a3b4",
        "7b1d5a3e-0c4f-4a2b-9d6e-1f2a3b4c5d6",
        "7b1d5a3e-0c4f-4a2b-9d6e-1f2a3b4c5d6g",
        "7b1d5a3e00c4f-4a2b-9d6e-1f2a3b4c5d6e",
    ],
)
def test_uuid_fallback_rejects_malformed_uuid(fctest, fcfont, uuid):
    victim, other = _prepare(fctest, fcfont, uuid)
    files = _listed_files(fctest)
    assert not any(f.startswith(str(victim)) for f in files), files
