# -*- coding: utf-8 -*-
"""岛仔（Daozai）视觉样式与几何绘制系统。

直接复刻 ``xiaotang-daozai`` 的两项核心视觉语言：
1. **岛体形态（``shape.rs``）**：
   - ``notch``（刘海）：顶部向外翻的凹肩耳朵（``wing = flare * (1 - t)^2.4``）+ 竖直侧边 + 底部大圆角；
   - ``pill``（胶囊）：全圆角悬浮胶囊。
2. **五款原生皮肤（``skin_paint.rs`` / ``theme.rs`` / ``app.rs``）**：
   - ``dark``（经典黑）：纯黑 OLED 底 ``#000000``、纯白字、``#161618`` 卡片、``#3EACF8`` 强调色；
   - ``cream``（奶油）：暖白底 ``#FFF3E4``、深棕墨字 ``#2E2016``、暖橙 ``#F08A24`` 强调色；
   - ``glass``（毛玻璃·浅）：通透白磨砂底 + 顶部 60% 柔光 + 苹果玻璃亮白描边；
   - ``glass_dark``（毛玻璃·深）：深色磨砂底 + 提亮灰字 + 半透玻璃描边；
   - ``cloud``（悬浮云）：流体极光渐变底 + 跟随鼠标移动的径向光晕。
"""
from __future__ import annotations

import math
from dataclasses import dataclass

from PySide6.QtCore import QPointF, QRectF, Qt
from PySide6.QtGui import (
    QBrush,
    QColor,
    QLinearGradient,
    QPainter,
    QPainterPath,
    QPen,
    QRadialGradient,
)

# 岛仔主题常用色（与 xiaotang-daozai/src/theme.rs 保持一致）
DAOZAI_BLUE = QColor(62, 172, 248)
DAOZAI_WATER_TRACK = QColor(15, 38, 64)
DAOZAI_RED = QColor(242, 48, 70)
DAOZAI_GREEN = QColor(48, 209, 88)
DAOZAI_ORANGE = QColor(255, 138, 61)


@dataclass(frozen=True)
class DaozaiSkinTokens:
    skin_id: str
    is_light: bool
    is_glass: bool
    primary: QColor
    secondary: QColor
    accent: QColor
    card_bg: str
    btn_bg: str
    btn_hover: str
    input_bg: str
    border_css: str
    rim: QColor
    sheen_alpha: int


_SKIN_TOKENS: dict[str, DaozaiSkinTokens] = {
    "dark": DaozaiSkinTokens(
        skin_id="dark",
        is_light=False,
        is_glass=False,
        primary=QColor(255, 255, 255),
        secondary=QColor(178, 178, 186),
        accent=QColor(62, 172, 248),
        card_bg="rgba(26, 26, 30, 0.96)",
        btn_bg="rgba(42, 42, 46, 0.96)",
        btn_hover="rgba(58, 58, 64, 0.98)",
        input_bg="rgba(34, 34, 38, 0.96)",
        border_css="rgba(255, 255, 255, 0.08)",
        rim=QColor(255, 255, 255, 34),
        sheen_alpha=12,
    ),
    "cream": DaozaiSkinTokens(
        skin_id="cream",
        is_light=True,
        is_glass=False,
        primary=QColor(46, 32, 22),
        secondary=QColor(134, 108, 88),
        accent=QColor(240, 138, 36),
        card_bg="rgba(245, 229, 208, 0.92)",
        btn_bg="rgba(238, 217, 190, 0.94)",
        btn_hover="rgba(230, 202, 168, 0.98)",
        input_bg="rgba(255, 250, 244, 0.96)",
        border_css="rgba(46, 32, 22, 0.10)",
        rim=QColor(46, 32, 22, 26),
        sheen_alpha=0,
    ),
    "glass": DaozaiSkinTokens(
        skin_id="glass",
        is_light=True,
        is_glass=True,
        primary=QColor(22, 22, 26),
        secondary=QColor(92, 96, 108),
        accent=QColor(10, 112, 230),
        card_bg="rgba(255, 255, 255, 0.58)",
        btn_bg="rgba(255, 255, 255, 0.72)",
        btn_hover="rgba(255, 255, 255, 0.90)",
        input_bg="rgba(255, 255, 255, 0.78)",
        border_css="rgba(22, 22, 26, 0.10)",
        rim=QColor(255, 255, 255, 165),
        sheen_alpha=36,
    ),
    "glass_dark": DaozaiSkinTokens(
        skin_id="glass_dark",
        is_light=False,
        is_glass=True,
        primary=QColor(255, 255, 255),
        secondary=QColor(196, 200, 212),
        accent=QColor(62, 172, 248),
        card_bg="rgba(40, 42, 52, 0.56)",
        btn_bg="rgba(56, 58, 70, 0.68)",
        btn_hover="rgba(74, 78, 92, 0.82)",
        input_bg="rgba(30, 32, 40, 0.72)",
        border_css="rgba(255, 255, 255, 0.14)",
        rim=QColor(255, 255, 255, 86),
        sheen_alpha=24,
    ),
    "cloud": DaozaiSkinTokens(
        skin_id="cloud",
        is_light=False,
        is_glass=True,
        primary=QColor(246, 248, 255),
        secondary=QColor(186, 196, 226),
        accent=QColor(138, 168, 255),
        card_bg="rgba(255, 255, 255, 0.10)",
        btn_bg="rgba(255, 255, 255, 0.14)",
        btn_hover="rgba(255, 255, 255, 0.24)",
        input_bg="rgba(16, 18, 36, 0.52)",
        border_css="rgba(255, 255, 255, 0.16)",
        rim=QColor(210, 220, 255, 110),
        sheen_alpha=28,
    ),
    "light": DaozaiSkinTokens(
        skin_id="light",
        is_light=True,
        is_glass=False,
        primary=QColor(31, 35, 40),
        secondary=QColor(107, 114, 128),
        accent=QColor(10, 112, 230),
        card_bg="rgba(242, 244, 248, 0.95)",
        btn_bg="rgba(232, 236, 242, 0.96)",
        btn_hover="rgba(220, 226, 236, 0.98)",
        input_bg="rgba(255, 255, 255, 0.98)",
        border_css="rgba(0, 0, 0, 0.08)",
        rim=QColor(0, 0, 0, 24),
        sheen_alpha=0,
    ),
}


def skin_tokens(style: str) -> DaozaiSkinTokens:
    return _SKIN_TOKENS.get(str(style or "dark"), _SKIN_TOKENS["dark"])


def skin_background_brush(style: str, rect: QRectF, opacity: float) -> QColor | QLinearGradient:
    """返回岛仔各皮肤的底色画刷（严格对齐 xiaotang-daozai 原版取色）。"""
    op = max(0.4, min(1.0, float(opacity)))
    st = str(style or "dark")
    if st == "cream":
        return QColor(255, 243, 228, round(250 * op))
    if st == "light":
        return QColor(255, 255, 255, round(244 * op))
    if st == "glass":
        grad = QLinearGradient(rect.left(), rect.top(), rect.left(), rect.bottom())
        grad.setColorAt(0.00, QColor(255, 255, 255, round(226 * op)))
        grad.setColorAt(0.48, QColor(242, 247, 255, round(192 * op)))
        grad.setColorAt(1.00, QColor(248, 251, 255, round(212 * op)))
        return grad
    if st == "glass_dark":
        grad = QLinearGradient(rect.left(), rect.top(), rect.left(), rect.bottom())
        grad.setColorAt(0.00, QColor(28, 30, 38, round(214 * op)))
        grad.setColorAt(0.55, QColor(18, 19, 25, round(196 * op)))
        grad.setColorAt(1.00, QColor(22, 24, 32, round(208 * op)))
        return grad
    if st == "cloud":
        grad = QLinearGradient(rect.left(), rect.top(), rect.right(), rect.bottom())
        grad.setColorAt(0.00, QColor(28, 26, 56, round(238 * op)))
        grad.setColorAt(0.46, QColor(42, 32, 74, round(232 * op)))
        grad.setColorAt(0.78, QColor(24, 48, 78, round(234 * op)))
        grad.setColorAt(1.00, QColor(36, 30, 68, round(238 * op)))
        return grad
    # 经典黑：纯黑 OLED 底
    return QColor(0, 0, 0, round(246 * op))


def build_notch_path(
    rect: QRectF,
    *,
    flare: float = 9.0,
    flare_h: float = 11.0,
    radius: float = 16.0,
) -> QPainterPath:
    """生成岛仔刘海轮廓（与 ``xiaotang-daozai/src/shape.rs`` 曲线方程一致）。

    顶部左右各带外翻凹肩 ``wing = flare * (1 - t)^2.4``，主体竖直侧边，
    底部平滑圆角 ``radius``。为防外翻肩超出 ``rect`` 边界，主体左右各内缩 ``flare``。
    """
    fl = max(0.0, min(float(flare), rect.width() * 0.14))
    x0 = rect.left() + fl
    x1 = rect.right() - fl
    y0 = rect.top()
    y1 = rect.bottom()
    body_w = max(2.0, x1 - x0)
    body_h = max(2.0, y1 - y0)
    r = max(0.0, min(float(radius), body_h * 0.5, body_w * 0.5))
    fh = max(1.0, min(float(flare_h), body_h * 0.5))

    rows: list[tuple[float, float, float]] = []
    n_flare = 14
    for i in range(n_flare + 1):
        t = i / n_flare
        wing = fl * ((1.0 - t) ** 2.4)
        rows.append((y0 + fh * t, x0 - wing, x1 + wing))
    if y1 - r > y0 + fh:
        rows.append((y1 - r, x0, x1))
    n_corner = 18
    for i in range(1, n_corner + 1):
        ang = (i / n_corner) * (math.pi * 0.5)
        rows.append((
            y1 - r + r * math.sin(ang),
            x0 + r - r * math.cos(ang),
            x1 - r + r * math.cos(ang),
        ))

    path = QPainterPath()
    if not rows:
        path.addRect(rect)
        return path
    # 顺时针：顶左 -> 顶右 -> 右侧自上而下 -> 左侧自下而上 -> 闭合
    path.moveTo(rows[0][1], rows[0][0])
    for y, _lx, rx in rows:
        path.lineTo(rx, y)
    for y, lx, _rx in reversed(rows):
        path.lineTo(lx, y)
    path.closeSubpath()
    return path


def build_island_path(
    rect: QRectF,
    *,
    shape_mode: str,
    expanded: bool,
    pill_radius: float,
) -> QPainterPath:
    """按形态（``notch`` / ``pill``）生成岛体轮廓路径。"""
    if str(shape_mode or "notch") == "notch":
        return build_notch_path(
            rect,
            flare=10.0 if expanded else 7.5,
            flare_h=12.0 if expanded else 9.0,
            radius=24.0 if expanded else min(15.0, rect.height() * 0.46),
        )
    path = QPainterPath()
    r = 22.0 if expanded else pill_radius
    r = min(r, rect.width() * 0.5, rect.height() * 0.5)
    path.addRoundedRect(rect, r, r)
    return path


def paint_cloud_glow(
    painter: QPainter,
    clip_path: QPainterPath,
    rect: QRectF,
    cursor_pos: QPointF | None,
) -> None:
    """悬浮云皮肤的柔和流光光晕（跟随鼠标移动）。"""
    center = cursor_pos if cursor_pos is not None else rect.center()
    radius = max(rect.width(), rect.height()) * 0.58
    glow = QRadialGradient(center, max(40.0, radius))
    glow.setColorAt(0.0, QColor(148, 176, 255, 76))
    glow.setColorAt(0.45, QColor(196, 132, 255, 36))
    glow.setColorAt(1.0, QColor(120, 150, 255, 0))
    painter.save()
    painter.setClipPath(clip_path)
    painter.setPen(Qt.PenStyle.NoPen)
    painter.setBrush(QBrush(glow))
    painter.drawRect(rect)
    painter.restore()


def paint_glass_sheen(
    painter: QPainter,
    clip_path: QPainterPath,
    rect: QRectF,
    sheen_alpha: int,
) -> None:
    """顶部柔和玻璃反光带（复刻岛仔前 60% 高度、最多 64px 淡出的白光）。"""
    if sheen_alpha <= 0:
        return
    span = min(64.0, rect.height() * 0.55)
    if span <= 2.0:
        return
    sheen = QLinearGradient(rect.left(), rect.top(), rect.left(), rect.top() + span)
    sheen.setColorAt(0.0, QColor(255, 255, 255, sheen_alpha))
    sheen.setColorAt(1.0, QColor(255, 255, 255, 0))
    painter.save()
    painter.setClipPath(clip_path)
    painter.setPen(Qt.PenStyle.NoPen)
    painter.setBrush(QBrush(sheen))
    painter.drawRect(QRectF(rect.left(), rect.top(), rect.width(), span))
    painter.restore()
