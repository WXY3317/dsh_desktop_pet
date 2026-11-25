"""Offline regression checks; no mihomo process, subscription writes or network."""

import pathlib
import queue
import sys
import tkinter as tk
import unittest
from types import SimpleNamespace
from unittest.mock import Mock, patch

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
from legacy import tk_app as app
import core
from legacy.tk_floating import floating_app


class Offline(floating_app(app.App)):
    def _poll_loop(self):
        pass

    def _prewarm(self):
        pass


class FloatingTests(unittest.TestCase):
    def setUp(self):
        self.settings = {"sources": [], "orb_position": {"x": 300, "y": 300}}
        self.patches = [
            patch.object(core, "load_settings", side_effect=lambda: dict(self.settings)),
            patch.object(core, "save_settings"),
            patch.object(core, "Core"),
        ]
        self.mocks = [p.start() for p in self.patches]
        self.root = tk.Tk()
        self.ui = Offline(self.root)
        self.ui.core.log_path = str(ROOT / "logs/core.log")
        self.root.update()

    def tearDown(self):
        for job in self.root.tk.call("after", "info"):
            self.root.after_cancel(job)
        self.root.destroy()
        for p in reversed(self.patches):
            p.stop()

    def test_compact_geometry_and_long_content(self):
        self.assertEqual((self.root.winfo_width(), self.root.winfo_height()), (64, 64))
        self.ui._render_state("新加坡", "很长的订阅节点名称 " * 8, 86, {"新加坡": 20})
        self.ui._show_details()
        self.root.update()
        self.assertLessEqual(self.ui.flyout.winfo_width(), 340)
        self.assertGreater(self.ui.row_node.winfo_height(), 30)

    def test_drag_does_not_toggle(self):
        self.ui.toggle = Mock()
        self.ui._press(SimpleNamespace(x_root=320, y_root=320))
        self.ui._drag(SimpleNamespace(x_root=370, y_root=360))
        self.root.update()
        self.ui._release(None)
        self.ui.toggle.assert_not_called()
        self.mocks[1].assert_called_once()
        self.assertEqual(self.root.winfo_x(), 350)

    def test_empty_hint_and_negative_monitor(self):
        self.assertIn("右键悬浮球", self.ui.hint.cget("text"))
        self.ui.settings["orb_position"] = {"x": -1800, "y": 200}
        with patch.object(self.ui, "_workarea", return_value=(-1920, 0, 0, 1080)):
            self.ui._place_saved()
            self.root.update()
            self.assertEqual(self.root.winfo_x(), -1800)
            self.ui.toggle = Mock()
            self.ui._press(SimpleNamespace(x_root=-1780, y_root=220))
            self.ui._drag(SimpleNamespace(x_root=-1680, y_root=220))
            self.root.update()
            self.assertEqual(self.root.winfo_x(), -1700)

    def test_click_toggles(self):
        self.ui.toggle = Mock()
        self.ui._press(SimpleNamespace(x_root=320, y_root=320))
        self.ui._release(None)
        self.ui.toggle.assert_called_once_with(True)

    def test_queue_states(self):
        self.ui.q.put(("connected", ("新加坡", "示例节点", 86)))
        self.ui._pump()
        self.assertTrue(self.ui.sw.on)
        self.ui.q.put(("disconnected", None))
        self.ui._pump()
        self.assertFalse(self.ui.sw.on)
        self.ui._set_busy(False, "连接失败", "请检查订阅")
        self.assertTrue(self.ui.sw.failed)

    def test_failed_disconnect_stops_core(self):
        self.ui.core.set_tun.side_effect = RuntimeError("offline")
        self.ui._disconnect_worker()
        self.ui.core.stop.assert_called_once()
        self.assertEqual(self.ui.q.get()[0], "disconnected")

    def test_offscreen_position_is_recovered(self):
        self.ui.settings["orb_position"] = {"x": 99999, "y": 99999}
        self.ui._place_saved()
        self.root.update()
        _, _, r, b = self.ui._workarea()
        self.assertLessEqual(self.root.winfo_x() + 64, r)
        self.assertLessEqual(self.root.winfo_y() + 64, b)


if __name__ == "__main__":
    unittest.main()
