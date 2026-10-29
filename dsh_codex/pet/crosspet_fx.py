"""CrossPet 立绘周围的忙碌特效 + 脚下名牌（对齐 crosspet/app/web/effects.js + #caption）。

不依赖 SMIL；用 QPainter 画静态但可随时间微动的小窗 / 光晕 / 名牌，
供 ``PetSprite`` / ``PetWindow`` 在 CrossPet 罩层激活时叠画。肥鱼模式不走这里。
"""

from __future__ import annotations

import math
import time
from typing import Iterable

from PySide6.QtCore import QPointF, QRect, QRectF, Qt
from PySide6.QtGui import (
    QColor,
    QFont,
    QPainter,
    QPainterPath,
    QPen,
)

INK = QColor("#4a2418")
CAPTION_BG = QColor(255, 255, 255, 217)  # rgba(255,255,255,.85)
CAPTION_FG = QColor("#6b4a3a")

# 忙碌姿态：出浮动小窗；idle/sleep 等不出
ACTIVE_POSES = frozenset({
    "thinking", "listening", "asking", "reading", "writing", "running",
    "searching", "delegating", "drawing", "hum", "update", "compact",
    "busy", "busy_left", "busy_right", "swamped", "swamped_left", "swamped_right",
    "oops", "surprised", "happy", "proud",
})

AURA = {
    "idle": ("#ffd9b0", 0.35),
    "listening": ("#ffb27a", 0.45),
    "thinking": ("#9ec5ff", 0.45),
    "reading": ("#ffe08a", 0.5),
    "writing": ("#ffd38a", 0.45),
    "running": ("#9be7b4", 0.45),
    "searching": ("#a6e3ff", 0.45),
    "delegating": ("#d7c4ff", 0.45),
    "happy": ("#fff08a", 0.6),
    "proud": ("#ffd54a", 0.6),
    "oops": ("#ff9b9b", 0.5),
    "asking": ("#c9d4ff", 0.5),
    "drawing": ("#ffd6e8", 0.45),
    "hum": ("#ffd0e6", 0.45),
    "busy": ("#9ec5ff", 0.5),
    "busy_left": ("#9ec5ff", 0.5),
    "busy_right": ("#9ec5ff", 0.5),
    "swamped": ("#ffb27a", 0.55),
    "swamped_left": ("#ffb27a", 0.55),
    "swamped_right": ("#ffb27a", 0.55),
}


def pose_is_active(pose: str) -> bool:
    p = (pose or "").strip().lower()
    if p in ACTIVE_POSES:
        return True
    return p.startswith("busy_") or p.startswith("swamped_")


def aura_key(pose: str) -> str:
    p = (pose or "idle").strip().lower() or "idle"
    if p.startswith("busy"):
        return "busy"
    if p.startswith("swamped"):
        return "swamped"
    return p if p in AURA else "thinking"


def card_kind_for_pose(pose: str) -> str:
    """多会话小卡片 / 单会话 surroundings 的道具种类（对齐 CrossFx.cardProp）。"""
    p = (pose or "thinking").strip().lower()
    if p in ("listening",):
        return "chat"
    if p in ("asking",):
        return "choice"
    if p in ("reading",):
        return "viewer"
    if p in ("writing", "compact"):
        return "editor"
    if p in ("running",):
        return "terminal"
    if p in ("searching",):
        return "browser"
    if p in ("delegating",):
        return "task"
    if p in ("drawing",):
        return "easel"
    if p in ("oops", "surprised"):
        return "error"
    if p in ("happy", "proud"):
        return "checklist"
    if p in ("hum",):
        return "music"
    return "thought"  # thinking / busy / default


def _traffic_lights(painter: QPainter, x: float, y: float, r: float = 3.2) -> None:
    for i, color in enumerate(("#ff5f56", "#ffbd2e", "#27c93f")):
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(QColor(color))
        painter.drawEllipse(QPointF(x + i * (r * 2.8 + 1.5), y), r, r)


def _win_frame(
    painter: QPainter,
    rect: QRectF,
    *,
    dark: bool = False,
    accent: QColor | None = None,
) -> None:
    painter.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    radius = min(9.0, rect.height() * 0.12)
    path = QPainterPath()
    path.addRoundedRect(rect, radius, radius)
    if dark:
        painter.setPen(QPen(QColor("#ffffff"), 2.2))
        painter.setBrush(QColor("#262626"))
    else:
        painter.setPen(QPen(INK, 2.0))
        painter.setBrush(QColor("#ffffff"))
    painter.drawPath(path)
    if not dark:
        title = QRectF(rect.x(), rect.y(), rect.width(), min(16.0, rect.height() * 0.22))
        title_path = QPainterPath()
        title_path.addRoundedRect(title, radius, radius)
        # 盖住下圆角：再填一块
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(accent or QColor("#eef1f5"))
        painter.drawPath(title_path)
        painter.drawRect(QRectF(title.x(), title.center().y(), title.width(), title.height() / 2))
    _traffic_lights(painter, rect.x() + 10, rect.y() + 8, r=max(2.4, rect.width() * 0.028))


def _draw_terminal(painter: QPainter, rect: QRectF, phase: float) -> None:
    """对齐 effects.js terminal：暗色窗 + `$ npm test` / `✓ 12 passed` / `$ git add .`。"""
    _win_frame(painter, rect, dark=True)
    lines = [
        ("$ npm test", "#e8e8e8"),
        ("✓ 12 passed", "#7CFC9A"),
        ("$ git add .", "#e8e8e8"),
    ]
    font = QFont("Consolas", max(7, int(rect.height() * 0.13)))
    font.setStyleHint(QFont.StyleHint.Monospace)
    painter.setFont(font)
    top = rect.y() + rect.height() * 0.32
    row_h = rect.height() * 0.20
    for i, (text, color) in enumerate(lines):
        # SMIL：按行延迟显现
        appear = (phase - i * 0.25) % 1.0
        alpha = 1.0 if appear > 0.08 else max(0.0, appear / 0.08)
        c = QColor(color)
        c.setAlphaF(alpha)
        painter.setPen(c)
        painter.drawText(
            QPointF(rect.x() + 8, top + i * row_h + row_h * 0.55),
            text,
        )


def _draw_viewer(painter: QPainter, rect: QRectF, phase: float) -> None:
    _win_frame(painter, rect, dark=False)
    cols = ["#c678dd", "#61afef", "#98c379", "#61afef", "#e5c07b", "#98c379", "#c678dd"]
    widths = [0.55, 0.72, 0.42, 0.65, 0.34, 0.58, 0.48]
    top = rect.y() + rect.height() * 0.28
    row_h = rect.height() * 0.09
    for i, (col, w) in enumerate(zip(cols, widths)):
        y = top + i * row_h
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(QColor("#c9ced6"))
        painter.drawRoundedRect(QRectF(rect.x() + 8, y, 6, row_h * 0.45), 2, 2)
        painter.setBrush(QColor(col))
        painter.drawRoundedRect(
            QRectF(rect.x() + 18, y, (rect.width() - 28) * w, row_h * 0.45), 2, 2)
    # 扫描高亮
    scan_y = top + ((phase % 1.0) * (rect.height() * 0.55))
    painter.setBrush(QColor(255, 211, 107, 70))
    painter.drawRoundedRect(QRectF(rect.x() + 4, scan_y, rect.width() - 8, row_h * 1.1), 3, 3)


def _draw_editor(painter: QPainter, rect: QRectF, phase: float) -> None:
    _win_frame(painter, rect, dark=True)
    widths = [0.62, 0.48, 0.74, 0.36, 0.58]
    colors = ["#e5c07b", "#61afef", "#98c379", "#c678dd", "#61afef"]
    top = rect.y() + rect.height() * 0.28
    row_h = rect.height() * 0.12
    font = QFont("Consolas", max(7, int(rect.height() * 0.1)))
    painter.setFont(font)
    for i, (w, col) in enumerate(zip(widths, colors)):
        t0 = 0.05 + i * 0.16
        local = (phase - t0) % 1.0
        grow = 0.0 if local < 0 else min(1.0, local / 0.12)
        y = top + i * row_h
        painter.setPen(QColor("#7CFC9A"))
        painter.drawText(QPointF(rect.x() + 7, y + row_h * 0.55), "+")
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(QColor(col))
        painter.drawRoundedRect(
            QRectF(rect.x() + 18, y, (rect.width() - 28) * w * grow, row_h * 0.4), 2.5, 2.5)


def _draw_chat(painter: QPainter, rect: QRectF, phase: float) -> None:
    _win_frame(painter, rect, dark=False)
    # 蓝气泡
    bubble = QRectF(rect.x() + rect.width() * 0.32, rect.y() + rect.height() * 0.32,
                    rect.width() * 0.55, rect.height() * 0.22)
    painter.setPen(Qt.PenStyle.NoPen)
    painter.setBrush(QColor("#5b8def"))
    painter.drawRoundedRect(bubble, bubble.height() / 2, bubble.height() / 2)
    # 输入三点
    cy = rect.y() + rect.height() * 0.72
    for i in range(3):
        bounce = math.sin((phase * 2 * math.pi) + i * 0.9) * 2.5
        painter.setBrush(QColor("#9aa3ad"))
        painter.drawEllipse(QPointF(rect.x() + 18 + i * 10, cy + bounce), 3.2, 3.2)


def _draw_browser(painter: QPainter, rect: QRectF, phase: float) -> None:
    _win_frame(painter, rect, dark=False)
    # 搜索框
    bar = QRectF(rect.x() + 8, rect.y() + rect.height() * 0.28, rect.width() - 16, rect.height() * 0.16)
    painter.setPen(QPen(QColor("#c9ced6"), 1.2))
    painter.setBrush(QColor("#f4f6f9"))
    painter.drawRoundedRect(bar, bar.height() / 2, bar.height() / 2)
    painter.setPen(Qt.PenStyle.NoPen)
    typed = min(1.0, (phase % 1.0) / 0.35) * (bar.width() * 0.55)
    painter.setBrush(QColor("#8a93a0"))
    painter.drawRoundedRect(QRectF(bar.x() + 18, bar.center().y() - 2, typed, 4), 2, 2)
    widths = [0.82, 0.68, 0.75]
    for i, w in enumerate(widths):
        y = rect.y() + rect.height() * (0.52 + i * 0.14)
        appear = 1.0 if (phase % 1.0) > 0.3 + i * 0.12 else 0.25
        c = QColor("#5b8def" if i == 0 else "#c9ced6")
        c.setAlphaF(appear)
        painter.setBrush(c)
        painter.drawRoundedRect(QRectF(rect.x() + 10, y, (rect.width() - 20) * w, 4), 2, 2)


def _draw_thought(painter: QPainter, rect: QRectF, phase: float, *, flip: bool = False) -> None:
    painter.save()
    if flip:
        cx = rect.center().x()
        painter.translate(cx, 0)
        painter.scale(-1, 1)
        painter.translate(-cx, 0)
    path = QPainterPath()
    # 云朵主体
    path.addEllipse(QRectF(rect.x() + rect.width() * 0.08, rect.y() + rect.height() * 0.18,
                           rect.width() * 0.55, rect.height() * 0.55))
    path.addEllipse(QRectF(rect.x() + rect.width() * 0.35, rect.y() + rect.height() * 0.05,
                           rect.width() * 0.5, rect.height() * 0.55))
    path.addEllipse(QRectF(rect.x() + rect.width() * 0.15, rect.y() + rect.height() * 0.35,
                           rect.width() * 0.7, rect.height() * 0.5))
    # effects.js thoughtCloud：整朵云 translate 0→-5→0，三点 opacity 0.2↔1
    bob = math.sin(phase * 2 * math.pi) * 5.0
    painter.translate(0, bob)
    painter.setPen(QPen(INK, 2.2))
    painter.setBrush(QColor("#ffffff"))
    painter.drawPath(path)
    # 尾泡
    painter.drawEllipse(QPointF(rect.x() + rect.width() * 0.12, rect.y() + rect.height() * 0.78), 5, 5)
    painter.drawEllipse(QPointF(rect.x() + rect.width() * 0.02, rect.y() + rect.height() * 0.92), 3.2, 3.2)
    # 三点（相位错开，跳动更明显）
    for i in range(3):
        pulse = 0.2 + 0.8 * (0.5 + 0.5 * math.sin((phase * 2 * math.pi) + i * 0.9))
        c = QColor("#5b8def")
        c.setAlphaF(pulse)
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(c)
        painter.drawEllipse(
            QPointF(rect.x() + rect.width() * (0.35 + i * 0.18), rect.y() + rect.height() * 0.42),
            5.0, 5.0)
    painter.restore()


def _draw_task(painter: QPainter, rect: QRectF, phase: float) -> None:
    _win_frame(painter, rect, dark=False)
    for i in range(3):
        cy = rect.y() + rect.height() * (0.38 + i * 0.2)
        done = (phase + i * 0.25) % 1.0 > 0.55
        painter.setPen(QPen(QColor("#c9ced6"), 2))
        painter.setBrush(Qt.BrushStyle.NoBrush)
        painter.drawEllipse(QPointF(rect.x() + 14, cy), 5.5, 5.5)
        if done:
            painter.setPen(Qt.PenStyle.NoPen)
            painter.setBrush(QColor("#3fb950"))
            painter.drawEllipse(QPointF(rect.x() + 14, cy), 6, 6)
            painter.setPen(QPen(QColor("#ffffff"), 2))
            painter.drawLine(QPointF(rect.x() + 11, cy), QPointF(rect.x() + 13.5, cy + 2.5))
            painter.drawLine(QPointF(rect.x() + 13.5, cy + 2.5), QPointF(rect.x() + 18, cy - 3))
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(QColor("#c9ced6"))
        painter.drawRoundedRect(QRectF(rect.x() + 26, cy - 2.5, rect.width() * (0.55 - i * 0.06), 5), 2.5, 2.5)


def _draw_error(painter: QPainter, rect: QRectF, phase: float) -> None:
    shake = math.sin(phase * 12) * 2.5
    r = QRectF(rect.x() + shake, rect.y(), rect.width(), rect.height())
    _win_frame(painter, r, dark=False, accent=QColor("#fde2e1"))
    painter.setPen(Qt.PenStyle.NoPen)
    painter.setBrush(QColor("#e5484d"))
    painter.drawEllipse(QPointF(r.x() + 18, r.y() + r.height() * 0.55), 8, 8)
    painter.setPen(QPen(QColor("#ffffff"), 2.2))
    painter.drawLine(QPointF(r.x() + 15, r.y() + r.height() * 0.55 - 3),
                     QPointF(r.x() + 21, r.y() + r.height() * 0.55 + 3))
    painter.drawLine(QPointF(r.x() + 21, r.y() + r.height() * 0.55 - 3),
                     QPointF(r.x() + 15, r.y() + r.height() * 0.55 + 3))
    painter.setPen(Qt.PenStyle.NoPen)
    painter.setBrush(QColor(229, 72, 77, 200))
    painter.drawRoundedRect(QRectF(r.x() + 32, r.y() + r.height() * 0.42, r.width() * 0.5, 5), 2, 2)
    painter.setBrush(QColor("#f2a7a9"))
    painter.drawRoundedRect(QRectF(r.x() + 32, r.y() + r.height() * 0.55, r.width() * 0.38, 4), 2, 2)


def _draw_checklist(painter: QPainter, rect: QRectF, phase: float) -> None:
    _win_frame(painter, rect, dark=False, accent=QColor("#e6f6ea"))
    for i in range(3):
        cy = rect.y() + rect.height() * (0.38 + i * 0.2)
        painter.setPen(QPen(QColor("#3fb950"), 2))
        painter.setBrush(QColor("#ffffff"))
        painter.drawRoundedRect(QRectF(rect.x() + 10, cy - 6, 12, 12), 3, 3)
        if (phase + i * 0.2) % 1.0 > 0.25:
            painter.setPen(QPen(QColor("#3fb950"), 2.4))
            painter.drawLine(QPointF(rect.x() + 13, cy), QPointF(rect.x() + 15.5, cy + 2.5))
            painter.drawLine(QPointF(rect.x() + 15.5, cy + 2.5), QPointF(rect.x() + 19.5, cy - 3))
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(QColor("#c9ced6"))
        painter.drawRoundedRect(QRectF(rect.x() + 28, cy - 2.5, rect.width() * 0.5, 5), 2.5, 2.5)


def _draw_music(painter: QPainter, rect: QRectF, phase: float) -> None:
    _win_frame(painter, rect, dark=False, accent=QColor("#fde7f0"))
    for i in range(5):
        h = rect.height() * (0.15 + 0.25 * (0.5 + 0.5 * math.sin(phase * 6 + i)))
        x = rect.x() + rect.width() * 0.35 + i * 10
        y = rect.y() + rect.height() * 0.7 - h
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(QColor("#e07a9a"))
        painter.drawRoundedRect(QRectF(x, y, 6, h), 2, 2)


def _draw_choice(painter: QPainter, rect: QRectF, phase: float) -> None:
    _win_frame(painter, rect, dark=False, accent=QColor("#eef0fb"))
    painter.setPen(Qt.PenStyle.NoPen)
    painter.setBrush(QColor(107, 74, 58, 140))
    painter.drawRoundedRect(QRectF(rect.x() + 10, rect.y() + rect.height() * 0.28,
                                   rect.width() * 0.55, 6), 3, 3)
    for i in range(2):
        oy = rect.y() + rect.height() * (0.48 + i * 0.22)
        painter.setPen(QPen(QColor("#d5dbe3"), 1.6))
        painter.setBrush(QColor("#ffffff"))
        painter.drawRoundedRect(QRectF(rect.x() + 10, oy, rect.width() - 20, rect.height() * 0.16), 8, 8)
    # 高亮在两选项间切换
    hi = 0 if (phase % 1.0) < 0.5 else 1
    oy = rect.y() + rect.height() * (0.48 + hi * 0.22)
    painter.setPen(QPen(QColor("#5b8def"), 2.2))
    painter.setBrush(QColor(91, 141, 239, 36))
    painter.drawRoundedRect(QRectF(rect.x() + 10, oy, rect.width() - 20, rect.height() * 0.16), 8, 8)


def _draw_easel(painter: QPainter, rect: QRectF, phase: float) -> None:
    _win_frame(painter, rect, dark=False, accent=QColor("#fde7f0"))
    board = QRectF(rect.x() + 8, rect.y() + rect.height() * 0.26, rect.width() - 16, rect.height() * 0.48)
    painter.setPen(QPen(QColor("#e5ddd0"), 1.2))
    painter.setBrush(QColor("#fffdf8"))
    painter.drawRoundedRect(board, 4, 4)
    colors = ["#ff8fab", "#7ec8e3", "#ffd166"]
    for i, col in enumerate(colors):
        painter.setPen(QPen(QColor(col), 3.5))
        y = board.y() + board.height() * (0.35 + i * 0.22)
        painter.drawLine(QPointF(board.x() + 8, y),
                         QPointF(board.x() + 8 + board.width() * min(1.0, phase + i * 0.2), y - 4 + i))
    for i, col in enumerate(["#ff8fab", "#ffd166", "#7ec8e3", "#9be7b4"]):
        painter.setPen(QPen(INK, 1))
        painter.setBrush(QColor(col))
        painter.drawEllipse(QPointF(rect.x() + 16 + i * 12, rect.y() + rect.height() * 0.88), 4, 4)


_DRAWERS = {
    "terminal": _draw_terminal,
    "viewer": _draw_viewer,
    "editor": _draw_editor,
    "chat": _draw_chat,
    "browser": _draw_browser,
    "thought": _draw_thought,
    "task": _draw_task,
    "error": _draw_error,
    "checklist": _draw_checklist,
    "music": _draw_music,
    "choice": _draw_choice,
    "easel": _draw_easel,
}


def draw_card(
    painter: QPainter,
    rect: QRectF,
    kind: str,
    *,
    phase: float = 0.0,
    flip: bool = False,
) -> None:
    drawer = _DRAWERS.get(kind) or _draw_thought
    if kind == "thought":
        _draw_thought(painter, rect, phase, flip=flip)
    else:
        drawer(painter, rect, phase)


def paint_aura(painter: QPainter, body: QRectF, pose: str, *, phase: float = 0.0) -> None:
    """对齐 CrossPet #aura：约一身体高的径向柔光，中心在躯干，不拖到脚底外。

    旧实现半径到 0.72·bodyH 且中心偏下，下沿远远探出 paint_bounds，透明窗上
    就会竖直拖影（用户对照截图底边那串光晕残影）。
    """
    key = aura_key(pose)
    hex_color, opacity = AURA.get(key, AURA["thinking"])
    base = QColor(hex_color)
    # CrossPet pulse 只 scale(1.04)，幅度很小；过大半透明环是拖影主因
    pulse = 0.97 + 0.03 * (0.5 + 0.5 * math.sin(phase * 2 * math.pi))
    cx = body.center().x()
    cy = body.y() + body.height() * 0.48
    # 直径约 0.95·bodyH，落在身体框内附近（对齐 stage 里 240/241 相对比例）
    r0 = body.height() * 0.48 * pulse
    for r_frac, mul in ((1.0, 0.22), (0.72, 0.18), (0.48, 0.16), (0.28, 0.14)):
        c = QColor(base)
        c.setAlphaF(max(0.0, min(1.0, opacity * mul)))
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(c)
        r = r0 * r_frac
        painter.drawEllipse(QPointF(cx, cy), r, r)


def paint_nameplate(
    painter: QPainter,
    body: QRectF,
    name: str,
    *,
    scale: float = 1.0,
) -> QRectF:
    """脚下白色圆角名牌；返回绘制矩形（便于脏区估算）。"""
    text = (name or "").strip()
    if not text:
        return QRectF()
    px = max(9, int(round(11 * scale)))
    font = QFont()
    font.setFamilies(["Segoe UI", "Microsoft YaHei UI", "PingFang SC", "sans-serif"])
    font.setPixelSize(px)
    font.setBold(True)
    painter.setFont(font)
    metrics = painter.fontMetrics()
    tw = max(metrics.horizontalAdvance(text), px * len(text) * 0.55)
    th = max(metrics.height(), px + 2)
    pad_x = max(8.0, 9.0 * scale)
    pad_y = max(2.0, 2.0 * scale)
    w = tw + pad_x * 2
    h = max(th + pad_y * 2, 14.0 * scale)
    x = body.center().x() - w / 2
    # 贴在脚底：大半在身体框内，下沿略探出（对齐 CrossPet #caption）
    y = body.bottom() - h * 0.72
    rect = QRectF(x, y, w, h)
    path = QPainterPath()
    path.addRoundedRect(rect, min(8.0 * scale, h / 2), min(8.0 * scale, h / 2))
    painter.setPen(Qt.PenStyle.NoPen)
    painter.setBrush(CAPTION_BG)
    painter.drawPath(path)
    painter.setPen(CAPTION_FG)
    painter.drawText(rect, Qt.AlignmentFlag.AlignCenter, text)
    return rect


def _body_from_frame(frame: QRectF) -> QRectF:
    """立绘在 640×360 鱼画布里按高贴底居中后的大致身体框。"""
    # CrossPet 立绘偏方；缩到画布高度后约占宽度的 45–55%
    bw = frame.width() * 0.48
    bh = frame.height() * 0.92
    return QRectF(
        frame.center().x() - bw / 2,
        frame.bottom() - bh,
        bw,
        bh,
    )


def side_card_rects(frame: QRectF, body: QRectF) -> tuple[QRectF, QRectF]:
    """左右会话卡位置：对齐 CrossPet 250×241 舞台上 [-6,92]/[190,92] 的观感。"""
    cw = max(52.0, frame.width() * 0.20)
    ch = max(44.0, frame.height() * 0.28)
    mid_y = body.y() + body.height() * 0.28
    left = QRectF(frame.x() + frame.width() * 0.02, mid_y, cw, ch)
    right = QRectF(frame.right() - cw - frame.width() * 0.02, mid_y, cw, ch)
    # 避免压住身体太多：略外推
    if left.right() > body.left() + body.width() * 0.12:
        left.moveRight(body.left() + body.width() * 0.08)
    if right.left() < body.right() - body.width() * 0.12:
        right.moveLeft(body.right() - body.width() * 0.08)
    return left, right


def single_fx_rect(frame: QRectF, body: QRectF, kind: str) -> QRectF:
    """单会话 surroundings：多数道具在右上；browser/checklist 在左上。"""
    cw = max(56.0, frame.width() * 0.22)
    ch = max(48.0, frame.height() * 0.30)
    top = body.y() + body.height() * 0.02
    if kind in ("browser", "checklist"):
        return QRectF(frame.x() + frame.width() * 0.02, top, cw, ch)
    return QRectF(frame.right() - cw - frame.width() * 0.02, top, cw, ch)


# 忙碌两侧小窗轮换池（对齐 CrossPet .scard 随会话姿态换内容的观感；
# 单会话卡住 thinking 时也要轮播，不能永远同一对 terminal+thought）
_SIDE_CYCLE = (
    "terminal", "viewer", "editor", "browser", "thought", "task", "chat", "choice",
)
# 每种小窗至少停这么久再切（对齐 CrossPet setCardPose 的 1.2s 下限，略放宽）
_SIDE_HOLD_SEC = 2.0
# 左右焦点翻转（对齐 CrossPet SESSION_FLIP = 1.5s）
_SIDE_FLIP_SEC = 1.5


def _cycle_kind(t: float, offset: int = 0, *, prefer: str = "") -> str:
    """按时间片轮换 kind；prefer 非空时把它钉在偶数片（主姿态更常露面）。"""
    slot = int(t / _SIDE_HOLD_SEC) + int(offset)
    if prefer and prefer in _SIDE_CYCLE and slot % 2 == 0:
        return prefer
    return _SIDE_CYCLE[slot % len(_SIDE_CYCLE)]


def _bob(phase: float, amp: float, phase0: float = 0.0) -> float:
    return math.sin((phase + phase0) * 2.0 * math.pi) * amp


def _shifted(rect: QRectF, dy: float) -> QRectF:
    out = QRectF(rect)
    out.translate(0.0, dy)
    return out


def _paint_side_card(
    painter: QPainter,
    rect: QRectF,
    kind: str,
    *,
    phase: float,
    focus: bool,
    opacity: float = 1.0,
    pop: float = 1.0,
) -> None:
    """画一张侧卡：焦点略放大、非焦点半透明（对齐 .scard.on / .focus）。"""
    painter.save()
    op = max(0.0, min(1.0, opacity)) * (1.0 if focus else 0.72)
    painter.setOpacity(op)
    cx, cy = rect.center().x(), rect.center().y()
    scale = max(0.55, min(1.12, float(pop))) * (1.06 if focus else 0.92)
    painter.translate(cx, cy)
    painter.scale(scale, scale)
    painter.translate(-cx, -cy)
    draw_card(painter, rect, kind, phase=phase, flip=(kind == "thought"))
    painter.restore()


def _fx_pose(pose: str, session_poses: list[str]) -> str:
    """特效用姿态：busy_*/swamped_* 立绘可以是忙碌，但 surroundings 跟干活内容。

    优先 session_poses[0]（当前会话真实姿态）；否则 busy → thinking。
    对齐用户对照：跑测试时右上角是终端，而不是两侧固定卡。
    """
    p = (pose or "idle").strip().lower()
    for sp in session_poses:
        s = str(sp).strip().lower()
        if s and not s.startswith(("busy", "swamped")):
            return s
    if p.startswith("busy") or p.startswith("swamped"):
        return "thinking"
    return p or "idle"


def paint_crosspet_overlays(
    painter: QPainter,
    frame: QRect,
    *,
    pose: str,
    name: str = "",
    sessions: int = 0,
    session_poses: Iterable[str] | None = None,
    scale: float = 1.0,
    now: float | None = None,
    fx_pose: str = "",
) -> None:
    """在立绘帧矩形上叠画光晕 / 浮动窗 / 名牌。

    ``frame`` 为立绘（或整只 sprite）的绘制矩形（overlay/窗口局部坐标）。
    特效对齐 CrossPet ``#fx`` surroundings：**一件**随姿态变的道具（跑命令→终端、
    思考→云），不再默认画两侧 .scard（那是多会话 ``#cards``，和对照图不一致）。
    """
    if frame.isNull() or frame.width() <= 0 or frame.height() <= 0:
        return
    t = time.monotonic() if now is None else float(now)
    phase = (t % 2.4) / 2.4
    bob_phase = (t % 2.0) / 2.0
    frame_f = QRectF(frame)
    body = _body_from_frame(frame_f)
    pose_l = (pose or "idle").strip().lower()
    poses = [str(p) for p in (session_poses or []) if str(p).strip()]
    work = (fx_pose or "").strip().lower() or _fx_pose(pose_l, poses)
    # sessions 仅影响是否「忙碌」立绘；surroundings 始终跟 work pose
    _ = sessions

    painter.save()
    painter.setRenderHint(QPainter.RenderHint.Antialiasing, True)

    paint_aura(painter, body, work or pose_l or "idle", phase=phase)

    if pose_is_active(work) or pose_is_active(pose_l):
        # 多会话时道具跟「焦点」会话轮换（动态），但始终只画一件——对齐对照图
        if len(poses) >= 2:
            idx = int(t / _SIDE_HOLD_SEC) % len(poses)
            work = _fx_pose(poses[idx], [])
        kind = card_kind_for_pose(work)
        r = single_fx_rect(frame_f, body, kind)
        amp = max(4.0, frame_f.height() * 0.022)
        if kind == "thought":
            r = QRectF(
                r.x() - r.width() * 0.05,
                r.y() - r.height() * 0.08,
                r.width() * 1.12,
                r.height() * 1.12,
            )
            amp = max(5.0, frame_f.height() * 0.028)
        elif kind == "terminal":
            # CrossPet terminal 约 130×86 @ 640 舞台，相对略扁
            r = QRectF(r.x(), r.y(), r.width() * 1.05, r.height() * 0.95)
        # 换姿态时轻微弹出
        slot_frac = (t % _SIDE_HOLD_SEC) / _SIDE_HOLD_SEC
        pop = 0.85 + 0.15 * min(1.0, slot_frac / 0.2) if len(poses) >= 2 else 1.0
        r = _shifted(r, _bob(bob_phase, amp, 0.0))
        painter.save()
        painter.setOpacity(0.92)
        if pop < 0.999:
            cx, cy = r.center().x(), r.center().y()
            painter.translate(cx, cy)
            painter.scale(pop, pop)
            painter.translate(-cx, -cy)
        draw_card(painter, r, kind, phase=phase, flip=False)
        painter.restore()

    if name:
        paint_nameplate(painter, body, name, scale=scale)

    painter.restore()


def overlay_margin(scale: float = 1.0) -> tuple[int, int, int, int]:
    """相对 sprite.rect() 的额外脏边距 (l,t,r,b)，给 paint_bounds 扩一圈。"""
    # 右上 surroundings + 光晕（收紧后仍略超 frame）+ 名牌
    side = max(10, int(round(52 * scale)))
    bottom = max(10, int(round(24 * scale)))
    top = max(8, int(round(36 * scale)))
    return side, top, side, bottom
