from __future__ import annotations

import json
import time

from PySide6.QtWidgets import QApplication

from pet.config import Config
from pet.island.daozai_services import (
    ClipboardShelfStore,
    DailyStore,
    MediaSnapshot,
    QuotaAggregator,
    WeatherService,
    WeatherSnapshot,
)
from pet.island.dynamic_island import DynamicIsland


def test_daily_store_todos_water_and_pomodoro(tmp_path):
    store = DailyStore(tmp_path)
    item = store.add_todo("完成灵动岛集成")
    assert item is not None
    assert store.pending_count() == 1
    assert store.toggle_todo(item.id) is True
    assert store.pending_count() == 0

    assert store.drink_water(250) == 250
    assert store.drink_water(300) == 550
    assert store.undo_water() == 250

    # 持久化重载验证
    reloaded = DailyStore(tmp_path)
    assert len(reloaded.todos) == 1
    assert reloaded.todos[0].done is True
    assert reloaded.water_total_ml == 250

    # 番茄专注计时器
    assert store.pomo_toggle() is True
    store.pomo_remaining_s = 2
    assert store.pomo_capsule_text() == "专注 00:02"
    assert store.pomo_tick() is False
    assert store.pomo_remaining_s == 1
    assert store.pomo_tick() is True
    assert store.pomo_completed_today == 1
    assert store.pomo_mode == "break"
    assert store.pomo_running is False


def test_existing_daily_page_enables_split_pages_on_upgrade(tmp_path):
    cfg = Config(base=tmp_path)
    data = dict(cfg.get("daozai_island"))
    data["enabled_tabs"] = ["music", "daily", "shelf"]
    cfg.set("daozai_island", data)
    tabs = cfg.get("daozai_island")["enabled_tabs"]
    assert {"daily", "focus", "water", "todo"}.issubset(tabs)


def test_clipboard_and_file_shelf_store(tmp_path):
    store = ClipboardShelfStore(tmp_path)
    assert store.record_clip("验证码 123456") is True
    assert store.record_clip("第二条文本") is True
    assert store.clips[0].text == "第二条文本"

    # 固定第一条后，新复制内容不会把固定条目挤下顶部
    assert store.toggle_pin_clip(0) is True
    assert store.clips[0].pinned is True
    assert store.record_clip("第三条文本") is True
    assert store.clips[0].text == "第二条文本"
    assert store.clips[1].text == "第三条文本"

    # 文件置物架去重与移除
    f1 = str(tmp_path / "demo.txt")
    assert store.add_files([f1, f1]) == 1
    assert len(store.files) == 1
    assert store.remove_file(f1) is True
    assert store.files == []


def test_weather_service_cache_and_city_persistence(tmp_path, monkeypatch):
    svc = WeatherService(tmp_path)
    svc.set_city("上海")
    assert svc.configured_city == "上海"

    monkeypatch.setattr(svc, "_geocode_city", lambda city, timeout=8.0: ("上海", 31.23, 121.47))
    monkeypatch.setattr(
        svc,
        "_fetch_open_meteo",
        lambda city, lat, lon, timeout=8.0: WeatherSnapshot(
            city=city, temp=23.4, icon="☀", desc="晴", updated_at=time.time()
        ),
    )
    snap = svc.fetch(force=True)
    assert snap.city == "上海"
    assert snap.capsule_text() == "☀ 23°"

    # 缓存命中不重复请求网络
    reloaded = WeatherService(tmp_path)
    cached = reloaded.cached_snapshot()
    assert cached is not None
    assert cached.city == "上海"
    assert cached.stale is False


def test_quota_aggregator_reads_local_quota_files(tmp_path, monkeypatch):
    (tmp_path / "deepseek-quota.json").write_text(
        json.dumps({"text": "¥18.50", "low": False, "at": time.time()}),
        encoding="utf-8",
    )
    (tmp_path / "gpt-quota.json").write_text(
        json.dumps({"text": "5h 82% · 周 64%", "low": False, "at": time.time()}),
        encoding="utf-8",
    )
    agg = QuotaAggregator(config=None)
    monkeypatch.setattr(agg, "_state_dirs", lambda: [tmp_path])
    items = agg.collect(live_probe=False)
    by_provider = {item.provider: item for item in items}
    assert by_provider["DeepSeek"].value == "¥18.50"
    assert by_provider["Codex / GPT"].value == "5h 82% · 周 64%"


def test_dynamic_island_integrates_daozai_tabs_skins_and_modes(tmp_path):
    app = QApplication.instance() or QApplication([])
    cfg = Config(base=tmp_path)
    cfg.set("dynamic_island", {"enabled": True, "style": "cream", "info_mode": "weather"})
    island = DynamicIsland(cfg)
    try:
        hub = island._daozai_hub
        assert hub.current_tab == "overview"

        # 皮肤支持岛仔五款原生配色（cream / cloud / glass_dark 等）与刘海/胶囊形态
        bg_cream, fg_cream, _ = island._style_palette()
        assert fg_cream.name() == "#2e2016"
        assert island._island_shape_mode() == "notch"
        cfg.set("dynamic_island", {"enabled": True, "shape": "pill", "style": "cloud", "info_mode": "music"})
        island.refresh_from_config()
        _, fg_cloud, _ = island._style_palette()
        assert fg_cloud.name() == "#f6f8ff"
        assert island._island_shape_mode() == "pill"
        cfg.set("dynamic_island", {"enabled": True, "shape": "notch", "style": "glass_dark", "info_mode": "music"})
        island.refresh_from_config()
        _, fg_gd, _ = island._style_palette()
        assert fg_gd.name() == "#ffffff"

        # 鼠标滚轮 & 箭头切页（对齐岛仔原版滚轮翻页交互）
        assert hub.current_tab == "overview"
        hub.step_tab(1)
        assert hub.current_tab == "music"
        hub.step_tab(1)
        assert hub.current_tab == "focus"
        hub.step_tab(1)
        assert hub.current_tab == "water"
        hub.step_tab(1)
        assert hub.current_tab == "todo"
        hub.step_tab(1)
        assert hub.current_tab == "weather"
        hub._last_wheel_at = 0.0
        assert hub.handle_wheel_delta(120) is True
        assert hub.current_tab == "todo"
        hub._last_wheel_at = 0.0
        assert hub.handle_wheel_delta(-120) is True
        assert hub.current_tab == "weather"

        # 切换岛仔功能页签后采用紧凑横向尺寸
        hub.set_current_tab("daily")
        assert hub.current_tab == "daily"
        assert island._card_width() >= 440

        # 音乐模式与番茄倒计时优先显示在胶囊主信息段
        hub._media_snap = MediaSnapshot(title="晴天", artist="周杰伦", playing=True)
        assert "晴天" in island._primary_segment().text
        hub.daily_store.pomo_toggle()
        assert island._primary_segment().text.startswith("专注 ")

        # 文件拖入置物架
        demo_file = tmp_path / "note.md"
        demo_file.write_text("hi", encoding="utf-8")
        assert hub.handle_dropped_files([str(demo_file)]) is True
        assert str(demo_file) in hub.shelf_store.files
    finally:
        island.close()
        app.processEvents()


def test_modern_settings_dialog_saves_daozai_settings_and_syncs_island(tmp_path, monkeypatch):
    from pet import feature_activation
    from pet.modern_settings_dialog import ModernSettingsDialog

    app = QApplication.instance() or QApplication([])
    cfg = Config(base=tmp_path)
    cfg.save()
    monkeypatch.setattr(feature_activation, "is_active", lambda name: True)

    dlg = ModernSettingsDialog(cfg, include_ai=False)
    try:
        sidebar_labels = [dlg.sidebar.item(i).text() for i in range(dlg.sidebar.count())]
        assert "桌面组件" not in sidebar_labels
        assert "通用" in sidebar_labels
        assert "无线设备" in sidebar_labels
        assert "桌宠常规" in sidebar_labels
        assert "桌宠" in sidebar_labels
        center = dlg._daozai_center
        assert center is not None
        center.dz_tab_checks["quota"].setChecked(False)
        center.dz_default_tab.setCurrentData("focus")
        center.dz_weather_city.setText("杭州")
        center.dz_pomo_focus.setValue(45)
        center.dz_pomo_break.setValue(10)
        center.dz_water_goal.setValue(2500)
        center.dz_water_step.setValue(300)
        center.dz_clip_enabled.setChecked(False)
        center.dz_clip_max.setValue(50)
        dlg._save()
    finally:
        dlg.close()
        app.processEvents()

    cfg.reload()
    saved = cfg.get("daozai_island", {})
    assert "quota" not in saved["enabled_tabs"]
    assert saved["default_tab"] == "focus"
    assert saved["weather_city"] == "杭州"
    assert saved["pomo_focus_minutes"] == 45
    assert saved["pomo_break_minutes"] == 10
    assert saved["water_goal_ml"] == 2500
    assert saved["water_step_ml"] == 300
    assert saved["clipboard_enabled"] is False
    assert saved["clipboard_max_items"] == 50

    island = DynamicIsland(cfg)
    try:
        hub = island._daozai_hub
        assert hub.default_tab == "focus"
        assert hub._tab_buttons["quota"].isHidden() is True
        assert hub.weather_service.configured_city == "杭州"
        assert hub.daily_store.pomo_focus_min == 45
        assert hub.daily_store.water_goal_ml == 2500
        assert hub.daily_store.water_step_ml == 300
        assert hub._clipboard_enabled is False
        assert hub.shelf_store.max_clips == 50
    finally:
        island.close()
        app.processEvents()


def test_daozai_feature_switches_remove_pages_from_island(tmp_path):
    app = QApplication.instance() or QApplication([])
    cfg = Config(base=tmp_path)
    island = DynamicIsland(cfg)
    try:
        hub = island._daozai_hub
        assert {"music", "weather", "shelf", "quota"}.issubset(hub._enabled_tabs)
        settings = dict(cfg.get("daozai_island"))
        settings.update({
            "music_enabled": False,
            "weather_enabled": False,
            "quota_enabled": False,
            "clipboard_enabled": False,
            "file_shelf_enabled": False,
        })
        cfg.set("daozai_island", settings)
        island.refresh_from_config()
        assert {"music", "weather", "shelf", "quota"}.isdisjoint(hub._enabled_tabs)
        assert hub._enabled_tabs[0] == "overview"
    finally:
        island.close()
        app.processEvents()


def test_performance_page_stays_inside_main_island(tmp_path):
    app = QApplication.instance() or QApplication([])
    cfg = Config(base=tmp_path)
    island = DynamicIsland(cfg)
    try:
        hub = island._daozai_hub
        assert hub._host_island is island
        assert "performance" in hub._enabled_tabs
        hub.set_current_tab("performance")
        assert hub.current_tab == "performance"
        assert hub._stack.currentWidget() is hub._stack.widget(hub._tab_indices["performance"])
        hub._render_performance()
        assert hub._performance_top.text()
    finally:
        island.close()
        app.processEvents()


def test_focus_water_todo_pages_share_daily_store(tmp_path):
    app = QApplication.instance() or QApplication([])
    island = DynamicIsland(Config(base=tmp_path))
    try:
        hub = island._daozai_hub
        hub.set_current_tab("focus")
        hub._focus_start.click()
        assert hub.daily_store.pomo_running is True
        hub.set_current_tab("water")
        hub._water_add.click()
        assert hub.daily_store.water_total_ml == hub.daily_store.water_step_ml
        hub.set_current_tab("todo")
        hub._todo_page_input.setText("同一个岛里的待办")
        hub._on_add_todo_page()
        assert hub.daily_store.pending_count() == 1
    finally:
        island.close()
        app.processEvents()


def test_calendar_and_wireless_pages_use_main_island(tmp_path):
    app = QApplication.instance() or QApplication([])
    cfg = Config(base=tmp_path)
    data = dict(cfg.get("daozai_island"))
    data["calendar_enabled"] = True
    cfg.set("daozai_island", data)
    island = DynamicIsland(cfg)
    try:
        hub = island._daozai_hub
        assert {"calendar", "wireless"}.issubset(hub._enabled_tabs)
        hub.set_current_tab("calendar")
        first = hub._calendar_month
        hub._shift_calendar_month(1)
        assert hub._calendar_month != first
        assert hub._calendar_title.text()
        hub._on_wireless_loaded(["测试蓝牙耳机"])
        assert "1" in hub._wireless_status.text()
        assert hub._wireless_list.count() == 2
    finally:
        island.close()
        app.processEvents()


def test_appearance_save_reloads_into_running_main_island(tmp_path, monkeypatch):
    from pet import feature_activation
    from pet.modern_settings_dialog import ModernSettingsDialog

    app = QApplication.instance() or QApplication([])
    running_config = Config(base=tmp_path)
    running_config.save()
    island = DynamicIsland(running_config)
    island.show()
    app.processEvents()
    before = island.grab().toImage().bits().tobytes()

    monkeypatch.setattr(feature_activation, "is_active", lambda name: True)
    editor_config = Config(base=tmp_path)
    dialog = ModernSettingsDialog(editor_config, include_ai=False)
    try:
        center = dialog._daozai_center
        center.dz_shape.set_value("pill")
        center.dz_skin.setCurrentData("cream")
        center.dz_opacity.setValue(0.65)
        center.dz_accent.setCurrentData("pink")
        center.dz_show_name.setChecked(False)
        dialog._save()
        running_config.reload()
        island.refresh_from_config()
        app.processEvents()
        assert island._island_shape_mode() == "pill"
        assert island._cfg["style"] == "cream"
        assert island._opacity() == 0.65
        assert island._cfg["accent"] == "pink"
        assert island._cfg["show_name"] is False
        assert island.grab().toImage().bits().tobytes() != before
    finally:
        dialog.close()
        island.close()
        app.processEvents()


def test_capture_exclusion_setting_updates_window_affinity(monkeypatch):
    import ctypes
    import sys
    from types import SimpleNamespace

    if sys.platform != "win32":
        return
    calls = []
    user32 = SimpleNamespace(
        SetWindowDisplayAffinity=lambda hwnd, affinity: calls.append((hwnd, affinity)) or 1
    )
    monkeypatch.setattr(ctypes, "windll", SimpleNamespace(user32=user32))
    config = SimpleNamespace(value=True, get=lambda key, default=None: {"exclude_from_capture": config.value})
    window = SimpleNamespace(config=config, isVisible=lambda: True, winId=lambda: 123)
    DynamicIsland._apply_capture_affinity(window)
    config.value = False
    DynamicIsland._apply_capture_affinity(window)
    assert calls == [(123, 0x11), (123, 0)]


def test_fullscreen_setting_hides_and_restores_main_island(tmp_path, monkeypatch):
    from pet import platform_win
    from pet.app import AppShell

    app = QApplication.instance() or QApplication([])
    cfg = Config(base=tmp_path)
    island = DynamicIsland(cfg)
    island.show()
    app.processEvents()
    shell = AppShell.__new__(AppShell)
    shell.app = app
    shell.config = cfg
    shell.island = island
    shell._island_fullscreen_timer = None
    fullscreen = [True]
    monkeypatch.setattr(platform_win, "_fg_fullscreen_probe", lambda: (fullscreen[0], "test"))
    try:
        shell._sync_island_fullscreen_timer()
        assert shell._island_fullscreen_timer.isActive()
        assert island.isVisible() is False
        fullscreen[0] = False
        shell._on_island_fullscreen_tick()
        assert island.isVisible() is True
        options = dict(cfg.get("daozai_island"))
        options["auto_hide_fullscreen"] = False
        cfg.set("daozai_island", options)
        shell._sync_island_fullscreen_timer()
        assert shell._island_fullscreen_timer.isActive() is False
    finally:
        if shell._island_fullscreen_timer is not None:
            shell._island_fullscreen_timer.stop()
            shell._island_fullscreen_timer.deleteLater()
        island.close()
        app.processEvents()


def test_oled_pixel_shift_changes_only_island_paint(tmp_path, monkeypatch):
    import pet.island.dynamic_island as island_module

    app = QApplication.instance() or QApplication([])
    cfg = Config(base=tmp_path)
    island = DynamicIsland(cfg)
    island.show()
    app.processEvents()
    monkeypatch.setattr(island_module.time, "monotonic", lambda: 0.0)
    before_geometry = island.geometry()
    before = island.grab().toImage().bits().tobytes()
    settings = dict(cfg.get("daozai_island"))
    settings["oled_pixel_shift"] = True
    cfg.set("daozai_island", settings)
    island.refresh_from_config()
    app.processEvents()
    after = island.grab().toImage().bits().tobytes()
    try:
        assert after != before
        assert island.geometry() == before_geometry
    finally:
        island.close()
        app.processEvents()


def test_clock_format_setting_updates_collapsed_island(tmp_path):
    app = QApplication.instance() or QApplication([])
    cfg = Config(base=tmp_path)
    island = DynamicIsland(cfg)
    try:
        options = dict(cfg.get("daozai_island"))
        options["clock_24h"] = False
        cfg.set("daozai_island", options)
        island.refresh_from_config()
        segment = island._primary_segment()
        assert segment.box_text == "88:88 PM"
        assert segment.text.endswith(("AM", "PM"))
    finally:
        island.close()
        app.processEvents()


def test_resident_weather_and_music_switches_update_capsule(tmp_path):
    app = QApplication.instance() or QApplication([])
    cfg = Config(base=tmp_path)
    island = DynamicIsland(cfg)
    try:
        hub = island._daozai_hub
        hub._weather_snap = WeatherSnapshot(temp=23, icon="☀")
        hub._media_snap = MediaSnapshot(title="测试曲目", playing=True)
        assert "23°" in hub.capsule_override_text("weather")
        assert "测试曲目" in hub.capsule_override_text("music")
        options = dict(cfg.get("daozai_island"))
        options["weather_resident"] = False
        options["music_island_lyric"] = False
        cfg.set("daozai_island", options)
        island.refresh_from_config()
        assert hub.capsule_override_text("weather") is None
        assert hub.capsule_override_text("music") is None
    finally:
        island.close()
        app.processEvents()


def test_daozai_settings_center_mounted_in_sidebar_with_all_14_tabs(tmp_path, monkeypatch):
    from pet import feature_activation
    from pet.modern_settings_dialog import ModernSettingsDialog
    from pet.settings_daozai_center import DAOZAI_NAV_ITEMS

    app = QApplication.instance() or QApplication([])
    cfg = Config(base=tmp_path)
    cfg.save()
    monkeypatch.setattr(feature_activation, "is_active", lambda name: True)

    dlg = ModernSettingsDialog(cfg, include_ai=False)
    try:
        sidebar_labels = [dlg.sidebar.item(i).text() for i in range(dlg.sidebar.count())]
        # 全部 14 项岛仔设置 + 桌宠设置统一平铺在同一单层侧栏（无嵌套双侧栏）
        for _group, _tid, title, _c, _s, _sub in DAOZAI_NAV_ITEMS:
            assert title in sidebar_labels
        for pet_label in ("桌宠常规", "桌宠", "代理", "功能模块", "接入 AI"):
            assert pet_label in sidebar_labels

        center = dlg._daozai_center
        assert center is not None
        assert len(DAOZAI_NAV_ITEMS) == 14

        # 在「灵动岛」设置中心修改跨标签项并保存
        center.dz_shape.set_value("pill")
        center.dz_skin.setCurrentData("cloud")
        center.dz_wireless_style.set_value("ring_only")
        center.dz_wireless_mode.set_value("custom")
        center.dz_mail_enabled.setChecked(True)
        center.dz_mail_provider.setCurrentData("gmail")
        center.dz_mail_otp_hide.set_value("300")
        center.dz_notify_qq.setChecked(True)
        center.dz_metric_checks["cpu"].setChecked(True)
        assert center.has_changes() is True
        dlg._save()
    finally:
        dlg.close()
        app.processEvents()

    cfg.reload()
    assert cfg.get("dynamic_island")["shape"] == "pill"
    assert cfg.get("dynamic_island")["style"] == "cloud"
    dz = cfg.get("daozai_island")
    assert dz["wireless_resident_style"] == "ring_only"
    assert dz["wireless_resident_mode"] == "custom"
    assert dz["mail_enabled"] is True
    assert dz["mail_provider"] == "gmail"
    assert dz["mail_otp_hide_seconds"] == 300
    assert dz["notify_qq"] is True
    assert "cpu" in cfg.get("island_metrics")
