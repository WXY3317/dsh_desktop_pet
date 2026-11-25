"""High-DPI Windows floating UI. All network/process work is serialized off-thread."""

from __future__ import annotations
import ctypes
import os
import re
import sys
import threading
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from urllib.parse import urlparse

from PySide6.QtCore import (
    Qt,
    QObject,
    Signal,
    QTimer,
    QPoint,
    QPointF,
    QRect,
    QRectF,
    QSize,
    QVariantAnimation,
    QEasingCurve,
)
from PySide6.QtGui import QColor, QPainter, QPen, QFont, QIcon, QPixmap, QCursor, QAction
from PySide6.QtWidgets import (
    QApplication,
    QWidget,
    QFrame,
    QLabel,
    QPushButton,
    QVBoxLayout,
    QHBoxLayout,
    QGridLayout,
    QDialog,
    QLineEdit,
    QFileDialog,
    QCheckBox,
    QScrollArea,
    QMessageBox,
    QMenu,
    QSystemTrayIcon,
    QListWidget,
    QListWidgetItem,
    QComboBox,
    QAbstractItemView,
)
import core
from usage import Allowances, format_bytes
from desktop_pet import draw_pet, PET_WIDTH, PET_HEIGHT
from countries import CATALOG, DEFAULT_PRIORITY, normalize_priority, country_name

LIGHT = dict(
    bg="#F5F5F5",
    surface="#FFFFFF",
    ink="#202020",
    muted="#646464",
    line="#E5E5E5",
    accent="#0067C0",
    soft="#E8F2FC",
    hover="#EEEEEE",
    green="#107C41",
)
DARK = dict(
    bg="#252525",
    surface="#303030",
    ink="#F3F3F3",
    muted="#B7B7B7",
    line="#424242",
    accent="#75B6FF",
    soft="#263D53",
    hover="#3B3B3B",
    green="#77D9A5",
)


def dark_mode():
    try:
        import winreg

        with winreg.OpenKey(
            winreg.HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        ) as key:
            return winreg.QueryValueEx(key, "AppsUseLightTheme")[0] == 0
    except (OSError, ImportError):
        return False


def font(size=13, weight=QFont.Weight.Normal):
    f = QFont("Segoe UI")
    f.setFamilies(["Segoe UI", "Microsoft YaHei UI"])
    f.setPixelSize(size)
    f.setWeight(weight)
    return f


def label(text, size=13, color=None, bold=False):
    w = QLabel(text)
    w.setFont(font(size, QFont.Weight.DemiBold if bold else QFont.Weight.Normal))
    w.setTextFormat(Qt.TextFormat.PlainText)
    w.setStyleSheet(
        f"font-size:{size}px;font-weight:{600 if bold else 400};color:{color or '#202020'};background:transparent;"
    )
    return w


def style(t):
    return f"""
    QWidget {{ color:{t["ink"]}; font-family:'Segoe UI','Microsoft YaHei UI'; font-size:13px; }}
    QDialog {{ background:{t["bg"]}; }}
    QLabel {{ background:transparent; }}
    QPushButton {{ background:{t["surface"]}; border:1px solid {t["line"]}; border-radius:6px; padding:7px 14px; min-height:18px; }}
    QPushButton:hover {{ background:{t["hover"]}; }}
    QPushButton:pressed {{ background:{t["soft"]}; }}
    QPushButton:focus {{ border:1px solid {t["accent"]}; }}
    QPushButton:disabled {{ color:{t["muted"]}; background:{t["bg"]}; }}
    QPushButton[primary="true"] {{ background:#0067C0; color:white; border:1px solid #0067C0; font-weight:600; }}
    QPushButton[primary="true"]:hover {{ background:#1975C5; border-color:#1975C5; }}
    QPushButton[primary="true"]:pressed {{ background:#005A9E; border-color:#005A9E; }}
    QPushButton[quiet="true"] {{ background:transparent; border:0; border-radius:6px; padding:5px 8px; }}
    QPushButton[quiet="true"]:hover {{ background:{t["hover"]}; }}
    QLineEdit {{ background:{t["surface"]}; border:1px solid {t["line"]}; border-bottom:1px solid {t["muted"]}; border-radius:6px; padding:8px 10px; selection-background-color:#0067C0; selection-color:white; }}
    QLineEdit:focus {{ border-bottom:2px solid {t["accent"]}; }}
    QScrollArea {{ border:0; background:transparent; }}
    QListWidget {{ background:{t["surface"]};border:1px solid {t["line"]};border-radius:8px;padding:5px;outline:0; }}
    QListWidget::item {{ border-radius:6px;padding:8px 12px;margin:1px 0; }}
    QListWidget::item:hover {{ background:{t["hover"]}; }}
    QListWidget::item:selected {{ background:{t["soft"]};color:{t["ink"]};font-weight:600; }}
    QComboBox {{ background:{t["surface"]};border:1px solid {t["line"]};border-radius:6px;padding:7px 30px 7px 10px; selection-background-color:#0067C0; selection-color:white; }}
    QComboBox:hover {{ border-color:{t["muted"]}; }}
    QComboBox:focus {{ border-color:{t["accent"]}; }}
    QComboBox::drop-down {{ border:0;width:28px;background:transparent; }}
    QComboBox::down-arrow {{ image:none;width:0;height:0; }}
    QComboBox QAbstractItemView {{ background:{t["surface"]};color:{t["ink"]};border:1px solid {t["line"]};padding:4px;outline:0;selection-background-color:{t["soft"]};selection-color:{t["ink"]}; }}
    QCheckBox {{ spacing:10px; background:transparent; }}
    QCheckBox::indicator {{ width:18px; height:18px; }}
    QScrollBar:vertical {{ background:transparent; width:6px; margin:2px; }}
    QScrollBar::handle:vertical {{ background:{t["muted"]}; border-radius:3px; min-height:24px; }}
    QScrollBar::add-line:vertical,QScrollBar::sub-line:vertical {{ height:0; }}
    QMenu {{ background:{t["surface"]}; border:1px solid {t["line"]}; border-radius:8px; padding:5px; }}
    QMenu::separator {{ height:1px; background:{t["line"]}; margin:4px 8px; }}
    QMenu::item {{ padding:7px 22px; border-radius:5px; }}
    QMenu::item:selected {{ background:{t["soft"]}; }}
    """


def glyph(p, kind, rect, color, width=1.7):
    """Authored geometric icons; no font glyphs or raster scaling."""
    p.save()
    p.setRenderHint(QPainter.RenderHint.Antialiasing)
    p.translate(rect.x(), rect.y())
    p.scale(rect.width() / 24, rect.height() / 24)
    p.setPen(
        QPen(
            QColor(color),
            width,
            Qt.PenStyle.SolidLine,
            Qt.PenCapStyle.RoundCap,
            Qt.PenJoinStyle.RoundJoin,
        )
    )
    p.setBrush(Qt.BrushStyle.NoBrush)
    if kind == "power":
        p.drawArc(QRectF(4.5, 4.5, 15, 15), 130 * 16, 280 * 16)
        p.drawLine(QPointF(12, 2.5), QPointF(12, 11))
    elif kind == "brand":
        p.drawArc(QRectF(4, 4, 16, 16), 45 * 16, 270 * 16)
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(QColor(color))
        p.drawEllipse(QRectF(18, 10, 4, 4))
    elif kind == "route":
        p.drawRoundedRect(QRectF(4, 3, 16, 18), 5, 5)
        p.drawLine(QPointF(9, 12), QPointF(11, 14))
        p.drawLine(QPointF(11, 14), QPointF(16, 9))
    elif kind == "sliders":
        p.drawLine(QPointF(4, 8), QPointF(7, 8))
        p.drawLine(QPointF(12, 8), QPointF(20, 8))
        p.drawEllipse(QRectF(7, 5.6, 4.8, 4.8))
        p.drawLine(QPointF(4, 16), QPointF(12, 16))
        p.drawLine(QPointF(17, 16), QPointF(20, 16))
        p.drawEllipse(QRectF(12, 13.6, 4.8, 4.8))
    elif kind == "dock":
        p.drawRoundedRect(QRectF(3.5, 5, 17, 14), 3, 3)
        p.drawLine(QPointF(15, 5.5), QPointF(15, 18.5))
    elif kind == "locate":
        p.drawEllipse(QRectF(6.5, 6.5, 11, 11))
        p.drawLine(QPointF(12, 3), QPointF(12, 6))
        p.drawLine(QPointF(12, 18), QPointF(12, 21))
        p.drawLine(QPointF(3, 12), QPointF(6, 12))
        p.drawLine(QPointF(18, 12), QPointF(21, 12))
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(QColor(color))
        p.drawEllipse(QRectF(10.6, 10.6, 2.8, 2.8))
    elif kind == "log":
        p.drawRoundedRect(QRectF(5, 3.5, 14, 17), 2.5, 2.5)
        p.drawLine(QPointF(8.5, 8.5), QPointF(15.5, 8.5))
        p.drawLine(QPointF(8.5, 12), QPointF(15.5, 12))
        p.drawLine(QPointF(8.5, 15.5), QPointF(13, 15.5))
    elif kind == "exit":
        p.drawLine(QPointF(10, 4.5), QPointF(5.5, 4.5))
        p.drawLine(QPointF(5.5, 4.5), QPointF(5.5, 19.5))
        p.drawLine(QPointF(5.5, 19.5), QPointF(10, 19.5))
        p.drawLine(QPointF(10, 12), QPointF(19.5, 12))
        p.drawLine(QPointF(15.8, 8.5), QPointF(19.5, 12))
        p.drawLine(QPointF(15.8, 15.5), QPointF(19.5, 12))
    elif kind == "more":
        p.setBrush(QColor(color))
        p.setPen(Qt.PenStyle.NoPen)
        for x in (5, 12, 19):
            p.drawEllipse(QRectF(x - 1.3, 10.7, 2.6, 2.6))
    elif kind == "close":
        p.drawLine(QPointF(7.5, 7.5), QPointF(16.5, 16.5))
        p.drawLine(QPointF(16.5, 7.5), QPointF(7.5, 16.5))
    elif kind == "chevron":
        p.drawLine(QPointF(7.5, 10), QPointF(12, 14.5))
        p.drawLine(QPointF(12, 14.5), QPointF(16.5, 10))
    p.restore()


def icon(kind, color):
    pix = QPixmap(48, 48)
    pix.fill(Qt.GlobalColor.transparent)
    p = QPainter(pix)
    glyph(p, kind, QRectF(0, 0, 48, 48), color)
    p.end()
    return QIcon(pix)


class Check(QCheckBox):
    def __init__(self, text="", parent=None, theme=LIGHT):
        super().__init__(text, parent)
        self.t = theme
        self.setMinimumHeight(26)
        self.setCursor(Qt.CursorShape.PointingHandCursor)

    def paintEvent(self, event):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        y = (self.height() - 18) / 2
        checked = self.isChecked()
        hovered = self.underMouse()
        fill = "#0067C0" if checked else (self.t["hover"] if hovered else self.t["surface"])
        edge = "#0067C0" if checked else (self.t["accent"] if hovered else self.t["muted"])
        p.setBrush(QColor(fill))
        p.setPen(QPen(QColor(edge), 1.2))
        p.drawRoundedRect(QRectF(1, y, 18, 18), 4.5, 4.5)
        if checked:
            p.setPen(
                QPen(
                    QColor("white"),
                    1.8,
                    Qt.PenStyle.SolidLine,
                    Qt.PenCapStyle.RoundCap,
                    Qt.PenJoinStyle.RoundJoin,
                )
            )
            p.drawLine(QPointF(5.2, y + 9.2), QPointF(8.6, y + 12.6))
            p.drawLine(QPointF(8.6, y + 12.6), QPointF(14.8, y + 6.0))
        p.setFont(font(13))
        p.setPen(QColor(self.t["ink"]))
        p.drawText(self.rect().adjusted(30, 0, 0, 0), Qt.AlignmentFlag.AlignVCenter, self.text())
        if self.hasFocus():
            p.setBrush(Qt.BrushStyle.NoBrush)
            p.setPen(QPen(QColor(self.t["accent"]), 1, Qt.PenStyle.DotLine))
            p.drawRoundedRect(self.rect().adjusted(0, 0, -1, -1), 3, 3)


class Combo(QComboBox):
    def __init__(self, theme=LIGHT, parent=None):
        super().__init__(parent)
        self.t = theme

    def paintEvent(self, event):
        super().paintEvent(event)
        p = QPainter(self)
        glyph(
            p,
            "chevron",
            QRectF(self.width() - 24, (self.height() - 16) / 2, 16, 16),
            self.t["muted"],
            1.8,
        )


class StatusDot(QWidget):
    def __init__(self, color):
        super().__init__()
        self.color = color
        self.setFixedSize(8, 8)

    def set_color(self, color):
        self.color = color
        self.update()

    def paintEvent(self, event):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(QColor(self.color))
        p.drawEllipse(QRectF(0.5, 0.5, 7, 7))


class Surface(QWidget):
    def __init__(self, theme, parent=None, flags=Qt.WindowType.Widget):
        super().__init__(parent, flags)
        self.t = theme
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground)
        self.setStyleSheet(style(theme))

    def paintEvent(self, event):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        dark = self.t is DARK
        # Soft, downward-offset shadow inside transparent window margins.
        for spread in range(9, 0, -1):
            p.setPen(Qt.PenStyle.NoPen)
            alpha = (9 if spread > 3 else 15) if dark else (3 if spread > 3 else 6)
            p.setBrush(QColor(0, 0, 0, alpha))
            p.drawRoundedRect(
                QRectF(
                    10 - spread,
                    11 - spread + 2,
                    self.width() - 20 + spread * 2,
                    self.height() - 20 + spread * 2,
                ),
                12 + spread,
                12 + spread,
            )
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(QColor(self.t["surface"]))
        p.drawRoundedRect(QRectF(10, 8, self.width() - 20, self.height() - 20), 12, 12)


class Orb(QWidget):
    def __init__(self, owner):
        super().__init__(
            None,
            Qt.WindowType.Tool
            | Qt.WindowType.FramelessWindowHint
            | Qt.WindowType.WindowStaysOnTopHint,
        )
        self.owner = owner
        self.hover = False
        self.dragged = False
        self.phase = 0
        self.keyboard_focus = False
        self.fold = 0.0
        self.collapsed = False
        self.dock_side = "right"
        self.anchor = QPoint(0, 0)
        self.fold_timer = QTimer(self)
        self.fold_timer.setSingleShot(True)
        self.fold_timer.timeout.connect(self.collapse)
        self.fold_anim = QVariantAnimation(self)
        self.fold_anim.setDuration(160)
        self.fold_anim.setEasingCurve(QEasingCurve.Type.OutCubic)
        self.fold_anim.valueChanged.connect(self._fold_frame)
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground)
        self.resize(PET_WIDTH, PET_HEIGHT)
        self.setCursor(Qt.CursorShape.PointingHandCursor)
        self.setAttribute(Qt.WidgetAttribute.WA_ShowWithoutActivating)
        self.setWindowTitle("ClashOne")
        self.setAccessibleName("ClashOne 连接开关")
        self.setFocusPolicy(Qt.FocusPolicy.StrongFocus)
        self.hover_timer = QTimer(self)
        self.hover_timer.setSingleShot(True)
        self.hover_timer.timeout.connect(owner.show_details)
        self.anim = QTimer(self)
        self.anim.timeout.connect(self.tick)

    def tick(self):
        self.phase = (self.phase + (7 if self.owner.connected or self.owner.busy else 3)) % 360
        self.update()

    def refresh(self):
        interval = 40 if self.owner.connected or self.owner.busy else 100
        if self.fold >= 1 or self.owner.closing:
            self.anim.stop()
        elif not self.anim.isActive() or self.anim.interval() != interval:
            self.anim.start(interval)
        self.setAccessibleName(
            "ClashOne 桌宠，"
            + self.owner.status
            + ("，活动中" if self.owner.connected else "，睡觉中")
        )
        self.update()

    def state_color(self):
        if self.owner.error:
            return "#C42B1C"
        if self.owner.busy:
            return "#A46400"
        return "#0067C0" if self.owner.connected else "#626A76"

    def paintEvent(self, event):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        if self.fold < 1:
            p.save()
            p.setOpacity(1 - self.fold)
            p.scale(self.width() / PET_WIDTH, self.height() / PET_HEIGHT)
            draw_pet(
                p, self.owner.connected, self.owner.busy, self.owner.error, self.phase, self.hover
            )
            if self.hasFocus() and self.keyboard_focus:
                p.setBrush(Qt.BrushStyle.NoBrush)
                p.setPen(QPen(QColor(self.owner.t["accent"]), 1, Qt.PenStyle.DotLine))
                p.drawRoundedRect(QRectF(4, 4, PET_WIDTH - 8, PET_HEIGHT - 8), 10, 10)
            p.restore()
        if self.fold > 0:
            p.setOpacity(self.fold)
            p.setPen(Qt.PenStyle.NoPen)
            p.setBrush(QColor(self.state_color()))
            top = (self.height() - 36) / 2
            p.drawRoundedRect(QRectF(2, top, 12, 36), 6, 6)
            p.setPen(QPen(QColor(255, 255, 255, 120), 1.5, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap))
            p.drawLine(QPointF(8, top + 11), QPointF(8, top + 25))

    def _fold_frame(self, value):
        self.fold = float(value)
        w = round(PET_WIDTH - (PET_WIDTH - 16) * self.fold)
        h = round(PET_HEIGHT - (PET_HEIGHT - 48) * self.fold)
        x = self.anchor.x() + (PET_WIDTH - w if self.dock_side == "right" else 0)
        self.setGeometry(x, self.anchor.y() + round((PET_HEIGHT - h) / 2), w, h)
        if self.fold >= 1:
            self.anim.stop()
        elif not self.anim.isActive():
            self.refresh()
        self.update()

    def dock(self, animate=False):
        self.fold_anim.stop()
        self.fold = 0.0
        self.collapsed = False
        self.resize(PET_WIDTH, PET_HEIGHT)
        screen = QApplication.screenAt(self.geometry().center()) or QApplication.primaryScreen()
        r = screen.availableGeometry()
        self.dock_side = "left" if self.geometry().center().x() < r.center().x() else "right"
        x = r.left() if self.dock_side == "left" else r.right() - PET_WIDTH + 1
        self.anchor = QPoint(x, max(r.top(), min(r.bottom() - PET_HEIGHT + 1, self.y())))
        self.move(self.anchor)
        self.fold_timer.start(900)

    def collapse(self):
        if not self.owner.settings.get("pet_auto_hide", False):
            return
        if (
            self.owner.closing
            or self.owner.menu_open
            or self.hover
            or self.owner.details.underMouse()
            or self.dragged
        ):
            return
        self.owner.details.hide()
        self.collapsed = True
        self.fold_anim.stop()
        self.fold_anim.setStartValue(self.fold)
        self.fold_anim.setEndValue(1.0)
        self.fold_anim.start()

    def expand(self):
        self.fold_timer.stop()
        self.collapsed = False
        self.fold_anim.stop()
        self.fold_anim.setStartValue(self.fold)
        self.fold_anim.setEndValue(0.0)
        self.fold_anim.start()

    def enterEvent(self, event):
        self.hover = True
        self.expand()
        self.update()
        self.hover_timer.start(350)
        self.owner.hide_timer.stop()

    def leaveEvent(self, event):
        self.hover = False
        self.update()
        self.hover_timer.stop()
        self.owner.hide_timer.start(300)
        self.fold_timer.start(900)

    def mousePressEvent(self, event):
        self.keyboard_focus = False
        if event.button() == Qt.MouseButton.LeftButton:
            self.hover_timer.stop()
            self.fold_timer.stop()
            self.fold_anim.stop()
            self._fold_frame(0.0)
            self.collapsed = False
            self.owner.details.hide()
            self.origin = event.globalPosition().toPoint()
            self.start = self.pos()
            self.dragged = False
        elif event.button() == Qt.MouseButton.RightButton:
            self.owner.menu(event.globalPosition().toPoint())

    def mouseMoveEvent(self, event):
        if event.buttons() & Qt.MouseButton.LeftButton:
            delta = event.globalPosition().toPoint() - self.origin
            if delta.manhattanLength() > 5:
                self.dragged = True
            if self.dragged:
                self.move(
                    self.owner.clamp(
                        self.start + delta, self.size(), event.globalPosition().toPoint()
                    )
                )

    def mouseReleaseEvent(self, event):
        if event.button() != Qt.MouseButton.LeftButton:
            return
        if self.dragged:
            self.dock()
            self.owner.save_position()
        else:
            self.owner.toggle()
        self.dragged = False
        self.fold_timer.start(900)

    def closeEvent(self, event):
        if self.owner.closing:
            event.accept()
        else:
            event.ignore()
            self.owner.quit()

    def keyPressEvent(self, event):
        self.keyboard_focus = True
        self.update()
        if event.key() in (Qt.Key.Key_Return, Qt.Key.Key_Space):
            self.owner.toggle()
        elif event.key() == Qt.Key.Key_Escape:
            self.owner.details.hide()
        elif event.key() == Qt.Key.Key_Menu or (
            event.key() == Qt.Key.Key_F10 and event.modifiers() & Qt.KeyboardModifier.ShiftModifier
        ):
            self.owner.menu(self.pos() + QPoint(32, 32))


class Details(Surface):
    def __init__(self, owner):
        super().__init__(
            owner.t,
            None,
            Qt.WindowType.Tool
            | Qt.WindowType.FramelessWindowHint
            | Qt.WindowType.WindowStaysOnTopHint,
        )
        self.owner = owner
        t = self.t
        self.setWindowTitle("节点状态")
        self.setFixedWidth(286)
        box = QVBoxLayout(self)
        box.setContentsMargins(28, 22, 24, 24)
        box.setSpacing(8)
        head = QHBoxLayout()
        head.setSpacing(7)
        self.dot = StatusDot(t["muted"])
        head.addWidget(self.dot, 0, Qt.AlignmentFlag.AlignVCenter)
        self.badge = label("未连接", 12, t["muted"], True)
        head.addWidget(self.badge)
        head.addStretch()
        self.delay = label("—", 12, t["muted"])
        head.addWidget(self.delay)
        more = QPushButton()
        more.setProperty("quiet", True)
        more.setIcon(icon("more", t["muted"]))
        more.setFixedSize(24, 24)
        more.setCursor(Qt.CursorShape.PointingHandCursor)
        more.setAccessibleName("更多操作")
        more.clicked.connect(lambda: owner.menu(QCursor.pos()))
        head.addWidget(more)
        box.addLayout(head)
        self.node = label("—", 15, t["ink"], True)
        self.node.setMaximumWidth(234)
        box.addWidget(self.node)
        divider = QFrame()
        divider.setFixedHeight(1)
        divider.setStyleSheet(f"background:{t['line']};")
        box.addWidget(divider)
        self.usage = label("本次  0 B", 12, t["muted"])
        box.addWidget(self.usage)
        self.problem = label("", 12, "#C42B1C" if t is LIGHT else "#FFB4AB")
        self.problem.setWordWrap(True)
        self.problem.hide()
        box.addWidget(self.problem)

    def refresh(self):
        o = self.owner
        t = self.t
        self.badge.setText(o.status)
        if o.error:
            tone = "#FFB4AB" if t is DARK else "#C42B1C"
            dot = "#F28B82" if t is DARK else "#C42B1C"
        elif o.busy:
            tone = "#F2B84B" if t is DARK else "#A46400"
            dot = tone
        elif o.connected:
            tone = t["accent"]
            dot = t["accent"]
        else:
            tone = t["muted"]
            dot = "#6E7681" if t is DARK else "#98A1AE"
        self.dot.set_color(dot)
        self.badge.setStyleSheet(f"font-size:12px;font-weight:600;color:{tone};background:transparent;")
        if o.connected and o.delay:
            self.delay.setText(f"{o.delay} ms")
            self.delay.setStyleSheet(
                f"font-size:11px;font-weight:600;color:{t['accent']};background:{t['soft']};"
                "padding:2px 8px;border-radius:9px;"
            )
        else:
            self.delay.setText("—")
            self.delay.setStyleSheet(f"font-size:12px;color:{t['muted']};background:transparent;")
        raw = o.node if o.connected else "—"
        self.node.setText(self.node.fontMetrics().elidedText(raw, Qt.TextElideMode.ElideRight, 234))
        self.node.setToolTip(raw if o.connected else "")
        self.usage.setText(
            "本次  "
            + format_bytes(o.session_bytes)
            + (" · 暂不可用" if o.usage_unavailable else "")
        )
        self.usage.setToolTip("本次启动后经过内核的上传 + 下载，包含直连流量；重连不清零")
        err_bg = "#3E2224" if t is DARK else "#FDECEC"
        err_fg = "#FFB4AB" if t is DARK else "#C42B1C"
        self.problem.setText(o.error or "")
        self.problem.setStyleSheet(
            f"font-size:12px;color:{err_fg};background:{err_bg};padding:6px 9px;border-radius:6px;"
        )
        self.problem.setToolTip(o.error)
        self.problem.setVisible(bool(o.error))
        self.adjustSize()

    def enterEvent(self, event):
        self.owner.hide_timer.stop()
        self.owner.orb.fold_timer.stop()

    def leaveEvent(self, event):
        self.owner.hide_timer.start(300)
        self.owner.orb.fold_timer.start(900)

    def keyPressEvent(self, event):
        if event.key() == Qt.Key.Key_Escape:
            self.hide()
            self.owner.orb.fold_timer.start(900)


class SourceDialog(QDialog):
    def __init__(self, parent, t):
        super().__init__(parent)
        self.setWindowTitle("添加订阅")
        self.setStyleSheet(style(t))
        self.resize(400, 220)
        box = QVBoxLayout(self)
        box.setContentsMargins(24, 24, 24, 24)
        box.setSpacing(12)
        box.addWidget(label("添加订阅链接", 18, t["ink"], True))
        self.name = QLineEdit()
        self.name.setPlaceholderText("名称（可选）")
        box.addWidget(self.name)
        self.url = QLineEdit()
        self.url.setPlaceholderText("https://example.com/subscribe")
        box.addWidget(self.url)
        self.issue = label("", 12, "#FFB4AB" if t is DARK else "#C42B1C")
        box.addWidget(self.issue)
        b = QPushButton("添加")
        b.setProperty("primary", True)
        b.clicked.connect(self.validate)
        box.addWidget(b)

    def validate(self):
        u = urlparse(self.url.text().strip())
        if u.scheme not in ("https", "http") or not u.netloc:
            self.issue.setText("请输入有效的 http 或 https 链接")
            return
        self.accept()


class CountryPriority(QDialog):
    def __init__(self, owner, parent=None):
        super().__init__(parent)
        self.owner = owner
        t = owner.t
        self.setWindowTitle("国家优先级")
        self.setWindowIcon(QIcon(core.ICON_PATH))
        self.setStyleSheet(style(t))
        self.resize(440, 500)
        self.setMinimumSize(400, 460)
        box = QVBoxLayout(self)
        box.setContentsMargins(26, 24, 26, 22)
        box.setSpacing(12)
        box.addWidget(label("国家优先级", 23, t["ink"], True))
        box.addWidget(label("从上到下选择，同一国家选择低延迟节点。", 12, t["muted"]))
        self.list = QListWidget()
        self.list.setAccessibleName("国家优先级，从上到下")
        self.list.setDragDropMode(QAbstractItemView.DragDropMode.InternalMove)
        self.list.setDefaultDropAction(Qt.DropAction.MoveAction)
        self.list.model().rowsMoved.connect(self.renumber)
        box.addWidget(self.list, 1)
        for code in normalize_priority(owner.settings.get("country_priority")):
            self.add_code(code)
        self.list.setCurrentRow(0)
        moves = QHBoxLayout()
        for title, step in [("上移", -1), ("下移", 1)]:
            button = QPushButton(title)
            button.clicked.connect(lambda checked=False, d=step: self.move_selected(d))
            moves.addWidget(button)
        remove = QPushButton("移除")
        remove.clicked.connect(self.remove_selected)
        moves.addWidget(remove)
        box.addLayout(moves)
        add_row = QHBoxLayout()
        self.country = Combo(t)
        self.country.setEditable(True)
        self.country.setMaxVisibleItems(10)
        self.country.setInsertPolicy(QComboBox.InsertPolicy.NoInsert)
        self.country.setAccessibleName("添加国家或节点关键词")
        for code, name, aliases in CATALOG:
            self.country.addItem(f"{name} · {code}", code)
        self.country.setCurrentIndex(next(i for i, c in enumerate(CATALOG) if c[0] == "JP"))
        add_row.addWidget(self.country, 1)
        add = QPushButton("添加")
        add.clicked.connect(self.add_country)
        add_row.addWidget(add)
        box.addLayout(add_row)
        note = label("按节点名称识别；AI 出口独立测速。", 12, t["muted"])
        note.setWordWrap(True)
        box.addWidget(note)
        self.issue = label("", 12, "#FFB4AB" if t is DARK else "#C42B1C")
        self.issue.setWordWrap(True)
        box.addWidget(self.issue)
        footer = QHBoxLayout()
        footer.addStretch()
        cancel = QPushButton("取消")
        cancel.clicked.connect(self.reject)
        footer.addWidget(cancel)
        save = QPushButton("保存")
        save.setProperty("primary", True)
        save.clicked.connect(self.commit)
        footer.addWidget(save)
        box.addLayout(footer)
        self.list.setFocus()

    def codes(self):
        return [self.list.item(i).data(Qt.ItemDataRole.UserRole) for i in range(self.list.count())]

    def add_code(self, code):
        if code in self.codes():
            self.list.setCurrentRow(self.codes().index(code))
            return
        item = QListWidgetItem()
        item.setData(Qt.ItemDataRole.UserRole, code)
        item.setSizeHint(QSize(0, 40))
        self.list.addItem(item)
        self.renumber()

    def renumber(self, *args):
        for i, code in enumerate(self.codes()):
            self.list.item(i).setText(f"{i + 1}    {country_name(code)}")

    def add_country(self):
        text = self.country.currentText().strip()
        index = self.country.currentIndex()
        if not text or len(text) > 64 or any(ord(c) < 32 for c in text):
            self.issue.setText("请输入国家或节点关键词。")
            return
        code = (
            self.country.itemData(index)
            if index >= 0 and text == self.country.itemText(index)
            else normalize_priority([text])[0]
        )
        self.add_code(code)
        self.issue.clear()

    def move_selected(self, step):
        row = self.list.currentRow()
        target = row + step
        if row < 0 or not 0 <= target < self.list.count():
            return
        item = self.list.takeItem(row)
        self.list.insertItem(target, item)
        self.list.setCurrentRow(target)
        self.renumber()

    def remove_selected(self):
        row = self.list.currentRow()
        if row >= 0:
            self.list.takeItem(row)
            self.renumber()

    def commit(self):
        if not self.codes():
            self.issue.setText("请至少保留一个国家或地区。")
            return
        if self.owner.busy:
            self.issue.setText("正在处理连接，请稍后保存。")
            return
        self.owner.apply_priority(self.codes())
        self.accept()


class Settings(QDialog):
    def __init__(self, owner):
        super().__init__()
        self.owner = owner
        t = owner.t
        self.setWindowTitle("ClashOne 设置")
        self.setWindowIcon(QIcon(core.ICON_PATH))
        self.setStyleSheet(style(t))
        self.setMinimumSize(420, 440)
        self.resize(460, 480)
        box = QVBoxLayout(self)
        box.setContentsMargins(28, 26, 28, 22)
        box.setSpacing(0)
        box.addWidget(label("订阅与设置", 23, t["ink"], True))
        box.addSpacing(7)
        box.addSpacing(17)
        title = QHBoxLayout()
        title.addWidget(label("订阅源", 14, t["ink"], True))
        title.addStretch()
        add = QPushButton("添加链接")
        add.clicked.connect(self.add_url)
        title.addWidget(add)
        local = QPushButton("导入文件")
        local.clicked.connect(self.add_file)
        title.addWidget(local)
        box.addLayout(title)
        box.addSpacing(12)
        self.scroll = QScrollArea()
        self.scroll.setWidgetResizable(True)
        self.list = QWidget()
        self.list.setStyleSheet("background:transparent;")
        self.rows = QVBoxLayout(self.list)
        self.rows.setContentsMargins(0, 0, 5, 0)
        self.rows.setSpacing(8)
        self.empty_hint = label("暂无订阅，点击右上角添加链接或导入文件", 12, t["muted"])
        self.empty_hint.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.empty_hint.setMinimumHeight(72)
        self.rows.addWidget(self.empty_hint)
        self.rows.addStretch()
        self.scroll.setWidget(self.list)
        box.addWidget(self.scroll, 1)
        self.hidden = {
            tuple(k)
            for k in owner.settings.get("hidden_sources", [])
            if isinstance(k, (list, tuple)) and len(k) == 2
        }
        self.items = []
        self.quota_labels = {}
        saved = core.normalize_sources(owner.settings)
        seen = set()
        for s in saved:
            self.add_source(dict(s), True)
            seen.add(self.key(s))
        if not owner.preview and owner.settings.get("discover_verge", True):
            for uid, name, url in core.verge_profiles():
                if name in owner.settings.get("hidden_source_names", []):
                    continue
                p = core.verge_profile_file(uid)
                if p:
                    s = {"type": "file", "path": p, "label": name}
                    if self.key(s) not in seen and self.key(s) not in self.hidden:
                        self.add_source(s, False)
                        seen.add(self.key(s))
        self._sync_empty()
        box.addSpacing(14)
        country_row = QHBoxLayout()
        country_meta = QVBoxLayout()
        country_meta.setSpacing(2)
        country_meta.addWidget(label("国家优先级", 13, t["ink"], True))
        self.priority_summary = label("", 12, t["muted"])
        country_meta.addWidget(self.priority_summary)
        self._refresh_priority_summary()
        country_row.addLayout(country_meta, 1)
        edit = QPushButton("调整顺序")
        edit.clicked.connect(self.edit_priority)
        country_row.addWidget(edit)
        box.addLayout(country_row)
        box.addSpacing(12)
        self.direct = Check("国内流量直连", theme=t)
        self.direct.setChecked(bool(owner.settings.get("direct_cn")))
        box.addWidget(self.direct)
        box.addSpacing(8)
        self.autostart = Check("开机自启", theme=t)
        self.autostart.setChecked(bool(owner.settings.get("autostart")))
        box.addWidget(self.autostart)
        box.addSpacing(14)
        self.issue = label("", 12, "#FFB4AB" if t is DARK else "#C42B1C")
        self.issue.setWordWrap(True)
        box.addWidget(self.issue)
        line = QFrame()
        line.setFixedHeight(1)
        line.setStyleSheet(f"background:{t['line']};")
        box.addWidget(line)
        box.addSpacing(16)
        footer = QHBoxLayout()
        footer.addStretch()
        cancel = QPushButton("取消")
        cancel.clicked.connect(self.reject)
        footer.addWidget(cancel)
        self.save = QPushButton("保存")
        self.save.setProperty("primary", True)
        self.save.clicked.connect(self.commit)
        footer.addWidget(self.save)
        box.addLayout(footer)
        self.scroll.setFocus()

    def _sync_empty(self):
        self.empty_hint.setVisible(not self.items)

    def _refresh_priority_summary(self):
        names = [country_name(c) for c in normalize_priority(self.owner.settings.get("country_priority"))]
        self.priority_summary.setText(" → ".join(names))

    def edit_priority(self):
        CountryPriority(self.owner, self).exec()
        self._refresh_priority_summary()

    @staticmethod
    def key(s):
        return (
            s.get("type"),
            os.path.normcase(os.path.abspath(s.get("path", "")))
            if s.get("type") == "file"
            else s.get("url", "").strip(),
        )

    def add_source(self, s, checked):
        self.hidden.discard(self.key(s))
        for old, ck, row in self.items:
            if self.key(old) == self.key(s):
                ck.setChecked(True)
                return
        t = self.owner.t
        row = QFrame()
        row.setObjectName("sourceRow")
        row.setStyleSheet(
            f"QFrame#sourceRow{{background:{t['surface']};border:1px solid {t['line']};border-radius:8px;}}"
            f"QFrame#sourceRow:hover{{border-color:{t['muted']};}}"
        )
        layout = QHBoxLayout(row)
        layout.setContentsMargins(14, 11, 10, 11)
        layout.setSpacing(10)
        ck = Check(theme=t)
        ck.setFixedWidth(22)
        ck.setChecked(checked)
        ck.setAccessibleName(s.get("label") or "订阅源")
        layout.addWidget(ck)
        texts = QVBoxLayout()
        texts.setSpacing(2)
        name = s.get("label") or (
            "订阅链接" if s.get("type") == "http" else os.path.basename(s.get("path", ""))
        )
        title = label(name, 13, t["ink"] if checked else t["muted"], True)
        title.setWordWrap(True)
        ck.toggled.connect(
            lambda on, w=title: w.setStyleSheet(
                f"font-size:13px;font-weight:600;color:{t['ink'] if on else t['muted']};background:transparent;"
            )
        )
        texts.addWidget(title)
        title.setToolTip("在线订阅" if s.get("type") == "http" else "本地文件")
        quota = label("剩余 " + self.owner.allowance_values.get(self.key(s), "—"), 11, t["muted"])
        quota.setTextFormat(Qt.TextFormat.PlainText)
        texts.addWidget(quota)
        self.quota_labels[self.key(s)] = quota
        layout.addLayout(texts, 1)
        remove = QPushButton()
        remove.setProperty("quiet", True)
        remove.setIcon(icon("close", t["muted"]))
        remove.setFixedSize(30, 30)
        remove.setCursor(Qt.CursorShape.PointingHandCursor)
        remove.setToolTip("移除此订阅")
        remove.setAccessibleName("移除 " + name)
        item = (s, ck, row)
        remove.clicked.connect(lambda: self.remove_source(item))
        layout.addWidget(remove)
        self.items.append(item)
        self.rows.insertWidget(self.rows.count() - 1, row)
        self._sync_empty()

    def refresh_allowances(self):
        for source, _, _ in self.items:
            key = self.key(source)
            self.quota_labels[key].setText("剩余 " + self.owner.allowance_values.get(key, "—"))

    def remove_source(self, item):
        self.hidden.add(self.key(item[0]))
        self.items.remove(item)
        item[2].hide()
        self.rows.removeWidget(item[2])
        item[2].deleteLater()
        self._sync_empty()

    def add_url(self):
        dlg = SourceDialog(self, self.owner.t)
        if dlg.exec() == QDialog.DialogCode.Accepted:
            self.add_source(
                {
                    "type": "http",
                    "url": dlg.url.text().strip(),
                    "label": dlg.name.text().strip() or "订阅链接",
                },
                True,
            )

    def add_file(self):
        path, _ = QFileDialog.getOpenFileName(self, "选择订阅文件", "", "YAML 文件 (*.yaml *.yml)")
        if path:
            self.add_source({"type": "file", "path": path, "label": Path(path).stem}, True)

    def commit(self):
        sources = [s for s, ck, row in self.items if ck.isChecked()]
        for s in sources:
            if s["type"] == "file" and not os.path.isfile(s["path"]) and not self.owner.preview:
                self.issue.setText("订阅文件已移动或删除，请重新导入。")
                return
        if self.owner.busy:
            self.issue.setText("正在处理连接，请稍后保存。")
            return
        try:
            self.owner.set_autostart(self.autostart.isChecked())
        except Exception:
            self.issue.setText("开机自启设置失败，请以管理员身份运行后重试。")
            return
        self.owner.apply_settings(
            sources, self.direct.isChecked(), [list(k) for k in sorted(self.hidden)]
        )
        self.accept()


class Events(QObject):
    done = Signal(str, object)


class ToggleSwitch(QWidget):
    def __init__(self, checked=False, theme=LIGHT, parent=None):
        super().__init__(parent)
        self.checked = bool(checked)
        self.t = theme
        self.setFixedSize(34, 18)
        self.setAttribute(Qt.WidgetAttribute.WA_TransparentForMouseEvents)

    def paintEvent(self, event):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        track = "#0067C0" if self.checked else ("#555E6A" if self.t is DARK else "#9AA4B2")
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(QColor(track))
        p.drawRoundedRect(QRectF(0, 0, 34, 18), 9, 9)
        p.setBrush(QColor("#FFFFFF"))
        p.drawEllipse(QRectF(18 if self.checked else 2, 2, 14, 14))


class MenuRow(QPushButton):
    def __init__(
        self,
        text,
        glyph_kind,
        theme,
        tag="",
        primary=False,
        danger=False,
        muted_text=False,
        switch=None,
    ):
        super().__init__(text)
        self.glyph_kind = glyph_kind
        self.t = theme
        self.tag = tag
        self.primary = primary
        self.danger = danger
        self.muted_text = muted_text
        self.switch = switch
        self.setFixedHeight(36 if primary else 34)
        self.setCursor(Qt.CursorShape.PointingHandCursor)
        self.setFocusPolicy(Qt.FocusPolicy.StrongFocus)
        if switch is not None:
            row = QHBoxLayout(self)
            row.setContentsMargins(0, 0, 8, 0)
            row.addStretch()
            row.addWidget(switch, 0, Qt.AlignmentFlag.AlignVCenter)

    def paintEvent(self, event):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        t = self.t
        hovered = self.underMouse() and self.isEnabled()
        r = QRectF(0, 0, self.width(), self.height())
        p.setPen(Qt.PenStyle.NoPen)
        if self.danger and hovered:
            p.setBrush(QColor("#3E2224" if t is DARK else "#FDECEC"))
            p.drawRoundedRect(r, 7, 7)
            fg = "#FFB4AB" if t is DARK else "#C42B1C"
            ic = fg
        elif self.primary and self.isEnabled():
            base = QColor(t["soft"])
            if hovered:
                base = base.lighter(112) if t is DARK else base.darker(104)
            p.setBrush(base)
            p.drawRoundedRect(r, 8, 8)
            fg = t["accent"]
            ic = t["accent"]
        else:
            if hovered:
                p.setBrush(QColor(t["hover"]))
                p.drawRoundedRect(r, 7, 7)
            fg = (
                t["muted"]
                if not self.isEnabled() or (self.muted_text and not hovered)
                else t["ink"]
            )
            ic = t["accent"] if (self.primary and self.isEnabled()) else (fg if self.danger else t["muted"])
            if hovered and not self.muted_text:
                ic = t["ink"]
        glyph(p, self.glyph_kind, QRectF(8, (self.height() - 16) / 2, 16, 16), ic, 1.75)
        p.setFont(font(13, QFont.Weight.DemiBold if self.primary else QFont.Weight.Normal))
        p.setPen(QColor(fg))
        right_pad = 46 if self.switch is not None else (56 if self.tag else 8)
        p.drawText(
            QRect(32, 0, self.width() - 32 - right_pad, self.height()),
            Qt.AlignmentFlag.AlignVCenter | Qt.AlignmentFlag.AlignLeft,
            self.text(),
        )
        if self.tag:
            p.setFont(font(11, QFont.Weight.DemiBold))
            p.setPen(QColor(t["accent"] if self.isEnabled() else t["muted"]))
            p.drawText(
                QRect(self.width() - 62, 0, 54, self.height()),
                Qt.AlignmentFlag.AlignVCenter | Qt.AlignmentFlag.AlignRight,
                self.tag,
            )
        if self.hasFocus():
            p.setBrush(Qt.BrushStyle.NoBrush)
            p.setPen(QPen(QColor(t["accent"]), 1, Qt.PenStyle.DotLine))
            p.drawRoundedRect(r.adjusted(1, 1, -1, -1), 7, 7)


class CountryChip(QPushButton):
    def __init__(self, code, active, theme):
        super().__init__(country_name(code))
        self.code = code
        self.active = active
        self.t = theme
        self.setFixedHeight(30)
        self.setCursor(Qt.CursorShape.PointingHandCursor)
        self.setFocusPolicy(Qt.FocusPolicy.StrongFocus)
        self.setToolTip(f"切换到 {country_name(code)}")

    def paintEvent(self, event):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        t = self.t
        hovered = self.underMouse() and self.isEnabled()
        r = QRectF(0.5, 0.5, self.width() - 1, self.height() - 1)
        if self.active:
            fill = QColor(t["soft"])
            if hovered:
                fill = fill.lighter(112) if t is DARK else fill.darker(104)
            edge = t["accent"]
            fg = t["accent"]
        else:
            fill = QColor(t["hover"] if hovered else t["bg"])
            edge = t["muted"] if hovered else t["line"]
            fg = t["ink"] if self.isEnabled() else t["muted"]
        p.setBrush(fill)
        p.setPen(QPen(QColor(edge), 1))
        p.drawRoundedRect(r, 7, 7)
        text = self.fontMetrics().elidedText(self.text(), Qt.TextElideMode.ElideRight, self.width() - 14)
        p.setFont(font(12, QFont.Weight.DemiBold if self.active else QFont.Weight.Normal))
        p.setPen(QColor(fg))
        if self.active and self.width() >= 58:
            tw = p.fontMetrics().horizontalAdvance(text)
            total = 5 + 5 + tw
            sx = max(6.0, (self.width() - total) / 2)
            p.setPen(Qt.PenStyle.NoPen)
            p.setBrush(QColor(t["accent"]))
            p.drawEllipse(QRectF(sx, (self.height() - 5) / 2, 5, 5))
            p.setPen(QColor(fg))
            p.drawText(
                QRect(int(sx + 10), 0, self.width() - int(sx + 14), self.height()),
                Qt.AlignmentFlag.AlignVCenter | Qt.AlignmentFlag.AlignLeft,
                text,
            )
        else:
            p.drawText(self.rect(), Qt.AlignmentFlag.AlignCenter, text)
        if self.hasFocus():
            p.setBrush(Qt.BrushStyle.NoBrush)
            p.setPen(QPen(QColor(t["accent"]), 1, Qt.PenStyle.DotLine))
            p.drawRoundedRect(r.adjusted(1.5, 1.5, -1.5, -1.5), 6, 6)


class ContextMenu(QDialog):
    def __init__(self, owner, from_tray=False):
        super().__init__(
            None,
            Qt.WindowType.Popup
            | Qt.WindowType.FramelessWindowHint
            | Qt.WindowType.NoDropShadowWindowHint,
        )
        self.owner = owner
        self.t = owner.t
        self.chosen = None
        t = self.t
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground)
        self.setStyleSheet(style(t))
        self.setWindowTitle("ClashOne 菜单")
        self.setFixedWidth(244)
        box = QVBoxLayout(self)
        box.setContentsMargins(18, 16, 18, 18)
        box.setSpacing(4)

        # 1. Primary connection control
        if owner.busy:
            self.connect_btn = MenuRow("正在处理…", "power", t, primary=True)
            self.connect_btn.setEnabled(False)
        elif owner.connected:
            tag = f"{owner.delay} ms" if owner.delay else "已连接"
            self.connect_btn = MenuRow("断开连接", "power", t, tag=tag, primary=False)
        else:
            self.connect_btn = MenuRow("连接代理", "power", t, primary=True)
        self.connect_btn.clicked.connect(lambda: self.choose(owner.toggle))
        box.addWidget(self.connect_btn)

        box.addSpacing(4)
        box.addWidget(self._divider())
        box.addSpacing(4)

        # 2. Inline country quick-switch pills + priority shortcut
        sec_head = QHBoxLayout()
        sec_head.setContentsMargins(8, 0, 4, 0)
        sec_head.addWidget(label("切换国家", 11, t["muted"], True))
        sec_head.addStretch()
        self.order_btn = QPushButton("调整顺序")
        self.order_btn.setCursor(Qt.CursorShape.PointingHandCursor)
        self.order_btn.setStyleSheet(
            f"QPushButton{{background:transparent;border:0;border-radius:4px;padding:2px 4px;"
            f"font-size:11px;color:{t['muted']};min-height:16px;}}"
            f"QPushButton:hover{{background:{t['hover']};color:{t['accent']};}}"
        )
        self.order_btn.clicked.connect(lambda: self.choose(owner.open_priority))
        sec_head.addWidget(self.order_btn)
        box.addLayout(sec_head)

        codes = normalize_priority(owner.settings.get("country_priority"))
        cols = 3 if len(codes) == 3 and all(len(country_name(c)) <= 3 for c in codes) else 2
        grid = QGridLayout()
        grid.setContentsMargins(6, 2, 6, 2)
        grid.setSpacing(6)
        self.country_buttons = {}
        for idx, code in enumerate(codes):
            active = bool(owner.connected and country_name(code) == owner.region)
            chip = CountryChip(code, active, t)
            chip.setEnabled(not owner.busy)
            chip.clicked.connect(lambda checked=False, c=code: self.choose(lambda: owner.switch_country(c)))
            self.country_buttons[code] = chip
            grid.addWidget(chip, idx // cols, idx % cols)
        box.addLayout(grid)

        box.addSpacing(4)
        box.addWidget(self._divider())
        box.addSpacing(2)

        # 3. Settings & pet behavior
        self.settings_btn = MenuRow("订阅与设置", "sliders", t)
        self.settings_btn.clicked.connect(lambda: self.choose(owner.open_settings))
        box.addWidget(self.settings_btn)

        self.auto_switch = ToggleSwitch(bool(owner.settings.get("pet_auto_hide", False)), t)
        self.auto_hide_btn = MenuRow("自动贴边收起", "dock", t, switch=self.auto_switch)
        self.auto_hide_btn.setAccessibleName("自动贴边收起")
        self.auto_hide_btn.clicked.connect(self._toggle_auto_hide)
        box.addWidget(self.auto_hide_btn)

        self.reveal_btn = None
        if from_tray or owner.orb.collapsed:
            self.reveal_btn = MenuRow("归位到主屏", "locate", t)
            self.reveal_btn.clicked.connect(lambda: self.choose(owner.reveal))
            box.addWidget(self.reveal_btn)

        box.addSpacing(2)
        box.addWidget(self._divider())
        box.addSpacing(2)

        # 4. Diagnostics & exit
        self.log_btn = MenuRow("运行日志", "log", t, muted_text=True)
        self.log_btn.clicked.connect(lambda: self.choose(owner.open_log))
        box.addWidget(self.log_btn)

        self.quit_btn = MenuRow("退出 ClashOne", "exit", t, danger=True)
        self.quit_btn.clicked.connect(lambda: self.choose(owner.quit))
        box.addWidget(self.quit_btn)

    def _divider(self):
        line = QFrame()
        line.setFixedHeight(1)
        line.setStyleSheet(f"background:{self.t['line']};")
        return line

    def _toggle_auto_hide(self):
        nxt = not self.auto_switch.checked
        self.auto_switch.checked = nxt
        self.auto_switch.update()
        self.owner.set_pet_auto_hide(nxt)

    def choose(self, callback):
        self.chosen = callback
        self.accept()

    def popup_at(self, point):
        self.adjustSize()
        screen = QApplication.screenAt(point) or QApplication.primaryScreen()
        r = screen.availableGeometry()
        x = point.x() - self.width() + 12 if point.x() + self.width() > r.right() else point.x() - 10
        y = point.y() - self.height() + 12 if point.y() + self.height() > r.bottom() else point.y() - 8
        self.move(
            max(r.left(), min(r.right() - self.width() + 1, x)),
            max(r.top(), min(r.bottom() - self.height() + 1, y)),
        )
        self.exec()

    def keyPressEvent(self, event):
        if event.key() == Qt.Key.Key_Down:
            self.focusNextChild()
        elif event.key() == Qt.Key.Key_Up:
            self.focusPreviousChild()
        else:
            super().keyPressEvent(event)

    def paintEvent(self, event):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        dark = self.t is DARK
        for spread in range(9, 0, -1):
            p.setPen(Qt.PenStyle.NoPen)
            alpha = (9 if spread > 3 else 15) if dark else (3 if spread > 3 else 6)
            p.setBrush(QColor(0, 0, 0, alpha))
            p.drawRoundedRect(
                QRectF(
                    10 - spread,
                    11 - spread + 2,
                    self.width() - 20 + spread * 2,
                    self.height() - 20 + spread * 2,
                ),
                12 + spread,
                12 + spread,
            )
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(QColor(self.t["surface"]))
        p.drawRoundedRect(QRectF(10, 8, self.width() - 20, self.height() - 20), 12, 12)


class Controller(QObject):
    def __init__(self, preview=False, theme=None):
        super().__init__()
        self.preview = preview
        self.t = theme or (DARK if dark_mode() else LIGHT)
        self.connected = False
        self.busy = False
        self.error = ""
        self.status = "未连接"
        self.region = ""
        self.node = ""
        self.delay = None
        self.counts = {}
        self.session_bytes = 0
        self.usage_unavailable = False
        self.allowance_values = {}
        self.allowances = Allowances()
        self.usage_pending = False
        self.allowance_pending = False
        self.closing = False
        self.polling = False
        self.monitor_pending = False
        self.menu_open = False
        self.next_country = None
        self.priority_window = None
        self.settings = {"sources": [], "direct_cn": True} if preview else core.load_settings()
        self.engine = None if preview else core.Core()
        if not preview:
            self.settings = core.load_settings()
            self.engine.set_priority(self.settings.get("country_priority"))
        self.pool = ThreadPoolExecutor(max_workers=1, thread_name_prefix="ClashOne-actions")
        self.checks = ThreadPoolExecutor(max_workers=2, thread_name_prefix="ClashOne-checks")
        self.operation_lock = threading.RLock()
        self.events = Events()
        self.events.done.connect(self.finished)
        self.hide_timer = QTimer(self)
        self.hide_timer.setSingleShot(True)
        self.hide_timer.timeout.connect(self.hide_details)
        self.details = Details(self)
        self.orb = Orb(self)
        self.settings_window = None
        self.tray = None
        pos = self.settings.get("orb_position_qt", {})
        screen = QApplication.primaryScreen().availableGeometry()
        try:
            point = QPoint(int(pos["x"]), int(pos["y"]))
        except (KeyError, TypeError, ValueError):
            point = QPoint(screen.right() - 80, screen.center().y())
        self.orb.move(self.clamp(point, self.orb.size()))
        self.orb.dock()
        self.refresh()
        self.poll_timer = QTimer(self)
        self.poll_timer.timeout.connect(self.poll)
        self.usage_timer = QTimer(self)
        self.usage_timer.timeout.connect(self.poll_usage)
        self.allowance_timer = QTimer(self)
        self.allowance_timer.setSingleShot(True)
        self.allowance_timer.timeout.connect(self.poll_allowances)
        self.monitor_timer = QTimer(self)
        self.monitor_timer.timeout.connect(self.monitor)
        if not preview:
            self.usage_timer.start(2000)
            self.allowance_timer.start(300000)
            QTimer.singleShot(0, self.poll_allowances)
            self.poll_timer.start(10000)
            self.monitor_timer.start(45000)
            self.setup_tray()
            QTimer.singleShot(500, self.prewarm)

    @staticmethod
    def clamp(pos, size, reference=None):
        screen = QApplication.screenAt(reference or pos) or QApplication.primaryScreen()
        r = screen.availableGeometry()
        return QPoint(
            max(r.left(), min(r.right() - size.width() + 1, pos.x())),
            max(r.top(), min(r.bottom() - size.height() + 1, pos.y())),
        )

    def submit(self, kind, fn):
        if kind in ("poll", "monitor", "ai", "usage", "allowances"):
            future = self.checks.submit(fn)
        else:

            def serialized():
                with self.operation_lock:
                    return fn()

            future = self.pool.submit(serialized)

        def done(f):
            if self.closing:
                return
            try:
                result = (True, f.result())
            except Exception as e:
                result = (False, str(e))
            self.events.done.emit(kind, result)

        future.add_done_callback(done)

    def prepare(self, country=None):
        if not self.engine.alive():
            self.engine.write_config(
                core.normalize_sources(self.settings),
                bool(self.settings.get("direct_cn")),
                country_priority=self.settings.get("country_priority"),
            )
            self.engine.start()
            self.engine.wait_ready(20)
        result = self.engine.pick_best(budget=3, priority=[country] if country else None)
        if not result[1]:
            raise RuntimeError(
                f"{country_name(country)}没有可用节点"
                if country
                else "没有可用节点，请检查国家优先级或订阅。"
            )
        if not self.engine.select_node(result[1]):
            raise RuntimeError("节点切换失败，请重试。")
        return result

    def prewarm(self):
        if self.busy or self.closing or not core.normalize_sources(self.settings):
            return
        self.busy = True
        self.status = "准备中"
        self.refresh()
        self.submit("warm", self.prepare)

    def toggle(self):
        if self.busy or self.closing:
            return
        if not self.connected and not core.normalize_sources(self.settings):
            self.next_country = None
            self.open_settings()
            return
        if not self.preview and not self.connected and not core.is_admin():
            QMessageBox.warning(
                self.orb, "需要管理员权限", "请退出 ClashOne，重新启动并允许管理员权限。"
            )
            return
        country = self.next_country
        self.next_country = None
        on = not self.connected
        self.busy = True
        self.error = ""
        self.status = "连接中" if on else "断开中"
        self.refresh()
        if self.preview:
            QTimer.singleShot(
                600,
                lambda: self.finished(
                    "connect" if on else "disconnect",
                    (True, ("新加坡", "示例订阅 · Singapore 04", 86) if on else None),
                ),
            )
            return

        def work():
            if not on:
                try:
                    self.engine.set_tun(False)
                except Exception:
                    self.engine.stop()
                return None
            picked = self.prepare(country)
            try:
                self.engine.set_tun(True)
                if not self.engine.tun_on():
                    raise RuntimeError("虚拟网卡未开启")
            except Exception:
                self.engine.stop()
                self.engine.write_config(
                    core.normalize_sources(self.settings),
                    bool(self.settings.get("direct_cn")),
                    tun_on=True,
                    country_priority=self.settings.get("country_priority"),
                )
                self.engine.start()
                self.engine.wait_ready(20)
                picked = self.engine.pick_best(budget=4, priority=[country] if country else None)
                if (
                    not picked[1]
                    or not self.engine.select_node(picked[1])
                    or not self.engine.tun_on()
                ):
                    self.engine.stop()
                    raise RuntimeError("连接失败，请检查权限和订阅。")
            return picked

        def safe_work():
            try:
                return work()
            except Exception:
                self.engine.stop()
                raise

        self.submit("connect" if on else "disconnect", safe_work)

    def finished(self, kind, result):
        if self.closing:
            return
        ok, data = result
        if kind == "usage":
            self.usage_pending = False
            self.usage_unavailable = not ok
            if ok:
                self.session_bytes = data
        elif kind == "allowances":
            self.allowance_pending = False
            if not self.preview:
                self.allowance_timer.start(300000)
            if ok:
                sources, values = data
                if sources == core.normalize_sources(self.settings):
                    self.allowance_values = values
                    if self.settings_window:
                        self.settings_window.refresh_allowances()
                else:
                    self.poll_allowances()
        elif kind == "poll":
            self.polling = False
            if ok and self.connected:
                self.region, self.node, self.delay, self.counts, _ = data
                if self.error == "暂时无法读取状态，请检查内核。":
                    self.error = ""
            elif not ok and self.connected:
                self.error = "暂时无法读取状态，请检查内核。"
        elif kind == "monitor":
            self.monitor_pending = False
            if ok and data and self.connected:
                self.region, self.node, self.delay = data
        elif kind == "quit":
            self.pool.shutdown(wait=False, cancel_futures=True)
            self.checks.shutdown(wait=False, cancel_futures=True)
            QApplication.quit()
            return
        elif kind == "ai":
            return
        else:
            self.busy = False
            if ok:
                self.error = ""
                if kind == "connect":
                    self.connected = True
                    self.region, self.node, self.delay = data
                    if not self.preview:
                        self.submit("ai", self.engine.warm_ai)
                elif kind in ("disconnect", "reload"):
                    self.connected = False
                elif kind == "switch":
                    self.region, self.node, self.delay = data
                if kind == "reload" and data:
                    self.toggle()
                    return
            else:
                self.error = data[:160]
                if kind == "connect":
                    self.connected = False
            self.status = "已连接" if self.connected else ("连接失败" if self.error else "未连接")
        if not self.closing:
            self.refresh()

    def refresh(self):
        self.orb.refresh()
        if self.preview or self.details.isVisible():
            self.details.refresh()
        if self.tray:
            self.tray.setToolTip("ClashOne · " + self.status)

    def poll_usage(self):
        if self.preview or self.closing or self.usage_pending:
            return
        self.usage_timer.setInterval(2000 if self.details.isVisible() else 5000)
        if not self.engine.alive():
            total = self.engine.usage.total
            if self.session_bytes != total or self.usage_unavailable:
                self.session_bytes = total
                self.usage_unavailable = False
                self.refresh()
            return
        self.usage_pending = True
        self.submit("usage", self.engine.traffic_total)

    def poll_allowances(self):
        if self.preview or self.closing or self.allowance_pending:
            return
        self.allowance_pending = True
        sources = core.normalize_sources(self.settings)

        def work():
            values = {}
            for source in sources:
                values[Settings.key(source)] = self.allowances.read(core.subscription_url(source))
            return sources, values

        self.submit("allowances", work)

    def poll(self):
        self.poll_timer.setInterval(2000 if self.details.isVisible() else 10000)
        if self.preview or not self.connected or self.busy or self.polling or self.closing:
            return
        self.polling = True
        self.submit("poll", self.engine.state)

    def monitor(self):
        if self.preview or not self.connected or self.busy or self.closing or self.monitor_pending:
            return
        self.monitor_pending = True

        def work():
            if core.probe_via_mixed() or core.probe_via_mixed():
                return None
            old = self.engine.state()[1]
            delays = self.engine.provider_nodes()
            delays.pop(old, None)
            picked = self.engine._best_in(delays)
            with self.operation_lock:
                if not self.connected or self.busy or self.closing:
                    return None
                if picked[1] and self.engine.select_node(picked[1]):
                    return picked

        self.submit("monitor", work)

    def show_details(self):
        if (
            self.closing
            or (self.settings_window and self.settings_window.isVisible())
            or (self.priority_window and self.priority_window.isVisible())
        ):
            return
        self.hide_timer.stop()
        self.orb.expand()
        self.details.refresh()
        r = (
            QApplication.screenAt(self.orb.anchor) or QApplication.primaryScreen()
        ).availableGeometry()
        anchor = self.orb.anchor
        x = (
            anchor.x() - self.details.width() - 2
            if self.orb.dock_side == "right"
            else anchor.x() + PET_WIDTH
        )
        self.details.move(self.clamp(QPoint(x, anchor.y() - 6), self.details.size(), anchor))
        self.details.show()
        self.details.raise_()
        if not self.preview:
            self.poll()
            self.poll_usage()

    def hide_details(self):
        if not self.details.underMouse() and not self.orb.underMouse():
            self.details.hide()

    def save_position(self):
        pos = {"x": self.orb.anchor.x(), "y": self.orb.anchor.y()}
        self.settings["orb_position_qt"] = pos
        if not self.preview:
            s = core.load_settings()
            s["orb_position_qt"] = pos
            core.save_settings(s)

    def open_settings(self):
        self.details.hide()
        self.hide_timer.stop()
        if self.settings_window and self.settings_window.isVisible():
            self.settings_window.raise_()
            self.settings_window.activateWindow()
            return
        self.settings_window = Settings(self)
        self.settings_window.show()
        self.settings_window.activateWindow()

    def open_priority(self):
        self.details.hide()
        self.hide_timer.stop()
        if self.priority_window and self.priority_window.isVisible():
            self.priority_window.raise_()
            self.priority_window.activateWindow()
            return
        self.priority_window = CountryPriority(self)
        self.priority_window.show()
        self.priority_window.activateWindow()

    def apply_priority(self, priority):
        if self.busy or self.closing:
            return
        priority = normalize_priority(priority)
        if priority == normalize_priority(self.settings.get("country_priority")):
            return
        self.settings["country_priority"] = priority
        if self.preview:
            self.refresh()
            return
        saved = core.load_settings()
        saved["country_priority"] = priority
        core.save_settings(saved)
        reconnect = self.connected
        self.busy = True
        self.status = "应用优先级"
        self.error = ""
        self.refresh()

        def reload_policy():
            self.engine.stop()
            self.engine.set_priority(priority)
            return reconnect

        self.submit("reload", reload_policy)

    def switch_country(self, code):
        if self.busy or self.closing:
            return
        if code not in normalize_priority(self.settings.get("country_priority")):
            return
        if not self.connected:
            self.next_country = code
            self.toggle()
            return
        self.busy = True
        self.status = "切换中"
        self.error = ""
        self.refresh()
        if self.preview:
            QTimer.singleShot(
                300,
                lambda: self.finished(
                    "switch", (True, (country_name(code), country_name(code) + " · 示例节点", 86))
                ),
            )
            return

        def work():
            picked = self.engine.pick_best(budget=3, priority=[code])
            if not picked[1]:
                raise RuntimeError(f"{country_name(code)}没有可用节点，已保留当前线路。")
            old = self.engine.state()[1]
            try:
                if not self.engine.select_node(picked[1]):
                    raise RuntimeError("节点切换失败")
            except Exception:
                if old:
                    self.engine.select_node(old)
                raise
            return picked

        self.submit("switch", work)

    def apply_settings(self, sources, direct, hidden_sources=None):
        self.settings.update(
            sources=sources, source=sources[0] if sources else None, direct_cn=direct
        )
        self.allowance_values = {}
        self.poll_allowances()
        if hidden_sources is not None:
            self.settings["hidden_sources"] = hidden_sources
        if not self.preview:
            saved = core.load_settings()
            saved.update(self.settings)
            core.save_settings(saved)
            reconnect = self.connected and bool(sources)
            self.busy = True
            self.status = "应用设置"
            self.refresh()

            def reload():
                self.engine.stop()
                return reconnect

            self.submit("reload", reload)
        else:
            self.refresh()

    def open_log(self):
        os.makedirs(core.LOG_DIR, exist_ok=True)
        path = os.path.join(core.LOG_DIR, "core.log")
        if not os.path.exists(path):
            Path(path).write_text("", encoding="utf-8")
        if os.name == "nt":
            os.startfile(path)

    def menu(self, point, from_tray=False):
        self.hide_timer.stop()
        self.orb.hover_timer.stop()
        self.orb.fold_timer.stop()
        self.details.hide()
        self.menu_open = True
        popup = ContextMenu(self, from_tray=from_tray)
        try:
            popup.popup_at(point)
        finally:
            self.menu_open = False
            self.orb.fold_timer.start(900)
        if popup.chosen and not self.closing:
            popup.chosen()

    def setup_tray(self):
        if QSystemTrayIcon.isSystemTrayAvailable():
            self.tray = QSystemTrayIcon(QIcon(core.ICON_PATH), self)
            self.tray.activated.connect(
                lambda reason: (
                    self.reveal()
                    if reason == QSystemTrayIcon.ActivationReason.Trigger
                    else self.menu(QCursor.pos(), from_tray=True)
                    if reason == QSystemTrayIcon.ActivationReason.Context
                    else None
                )
            )
            self.tray.show()

    def reveal(self):
        screen = QApplication.primaryScreen().availableGeometry()
        self.orb.fold_anim.stop()
        self.orb.fold = 0.0
        self.orb.resize(PET_WIDTH, PET_HEIGHT)
        self.orb.move(screen.right() - PET_WIDTH + 1, screen.center().y())
        self.orb.dock()
        self.orb.show()
        self.orb.raise_()
        self.show_details()
        self.orb.fold_timer.start(1800)

    def set_pet_auto_hide(self, enabled):
        self.settings["pet_auto_hide"] = bool(enabled)
        if not self.preview:
            saved = core.load_settings()
            saved["pet_auto_hide"] = bool(enabled)
            core.save_settings(saved)
        if enabled:
            self.orb.fold_timer.start(900)
        else:
            self.orb.expand()

    def set_autostart(self, enabled):
        if bool(self.settings.get("autostart")) == bool(enabled):
            return
        if not self.preview:
            import startup

            startup.set_enabled(enabled)
            saved = core.load_settings()
            saved["autostart"] = bool(enabled)
            core.save_settings(saved)
        self.settings["autostart"] = bool(enabled)

    def shutdown_now(self):
        if self.closing:
            return
        self.closing = True
        for timer in (
            self.poll_timer,
            self.usage_timer,
            self.allowance_timer,
            self.monitor_timer,
            self.hide_timer,
            self.orb.fold_timer,
            self.orb.fold_anim,
            self.orb.hover_timer,
            self.orb.anim,
        ):
            timer.stop()
        self.orb.hide()
        self.details.hide()
        if self.settings_window:
            self.settings_window.close()
        if self.priority_window:
            self.priority_window.close()
        if self.tray:
            self.tray.hide()
        try:
            if not self.preview:
                self.engine.shutdown()
        finally:
            self.connected = False
            self.pool.shutdown(wait=False, cancel_futures=True)
            self.checks.shutdown(wait=False, cancel_futures=True)

    def session_shutdown(self, manager):
        # Finish exiting even if another app later cancels Windows shutdown.
        self.quit()

    def quit(self):
        try:
            self.shutdown_now()
        finally:
            QApplication.quit()


_MUTEX = None


def acquire_lock():
    global _MUTEX
    if os.name != "nt":
        return True
    from ctypes import wintypes

    k = ctypes.windll.kernel32
    k.CreateMutexW.argtypes = [ctypes.c_void_p, wintypes.BOOL, wintypes.LPCWSTR]
    k.CreateMutexW.restype = wintypes.HANDLE
    _MUTEX = k.CreateMutexW(None, False, "Local\\ClashOneSingleInstance")
    return bool(_MUTEX) and k.GetLastError() != 183


def main():
    preview = "--preview" in sys.argv
    if not preview and os.name == "nt" and not core.is_admin():
        if core.elevate_and_run(
            str(Path(__file__).resolve()), "--on" if "--on" in sys.argv else ""
        ):
            return
    qapp = QApplication(sys.argv)
    qapp.setApplicationName("ClashOne")
    qapp.setQuitOnLastWindowClosed(False)
    qapp.setFont(font())
    qapp.setWindowIcon(QIcon(core.ICON_PATH))
    if not preview and not acquire_lock():
        QMessageBox.information(
            None, "ClashOne", "ClashOne 已在运行。请先退出旧版本，再启动新界面。"
        )
        return
    ui = Controller(preview=preview)
    ui.orb.show()
    qapp.aboutToQuit.connect(ui.shutdown_now)
    qapp.commitDataRequest.connect(ui.session_shutdown, Qt.ConnectionType.DirectConnection)
    if "--on" in sys.argv:
        QTimer.singleShot(100, ui.toggle)
    try:
        result = qapp.exec()
    finally:
        ui.shutdown_now()
    sys.exit(result)


if __name__ == "__main__":
    main()
