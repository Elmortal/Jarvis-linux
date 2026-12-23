"""Поиск библиотек, которых не хватает окну."""

import shutil
import subprocess
from pathlib import Path

import pytest

from jarvis import window


@pytest.mark.skipif(not shutil.which("gcc") or not Path("/lib64/ld-linux-x86-64.so.2").exists(), reason="нужны gcc и glibc")
def test_names_every_missing_library(tmp_path):
    (tmp_path / "a.c").write_text("int a(void) { return 1; }")
    libs = ["libjarvisone.so", "libjarvistwo.so"]
    for name in libs:
        subprocess.run(["gcc", "-shared", "-fPIC", f"-Wl,-soname,{name}.1", "-o", name, "a.c"], cwd=tmp_path, check=True)
    subprocess.run(["gcc", "-shared", "-fPIC", "-Wl,--no-as-needed", "-o", "plugin.so", "a.c", *libs], cwd=tmp_path, check=True)
    assert window.not_found([tmp_path / "plugin.so"]) == ["libjarvisone.so.1", "libjarvistwo.so.1"]
    assert window.not_found([Path("/lib64/ld-linux-x86-64.so.2")]) == []
