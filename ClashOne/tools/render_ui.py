"""Render actual Qt widgets offscreen; sample data, no processes or network."""

import os

os.environ["QT_QPA_PLATFORM"] = "offscreen"
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
from PySide6.QtWidgets import QApplication
from PySide6.QtGui import QPixmap, QPainter, QColor, QFontDatabase
from PySide6.QtCore import Qt, QPoint
from fluent_ui import Controller, Settings, CountryPriority, ContextMenu, LIGHT, DARK, font

app = QApplication([])
for path in [
    "C:/Windows/Fonts/segoeui.ttf",
    "C:/Windows/Fonts/seguisb.ttf",
    "C:/Windows/Fonts/msyh.ttc",
]:
    QFontDatabase.addApplicationFont(path)
app.setFont(font())
app.setStyle("Fusion")
out = Path(__file__).resolve().parents[1] / ".impeccable/review"
out.mkdir(parents=True, exist_ok=True)
objects = []


def capture(w, path):
    w.show()
    app.processEvents()
    pix = QPixmap(w.size() * 2)
    pix.setDevicePixelRatio(2)
    pix.fill(Qt.GlobalColor.transparent)
    w.render(pix)
    pix.save(str(path))
    return pix


for name, t in [("light", LIGHT), ("dark", DARK)]:
    c = Controller(preview=True, theme=t)
    objects.append(c)
    c.orb.fold_timer.stop()
    c.settings = {
        "sources": [
            {"type": "http", "url": "https://example.com/a", "label": "示例订阅 A"},
            {"type": "file", "path": "example.yaml", "label": "我的订阅"},
        ],
        "direct_cn": True,
    }
    c.connected = True
    c.status = "已连接"
    c.region = "新加坡"
    c.node = "[示例订阅 A] 新加坡 4"
    c.delay = 86
    c.session_bytes = 154328971
    c.allowance_values = {
        Settings.key(source): value
        for source, value in zip(c.settings["sources"], ["41.51 GB", "66.63 GB"])
    }
    c.counts = {"新加坡": 9, "韩国": 3, "美国": 8}
    c.refresh()
    capture(c.orb, out / f"orb-{name}.png")
    capture(c.details, out / f"details-{name}.png")
    menu_on = ContextMenu(c)
    menu_on.adjustSize()
    objects.append(menu_on)
    capture(menu_on, out / f"menu-{name}.png")
    menu_on.hide()
    s = Settings(c)
    objects.append(s)
    capture(s, out / f"settings-{name}.png")
    priority = CountryPriority(c)
    objects.append(priority)
    capture(priority, out / f"priority-{name}.png")
    priority.hide()
    c.orb._fold_frame(1.0)
    capture(c.orb, out / f"orb-collapsed-{name}.png")
    c.orb._fold_frame(0.0)
    c.connected = False
    c.status = "未连接"
    c.error = ""
    c.refresh()
    capture(c.orb, out / f"orb-off-{name}.png")
    menu_off = ContextMenu(c, from_tray=True)
    menu_off.adjustSize()
    objects.append(menu_off)
    capture(menu_off, out / f"menu-off-{name}.png")
    menu_off.hide()
    board = QPixmap(980, 620)
    board.fill(QColor("#E8EAED" if name == "light" else "#181B20"))
    p = QPainter(board)
    p.setFont(font(15))
    p.setPen(QColor(t["ink"]))
    p.drawText(36, 38, "ClashOne / " + name + " · 实际控件渲染 · 示例数据")
    p.drawPixmap(
        36,
        70,
        QPixmap(str(out / f"details-{name}.png")).scaled(
            c.details.size(),
            Qt.AspectRatioMode.KeepAspectRatio,
            Qt.TransformationMode.SmoothTransformation,
        ),
    )
    p.drawPixmap(
        36,
        228,
        QPixmap(str(out / f"menu-{name}.png")).scaled(
            menu_on.size(),
            Qt.AspectRatioMode.KeepAspectRatio,
            Qt.TransformationMode.SmoothTransformation,
        ),
    )
    p.drawPixmap(
        350,
        78,
        QPixmap(str(out / f"orb-{name}.png")).scaled(
            64, 64, Qt.AspectRatioMode.KeepAspectRatio, Qt.TransformationMode.SmoothTransformation
        ),
    )
    p.drawText(365, 165, "开启")
    p.drawPixmap(
        350,
        188,
        QPixmap(str(out / f"orb-off-{name}.png")).scaled(
            64, 64, Qt.AspectRatioMode.KeepAspectRatio, Qt.TransformationMode.SmoothTransformation
        ),
    )
    p.drawText(365, 275, "关闭")
    p.drawPixmap(
        398,
        306,
        QPixmap(str(out / f"orb-collapsed-{name}.png")).scaled(
            16, 48, Qt.AspectRatioMode.KeepAspectRatio, Qt.TransformationMode.SmoothTransformation
        ),
    )
    p.drawText(365, 380, "收起")
    p.drawPixmap(
        480,
        76,
        QPixmap(str(out / f"settings-{name}.png")).scaled(
            s.size(), Qt.AspectRatioMode.KeepAspectRatio, Qt.TransformationMode.SmoothTransformation
        ),
    )
    p.end()
    board.save(str(out / f"board-{name}.png"))
    c.status = "连接失败"
    c.error = "没有可用节点，请检查订阅或稍后重试。"
    c.refresh()
    capture(c.details, out / f"details-error-{name}.png")
    c.busy = True
    c.status = "连接中"
    c.error = ""
    c.refresh()
    capture(c.orb, out / f"orb-busy-{name}.png")
    c.orb.anim.stop()
    c.orb.fold_timer.stop()
    c.orb.fold_anim.stop()
for c in objects:
    if isinstance(c, Controller):
        c.pool.shutdown(wait=False, cancel_futures=True)
        c.checks.shutdown(wait=False, cancel_futures=True)
print(out)
