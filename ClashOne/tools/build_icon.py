"""Build the blue/white vector cat app icon and multi-size Windows .ico."""

import os

os.environ["QT_QPA_PLATFORM"] = "offscreen"
from pathlib import Path
from PySide6.QtWidgets import QApplication
from PySide6.QtGui import (
    QImage,
    QPainter,
    QColor,
    QPen,
    QPainterPath,
    QLinearGradient,
)
from PySide6.QtCore import QRectF, QPointF, Qt
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]


def paint_cat_badge(p):
    """Paint on a 64x64 logical coordinate canvas."""
    p.setRenderHint(QPainter.RenderHint.Antialiasing)

    # Rounded square badge with subtle top-to-bottom depth.
    bg = QLinearGradient(QPointF(32, 2), QPointF(32, 62))
    bg.setColorAt(0, QColor("#1077D4"))
    bg.setColorAt(1, QColor("#0056A3"))
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(bg)
    p.drawRoundedRect(QRectF(2, 2, 60, 60), 15, 15)

    # Subtle ground/chin shadow inside badge so the white fur pops.
    p.setBrush(QColor(0, 32, 72, 46))
    p.drawEllipse(QRectF(13, 45, 38, 10))

    fur = QLinearGradient(QPointF(32, 13), QPointF(32, 51))
    fur.setColorAt(0, QColor("#FFFFFF"))
    fur.setColorAt(1, QColor("#EAF2FB"))

    # Left & right ears (slightly curved outer edges).
    for bl, tip, br in (
        ((13.5, 29), (15.5, 11.5), (27.5, 21.5)),
        ((36.5, 21.5), (48.5, 11.5), (50.5, 29)),
    ):
        ear = QPainterPath(QPointF(*bl))
        ear.quadTo(QPointF(tip[0] - (tip[0] - bl[0]) * 0.12, tip[1] + 1.5), QPointF(*tip))
        ear.quadTo(QPointF(tip[0] + (br[0] - tip[0]) * 0.18, tip[1] + 2), QPointF(*br))
        ear.closeSubpath()
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(fur)
        p.drawPath(ear)

        cx = (bl[0] + br[0]) / 2
        cy = (bl[1] + br[1]) / 2
        pts = [(cx + (x - cx) * 0.54, cy + (y - cy) * 0.54 + 1.1) for x, y in (bl, tip, br)]
        inner = QPainterPath(QPointF(*pts[0]))
        inner.lineTo(QPointF(*pts[1]))
        inner.lineTo(QPointF(*pts[2]))
        inner.closeSubpath()
        p.setBrush(QColor("#F6C4D0"))
        p.drawPath(inner)

    # Head silhouette.
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(fur)
    p.drawEllipse(QRectF(11.5, 18.5, 41, 31.5))

    # Three soft forehead tabby strokes.
    p.setPen(
        QPen(
            QColor("#BBD0E4"),
            1.5,
            Qt.PenStyle.SolidLine,
            Qt.PenCapStyle.RoundCap,
        )
    )
    for x, top in ((28.2, 21.2), (32.0, 20.2), (35.8, 21.2)):
        p.drawLine(QPointF(x, top), QPointF(x, top + 3.4))

    # Eyes + catchlights.
    p.setPen(Qt.PenStyle.NoPen)
    for ex in (21.6, 37.2):
        p.setBrush(QColor("#24374D"))
        p.drawEllipse(QRectF(ex, 30.2, 5.2, 7.2))
        p.setBrush(QColor("#FFFFFF"))
        p.drawEllipse(QRectF(ex + 1.0, 31.2, 2.0, 2.2))
        p.drawEllipse(QRectF(ex + 3.1, 34.8, 1.0, 1.0))

    # Blush cheeks.
    p.setBrush(QColor(244, 142, 164, 85))
    p.drawEllipse(QRectF(15.8, 37.2, 6.8, 3.8))
    p.drawEllipse(QRectF(41.4, 37.2, 6.8, 3.8))

    # Pink nose.
    nose = QPainterPath(QPointF(29.8, 38.0))
    nose.quadTo(QPointF(32.0, 37.1), QPointF(34.2, 38.0))
    nose.quadTo(QPointF(33.4, 40.2), QPointF(32.0, 40.5))
    nose.quadTo(QPointF(30.6, 40.2), QPointF(29.8, 38.0))
    p.setBrush(QColor("#E8869B"))
    p.drawPath(nose)

    # Smile mouth.
    mouth = QPainterPath(QPointF(27.8, 41.4))
    mouth.quadTo(QPointF(29.9, 44.0), QPointF(32.0, 41.6))
    mouth.quadTo(QPointF(34.1, 44.0), QPointF(36.2, 41.4))
    p.setBrush(Qt.BrushStyle.NoBrush)
    p.setPen(
        QPen(
            QColor("#24374D"),
            1.35,
            Qt.PenStyle.SolidLine,
            Qt.PenCapStyle.RoundCap,
            Qt.PenJoinStyle.RoundJoin,
        )
    )
    p.drawPath(mouth)

    # Subtle whiskers.
    p.setPen(
        QPen(
            QColor("#B6C8DA"),
            1.05,
            Qt.PenStyle.SolidLine,
            Qt.PenCapStyle.RoundCap,
        )
    )
    p.drawLine(QPointF(13.2, 36.2), QPointF(18.6, 37.6))
    p.drawLine(QPointF(13.5, 39.8), QPointF(18.6, 39.4))
    p.drawLine(QPointF(45.4, 37.6), QPointF(50.8, 36.2))
    p.drawLine(QPointF(45.4, 39.4), QPointF(50.5, 39.8))

    # Signature scarf collar & knot under chin.
    band = QPainterPath(QPointF(20.5, 47.2))
    band.quadTo(QPointF(32.0, 51.6), QPointF(43.5, 47.2))
    band.lineTo(QPointF(42.5, 51.2))
    band.quadTo(QPointF(32.0, 55.6), QPointF(21.5, 51.2))
    band.closeSubpath()
    p.setPen(QPen(QColor("#FFFFFF"), 1.1))
    p.setBrush(QColor("#2B8CE6"))
    p.drawPath(band)
    p.drawEllipse(QRectF(36.2, 48.6, 5.4, 4.8))


def main():
    app = QApplication.instance() or QApplication([])
    _ = app
    image = QImage(1024, 1024, QImage.Format.Format_ARGB32)
    image.fill(Qt.GlobalColor.transparent)
    p = QPainter(image)
    p.scale(16, 16)
    paint_cat_badge(p)
    p.end()
    png_path = ROOT / "assets/app-blue.png"
    image.save(str(png_path))
    with Image.open(png_path) as source:
        source.save(
            ROOT / "assets/app-blue.ico",
            sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
        )
    print("Created assets/app-blue.png and assets/app-blue.ico")


if __name__ == "__main__":
    main()
