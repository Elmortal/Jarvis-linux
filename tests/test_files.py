"""Согласованность частей между собой и файлы, которые программа создаёт."""

import json
import re
import sys
import zipfile
from pathlib import Path
from xml.etree import ElementTree

import pytest

from jarvis import catalog, config, docs, info, models, obs, server, voice
from jarvis.actions import ACTIONS

WEB = Path(server.WEB)


def test_every_builtin_command_is_valid(a):
    assert a.problems == []
    assert len(a.commands) > 150


def test_settings_used_by_ui_exist():
    js = (WEB / "app.js").read_text(encoding="utf-8")
    known = config.Settings(Path("/nonexistent"))
    used = set(re.findall(r'\b(?:sw|txt|sel|num|range|pick|setting)\("([a-z_]+\.[a-z_.]+)"', js))
    assert len(used) > 15
    assert not [k for k in used if known.get(k) is None]


def test_icons_used_by_ui_exist():
    have = set(re.findall(r'id="([a-z0-9-]+)"', (WEB / "icons.svg").read_text(encoding="utf-8")))
    js = (WEB / "app.js").read_text(encoding="utf-8") + (WEB / "remote.html").read_text(encoding="utf-8")
    used = set(re.findall(r'\bicon(?:Btn)?\("([a-z0-9-]+)"', js)) | set(re.findall(r'name: "([a-z0-9-]+)"', js))
    assert used and used <= have, used - have


def test_optional_arguments_name_real_actions():
    assert server._OPTIONAL_ARG <= set(ACTIONS)


def test_models_are_described_completely():
    for m in models.MODELS.values():
        assert m.title and m.kind in ("vad", "stt", "tts")


def test_docx(tmp_path):
    path = tmp_path / "a.docx"
    docs.write_docx(path, "# Заявление\n\nПрошу <отпуск> & **срочно**\n\n- раз\n- два")
    with zipfile.ZipFile(path) as z:
        for name in z.namelist():
            ElementTree.fromstring(z.read(name))
        text = "".join(ElementTree.fromstring(z.read("word/document.xml")).itertext())
    assert "Прошу <отпуск> & срочно" in text and "**" not in text


def test_xlsx(tmp_path):
    path = tmp_path / "a.xlsx"
    docs.write_xlsx(path, [["Статья", "Сумма"], ["Еда & дом", 1200], ["Итого", "=SUM(B2:B2)"]])
    with zipfile.ZipFile(path) as z:
        for name in z.namelist():
            ElementTree.fromstring(z.read(name))
        sheet = z.read("xl/worksheets/sheet1.xml").decode()
    assert "<v>1200</v>" in sheet and "<f>SUM(B2:B2)</f>" in sheet


def test_desktop_file(tmp_path):
    f = tmp_path / "org.app.desktop"
    f.write_text('[Desktop Entry]\nType=Application\nName=Editor\nName[ru]=Правка\nExec=env A=1 "/opt/My App/run" --new %U\nCategories=Office;\n', encoding="utf-8")
    item = catalog.parse_desktop(f, "org.app", {})
    assert item.title == "Правка" and "Editor" in item.names and "%" not in item.target and item.process == "run"
    f.write_text("[Desktop Entry]\nType=Application\nName=X\nExec=x\nNoDisplay=true\n", encoding="utf-8")
    assert catalog.parse_desktop(f, "x", {}) is None


def test_find_files_skips_hidden(tmp_path):
    (tmp_path / "Документы").mkdir()
    (tmp_path / "Документы" / "Отчёт март.pdf").write_text("x")
    (tmp_path / ".cache").mkdir()
    (tmp_path / ".cache" / "отчёт март.tmp").write_text("x")
    assert [f["name"] for f in info.find_files("отчет март", tmp_path)] == ["Отчёт март.pdf"]


def test_obs_password_hash():
    # Пример из описания протокола obs-websocket 5
    assert obs._auth("supersecretpassword", "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=", "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=") \
        == "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4="


np = pytest.importorskip("numpy")


def clap_track(*at, seconds=3):
    rng = np.random.default_rng(1)
    x = rng.normal(0, 0.002, voice.RATE * seconds)
    n = int(voice.RATE * 0.08)
    for t in at:
        i = int(t * voice.RATE)
        x[i:i + n] += rng.normal(0, 1, n) * np.exp(-np.arange(n) / voice.RATE * 70) * 0.7
    return x.astype(np.float32)


@pytest.mark.parametrize("at, hits", [((1, 1.4), 1), ((1,), 0), ((0.5, 2), 0), ((1, 1.4, 1.8), 0)])
def test_claps(at, hits):
    detector, x = voice.Claps(), clap_track(*at)
    assert sum(detector.feed(x[i:i + voice.BLOCK]) for i in range(0, len(x) - voice.BLOCK, voice.BLOCK)) == hits


def test_python_version_is_declared():
    text = (Path(__file__).parent.parent / "pyproject.toml").read_text(encoding="utf-8")
    assert 'requires-python = ">=3.9"' in text and sys.version_info >= (3, 9)
    assert json.dumps(config.DEFAULTS)
