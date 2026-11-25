"""Render the actual Windows pet widget states offscreen for visual review."""

import os

os.environ["QT_QPA_PLATFORM"] = "offscreen"
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
from PySide6.QtWidgets import QApplication
from PySide6.QtGui import QPixmap, QPainter, QColor, QFontDatabase
from PySide6.QtCore import Qt, QPoint
from fluent_ui import Controller, LIGHT, font

app = QApplication([])
for f in ["segoeui.ttf", "msyh.ttc"]:
    QFontDatabase.addApplicationFont("C:/Windows/Fonts/" + f)
out = Path(__file__).resolve().parents[1] / ".impeccable/review"
out.mkdir(exist_ok=True, parents=True)
board = QPixmap(960, 360)
board.fill(QColor("#F0F3F7"))
p = QPainter(board)
for i, (name, connected, busy, error) in enumerate(
    [
        ("活动 · 已连接", True, False, ""),
        ("睡觉 · 已断开", False, False, ""),
        ("等待连接", False, True, ""),
        ("连接出错", False, False, "error"),
    ]
):
    c = Controller(preview=True, theme=LIGHT)
    c.connected = connected
    c.busy = busy
    c.error = error
    c.orb.phase = 70
    c.refresh()
    c.orb.anim.stop()
    c.orb.fold_timer.stop()
    c.orb.show()
    app.processEvents()
    pix = QPixmap(c.orb.size() * 2)
    pix.setDevicePixelRatio(2)
    pix.fill(Qt.GlobalColor.transparent)
    c.orb.render(pix)
    pix.save(str(out / f"pet-{i}.png"))
    large = pix.scaled(
        224, 208, Qt.AspectRatioMode.KeepAspectRatio, Qt.TransformationMode.SmoothTransformation
    )
    large.setDevicePixelRatio(1)
    p.drawPixmap(QPoint(i * 240 + 8, 40), large)
    p.setPen(QColor("#42566D"))
    p.setFont(font(15))
    p.drawText(i * 240 + 35, 300, name)
    c.shutdown_now()
p.end()
board.save(str(out / "pet-states.png"))
print(out / "pet-states.png")
