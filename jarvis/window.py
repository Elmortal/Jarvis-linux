"""Окно программы: своё (Qt), отдельное окно браузера или обычная вкладка — что есть в системе."""

from __future__ import annotations

import importlib.util
import logging
import re
import subprocess
import sys
from pathlib import Path
from typing import TYPE_CHECKING

from .system import Fail, child_env, has, spawn

if TYPE_CHECKING:
    from .cli import Runtime

log = logging.getLogger("jarvis")
ICON = Path(__file__).parent / "web" / "icon.svg"

_CHROMIUM = (
    "chromium", "chromium-browser", "google-chrome-stable", "google-chrome", "brave", "brave-browser", "microsoft-edge-stable",
    "vivaldi-stable", "vivaldi", "yandex-browser",
)


def open_browser(url: str) -> None:
    for tool in _CHROMIUM:
        if has(tool):
            spawn([tool, f"--app={url}", "--class=jarvis-linux", "--window-size=1240,820"])
            return
    try:
        spawn(["xdg-open", url])
    except Fail:
        print(f"Откройте в браузере: {url}")


def _qt_folder() -> Path | None:
    spec = importlib.util.find_spec("PySide6")
    return Path(next(iter(spec.submodule_search_locations))) / "Qt" if spec and spec.submodule_search_locations else None


def qt_installed() -> bool:
    return _qt_folder() is not None


def missing_libraries() -> list[str]:
    """Каких системных библиотек не хватает своему окну."""
    folder = _qt_folder()
    if not folder:
        return []
    return not_found([folder / "lib/libQt6WebEngineCore.so.6", *folder.glob("plugins/platforms/libqxcb.so"), *folder.glob("plugins/platforms/libqwayland*.so")])


def not_found(files: list[Path]) -> list[str]:
    # Спрашиваем сам загрузчик: программы ldd в части дистрибутивов нет
    loader = next((x for x in ("/lib64/ld-linux-x86-64.so.2", "/lib/ld-linux-aarch64.so.1") if Path(x).exists()), "")
    out = ""
    for file in files:
        try:
            # С этой переменной загрузчик ничего не запускает, а перечисляет зависимости, как ldd
            env = {**child_env(), "LD_TRACE_LOADED_OBJECTS": "1"}
            out += subprocess.run([loader, str(file)], capture_output=True, text=True, timeout=20, env=env).stdout
        except (OSError, subprocess.TimeoutExpired):
            return []
    return sorted(set(re.findall(r"^\s*(\S+) => not found", out, re.M)))


# Без видеодрайвера или нужной библиотеки Qt завершает весь процесс, поэтому сначала пробуем в отдельном
_PROBE = """
from PySide6.QtCore import QTimer
from PySide6.QtWebEngineWidgets import QWebEngineView
from PySide6.QtWidgets import QApplication
app = QApplication(["jarvis-linux"])
view = QWebEngineView()
view.loadFinished.connect(lambda ok: app.exit(0 if ok else 3))
view.setHtml("<p>ok</p>")
QTimer.singleShot(15000, lambda: app.exit(4))
code = app.exec()
import os
os._exit(code)
"""


def qt_problem() -> str:
    """Почему своё окно не откроется; пустая строка — откроется."""
    if not qt_installed():
        return "не установлена библиотека окон PySide6"
    try:
        done = subprocess.run([sys.executable, "-c", _PROBE], capture_output=True, text=True, errors="replace", timeout=25, env=child_env())
    except subprocess.TimeoutExpired:
        return "Qt не отвечает"
    if done.returncode == 0:
        return ""
    log.debug("проба окна: код %s\n%s", done.returncode, done.stderr)
    lost = missing_libraries()
    if lost:
        return "не хватает библиотек: " + ", ".join(lost)
    lines = [line.strip() for line in done.stderr.splitlines() if line.strip()]
    for clue in ("ImportError", "FATAL|sandbox", "(?i)could not|cannot"):
        for line in lines:
            if re.search(clue, line):
                return line
    return lines[-1] if lines else f"Qt завершился с кодом {done.returncode}"


def run_qt(rt: "Runtime", hidden: bool) -> None:
    """Окно и значок в трее. Работает в главном потоке до выхода."""
    from PySide6.QtCore import QTimer, QUrl
    from PySide6.QtGui import QAction, QDesktopServices, QIcon
    from PySide6.QtWebEngineCore import QWebEnginePage, QWebEngineProfile
    from PySide6.QtWebEngineWidgets import QWebEngineView
    from PySide6.QtWidgets import QApplication, QMenu, QSystemTrayIcon

    app = QApplication(["jarvis-linux"])
    app.setApplicationName("Jarvis")
    app.setDesktopFileName("jarvis-linux")
    app.setQuitOnLastWindowClosed(False)
    icon = QIcon.fromTheme("jarvis-linux", QIcon(str(ICON)))
    app.setWindowIcon(icon)

    class Page(QWebEnginePage):
        def acceptNavigationRequest(self, url, kind, main):  # noqa: N802
            if url.host() in ("127.0.0.1", ""):
                return True
            QDesktopServices.openUrl(url)  # внешние ссылки — в обычный браузер
            return False

        def createWindow(self, kind):  # noqa: N802
            page = Page(self.profile(), self)
            page.urlChanged.connect(lambda u: (QDesktopServices.openUrl(u), page.deleteLater()))
            return page

    profile = QWebEngineProfile("jarvis", app)
    view = QWebEngineView()

    def save(item) -> None:
        item.accept()

    profile.downloadRequested.connect(save)
    view.setPage(Page(profile, view))
    view.setWindowTitle("Jarvis")
    view.resize(1240, 820)
    view.setMinimumSize(420, 560)
    view.load(QUrl(rt.url(token=True)))

    def show() -> None:
        view.show()
        view.raise_()
        view.activateWindow()

    tray = QSystemTrayIcon(icon, app)
    menu = QMenu()

    def add(title: str, fn) -> QAction:
        act = menu.addAction(title)
        act.triggered.connect(fn)
        return act

    add("Открыть", show)
    if rt.assistant.voice:
        add("Говорить", lambda: rt.assistant.hotkey("listen", ""))
        mic = add("Слушать микрофон", lambda on: rt.assistant.update_settings({"voice": {"enabled": on}}))
        mic.setCheckable(True)
        menu.aboutToShow.connect(lambda: mic.setChecked(bool(rt.assistant.settings.get("voice.enabled"))))
    menu.addSeparator()
    add("Выйти", rt.quit)
    tray.setContextMenu(menu)
    tray.setToolTip("Jarvis")
    tray.activated.connect(
        lambda why: (view.hide() if view.isVisible() else show()) if why == QSystemTrayIcon.ActivationReason.Trigger else None
    )
    tray.show()
    if not hidden or not QSystemTrayIcon.isSystemTrayAvailable():
        show()

    def tick() -> None:
        if rt.show_requested.is_set():
            rt.show_requested.clear()
            show()
        if rt.stopped.is_set():
            app.quit()

    timer = QTimer()
    timer.timeout.connect(tick)
    timer.start(200)
    app.exec()
    view.setPage(None)


