"""CrossPet 立绘周围的忙碌特效 + 脚下名牌（对齐 crosspet/app/web/effects.js + #caption）。

不依赖 SMIL；用 QPainter 画静态但可随时间微动的小窗 / 光晕 / 名牌，
供 ``PetSprite`` / ``PetWindow`` 在 CrossPet 罩层激活时叠画。肥鱼模式不走这里。
"""

from __future__ import annotations

import math
import time
from typing import Iterable

from PySide6.QtCore import QByteArray, QPointF, QRect, QRectF, Qt
from PySide6.QtGui import (
    QColor,
    QFont,
    QPainter,
    QPainterPath,
    QPen,
)
from PySide6.QtSvg import QSvgRenderer

INK = QColor("#4a2418")
CAPTION_BG = QColor(255, 255, 255, 217)  # rgba(255,255,255,.85)
CAPTION_FG = QColor("#6b4a3a")
CAPTION_QUOTA_FG = QColor("#8a6a5a")
CAPTION_QUOTA_LOW = QColor("#c45c26")  # 额度偏低时偏暖

# CrossPet 网页里 #body img 宽 155%、舞台近方形；肥鱼画布偏扁，立绘按此倍率
# 放大贴底，观感更接近原版大小与清晰度（源 webp 与安装版字节相同）。
CROSSPET_ART_BOOST = 1.32

# 忙碌姿态：出浮动小窗；idle/sleep 等不出
ACTIVE_POSES = frozenset({
    "thinking", "listening", "asking", "reading", "writing", "running",
    "searching", "delegating", "drawing", "hum", "update", "compact",
    "busy", "busy_left", "busy_right", "swamped", "swamped_left", "swamped_right",
    "oops", "surprised", "happy",
})
# 原版 idle / 待机类：surroundings 只有星星，绝不画小窗
REST_POSES = frozenset({
    "idle", "sleeping", "tired", "hungry", "",
})
# proud 的「奖杯」在立绘里，surroundings 是皇冠不是清单框；不画 checklist 小窗
NO_WINDOW_POSES = REST_POSES | frozenset({"proud", "pat"})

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


def pose_shows_window(pose: str) -> bool:
    """是否该画右上角/左上角小窗（对齐 CrossPet surroundings 有卡片的姿态）。"""
    p = (pose or "").strip().lower()
    if p in NO_WINDOW_POSES:
        return False
    if p.startswith(("greet_", "fest_", "edge_")):
        return False
    return pose_is_active(p)


# 对齐 CrossPet index.html MOTION / @keyframes：脚底为轴的轻微晃动
# (kind, period_sec, amp) — bob 的 amp 是身高比例；rock 的 amp 是角度（度）
# CrossPet 网页 #body 只有舞台高的 ~75%，我们画的是放大后的整幅立绘；
# 同百分比像素位移会更大，所以整体再乘 MOTION_SCALE 压到接近原版观感。
MOTION_SCALE = 0.55
_MOTION_DEFAULT = ("bob", 3.2, 0.025)
_POSE_MOTION: dict[str, tuple[str, float, float]] = {
    "idle": ("bob", 3.2, 0.025),
    "listening": ("bob", 0.8, 0.05),
    "thinking": ("rock", 3.0, 2.5),
    "reading": ("rock", 3.0, 2.5),
    "writing": ("bob", 3.2, 0.025),
    "running": ("bob", 0.45, 0.018),
    "searching": ("rock", 1.8, 2.5),
    "delegating": ("rock", 1.8, 2.5),
    "drawing": ("rock", 3.0, 2.5),
    "happy": ("bob", 0.7, 0.09),
    "proud": ("bob", 0.8, 0.05),
    "oops": ("shake", 1.4, 0.03),
    "surprised": ("bob", 3.2, 0.025),
    "asking": ("bob", 0.8, 0.05),
    "pat": ("rock", 1.8, 2.5),
    "sleeping": ("bob", 4.5, 0.008),
    "tired": ("bob", 4.5, 0.008),
    "hum": ("rock", 1.8, 2.5),
    "compact": ("squish", 1.6, 0.04),
    "update": ("bob", 0.8, 0.05),
    "busy": ("rock", 3.0, 2.5),
    "busy_left": ("rock", 3.0, 2.5),
    "busy_right": ("rock", 3.0, 2.5),
    "swamped": ("rock", 1.8, 2.5),
    "swamped_left": ("rock", 1.8, 2.5),
    "swamped_right": ("rock", 1.8, 2.5),
}


def motion_for_pose(pose: str) -> tuple[str, float, float]:
    p = (pose or "idle").strip().lower() or "idle"
    if p in _POSE_MOTION:
        return _POSE_MOTION[p]
    if p.startswith("busy"):
        return _POSE_MOTION["busy"]
    if p.startswith("swamped"):
        return _POSE_MOTION["swamped"]
    if p.startswith("greet_") or p.startswith("fest_"):
        return ("bob", 0.8, 0.05)
    return _MOTION_DEFAULT


def _motion_pulse(phase: float) -> float:
    """CSS ease-in-out 0→1→0（关键帧 0/50/100）。"""
    return 0.5 - 0.5 * math.cos(2.0 * math.pi * (phase % 1.0))


def body_motion(
    pose: str,
    *,
    now: float | None = None,
    height: float = 200.0,
    width: float = 160.0,
) -> tuple[float, float, float, float, float]:
    """返回 (dx, dy, rot_deg, sx, sy)，对齐 CrossPet ``#body`` transform-origin: 50% 100%。"""
    kind, period, amp = motion_for_pose(pose)
    t = time.monotonic() if now is None else float(now)
    period = max(0.05, float(period))
    phase = (t % period) / period
    p = _motion_pulse(phase)
    scale = float(MOTION_SCALE)
    # 位移按「未放大的参考身高」算，避免 CROSSPET_ART_BOOST 把晃动一起放大
    h = max(1.0, float(height) / max(1.0, float(CROSSPET_ART_BOOST)))
    w = max(1.0, float(width) / max(1.0, float(CROSSPET_ART_BOOST)))
    if kind == "rock":
        # 0% -amp° → 50% +amp°；角度也乘 scale，立绘更大时同样角度弧长更大
        deg = amp * scale
        return 0.0, 0.0, -deg + 2.0 * deg * p, 1.0, 1.0
    if kind == "shake":
        wobble = (
            math.sin(phase * 2.0 * math.pi * 5.0)
            * amp
            * scale
            * w
            * (1.0 if phase < 0.5 else 0.35)
        )
        return wobble, 0.0, 0.0, 1.0, 1.0
    if kind == "squish":
        a = amp * scale
        sy = 1.0 + a * p
        sx = 1.0 - a * 0.8 * p
        return 0.0, 0.0, 0.0, sx, sy
    # bob / hop / jump：向上抬（负 y）
    dy = -amp * scale * h * p
    if kind == "bob" and amp >= 0.08:
        sx = 1.0 - 0.012 * scale * p
        sy = 1.0 + 0.012 * scale * p
        return 0.0, dy, 0.0, sx, sy
    if amp <= 0.01:
        return 0.0, dy, 0.0, 1.0 + 0.006 * scale * p, 1.0 + 0.009 * scale * p
    return 0.0, dy, 0.0, 1.0, 1.0


def begin_body_motion(
    painter: QPainter,
    body: QRect | QRectF,
    pose: str,
    *,
    now: float | None = None,
) -> None:
    """以脚底中心为轴套上身体微动（调用方须 ``painter.save/restore``）。"""
    rect = QRectF(body)
    if rect.width() <= 0 or rect.height() <= 0:
        return
    dx, dy, rot, sx, sy = body_motion(
        pose, now=now, height=rect.height(), width=rect.width()
    )
    if abs(dx) < 1e-4 and abs(dy) < 1e-4 and abs(rot) < 1e-4 and abs(sx - 1.0) < 1e-4 and abs(sy - 1.0) < 1e-4:
        return
    # transform-origin: 50% 100%（脚底中心）
    ox = rect.center().x()
    oy = rect.bottom()
    painter.translate(ox + dx, oy + dy)
    if abs(rot) >= 1e-4:
        painter.rotate(rot)
    if abs(sx - 1.0) >= 1e-4 or abs(sy - 1.0) >= 1e-4:
        painter.scale(sx, sy)
    painter.translate(-ox, -oy)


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
    if p in ("happy",):
        return "checklist"
    # proud：原版 surroundings 是 trophy/crown，没有清单小窗
    if p in ("proud",):
        return ""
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


# effects.js thoughtCloud 原路径（画布 CW×CH=580×560，云心约 470,58）
# 用 SVG 渲染，避免多椭圆 OddEven 描边叠出「脏双边」
_THOUGHT_VIEW = (388.0, 16.0, 150.0, 110.0)  # x,y,w,h
_THOUGHT_SVG = """<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" viewBox="388 16 150 110">
  <circle cx="408" cy="96" r="8" fill="#fff" stroke="#4a2418" stroke-width="3"/>
  <circle cx="396" cy="112" r="5" fill="#fff" stroke="#4a2418" stroke-width="3"/>
  <path d="M420 76 a22 22 0 0 1 10 -40 a28 28 0 0 1 50 -10 a24 24 0 0 1 40 18 a20 20 0 0 1 -6 38 z"
        fill="#fff" stroke="#4a2418" stroke-width="3" stroke-linejoin="round"/>
</svg>
"""
_thought_renderer: QSvgRenderer | None = None


def _thought_svg() -> QSvgRenderer:
    global _thought_renderer
    if _thought_renderer is None or not _thought_renderer.isValid():
        _thought_renderer = QSvgRenderer(QByteArray(_THOUGHT_SVG.encode("utf-8")))
    return _thought_renderer


def _fit_aspect(bounds: QRectF, aspect: float) -> QRectF:
    """在 bounds 内居中放入固定宽高比矩形（不拉伸）。"""
    if bounds.width() <= 0 or bounds.height() <= 0 or aspect <= 0:
        return QRectF(bounds)
    bw, bh = bounds.width(), bounds.height()
    if bw / bh > aspect:
        w = bh * aspect
        h = bh
    else:
        w = bw
        h = bw / aspect
    return QRectF(
        bounds.x() + (bw - w) * 0.5,
        bounds.y() + (bh - h) * 0.5,
        w,
        h,
    )


def _draw_thought(painter: QPainter, rect: QRectF, phase: float, *, flip: bool = False) -> None:
    """对齐 CrossPet ``thoughtCloud``：单路径白云 + 两尾泡 + 三蓝点依次亮。"""
    painter.save()
    painter.setOpacity(1.0)
    # 原版 float 幅度 5px @ 560 高 ≈ 0.9%
    bob = math.sin(phase * 2 * math.pi) * max(2.0, min(5.0, rect.height() * 0.04))
    painter.translate(0, bob)
    if flip:
        cx = rect.center().x()
        painter.translate(cx, 0)
        painter.scale(-1, 1)
        painter.translate(-cx, 0)

    # 原 viewBox 150×110 ≈ 1.36，必须等比；塞进扁框会把云压扁
    aspect = _THOUGHT_VIEW[2] / _THOUGHT_VIEW[3]
    cloud = _fit_aspect(rect, aspect)
    renderer = _thought_svg()
    if renderer.isValid():
        renderer.render(painter, cloud)
    else:
        path = QPainterPath()
        path.setFillRule(Qt.FillRule.WindingFill)
        path.addEllipse(QRectF(cloud.x() + cloud.width() * 0.12, cloud.y() + cloud.height() * 0.22,
                               cloud.width() * 0.55, cloud.height() * 0.55))
        path.addEllipse(QRectF(cloud.x() + cloud.width() * 0.38, cloud.y() + cloud.height() * 0.08,
                               cloud.width() * 0.48, cloud.height() * 0.52))
        path.addEllipse(QRectF(cloud.x() + cloud.width() * 0.22, cloud.y() + cloud.height() * 0.38,
                               cloud.width() * 0.62, cloud.height() * 0.48))
        painter.setPen(QPen(INK, max(1.8, cloud.width() * 0.025)))
        painter.setBrush(QColor("#ffffff"))
        painter.drawPath(path)

    # 三点：原版 cx = 448,470,492；cy≈60
    vx, vy, vw, vh = _THOUGHT_VIEW
    for i in range(3):
        local = (phase + i * 0.25) % 1.0
        pulse = 0.2 + 0.8 * (0.5 + 0.5 * math.sin(local * 2 * math.pi))
        c = QColor("#5b8def")
        c.setAlphaF(pulse)
        ox = 448.0 + i * 22.0
        oy = 60.0
        px = cloud.x() + (ox - vx) / vw * cloud.width()
        py = cloud.y() + (oy - vy) / vh * cloud.height()
        r = max(3.2, cloud.width() * 0.04)
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(c)
        painter.drawEllipse(QPointF(px, py), r, r)
    painter.restore()


def _draw_task(painter: QPainter, rect: QRectF, phase: float) -> None:
    """对齐 effects.js taskCard：转圈加载依次变成绿色对勾（不是清单方框）。"""
    _win_frame(painter, rect, dark=False)
    for i in range(3):
        cy = rect.y() + rect.height() * (0.38 + i * 0.2)
        cx = rect.x() + 14
        # 原版 keyTimes：约 0.3 / 0.52 / 0.74 完成
        done_at = 0.30 + i * 0.22
        done = (phase % 1.0) >= done_at
        painter.setPen(QPen(QColor("#c9ced6"), 2.2))
        painter.setBrush(Qt.BrushStyle.NoBrush)
        painter.drawEllipse(QPointF(cx, cy), 5.5, 5.5)
        if done:
            painter.setPen(Qt.PenStyle.NoPen)
            painter.setBrush(QColor("#3fb950"))
            painter.drawEllipse(QPointF(cx, cy), 6.2, 6.2)
            painter.setPen(QPen(QColor("#ffffff"), 2))
            painter.drawLine(QPointF(cx - 3.5, cy), QPointF(cx - 1.0, cy + 2.5))
            painter.drawLine(QPointF(cx - 1.0, cy + 2.5), QPointF(cx + 4.0, cy - 3))
        else:
            # 蓝色加载弧
            painter.save()
            painter.translate(cx, cy)
            painter.rotate(phase * 360.0 * 4.0)
            painter.setPen(QPen(QColor("#5b8def"), 2.2))
            painter.drawArc(QRectF(-6, -6, 12, 12), 0, 90 * 16)
            painter.restore()
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(QColor("#c9ced6"))
        widths = (0.55, 0.44, 0.60)
        painter.drawRoundedRect(
            QRectF(rect.x() + 26, cy - 2.5, rect.width() * widths[i], 5), 2.5, 2.5
        )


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


def aura_enabled_auto() -> bool:
    """对齐 CrossPet：自动模式下深色系统主题不画光晕（否则透明窗上会像一圈脏盘）。"""
    try:
        from PySide6.QtGui import QGuiApplication
        from PySide6.QtCore import Qt as _Qt

        app = QGuiApplication.instance()
        if app is None:
            return True
        hints = app.styleHints()
        scheme = hints.colorScheme()
        # Qt6.5+ ColorScheme.Dark；浅色 / 未知仍画
        dark = getattr(_Qt, "ColorScheme", None)
        if dark is not None and scheme == dark.Dark:
            return False
    except Exception:
        pass
    return True


def paint_aura(painter: QPainter, body: QRectF, pose: str, *, phase: float = 0.0) -> None:
    """对齐 CrossPet #aura：径向渐变柔光，必须画在立绘**后面**。

    CrossPet DOM：``#aura`` → ``#body`` → ``#fx``；且深色桌面默认关掉光晕
    （``prefers-color-scheme: dark``），否则会像截图右侧那样罩一层脏圆。
    """
    if not aura_enabled_auto():
        return
    key = aura_key(pose)
    hex_color, opacity = AURA.get(key, AURA["thinking"])
    base = QColor(hex_color)
    pulse = 0.98 + 0.02 * (0.5 + 0.5 * math.sin(phase * 2 * math.pi))
    cx = body.center().x()
    cy = body.y() + body.height() * 0.42
    r0 = max(body.width(), body.height()) * 0.52 * pulse
    # 模拟 radial-gradient：外圈很淡，中心略亮，整体透明度压低，避免盖住立绘观感
    for r_frac, mul in ((1.0, 0.12), (0.7, 0.10), (0.42, 0.08), (0.2, 0.06)):
        c = QColor(base)
        c.setAlphaF(max(0.0, min(1.0, opacity * mul)))
        painter.setPen(Qt.PenStyle.NoPen)
        painter.setBrush(c)
        painter.drawEllipse(QPointF(cx, cy), r0 * r_frac, r0 * r_frac)


def paint_nameplate(
    painter: QPainter,
    body: QRectF,
    name: str,
    *,
    scale: float = 1.0,
    quota: str = "",
    low_quota: bool = False,
) -> QRectF:
    """脚下白色圆角名牌（角色名和/或额度）；可只画额度一行。"""
    text = (name or "").strip()
    sub = (quota or "").strip()
    if not text and not sub:
        return QRectF()
    # 名牌宽度有限：过长额度截断，避免铺满半个屏幕
    if len(sub) > 42:
        sub = sub[:41] + "…"
    # 仅额度：用额度字号当主行，避免空名占高
    quota_only = bool(sub) and not text
    px = max(9, int(round(11 * scale)))
    sub_px = max(8, int(round(9 * scale)))
    font = QFont()
    font.setFamilies(["Segoe UI", "Microsoft YaHei UI", "PingFang SC", "sans-serif"])
    font.setPixelSize(sub_px if quota_only else px)
    font.setBold(not quota_only)
    painter.setFont(font)
    metrics = painter.fontMetrics()
    if quota_only:
        tw = float(metrics.horizontalAdvance(sub))
        th = float(max(metrics.height(), sub_px + 2))
        sub_h = 0.0
        sub_w = 0.0
    else:
        tw = max(metrics.horizontalAdvance(text), px * len(text) * 0.55)
        th = max(metrics.height(), px + 2)
        sub_h = 0.0
        sub_w = 0.0
        if sub:
            sub_font = QFont(font)
            sub_font.setPixelSize(sub_px)
            sub_font.setBold(False)
            painter.setFont(sub_font)
            sm = painter.fontMetrics()
            sub_w = float(sm.horizontalAdvance(sub))
            sub_h = float(max(sm.height(), sub_px + 1))
            painter.setFont(font)
    pad_x = max(8.0, 9.0 * scale)
    pad_y = max(2.0, 2.0 * scale)
    gap = 1.0 * scale if (sub and text) else 0.0
    w = max(tw, sub_w) + pad_x * 2
    h = th + sub_h + gap + pad_y * 2
    h = max(h, 14.0 * scale)
    x = body.center().x() - w / 2
    # 贴在脚底：大半在身体框内，下沿略探出（对齐 CrossPet #caption）
    y = body.bottom() - h * 0.72
    rect = QRectF(x, y, w, h)
    path = QPainterPath()
    path.addRoundedRect(rect, min(8.0 * scale, h / 2), min(8.0 * scale, h / 2))
    painter.setPen(Qt.PenStyle.NoPen)
    painter.setBrush(CAPTION_BG)
    painter.drawPath(path)
    if quota_only:
        painter.setPen(CAPTION_QUOTA_LOW if low_quota else CAPTION_QUOTA_FG)
        painter.drawText(rect, Qt.AlignmentFlag.AlignCenter, sub)
    elif sub:
        name_rect = QRectF(rect.x(), rect.y() + pad_y * 0.4, rect.width(), th)
        sub_rect = QRectF(
            rect.x(),
            name_rect.bottom() + gap,
            rect.width(),
            sub_h + pad_y * 0.6,
        )
        painter.setPen(CAPTION_FG)
        painter.drawText(name_rect, Qt.AlignmentFlag.AlignHCenter | Qt.AlignmentFlag.AlignVCenter, text)
        sub_font = QFont(font)
        sub_font.setPixelSize(sub_px)
        sub_font.setBold(False)
        painter.setFont(sub_font)
        painter.setPen(CAPTION_QUOTA_LOW if low_quota else CAPTION_QUOTA_FG)
        painter.drawText(sub_rect, Qt.AlignmentFlag.AlignHCenter | Qt.AlignmentFlag.AlignTop, sub)
    else:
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
    """单会话 surroundings：多数道具在右上；browser/checklist 在左上。

    思考云对齐 effects.js viewBox 150×110（约 1.36:1），相对身体约 38% 宽，
    不要按扁鱼画布比例硬拉，否则会压成扁云。
    """
    if kind == "thought":
        aspect = _THOUGHT_VIEW[2] / _THOUGHT_VIEW[3]  # 150/110
        # 原版云宽 ≈ 150/374 ≈ 体宽 40%；略收一点贴对照图
        cw = max(56.0, min(body.width() * 0.42, frame.width() * 0.22))
        ch = cw / aspect
        # 右上、略高于头顶
        left = frame.right() - cw - frame.width() * 0.02
        top = body.y() - ch * 0.15
        return QRectF(left, top, cw, ch)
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


def paint_crosspet_aura(
    painter: QPainter,
    frame: QRect,
    *,
    pose: str = "idle",
    fx_pose: str = "",
    now: float | None = None,
) -> None:
    """只画身后光晕（须在立绘之前调用）。"""
    if frame.isNull() or frame.width() <= 0 or frame.height() <= 0:
        return
    t = time.monotonic() if now is None else float(now)
    phase = (t % 2.4) / 2.4
    frame_f = QRectF(frame)
    body = _body_from_frame(frame_f)
    pose_l = (pose or "idle").strip().lower()
    work = (fx_pose or "").strip().lower() or pose_l
    painter.save()
    painter.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    paint_aura(painter, body, work or pose_l or "idle", phase=phase)
    painter.restore()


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
    quota: str = "",
    low_quota: bool = False,
    draw_aura: bool = False,
) -> None:
    """在立绘帧矩形上叠画浮动窗 / 名牌（默认不含光晕）。

    ``frame`` 为立绘（或整只 sprite）的绘制矩形（overlay/窗口局部坐标）。
    光晕请用 ``paint_crosspet_aura`` 画在立绘之前（对齐 CrossPet DOM 顺序）。
    ``draw_aura=True`` 仅兼容旧单次调用路径。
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
    _ = sessions

    painter.save()
    painter.setRenderHint(QPainter.RenderHint.Antialiasing, True)

    if draw_aura:
        paint_aura(painter, body, work or pose_l or "idle", phase=phase)

    # 立绘已是 idle/proud 等：即使 fx_pose 残留旧工具态，也不画小窗（对齐原版空闲无框）
    show_fx = pose_shows_window(pose_l) and pose_shows_window(work)
    if show_fx:
        if len(poses) >= 2:
            idx = int(t / _SIDE_HOLD_SEC) % len(poses)
            work = _fx_pose(poses[idx], [])
            if not pose_shows_window(work):
                work = ""
        kind = card_kind_for_pose(work) if work else ""
        if kind:
            r = single_fx_rect(frame_f, body, kind)
            # 原版小窗几乎不浮动；思考云只轻微上下
            amp = max(2.0, frame_f.height() * 0.008) if kind == "thought" else 0.0
            if kind == "terminal":
                r = QRectF(r.x(), r.y(), r.width() * 1.05, r.height() * 0.95)
            slot_frac = (t % _SIDE_HOLD_SEC) / _SIDE_HOLD_SEC
            pop = 0.85 + 0.15 * min(1.0, slot_frac / 0.2) if len(poses) >= 2 else 1.0
            r = _shifted(r, _bob(bob_phase, amp, 0.0))
            painter.save()
            painter.setOpacity(1.0 if kind == "thought" else 0.96)
            if pop < 0.999:
                cx, cy = r.center().x(), r.center().y()
                painter.translate(cx, cy)
                painter.scale(pop, pop)
                painter.translate(-cx, -cy)
            draw_card(painter, r, kind, phase=phase, flip=False)
            painter.restore()

    # 默认不画角色名；仅当传入额度（设置「显示 GPT 额度」）时画脚下额度行
    if (quota or "").strip():
        paint_nameplate(
            painter,
            body,
            "",  # 不显示角色名
            scale=scale,
            quota=quota,
            low_quota=low_quota,
        )
    else:
        _ = name

    painter.restore()


def overlay_margin(scale: float = 1.0) -> tuple[int, int, int, int]:
    """相对 sprite.rect() 的额外脏边距 (l,t,r,b)，给 paint_bounds 扩一圈。"""
    # 放大立绘探出顶边 + 大光晕 + 右上道具 + 名牌 + 身体微动（jump ~9%）
    side = max(14, int(round(62 * scale)))
    bottom = max(14, int(round(36 * scale)))
    top = max(20, int(round(88 * scale * CROSSPET_ART_BOOST)))
    return side, top, side, bottom
