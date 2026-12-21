# Copyright (C) 2026 fontconfig Authors
# SPDX-License-Identifier: HPND

from pathlib import Path
import subprocess
import sys


def test_remove_last_char_on_page(tmp_path):
    """Removing a character must leave no empty page for the subset check."""
    generator = Path(__file__).resolve().parents[1] / "fc-lang" / "fc-lang.py"
    orth = tmp_path / "xx_yy.orth"

    def generate(text):
        orth.write_text(text, encoding="utf-8")
        return subprocess.check_output(
            [sys.executable, generator, orth.name], cwd=tmp_path, input=b""
        )

    assert generate("0041-0042\n0100\n-0042\n-0100\n") == generate("0041\n")
