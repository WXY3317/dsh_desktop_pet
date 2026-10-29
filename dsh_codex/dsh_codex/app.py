"""桌宠进程：托盘、轮询两边的事件、设置和对话。"""

from __future__ import annotations

import sys
import time

from PySide6.QtCore import QTimer
from PySide6.QtGui import QAction, QColor, QIcon, QPixmap
from PySide6.QtWidgets import (
    QApplication,
    QCheckBox,
    QComboBox,
    QDialog,
    QDialogButtonBox,
    QDoubleSpinBox,
    QFormLayout,
    QLineEdit,
    QMenu,
    QSystemTrayIcon,
    QVBoxLayout,
)

from .characters import discover
from .chat import ChatDialog
from .config import Settings, load, save
from .foreground import foreground_exe, set_autostart
from .follow import host_for_exe
from .paths import crosspet_state_dirs, dsh_agent_event_dirs, sibling_character_roots, shenshen_root
from .state_bus import Snapshot, StateBus
from .window import HAS_VIDEO, PetWindow


class SettingsDialog(QDialog):
    def __init__(self, settings: Settings, names: list[tuple[str, str]], parent=None) -> None:
        super().__init__(parent)
        self.setWindowTitle("桌宠设置")
        self.settings = settings
        form = QFormLayout()
        self.character = QComboBox()
        self.character.addItem("跟着 AI", "auto")
        for cid, name in names:
            self.character.addItem(name, cid)
        idx = self.character.findData(settings.character)
        self.character.setCurrentIndex(max(0, idx))
        self.follow_apps = QCheckBox("跟着前台的 AI 换人")
        self.follow_apps.setChecked(settings.follow_apps)
        self.follow_events = QCheckBox("跟着正在干活的事件换人")
        self.follow_events.setChecked(settings.follow_events)
        self.wander = QCheckBox("闲着的时候自己挪")
        self.wander.setChecked(settings.wander)
        self.animations = QCheckBox("DeepSeek 播放肥鱼动画")
        self.animations.setChecked(settings.animations and HAS_VIDEO)
        if not HAS_VIDEO:
            self.animations.setEnabled(False)
            self.animations.setToolTip("这台电脑的 PySide6 加载不了 Qt Multimedia，DeepSeek 会改用立绘。")
        self.autostart = QCheckBox("登录时启动")
        self.autostart.setChecked(settings.autostart)
        self.scale = QDoubleSpinBox()
        self.scale.setRange(0.6, 1.6)
        self.scale.setSingleStep(0.1)
        self.scale.setValue(settings.scale)
        self.opacity = QDoubleSpinBox()
        self.opacity.setRange(0.35, 1.0)
        self.opacity.setSingleStep(0.05)
        self.opacity.setValue(settings.opacity)
        self.api_url = QLineEdit(settings.chat_api_url)
        self.model = QLineEdit(settings.chat_model)
        self.api_key = QLineEdit(settings.chat_api_key)
        self.api_key.setEchoMode(QLineEdit.EchoMode.Password)
        self.api_key.setPlaceholderText("只保存在本机配置里")
        form.addRow("角色", self.character)
        form.addRow(self.follow_apps)
        form.addRow(self.follow_events)
        form.addRow(self.wander)
        form.addRow(self.animations)
        form.addRow(self.autostart)
        form.addRow("大小", self.scale)
        form.addRow("不透明度", self.opacity)
        form.addRow("对话接口", self.api_url)
        form.addRow("模型", self.model)
        form.addRow("API Key", self.api_key)
        buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Save | QDialogButtonBox.StandardButton.Cancel)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        layout = QVBoxLayout(self)
        layout.addLayout(form)
        layout.addWidget(buttons)

    def apply(self) -> Settings:
        self.settings.character = self.character.currentData()
        self.settings.follow_apps = self.follow_apps.isChecked()
        self.settings.follow_events = self.follow_events.isChecked()
        self.settings.wander = self.wander.isChecked()
        self.settings.animations = self.animations.isChecked()
        self.settings.autostart = self.autostart.isChecked()
        self.settings.scale = self.scale.value()
        self.settings.opacity = self.opacity.value()
        self.settings.chat_api_url = self.api_url.text().strip() or self.settings.chat_api_url
        self.settings.chat_model = self.model.text().strip() or self.settings.chat_model
        self.settings.chat_api_key = self.api_key.text()
        self.settings.clamped()
        save(self.settings)
        set_autostart(self.settings.autostart)
        return self.settings


def _tray_icon() -> QIcon:
    pix = QPixmap(32, 32)
    pix.fill(QColor("#4c8dff"))
    return QIcon(pix)


class PetApp:
    def __init__(self, demo: bool = False) -> None:
        self.demo = demo
        self.settings = load()
        self.bus = StateBus()
        self.characters = discover(sibling_character_roots())
        self.clip_root = shenshen_root()
        self.foreground_host: str | None = None
        self._demo_i = 0
        self._demo_ticks = 0
        self.qt = QApplication.instance() or QApplication(sys.argv)
        self.qt.setQuitOnLastWindowClosed(False)
        self.window = PetWindow(self.settings)
        self.window.open_chat = self.open_chat
        self.window.open_settings = self.open_settings
        self.window.spawn_another = self.spawn
        self.extras: list[PetWindow] = []
        self._insert_spawn(self.window)
        self.tray = QSystemTrayIcon(_tray_icon())
        self.tray.setToolTip("dsh_codex")
        show_action = QAction("显示")
        show_action.triggered.connect(self.window.show)
        quit_action = QAction("退出")
        quit_action.triggered.connect(self.qt.quit)
        menu = QMenu()
        menu.addAction(show_action)
        menu.addAction(quit_action)
        self.tray.setContextMenu(menu)
        self.tray.activated.connect(self._tray_activated)
        self.tray.show()
        self.window.place_on_active_screen()
        self.window.show()
        self.window.raise_()
        self.tray.showMessage("dsh_codex", "桌宠已出现在主屏幕右下角", QSystemTrayIcon.MessageIcon.Information, 3000)
        self.poll_timer = QTimer()
        self.poll_timer.timeout.connect(self.poll)
        self.poll_timer.start(300)
        self.front_timer = QTimer()
        self.front_timer.timeout.connect(self._refresh_foreground)
        self.front_timer.start(1000)
        self.poll()

    def _insert_spawn(self, window: PetWindow) -> None:
        menu_hook = window._menu

        def menu(pos):
            from PySide6.QtWidgets import QMenu

            built = QMenu(window)
            built.addAction("摸摸头", lambda: window.set_local_pose("pat", 1.6))
            built.addAction("再生一只", self.spawn)
            roles = built.addMenu("换角色")
            roles.addAction("跟着 AI", lambda: window._set_character("auto"))
            for cid, char in self.characters.items():
                roles.addAction(char.name, lambda cid=cid: window._set_character(cid))
            built.addAction("和她说…", self.open_chat)
            built.addAction("设置…", self.open_settings)
            built.addSeparator()
            built.addAction("暂时隐藏", window.hide)
            built.addAction("退出", self.qt.quit)
            built.exec(pos)

        window._menu = menu
        del menu_hook

    def windows(self) -> list[PetWindow]:
        return [self.window, *self.extras]

    def spawn(self) -> None:
        extra = PetWindow(self.settings)
        extra.open_chat = self.open_chat
        extra.open_settings = self.open_settings
        self._insert_spawn(extra)
        extra.move(self.window.x() - 40, self.window.y() - 40)
        extra.show()
        self.extras.append(extra)
        self.poll()

    def _refresh_foreground(self) -> None:
        self.foreground_host = host_for_exe(foreground_exe())

    def _demo_snapshot(self) -> Snapshot:
        ids = [cid for cid in ("claude", "gpt", "deepseek", "gemini", "grok") if cid in self.characters]
        if not ids:
            ids = list(self.characters)
        cid = ids[self._demo_i % len(ids)]
        poses = ["thinking", "writing", "running", "happy", "idle"]
        pose = poses[self._demo_i % len(poses)]
        self._demo_ticks += 1
        if self._demo_ticks % 8 == 0:
            self._demo_i += 1
        return Snapshot(character=cid, pose=pose, event="demo", source="demo", ts=time.time(), line_pose=pose, quota="演示")

    def poll(self) -> None:
        if self.demo:
            snap = self._demo_snapshot()
        else:
            manual = self.settings.character
            snap = self.bus.snapshot(
                state_dirs=crosspet_state_dirs(),
                agent_dirs=dsh_agent_event_dirs(),
                now=time.time(),
                manual=None if manual in ("", "auto") else manual,
                foreground_host=self.foreground_host,
                follow_apps=self.settings.follow_apps,
                follow_events=self.settings.follow_events,
                known=set(self.characters),
            )
        for window in self.windows():
            window.settings = self.settings
            window.setWindowOpacity(self.settings.opacity)
            window.apply(snap, self.characters, self.clip_root)

    def open_chat(self) -> None:
        char = self.characters.get(self.window.snapshot.character)
        name = char.name if char else "桌宠"
        persona = f"你是桌宠{name}。用短句说话，像一只陪在电脑旁边的小动物，不要长篇。"
        dialog = ChatDialog(self.settings, persona, self.window)
        dialog.show()
        self._chat = dialog

    def open_settings(self) -> None:
        names = [(cid, char.name) for cid, char in self.characters.items()]
        dialog = SettingsDialog(self.settings, names, self.window)
        if dialog.exec():
            self.settings = dialog.apply()
            self.poll()

    def _tray_activated(self, reason) -> None:
        if reason == QSystemTrayIcon.ActivationReason.DoubleClick:
            self.window.show()
            self.window.raise_()


def run(argv: list[str] | None = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    app = QApplication.instance() or QApplication(sys.argv)
    PetApp(demo="--demo" in args)
    return app.exec()
