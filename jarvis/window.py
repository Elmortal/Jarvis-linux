"""Окно программы: своё (Qt), отдельное окно браузера или обычная вкладка — что есть в системе."""

from __future__ import annotations

import logging
import subprocess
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


def qt_available() -> bool:
    try:
        import PySide6.QtWebEngineWidgets  # noqa: F401
        import PySide6.QtWidgets  # noqa: F401
    except ImportError as exc:
        log.debug("Qt недоступен: %s", exc)
        return False
    # Без видеодрайвера Qt завершает весь процесс, поэтому сначала пробуем в отдельном
    import sys

    probe = "from PySide6.QtWidgets import QApplication; QApplication([])"
    try:
        return subprocess.run([sys.executable, "-c", probe], capture_output=True, timeout=15, env=child_env()).returncode == 0
    except subprocess.TimeoutExpired:
        return False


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
        add("Говорить", lambda: rt.assistant.voice.listen_once())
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


