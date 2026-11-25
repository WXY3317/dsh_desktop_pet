import json
from types import SimpleNamespace

from PySide6.QtCore import Qt
from PySide6.QtWidgets import QApplication, QMenu

from pet import clash_integration
from pet.clash_integration import ClashSettingsPanel, _active_sources, _modules


def test_switch_subscription_keeps_both_urls(tmp_path, monkeypatch):
    app = QApplication.instance() or QApplication([])
    core, _ = _modules()
    settings_path = tmp_path / "settings.json"
    monkeypatch.setattr(core, "SETTINGS_PATH", str(settings_path))
    settings_path.write_text(json.dumps({
        "sources": [
            {"type": "http", "url": "https://one.example/sub", "label": "One"},
            {"type": "http", "url": "https://two.example/sub", "label": "Two"},
        ],
        "country_priority": ["JP", "SG"],
    }), encoding="utf-8")

    panel = ClashSettingsPanel()
    assert panel.sources.count() == 2
    assert panel.priority.item(0).text() == "日本(JP)"
    assert panel.priority.item(1).text() == "新加坡(SG)"
    assert panel.sources.item(0).checkState() == Qt.CheckState.Checked
    panel.sources.item(1).setCheckState(Qt.CheckState.Checked)
    assert panel.sources.item(0).checkState() == Qt.CheckState.Unchecked
    panel.save()

    saved = core.load_settings()
    assert len(saved["sources"]) == 2
    assert [source["enabled"] for source in saved["sources"]] == [False, True]
    assert saved["country_priority"] == ["JP", "SG"]
    assert [source["url"] for source in _active_sources(core, saved)] == ["https://two.example/sub"]

    reopened = ClashSettingsPanel()
    assert reopened.sources.count() == 2
    assert reopened.sources.item(1).checkState() == Qt.CheckState.Checked
    panel.deleteLater()
    reopened.deleteLater()
    app.processEvents()


def test_proxy_menu_shows_current_node_latency(monkeypatch):
    app = QApplication.instance() or QApplication([])
    current = SimpleNamespace(
        status="已连接", connected=True, region="日本", node="日本04", delay=86,
        session_bytes=1024, busy=False, settings={"country_priority": []},
        countries=SimpleNamespace(normalize_priority=lambda _value: []),
        toggle=lambda: None,
    )
    monkeypatch.setattr(clash_integration, "service", lambda: current)
    menu = QMenu()
    submenu = clash_integration.add_proxy_menu(menu)
    assert submenu.actions()[0].text() == "已连接 · 日本 · 日本04 · 86 ms"
    current.delay = None
    second_menu = QMenu()
    second = clash_integration.add_proxy_menu(second_menu)
    assert second.actions()[0].text().endswith("延迟待测")
    app.processEvents()


def test_with_source_enabled_flips_exactly_one(tmp_path, monkeypatch):
    settings = {
        "sources": [
            {"type": "http", "url": "https://one.example/sub", "label": "One", "enabled": True},
            {"type": "http", "url": "https://two.example/sub", "label": "Two", "enabled": False},
        ],
        "source": {"type": "http", "url": "https://one.example/sub", "label": "One"},
    }
    updated = clash_integration._with_source_enabled(settings, 1)
    assert [source["enabled"] for source in updated["sources"]] == [False, True]
    assert updated["source"]["url"] == "https://two.example/sub"
    # 入参不被就地改写：调用方手里那份 settings 还有别的用途。
    assert settings["sources"][0]["enabled"] is True
    # 已经是这条 → None（不白写盘、不白重启内核）
    assert clash_integration._with_source_enabled(updated, 1) is None
    assert clash_integration._with_source_enabled(settings, 9) is None


def test_proxy_menu_switches_subscription_by_click(monkeypatch):
    app = QApplication.instance() or QApplication([])
    switched = []
    current = SimpleNamespace(
        status="未连接", connected=False, region="", node="", delay=None,
        session_bytes=0, busy=False,
        settings={"country_priority": [], "sources": [
            {"type": "http", "url": "https://one.example/sub", "label": "三毛机场", "enabled": False},
            {"type": "http", "url": "https://two.example/sub", "label": "Speed cloud", "enabled": True},
        ]},
        countries=SimpleNamespace(normalize_priority=lambda _value: []),
        toggle=lambda: None, switch_source=switched.append,
    )
    monkeypatch.setattr(clash_integration, "service", lambda: current)
    menu = QMenu()
    proxy = clash_integration.add_proxy_menu(menu)
    source_menu = next(action.menu() for action in proxy.actions()
                       if action.menu() is not None and action.text() == "切换订阅")
    assert [action.text() for action in source_menu.actions()] == ["三毛机场", "Speed cloud"]
    assert [action.isChecked() for action in source_menu.actions()] == [False, True]
    assert all(action.property("closeOnTrigger") for action in source_menu.actions())
    source_menu.actions()[0].trigger()
    assert switched == [0]
    app.processEvents()


def test_settings_checkbox_follows_menu_switch(tmp_path, monkeypatch):
    app = QApplication.instance() or QApplication([])
    core, _ = _modules()
    settings_path = tmp_path / "settings.json"
    monkeypatch.setattr(core, "SETTINGS_PATH", str(settings_path))
    settings = {
        "sources": [
            {"type": "http", "url": "https://one.example/sub", "label": "One", "enabled": True},
            {"type": "http", "url": "https://two.example/sub", "label": "Two", "enabled": False},
        ],
        "country_priority": ["JP"],
    }
    settings_path.write_text(json.dumps(settings), encoding="utf-8")

    panel = ClashSettingsPanel()
    assert panel.sources.item(0).checkState() == Qt.CheckState.Checked

    # 模拟右键菜单里切到第二条（换进程也一样：只认盘上的文件）
    core.save_settings(clash_integration._with_source_enabled(core.load_settings(), 1))
    panel._settings_mtime = -1  # 绕开 mtime 粒度，强制监视器认为文件变了
    panel._sync_external_selection()
    assert panel.sources.item(0).checkState() == Qt.CheckState.Unchecked
    assert panel.sources.item(1).checkState() == Qt.CheckState.Checked

    # 同步过的勾选要能原样保存回去，不能被旧状态覆盖
    panel.save()
    assert [source["enabled"] for source in core.load_settings()["sources"]] == [False, True]
    panel.deleteLater()
    app.processEvents()


def test_settings_checkbox_keeps_unsaved_choice_when_disk_has_none(tmp_path, monkeypatch):
    app = QApplication.instance() or QApplication([])
    core, _ = _modules()
    settings_path = tmp_path / "settings.json"
    monkeypatch.setattr(core, "SETTINGS_PATH", str(settings_path))
    settings_path.write_text(json.dumps({
        "sources": [{"type": "http", "url": "https://one.example/sub", "label": "One",
                     "enabled": False}],
    }), encoding="utf-8")

    panel = ClashSettingsPanel()
    panel._add_source({"type": "http", "url": "https://new.example/sub", "label": "New"}, True)
    panel._select_source(panel.sources.item(1))
    panel._settings_mtime = -1
    panel._sync_external_selection()
    assert panel.sources.item(1).checkState() == Qt.CheckState.Checked
    panel.deleteLater()
    app.processEvents()
