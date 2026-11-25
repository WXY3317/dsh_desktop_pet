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
