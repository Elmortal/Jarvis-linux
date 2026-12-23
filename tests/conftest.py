"""Тесты не трогают настоящие настройки и ничего не запускают на компьютере."""

import os
import tempfile

_home = tempfile.mkdtemp(prefix="jarvis-test-")
os.environ["HOME"] = _home
for var in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"):
    os.environ.pop(var, None)
os.environ["XDG_DATA_DIRS"] = _home + "/none"

import pytest  # noqa: E402

from jarvis import config, demo, system  # noqa: E402
from jarvis.catalog import Item  # noqa: E402
from jarvis.engine import Assistant  # noqa: E402


@pytest.fixture
def did():
    """Что программа попыталась бы сделать с компьютером."""
    system.DEMO = True
    system.demo_log.clear()
    yield system.demo_log
    system.DEMO = False


@pytest.fixture
def a(tmp_path, did, monkeypatch):
    for module, name in ((demo.info, "weather"), (demo.info, "rates_brief"), (demo.info, "rate"), (demo.info, "find_files"), (demo.sound, "volume")):
        monkeypatch.setattr(module, name, getattr(module, name))  # demo.fill подменяет их, после теста вернутся
    it = Assistant(config.Settings(tmp_path / "settings.json"), tmp_path / "data", tmp_path / "config")
    demo.fill(it)
    it.catalog.scan()
    it.catalog.apps["steam"] = Item("app", "steam", "Steam", "steam", ["Steam", "стим"])
    it.settings.update({"contacts": [{"name": "Петя", "telegram": "petya"}, {"name": "Мама", "telegram": "+79001234567"}]})
    it.reload()
    yield it
    it.close()
