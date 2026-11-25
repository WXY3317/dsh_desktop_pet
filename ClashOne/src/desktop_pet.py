"""Original vector cat for the Windows control; no external sprite/runtime dependencies."""

import math
from PySide6.QtCore import Qt, QRectF, QPointF
from PySide6.QtGui import QColor, QPen, QPainterPath, QLinearGradient, QRadialGradient

PET_WIDTH, PET_HEIGHT = 112, 104

INK = "#33465C"
OUTLINE = "#7D93AD"
FUR_TOP = "#FFFFFF"
FUR_BOTTOM = "#E6EFF9"
EAR = "#F5C7D1"
NOSE = "#E8899D"
BLUSH = QColor(242, 140, 160, 70)
WHISKER = "#A9BACB"
SLEEP = "#7C899A"


def state_accent(connected, busy, error):
    return "#C42B1C" if error else "#A46400" if busy else "#0067C0" if connected else SLEEP


def draw_pet(p, connected, busy, error, phase, hover=False):
    p.save()
    wave = math.sin(math.radians(phase))
    accent = QColor(state_accent(connected, busy, error))
    deep = accent.darker(135)

    def pen(color, width=1.4):
        p.setPen(
            QPen(
                QColor(color),
                width,
                Qt.PenStyle.SolidLine,
                Qt.PenCapStyle.RoundCap,
                Qt.PenJoinStyle.RoundJoin,
            )
        )

    def fur(rect):
        g = QLinearGradient(rect.topLeft(), rect.bottomLeft())
        g.setColorAt(0, QColor(FUR_TOP))
        g.setColorAt(1, QColor(FUR_BOTTOM))
        return g

    def ellipse(x, y, w, h, fill, edge=None, width=1.4):
        r = QRectF(x, y, w, h)
        p.setBrush(fur(r) if fill == "fur" else QColor(fill))
        pen(edge, width) if edge else p.setPen(Qt.PenStyle.NoPen)
        p.drawEllipse(r)

    def shape(path, fill, edge=None, width=1.4):
        p.setBrush(fur(path.boundingRect()) if fill == "fur" else QColor(fill))
        pen(edge, width) if edge else p.setPen(Qt.PenStyle.NoPen)
        p.drawPath(path)

    def ear(base_l, tip, base_r, inner=True):
        """Soft, slightly rounded ear; inner shape is inset toward the tip."""
        e = QPainterPath(QPointF(*base_l))
        e.quadTo(QPointF(tip[0] - (tip[0] - base_l[0]) * 0.1, tip[1] + 2), QPointF(*tip))
        e.quadTo(QPointF(tip[0] + (base_r[0] - tip[0]) * 0.2, tip[1] + 3), QPointF(*base_r))
        e.closeSubpath()
        shape(e, "fur", OUTLINE)
        if inner:
            cx = (base_l[0] + base_r[0]) / 2
            cy = (base_l[1] + base_r[1]) / 2
            k = 0.58
            pts = [
                (cx + (x - cx) * k, cy + (y - cy) * k + 1.5)
                for x, y in (base_l, tip, base_r)
            ]
            i = QPainterPath(QPointF(*pts[0]))
            i.quadTo(QPointF(pts[1][0], pts[1][1] + 2), QPointF(*pts[1]))
            i.quadTo(QPointF(pts[1][0] + 1, pts[1][1] + 3), QPointF(*pts[2]))
            i.closeSubpath()
            shape(i, EAR)

    def tail(path, width):
        p.setBrush(Qt.BrushStyle.NoBrush)
        pen(deep, width + 2.4)
        p.drawPath(path)
        pen(accent, width)
        p.drawPath(path)

    def zee(x, y, s, alpha):
        c = QColor(accent)
        c.setAlpha(alpha)
        z = QPainterPath(QPointF(x, y))
        z.lineTo(x + s, y)
        z.lineTo(x, y + s)
        z.lineTo(x + s, y + s)
        p.setBrush(Qt.BrushStyle.NoBrush)
        pen(c, 1.7)
        p.drawPath(z)

    # Ground contact shadow.
    awake = connected or busy
    lift = abs(wave) * (2.4 if connected else 1) if awake else 0
    shadow = QRadialGradient(QPointF(57, 94), 36)
    shadow.setColorAt(0, QColor(36, 48, 64, int(60 - lift * 8)))
    shadow.setColorAt(1, QColor(36, 48, 64, 0))
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(shadow)
    p.drawEllipse(QRectF(19, 89, 76, 10))

    if awake:
        p.translate(0, -lift)
        t = QPainterPath(QPointF(76, 80))
        t.cubicTo(101, 90, 106, 58 + wave * 6, 92, 57 + wave * 7)
        tail(t, 6.5)
        ellipse(34, 54, 48, 38, "fur", OUTLINE)
        # Front paws with a hint of toes.
        for x, dy in ((39, wave * 1.6), (61, -wave * 1.6)):
            ellipse(x, 84 + dy, 16, 9, "fur", OUTLINE)
            pen(WHISKER, 1)
            p.drawLine(QPointF(x + 5.5, 87.5 + dy), QPointF(x + 5.5, 90 + dy))
            p.drawLine(QPointF(x + 10.5, 87.5 + dy), QPointF(x + 10.5, 90 + dy))
        ear((30, 40), (32, 12), (51, 27))
        ear((66, 27), (86, 11), (88, 40))
        ellipse(27, 23, 62, 46, "fur", OUTLINE)
        # Three soft tabby marks on the forehead.
        pen("#C3D2E1", 1.4)
        for x, top in ((53, 27), (58.5, 25.5), (64, 27)):
            p.drawLine(QPointF(x, top), QPointF(x, top + 4.5))
        if hover:
            # Happy, closed eyes when the pointer arrives.
            p.setBrush(Qt.BrushStyle.NoBrush)
            pen(INK, 2)
            p.drawArc(QRectF(41.5, 42, 9, 7), 20 * 16, 140 * 16)
            p.drawArc(QRectF(66.5, 42, 9, 7), 20 * 16, 140 * 16)
        elif 328 < phase < 350:
            pen(INK, 2)
            p.drawLine(QPointF(42.5, 45.5), QPointF(50.5, 45.5))
            p.drawLine(QPointF(67.5, 45.5), QPointF(75.5, 45.5))
        else:
            ellipse(43, 40, 7, 10, INK)
            ellipse(68, 40, 7, 10, INK)
            ellipse(44.4, 41.4, 2.6, 3, "white")
            ellipse(69.4, 41.4, 2.6, 3, "white")
            ellipse(47.4, 46.4, 1.2, 1.2, "white")
            ellipse(72.4, 46.4, 1.2, 1.2, "white")
        ellipse(35, 50, 10, 5.5, BLUSH)
        ellipse(73, 50, 10, 5.5, BLUSH)
        nose = QPainterPath(QPointF(55.6, 51))
        nose.quadTo(QPointF(58.5, 49.8), QPointF(61.4, 51))
        nose.quadTo(QPointF(60.4, 53.6), QPointF(58.5, 54))
        nose.quadTo(QPointF(56.6, 53.6), QPointF(55.6, 51))
        shape(nose, NOSE)
        mouth = QPainterPath(QPointF(53, 55))
        mouth.quadTo(55.6, 58.4, 58.5, 55.2)
        mouth.quadTo(61.4, 58.4, 64, 55)
        p.setBrush(Qt.BrushStyle.NoBrush)
        pen(INK, 1.2)
        p.drawPath(mouth)
        pen(WHISKER, 1)
        p.drawLine(QPointF(30, 49), QPointF(39, 51.5))
        p.drawLine(QPointF(30, 54), QPointF(39, 53.5))
        p.drawLine(QPointF(78, 51.5), QPointF(87, 49))
        p.drawLine(QPointF(78, 53.5), QPointF(87, 54))
        # Scarf: a curved band, a knot and a tail that sways with the walk.
        band = QPainterPath(QPointF(41, 63.5))
        band.quadTo(58.5, 70, 76, 63.5)
        band.lineTo(75, 69.5)
        band.quadTo(58.5, 77, 42, 69.5)
        band.closeSubpath()
        shape(band, accent, deep, 1)
        pen(QColor(255, 255, 255, 80), 1.2)
        p.setBrush(Qt.BrushStyle.NoBrush)
        hi = QPainterPath(QPointF(45, 66))
        hi.quadTo(58.5, 71, 72, 66)
        p.drawPath(hi)
        flap = QPainterPath(QPointF(66, 70))
        flap.lineTo(74, 70.5)
        flap.quadTo(74 + wave * 1.5, 77, 72 + wave * 2.5, 82)
        flap.lineTo(65 + wave * 1.5, 79)
        flap.closeSubpath()
        shape(flap, accent, deep, 1)
        ellipse(66, 66.5, 8, 7, accent, deep, 1)
    else:
        p.translate(0, -wave * 0.8)
        ellipse(26, 56, 66, 34, "fur", OUTLINE)
        ear((27, 58), (27, 39), (43, 48))
        ear((52, 47), (66, 39), (67, 59))
        ellipse(22, 46, 50, 33, "fur", OUTLINE)
        p.setBrush(Qt.BrushStyle.NoBrush)
        pen(INK, 1.8)
        p.drawArc(QRectF(31, 56, 10, 7), 200 * 16, 140 * 16)
        p.drawArc(QRectF(50, 56, 10, 7), 200 * 16, 140 * 16)
        ellipse(27, 63, 9, 5, BLUSH)
        ellipse(56, 63, 9, 5, BLUSH)
        nose = QPainterPath(QPointF(43.5, 64))
        nose.quadTo(QPointF(45.5, 63), QPointF(47.5, 64))
        nose.quadTo(QPointF(46.5, 66.2), QPointF(45.5, 66.4))
        nose.quadTo(QPointF(44.5, 66.2), QPointF(43.5, 64))
        shape(nose, NOSE)
        t = QPainterPath(QPointF(87, 70))
        t.cubicTo(101, 92, 68, 97, 52, 84)
        tail(t, 7)
        ellipse(30, 74, 18, 8, "fur", OUTLINE)
        breathe = (wave + 1) / 2
        zee(76, 38 - wave * 2, 6, int(120 + 110 * breathe))
        zee(88, 26 - wave * 3, 4.5, int(220 - 110 * breathe))
    if busy:
        p.setBrush(Qt.BrushStyle.NoBrush)
        track = QColor(accent)
        track.setAlpha(50)
        pen(track, 2.2)
        p.drawEllipse(QRectF(88, 10, 15, 15))
        pen(accent, 2.2)
        p.drawArc(QRectF(88, 10, 15, 15), int(-phase * 16), 100 * 16)
    if error:
        ellipse(87, 76, 18, 18, accent, "white", 1.6)
        pen("white", 2.1)
        p.drawLine(QPointF(96, 80.5), QPointF(96, 86))
        ellipse(95, 88.6, 2.1, 2.1, "white")
    p.restore()
