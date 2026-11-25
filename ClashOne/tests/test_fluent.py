"""Qt regression tests use offscreen windows and mocked core; no proxy changes."""

import os

os.environ["QT_QPA_PLATFORM"] = "offscreen"
import pathlib
import sys
import threading
import time
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1] / "src"))
from PySide6.QtWidgets import QApplication
from PySide6.QtCore import Qt, QPoint, QEvent
from PySide6.QtTest import QTest
from desktop_pet import PET_WIDTH, PET_HEIGHT
from fluent_ui import (
    Controller,
    Settings,
    CountryPriority,
    ContextMenu,
    SourceDialog,
    LIGHT,
    DARK,
    Check,
)
import core

APP = QApplication.instance() or QApplication([])
APP.setQuitOnLastWindowClosed(False)


class QtTests(unittest.TestCase):
    def setUp(self):
        self.ui = Controller(preview=True, theme=LIGHT)
        self.ui.settings["sources"] = [
            {"type": "http", "url": "https://example.com/a", "label": "A"}
        ]
        self.ui.engine = Mock()
        self.ui.engine.alive.return_value = True
        self.ui.engine.pick_best.return_value = ("新加坡", "SG 01", 86)
        self.ui.engine.select_node.return_value = True
        self.ui.engine.tun_on.return_value = True

    def tearDown(self):
        self.ui.closing = True
        for timer in (
            self.ui.poll_timer,
            self.ui.monitor_timer,
            self.ui.hide_timer,
            self.ui.orb.anim,
            self.ui.orb.hover_timer,
            self.ui.orb.fold_timer,
            self.ui.orb.fold_anim,
        ):
            timer.stop()
        for w in (self.ui.orb, self.ui.details, self.ui.settings_window):
            if w:
                w.close()
                w.deleteLater()
        self.ui.pool.shutdown(wait=True, cancel_futures=True)
        self.ui.checks.shutdown(wait=True, cancel_futures=True)
        for widget in APP.topLevelWidgets():
            widget.close()
            widget.deleteLater()
        self.ui.deleteLater()
        APP.sendPostedEvents(None, QEvent.Type.DeferredDelete)
        APP.processEvents()

    def await_idle(self, timeout=2):
        end = time.monotonic() + timeout
        while self.ui.busy and time.monotonic() < end:
            QTest.qWait(10)
        self.assertFalse(self.ui.busy)

    def test_priority_reorder_save_and_reopen(self):
        dialog = CountryPriority(self.ui)
        dialog.add_code("JP")
        dialog.list.setCurrentRow(3)
        for _ in range(3):
            dialog.move_selected(-1)
        dialog.commit()
        self.assertEqual(self.ui.settings["country_priority"], ["JP", "SG", "KR", "US"])
        self.assertEqual(CountryPriority(self.ui).codes(), ["JP", "SG", "KR", "US"])

    def test_priority_empty_cannot_save(self):
        dialog = CountryPriority(self.ui)
        dialog.list.clear()
        dialog.commit()
        self.assertTrue(dialog.issue.text())

    def test_manual_country_failure_keeps_current_node(self):
        self.ui.preview = False
        self.ui.connected = True
        self.ui.node = "SG 01"
        self.ui.settings["country_priority"] = ["JP", "SG"]
        self.ui.engine.pick_best.return_value = ("", "", None)
        self.ui.switch_country("JP")
        self.await_idle()
        self.assertTrue(self.ui.connected)
        self.assertEqual(self.ui.node, "SG 01")
        self.ui.engine.select_node.assert_not_called()

    def test_manual_country_success_does_not_reorder_policy(self):
        self.ui.preview = False
        self.ui.connected = True
        self.ui.settings["country_priority"] = ["SG", "JP"]
        self.ui.engine.pick_best.return_value = ("日本", "JP 01", 90)
        self.ui.engine.state.return_value = ("新加坡", "SG 01", 80, {}, False)
        self.ui.switch_country("JP")
        self.await_idle()
        self.assertEqual(self.ui.node, "JP 01")
        self.assertEqual(self.ui.settings["country_priority"], ["SG", "JP"])
        self.ui.engine.pick_best.assert_called_once_with(budget=3, priority=["JP"])

    def test_session_shutdown_is_immediate_and_idempotent(self):
        self.ui.preview = False
        self.ui.connected = True
        with patch.object(QApplication, "quit") as quit_app:
            self.ui.session_shutdown(None)
            quit_app.assert_called_once()
        self.ui.shutdown_now()
        self.ui.engine.shutdown.assert_called_once()
        self.assertFalse(self.ui.connected)
        self.assertTrue(self.ui.closing)

    def test_close_orb_requests_application_exit(self):
        with patch.object(self.ui, "quit") as quit_app:
            self.ui.orb.close()
            quit_app.assert_called_once()

    def test_autostart_setting_preview_does_not_touch_system(self):
        self.ui.set_autostart(True)
        self.assertTrue(self.ui.settings["autostart"])
        self.ui.set_autostart(False)
        self.assertFalse(self.ui.settings["autostart"])

    def test_failed_fallback_stops_core(self):
        self.ui.preview = False
        self.ui.engine.set_tun.side_effect = RuntimeError("hot TUN unavailable")
        self.ui.engine.wait_ready.side_effect = RuntimeError("startup failed")
        with patch.object(core, "is_admin", return_value=True):
            self.ui.toggle()
            self.await_idle()
        self.assertFalse(self.ui.connected)
        self.assertGreaterEqual(self.ui.engine.stop.call_count, 2)
        self.assertTrue(self.ui.error)

    def test_disconnect_does_not_wait_for_health_checks(self):
        release = threading.Event()
        self.ui.checks.submit(lambda: release.wait(3))
        self.ui.checks.submit(lambda: release.wait(3))
        try:
            self.ui.preview = False
            self.ui.connected = True
            self.ui.toggle()
            self.await_idle(timeout=1)
            self.assertFalse(self.ui.connected)
            self.ui.engine.set_tun.assert_called_once_with(False)
        finally:
            release.set()

    def test_hidden_details_do_not_relayout_and_show_refreshes(self):
        self.ui.preview = False
        self.ui.details.hide()
        with patch.object(self.ui.details, "refresh") as refresh:
            self.ui.refresh()
            refresh.assert_not_called()
            with patch.object(self.ui, "poll"), patch.object(self.ui, "poll_usage"):
                self.ui.show_details()
            refresh.assert_called_once()

    def test_stopped_core_final_traffic_reaches_ui_without_a_worker(self):
        self.ui.preview = False
        self.ui.engine.alive.return_value = False
        self.ui.engine.usage.total = 4096
        with patch.object(self.ui, "submit") as submit:
            self.ui.poll_usage()
            submit.assert_not_called()
        self.assertEqual(self.ui.session_bytes, 4096)

    def test_collapsed_pet_stops_animation_and_expansion_resumes(self):
        self.ui.orb._fold_frame(1.0)
        self.assertFalse(self.ui.orb.anim.isActive())
        self.ui.refresh()
        self.assertFalse(self.ui.orb.anim.isActive())
        self.ui.orb._fold_frame(0.5)
        self.assertTrue(self.ui.orb.anim.isActive())

    def test_monitor_does_not_queue_duplicate_checks(self):
        self.ui.preview = False
        self.ui.connected = True
        with patch.object(self.ui, "submit") as submit:
            self.ui.monitor()
            self.ui.monitor()
            submit.assert_called_once()
            self.ui.finished("monitor", (True, None))
            self.ui.monitor()
            self.assertEqual(submit.call_count, 2)

    def test_hidden_status_polling_is_slower_without_losing_visible_updates(self):
        self.ui.details.hide()
        self.ui.poll()
        self.assertEqual(self.ui.poll_timer.interval(), 10000)
        self.ui.details.show()
        self.ui.poll()
        self.assertEqual(self.ui.poll_timer.interval(), 2000)

    def test_allowance_only_appears_in_settings_and_updates_by_source(self):
        self.assertFalse(hasattr(self.ui.details, "allowance"))
        source = self.ui.settings["sources"][0]
        settings = Settings(self.ui)
        self.ui.settings_window = settings
        key = Settings.key(source)
        self.ui.finished(
            "allowances", (True, (core.normalize_sources(self.ui.settings), {key: "12.00 GB"}))
        )
        self.assertEqual(settings.quota_labels[key].text(), "剩余 12.00 GB")

    def test_hidden_source_name_prevents_automatic_discovery(self):
        self.ui.preview = False
        self.ui.settings["hidden_source_names"] = ["hidden-provider"]
        with (
            patch.object(
                core,
                "verge_profiles",
                return_value=[("id", "hidden-provider", "https://example.com/hidden")],
            ),
            patch.object(core, "verge_profile_file", return_value="C:/profiles/id.yaml"),
        ):
            settings = Settings(self.ui)
            self.ui.settings_window = settings
        self.assertEqual(len(settings.items), 1)

    def test_poll_error_recovers(self):
        self.ui.connected = True
        self.ui.finished("poll", (False, "timeout"))
        self.assertTrue(self.ui.error)
        self.ui.finished("poll", (True, ("新加坡", "SG 01", 86, {"新加坡": 9}, True)))
        self.assertEqual(self.ui.error, "")

    def test_multi_url_settings_preserve_distinct_sources(self):
        self.ui.settings["sources"].append(
            {"type": "http", "url": "https://example.com/b", "label": "B"}
        )
        dlg = Settings(self.ui)
        dlg.commit()
        self.assertEqual(
            [s["url"] for s in self.ui.settings["sources"]],
            ["https://example.com/a", "https://example.com/b"],
        )
        dlg.close()

    def test_remove_last_source_clears_legacy_fallback(self):
        self.ui.settings["source"] = self.ui.settings["sources"][0]
        dlg = Settings(self.ui)
        dlg.remove_source(dlg.items[0])
        dlg.commit()
        self.assertEqual(core.normalize_sources(self.ui.settings), [])
        self.assertIsNone(self.ui.settings["source"])
        dlg.close()

    def test_removed_discovered_subscription_stays_removed(self):
        self.ui.preview = False
        with (
            patch.object(core, "verge_profiles", return_value=[("demo", "示例云", "")]),
            patch.object(core, "verge_profile_file", return_value="demo.yaml"),
        ):
            dlg = Settings(self.ui)
            item = next(i for i in dlg.items if i[0].get("label") == "示例云")
            dlg.remove_source(item)
            self.ui.preview = True
            dlg.commit()
            dlg.close()
            self.ui.preview = False
            again = Settings(self.ui)
            self.assertFalse(any(i[0].get("label") == "示例云" for i in again.items))
            again.close()
        self.ui.preview = True

    def test_cancel_does_not_persist_removal(self):
        before = dict(self.ui.settings)
        dlg = Settings(self.ui)
        dlg.remove_source(dlg.items[0])
        dlg.reject()
        self.assertEqual(self.ui.settings, before)

    def test_explicit_import_restores_removed_source(self):
        dlg = Settings(self.ui)
        s = dict(dlg.items[0][0])
        dlg.remove_source(dlg.items[0])
        self.assertIn(dlg.key(s), dlg.hidden)
        dlg.add_source(s, True)
        self.assertNotIn(dlg.key(s), dlg.hidden)
        dlg.close()

    def test_collapse_expand_preserves_edge_and_position(self):
        orb = self.ui.orb
        orb.hover = False
        orb.dragged = False
        self.ui.settings["pet_auto_hide"] = True
        r = APP.primaryScreen().availableGeometry()
        for side in ("left", "right"):
            orb.move(r.left() if side == "left" else r.right() - PET_WIDTH + 1, r.top() + 120)
            orb.dock()
            anchor = QPoint(orb.anchor)
            orb.collapse()
            QTest.qWait(200)
            self.assertTrue(orb.collapsed)
            self.assertEqual(orb.width(), 16)
            self.assertTrue(r.contains(orb.geometry()))
            orb.enterEvent(None)
            QTest.qWait(200)
            self.assertFalse(orb.collapsed)
            self.assertEqual(orb.width(), PET_WIDTH)
            self.assertEqual(orb.pos(), anchor)
            orb.hover = False
            orb.hover_timer.stop()

    def test_pet_stays_visible_by_default_and_optional_fold(self):
        orb = self.ui.orb
        orb.hover = False
        orb.dragged = False
        orb.collapse()
        QTest.qWait(180)
        self.assertFalse(orb.collapsed)
        self.assertEqual(orb.width(), PET_WIDTH)
        self.ui.set_pet_auto_hide(True)
        orb.collapse()
        QTest.qWait(180)
        self.assertTrue(orb.collapsed)
        self.ui.set_pet_auto_hide(False)
        QTest.qWait(180)
        self.assertFalse(orb.collapsed)
        self.assertEqual(orb.width(), PET_WIDTH)

    def test_pet_active_and_sleeping_frames_differ(self):
        orb = self.ui.orb
        orb.show()
        orb.phase = 90
        self.ui.connected = True
        self.ui.refresh()
        orb.anim.stop()
        active = orb.grab().toImage()
        self.ui.connected = False
        self.ui.refresh()
        orb.anim.stop()
        sleeping = orb.grab().toImage()
        self.assertNotEqual(active, sleeping)
        self.ui.connected = True
        self.ui.refresh()
        phase = orb.phase
        QTest.qWait(100)
        self.assertNotEqual(orb.phase, phase)

    def test_orb_colors_distinguish_states(self):
        self.ui.connected = False
        off = self.ui.orb.state_color()
        self.ui.connected = True
        on = self.ui.orb.state_color()
        self.assertNotEqual(off, on)
        self.assertEqual(on, "#0067C0")
        self.ui.error = "error"
        self.assertEqual(self.ui.orb.state_color(), "#C42B1C")

    def test_checkbox_keyboard(self):
        ck = Check("国内流量直连", theme=DARK)
        ck.show()
        ck.setFocus()
        QTest.keyClick(ck, Qt.Key.Key_Space)
        self.assertTrue(ck.isChecked())
        ck.close()

    def test_url_validation(self):
        dlg = SourceDialog(None, LIGHT)
        dlg.url.setText("http-invalid")
        dlg.validate()
        self.assertTrue(dlg.issue.text())
        dlg.close()

    def test_unavailable_nodes_fail_prepare(self):
        self.ui.engine.pick_best.return_value = ("", "", None)
        with self.assertRaises(RuntimeError):
            self.ui.prepare()

    def test_render_size_and_long_node(self):
        self.ui.connected = True
        self.ui.node = "long subscription node " * 30
        self.ui.region = "新加坡"
        self.ui.refresh()
        self.assertEqual(self.ui.details.width(), 286)
        self.assertLess(len(self.ui.details.node.text()), len(self.ui.node))
        self.assertEqual(self.ui.orb.size().width(), PET_WIDTH)
        point = self.ui.clamp(QPoint(99999, 99999), self.ui.orb.size())
        self.assertTrue(APP.primaryScreen().availableGeometry().contains(point))

    def test_details_surface_error_text_and_settings_empty_state(self):
        self.ui.error = "没有可用节点，请检查订阅。"
        self.ui.status = "连接失败"
        self.ui.refresh()
        self.assertEqual(self.ui.details.problem.text(), "没有可用节点，请检查订阅。")
        dlg = Settings(self.ui)
        self.assertTrue(dlg.empty_hint.isHidden())
        self.assertIn("→", dlg.priority_summary.text())
        dlg.remove_source(dlg.items[0])
        self.assertFalse(dlg.empty_hint.isHidden())
        dlg.close()

    def test_pet_hover_expression_differs_from_idle_awake(self):
        orb = self.ui.orb
        orb.show()
        orb.phase = 70
        self.ui.connected = True
        orb.hover = False
        self.ui.refresh()
        orb.anim.stop()
        normal = orb.grab().toImage()
        orb.hover = True
        orb.update()
        hovered = orb.grab().toImage()
        self.assertNotEqual(normal, hovered)

    def test_context_menu_inline_countries_live_switch_and_tray_recovery(self):
        self.ui.connected = True
        self.ui.region = "韩国"
        self.ui.delay = 64
        pet_menu = ContextMenu(self.ui, from_tray=False)
        self.assertIsNone(pet_menu.reveal_btn)
        self.assertTrue(pet_menu.country_buttons["KR"].active)
        self.assertFalse(pet_menu.country_buttons["SG"].active)
        pet_menu.auto_hide_btn.click()
        self.assertTrue(self.ui.settings["pet_auto_hide"])
        self.assertTrue(pet_menu.auto_switch.checked)
        pet_menu.country_buttons["US"].click()
        self.assertIsNotNone(pet_menu.chosen)
        pet_menu.close()

        tray_menu = ContextMenu(self.ui, from_tray=True)
        self.assertIsNotNone(tray_menu.reveal_btn)
        tray_menu.close()


if __name__ == "__main__":
    unittest.main()
