"""透明、可拖、可扔的桌宠窗口。立绘来自 CrossPet，肥鱼动画来自 dsh 素材。"""

from __future__ import annotations

import time
from pathlib import Path

from PySide6.QtCore import QPoint, Qt, QTimer, QUrl, Signal
from PySide6.QtGui import QColor, QFont, QPainter, QPixmap
from PySide6.QtWidgets import QApplication, QLabel, QMenu, QVBoxLayout, QWidget

from .characters import Character
from .clips import clip_for
from .config import Settings
from .state_bus import Snapshot

try:
    from PySide6.QtMultimedia import QAudioOutput, QMediaPlayer
    from PySide6.QtMultimediaWidgets import QVideoWidget

    HAS_VIDEO = True
except ImportError:
    HAS_VIDEO = False


def _placeholder(name: str, accent: str, side: int) -> QPixmap:
    pix = QPixmap(side, side)
    pix.fill(Qt.GlobalColor.transparent)
    painter = QPainter(pix)
    painter.setRenderHint(QPainter.RenderHint.Antialiasing)
    color = QColor(accent)
    if not color.isValid():
        color = QColor("#7eb6ff")
    painter.setBrush(color)
    painter.setPen(Qt.PenStyle.NoPen)
    painter.drawEllipse(8, 8, side - 16, side - 16)
    painter.setPen(QColor("white"))
    painter.setFont(QFont("Microsoft YaHei", max(10, side // 14)))
    painter.drawText(pix.rect(), Qt.AlignmentFlag.AlignCenter, name[:6])
    painter.end()
    return pix


class PetWindow(QWidget):
    pat_requested = Signal()
    hidden_changed = Signal(bool)

    def __init__(self, settings: Settings) -> None:
        super().__init__(None)
        self.settings = settings
        self.characters: dict[str, Character] = {}
        self.clip_root: Path | None = None
        self.snapshot = Snapshot()
        self.local_pose = ""
        self.local_until = 0.0
        self._drag = False
        self._press_global = QPoint()
        self._press_pos = QPoint()
        self._moved = False
        self._samples: list[tuple[float, QPoint]] = []
        self.vx = 0.0
        self.vy = 0.0
        self.throwing = False
        self.wander_dir = 1
        self._wander_tick = 0
        self._shown_clip = ""
        self._shown_sprite = ""

        self.setWindowFlags(
            Qt.WindowType.FramelessWindowHint | Qt.WindowType.WindowStaysOnTopHint | Qt.WindowType.Tool
        )
        self.setWindowTitle("dsh_codex")
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)
        self.setWindowOpacity(settings.opacity)

        self.bubble = QLabel()
        self.bubble.setWordWrap(True)
        self.bubble.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.bubble.setStyleSheet(
            "background: rgba(20,20,20,180); color: white; border-radius: 10px; padding: 6px 8px;"
        )
        self.bubble.hide()

        self.sprite = QLabel()
        self.sprite.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.video = None
        self.player = None
        if HAS_VIDEO:
            self.video = QVideoWidget()
            self.video.setStyleSheet("background: transparent;")
            self.player = QMediaPlayer()
            self.audio = QAudioOutput()
            self.audio.setVolume(0)
            self.player.setAudioOutput(self.audio)
            self.player.setVideoOutput(self.video)
            self.video.hide()

        self.name = QLabel("DeepSeek")
        self.name.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.quota = QLabel("")
        self.quota.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.quota.setWordWrap(True)
        for label in (self.name, self.quota):
            label.setStyleSheet("background: transparent;")

        layout = QVBoxLayout(self)
        layout.setContentsMargins(8, 8, 8, 8)
        layout.addWidget(self.bubble)
        if self.video is not None:
            layout.addWidget(self.video, alignment=Qt.AlignmentFlag.AlignCenter)
        layout.addWidget(self.sprite, alignment=Qt.AlignmentFlag.AlignCenter)
        layout.addWidget(self.name)
        layout.addWidget(self.quota)

        self.resize(280, 420)
        self.place_on_active_screen()

        self._tick = QTimer(self)
        self._tick.timeout.connect(self._physics)
        self._tick.start(16)
        self._bubble_timer = QTimer(self)
        self._bubble_timer.setSingleShot(True)
        self._bubble_timer.timeout.connect(self.bubble.hide)

    def place_on_active_screen(self) -> None:
        """Always put the pet on the primary screen's bottom-right corner."""
        app = QApplication.instance()
        if app is None:
            return
        screen = app.primaryScreen()
        if screen is None:
            return
        area = screen.availableGeometry()
        self.move(area.right() - max(self.width(), 260) - 24, area.bottom() - max(self.height(), 320) - 24)

    def apply(self, snapshot: Snapshot, characters: dict[str, Character], clip_root: Path | None) -> None:
        self.snapshot = snapshot
        self.characters = characters
        self.clip_root = clip_root
        self._render()

    def set_local_pose(self, pose: str, seconds: float = 1.4) -> None:
        self.local_pose = pose
        self.local_until = time.time() + seconds
        self._render()

    def _pose(self) -> str:
        if self.local_pose and time.time() < self.local_until:
            return self.local_pose
        self.local_pose = ""
        return self.snapshot.pose or "idle"

    def _render(self) -> None:
        char = self.characters.get(self.snapshot.character) or next(iter(self.characters.values()), None)
        pose = self._pose()
        side = int(260 * self.settings.scale)
        if char is None:
            self.sprite.setPixmap(_placeholder("Pet", "#7eb6ff", side))
            self.name.setText("桌宠")
        else:
            self.name.setText(char.name)
            self.name.setStyleSheet(f"background: transparent; color: {char.accent}; font-weight: 600;")
            clip = clip_for(self.clip_root, char.id, pose) if self.settings.animations else None
            if clip is not None and self.player is not None and self.video is not None:
                self.sprite.hide()
                self.video.show()
                self.video.setFixedSize(side, int(side * 0.72))
                key = str(clip)
                if key != self._shown_clip:
                    self._shown_clip = key
                    self.player.setSource(QUrl.fromLocalFile(key))
                    loops = QMediaPlayer.Loops.Infinite if pose in ("idle", "thinking", "listening", "running", "sleeping") else 1
                    self.player.setLoops(loops)
                    self.player.play()
            else:
                if self.video is not None:
                    self.video.hide()
                    if self.player is not None:
                        self.player.stop()
                    self._shown_clip = ""
                self.sprite.show()
                path = char.sprite(pose) if char else None
                token = f"{path}:{side}"
                if token != self._shown_sprite:
                    self._shown_sprite = token
                    if path is not None:
                        pix = QPixmap(str(path))
                        if pix.isNull():
                            pix = _placeholder(char.name, char.accent, side)
                        else:
                            pix = pix.scaledToHeight(side, Qt.TransformationMode.SmoothTransformation)
                    else:
                        pix = _placeholder(char.name, char.accent, side)
                    self.sprite.setPixmap(pix)
            salt = int(self.snapshot.ts or 0)
            text = char.line(self.snapshot.line_pose or pose, salt)
            if self.snapshot.sessions >= 2:
                text = f"同时 {self.snapshot.sessions} 个对话 · {text}"
            self._show_bubble(text, pose)
        quota = self.snapshot.quota
        self.quota.setText(quota)
        color = "#e07040" if self.snapshot.low_quota else "#666"
        self.quota.setStyleSheet(f"background: transparent; color: {color};")
        self.quota.setVisible(bool(quota))
        self.adjustSize()

    def _show_bubble(self, text: str, pose: str) -> None:
        if pose in ("idle",) and not self.local_pose:
            self.bubble.hide()
            return
        self.bubble.setText(text)
        self.bubble.show()
        if pose not in ("asking", "oops"):
            self._bubble_timer.start(4000)

    def mousePressEvent(self, event) -> None:
        if event.button() == Qt.MouseButton.RightButton:
            self._menu(event.globalPosition().toPoint())
            return
        if event.button() != Qt.MouseButton.LeftButton:
            return
        self._drag = True
        self._moved = False
        self.throwing = False
        self._press_global = event.globalPosition().toPoint()
        self._press_pos = self.pos()
        self._samples = [(time.time(), self._press_global)]
        event.accept()

    def mouseMoveEvent(self, event) -> None:
        if not self._drag:
            return
        now = event.globalPosition().toPoint()
        delta = now - self._press_global
        if delta.manhattanLength() > 5:
            self._moved = True
            self.set_local_pose("drag", 0.4)
        self.move(self._press_pos + delta)
        self._samples.append((time.time(), now))
        self._samples = self._samples[-6:]
        event.accept()

    def mouseReleaseEvent(self, event) -> None:
        if event.button() != Qt.MouseButton.LeftButton:
            return
        self._drag = False
        if not self._moved:
            self.set_local_pose("pat", 1.6)
            self.pat_requested.emit()
            return
        if len(self._samples) >= 2:
            t0, p0 = self._samples[0]
            t1, p1 = self._samples[-1]
            dt = max(0.016, t1 - t0)
            self.vx = (p1.x() - p0.x()) / dt / 60
            self.vy = (p1.y() - p0.y()) / dt / 60
            if abs(self.vx) + abs(self.vy) > 8:
                self.throwing = True
        self.local_pose = ""
        event.accept()

    def _physics(self) -> None:
        screen = QApplication.primaryScreen()
        if screen is None:
            return
        area = screen.availableGeometry()
        if self.throwing:
            self.vy += 0.45
            self.vx *= 0.985
            nx = self.x() + int(self.vx)
            ny = self.y() + int(self.vy)
            if nx < area.left() or nx + self.width() > area.right():
                self.vx *= -0.5
                nx = min(max(nx, area.left()), area.right() - self.width())
            if ny + self.height() > area.bottom():
                ny = area.bottom() - self.height()
                self.vy *= -0.42
                if abs(self.vy) < 1.2 and abs(self.vx) < 1.2:
                    self.throwing = False
            self.move(nx, ny)
            return
        pose = self._pose()
        if self.settings.wander and not self._drag and pose in ("idle", "sleeping"):
            self._wander_tick += 1
            if self._wander_tick % 6:
                return
            step = self.wander_dir * max(1, int(self.settings.scale))
            nx = self.x() + step
            if nx < area.left() + 8 or nx + self.width() > area.right() - 8:
                self.wander_dir *= -1
            else:
                self.move(nx, self.y())

    def _menu(self, global_pos: QPoint) -> None:
        menu = QMenu(self)
        menu.addAction("摸摸头", lambda: self.set_local_pose("pat", 1.6))
        menu.addSeparator()
        roles = menu.addMenu("换角色")
        roles.addAction("跟着 AI", lambda: self._set_character("auto"))
        for cid, char in self.characters.items():
            roles.addAction(char.name, lambda cid=cid: self._set_character(cid))
        menu.addAction("和她说…", self._open_chat)
        menu.addAction("设置…", self._open_settings)
        menu.addSeparator()
        menu.addAction("暂时隐藏", self.hide)
        menu.addAction("退出", QApplication.instance().quit)
        menu.exec(global_pos)

    def _set_character(self, cid: str) -> None:
        self.settings.character = cid
        from .config import save

        save(self.settings)

    def _open_chat(self) -> None:
        opener = getattr(self, "open_chat", None)
        if opener:
            opener()

    def _open_settings(self) -> None:
        opener = getattr(self, "open_settings", None)
        if opener:
            opener()

    def hide(self) -> None:
        super().hide()
        self.hidden_changed.emit(True)

    def show(self) -> None:
        super().show()
        self.hidden_changed.emit(False)
