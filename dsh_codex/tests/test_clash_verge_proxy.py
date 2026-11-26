"""Tests for the Clash Verge Rev-style proxy engine and integration."""

from types import SimpleNamespace

import pytest
from PySide6.QtWidgets import QApplication, QMenu

from pet import clash_integration
from pet.clash_integration import ClashSettingsPanel, _modules


def _load_engine_modules():
    core, countries = _modules()
    import sysproxy
    return core, countries, sysproxy


def test_sysproxy_format_bypass_matches_clash_verge_rev():
    _, _, sysproxy = _load_engine_modules()
    assert sysproxy.format_bypass(True, "") == sysproxy.DEFAULT_BYPASS
    assert sysproxy.format_bypass(False, "") == sysproxy.DEFAULT_BYPASS
    assert sysproxy.format_bypass(False, "example.com") == "example.com"
    assert sysproxy.format_bypass(True, "example.com") == f"{sysproxy.DEFAULT_BYPASS};example.com"
    assert "<local>" in sysproxy.DEFAULT_BYPASS
    assert "127.*" in sysproxy.DEFAULT_BYPASS


def test_sysproxy_is_our_proxy():
    _, _, sysproxy = _load_engine_modules()
    assert sysproxy.is_our_proxy({"enable": True, "server": "127.0.0.1:7891"}, port=7891)
    assert sysproxy.is_our_proxy(
        {"enable": True, "server": "http=127.0.0.1:7891;https=127.0.0.1:7891"}, port=7891
    )
    assert not sysproxy.is_our_proxy({"enable": False, "server": "127.0.0.1:7891"}, port=7891)
    assert not sysproxy.is_our_proxy({"enable": True, "server": "127.0.0.1:7897"}, port=7891)


def test_merge_verge_config_preserves_profile_and_enforces_control_plane():
    core, _, _ = _load_engine_modules()
    profile = {
        "port": 7890,
        "socks-port": 7891,
        "redir-port": 7892,
        "external-controller-pipe": r"\\.\pipe\old",
        "proxies": [
            {"name": "日本 01", "type": "ss", "server": "1.2.3.4", "port": 443},
            {"name": "新加坡 01", "type": "ss", "server": "1.2.3.5", "port": 443},
        ],
        "proxy-groups": [
            {"name": "Proxy", "type": "select", "proxies": ["Auto", "日本 01", "新加坡 01"]},
            {"name": "Auto", "type": "url-test", "proxies": ["日本 01", "新加坡 01"]},
        ],
        "rules": ["DOMAIN-SUFFIX,openai.com,Proxy", "GEOIP,CN,DIRECT", "MATCH,Proxy"],
    }
    settings = core.default_settings()
    settings["proxy_mode"] = "rule"

    merged = core.merge_verge_config(profile, settings, secret="test-secret", tun_enable=False)

    # Profile's own proxies, groups, and rules are preserved verbatim.
    assert len(merged["proxies"]) == 2
    assert [g["name"] for g in merged["proxy-groups"]] == ["Proxy", "Auto"]
    assert merged["rules"] == ["DOMAIN-SUFFIX,openai.com,Proxy", "GEOIP,CN,DIRECT", "MATCH,Proxy"]

    # Conflicting ports / IPC stripped; Verge control-plane enforced.
    for stripped in ("port", "socks-port", "redir-port", "external-controller-pipe"):
        assert stripped not in merged
    assert merged["mixed-port"] == core.MIXED_PORT
    assert merged["external-controller"] == f"127.0.0.1:{core.CTRL_PORT}"
    assert merged["secret"] == "test-secret"
    assert merged["mode"] == "rule"
    assert merged["unified-delay"] is True
    assert merged["geodata-mode"] is True
    assert merged["tun"]["enable"] is False
    assert merged["tun"]["dns-hijack"] == ["any:53"]


def test_merge_verge_config_synthesizes_groups_for_bare_proxies():
    core, _, _ = _load_engine_modules()
    profile = {
        "proxies": [{"name": "日本 01", "type": "ss", "server": "1.2.3.4", "port": 443}],
    }
    merged = core.merge_verge_config(profile, core.default_settings(), secret="s", tun_enable=False)
    assert merged["proxy-groups"][0]["name"] == "节点选择"
    assert "MATCH,节点选择" in merged["rules"]


def test_clash_core_connect_uses_system_proxy_without_admin(monkeypatch):
    core, _, sysproxy = _load_engine_modules()
    engine = core.ClashCore()
    events = []

    monkeypatch.setattr(core, "is_admin", lambda: False)
    monkeypatch.setattr(engine, "is_running", lambda: True)
    monkeypatch.setattr(
        sysproxy,
        "enable_system_proxy",
        lambda host, port, bypass=None: events.append(("enable", host, port, bypass)),
    )
    monkeypatch.setattr(
        sysproxy,
        "disable_system_proxy",
        lambda: events.append(("disable",)),
    )

    settings = core.default_settings()
    engine.connect(settings)
    assert engine.sysproxy_active is True
    assert engine.is_connected() is True
    assert events[0][:3] == ("enable", "127.0.0.1", core.MIXED_PORT)

    # TUN mode still enforces admin check cleanly without breaking system proxy.
    with pytest.raises(PermissionError):
        engine.set_tun(True)

    engine.disconnect()
    assert engine.sysproxy_active is False
    assert events[-1] == ("disable",)


def test_resolve_active_node_follows_nested_groups(monkeypatch):
    core, _, _ = _load_engine_modules()
    engine = core.ClashCore()
    engine._selector_order = ["Proxy"]
    proxies = {
        "Proxy": {"type": "Selector", "now": "Auto", "all": ["Auto", "日本 01", "DIRECT"]},
        "Auto": {"type": "URLTest", "now": "日本 01", "all": ["日本 01", "新加坡 01"]},
        "日本 01": {"type": "Shadowsocks", "history": [{"delay": 68}]},
        "新加坡 01": {"type": "Shadowsocks", "history": [{"delay": 95}]},
        "GLOBAL": {"type": "Selector", "now": "新加坡 01", "all": ["Proxy", "新加坡 01"]},
    }
    monkeypatch.setattr(engine, "get_mode", lambda: "rule")
    assert engine.primary_group(proxies) == "Proxy"
    assert engine.resolve_active_node(proxies) == ("日本", "日本 01", 68)

    monkeypatch.setattr(engine, "get_mode", lambda: "global")
    assert engine.primary_group(proxies) == "GLOBAL"
    assert engine.resolve_active_node(proxies) == ("新加坡", "新加坡 01", 95)

    monkeypatch.setattr(engine, "get_mode", lambda: "direct")
    assert engine.resolve_active_node(proxies) == ("直连", "DIRECT", None)


def test_default_settings_use_rule_mode_and_tun_enabled():
    core, _, _ = _load_engine_modules()
    defaults = core.default_settings()
    assert defaults["proxy_mode"] == "rule"
    assert defaults["tun_mode"] is True


def test_proxy_menu_only_shows_country_and_subscription_submenus(monkeypatch):
    app = QApplication.instance() or QApplication([])
    _, countries, _ = _load_engine_modules()
    picked_countries = []
    current = SimpleNamespace(
        status="已连接",
        connected=True,
        region="日本",
        node="日本 01",
        delay=68,
        session_bytes=1024,
        busy=False,
        proxy_mode="rule",
        primary_group="Proxy",
        current_selection="日本 01",
        cached_nodes=[
            {"name": "日本 01", "type": "Shadowsocks", "delay": 68},
            {"name": "新加坡 01", "type": "Shadowsocks", "delay": 55},
        ],
        settings={"country_priority": ["SG", "JP", "US"], "sources": []},
        countries=countries,
        toggle=lambda: None,
        switch_country=picked_countries.append,
        switch_node=lambda _g, _n: None,
        switch_mode=lambda _m: None,
        refresh_subscription=lambda: None,
    )
    monkeypatch.setattr(clash_integration, "service", lambda: current)
    menu = QMenu()
    proxy = clash_integration.add_proxy_menu(menu)

    action_texts = [a.text() for a in proxy.actions()]
    assert "代理模式" not in action_texts
    assert "刷新订阅" not in action_texts
    assert not any(t.startswith("切换节点") for t in action_texts)

    country_menu = next(
        a.menu() for a in proxy.actions() if a.menu() is not None and a.text() == "切换国家"
    )
    assert [a.text() for a in country_menu.actions()] == ["新加坡", "日本", "美国"]
    assert [a.isChecked() for a in country_menu.actions()] == [False, True, False]
    assert all(a.property("closeOnTrigger") for a in country_menu.actions())
    country_menu.actions()[0].trigger()
    assert picked_countries == ["SG"]
    app.processEvents()


def test_select_country_node_picks_fastest_by_live_delay(tmp_path, monkeypatch):
    app = QApplication.instance() or QApplication([])
    core, countries, _ = _load_engine_modules()
    monkeypatch.setattr(core, "SETTINGS_PATH", str(tmp_path / "settings.json"))

    svc = clash_integration.ClashService()
    try:
        selected = []
        nodes = [
            {"name": "新加坡-自动", "type": "URLTest", "delay": 10},
            {"name": "新加坡 01", "type": "Shadowsocks", "delay": 200},
            {"name": "新加坡 02", "type": "Shadowsocks", "delay": 150},
            {"name": "新加坡 03", "type": "Shadowsocks", "delay": None},
            {"name": "日本 01", "type": "Shadowsocks", "delay": 40},
        ]
        live_delays = {
            "新加坡 01": 180,
            "新加坡 02": 52,
            "新加坡 03": None,  # timeout
        }
        monkeypatch.setattr(svc.engine, "list_nodes", lambda group=None: ("Proxy", "日本 01", nodes))
        monkeypatch.setattr(
            svc.engine,
            "test_node_delay",
            lambda name, **kw: live_delays.get(name),
        )
        monkeypatch.setattr(
            svc.engine,
            "select_node",
            lambda g, n: selected.append((g, n)),
        )

        svc._select_country_node("SG")
        assert selected == [("Proxy", "新加坡 02")]
        assert core.load_settings()["selected_nodes"]["Proxy"] == "新加坡 02"
    finally:
        svc.shutdown()
        app.processEvents()


def test_auto_connect_triggers_only_when_subscription_configured(tmp_path, monkeypatch):
    app = QApplication.instance() or QApplication([])
    core, _, _ = _load_engine_modules()
    settings_path = tmp_path / "settings.json"
    monkeypatch.setattr(core, "SETTINGS_PATH", str(settings_path))

    svc = clash_integration.ClashService()
    try:
        toggled = []
        monkeypatch.setattr(svc, "toggle", lambda *a, **kw: toggled.append(True))
        # No subscriptions configured -> silent no-op.
        assert svc.auto_connect() is False
        assert toggled == []

        # With an enabled subscription -> auto-connects.
        svc.settings = {
            "sources": [{"type": "http", "url": "https://one.example/sub", "enabled": True}]
        }
        assert svc.auto_connect() is True
        assert svc._silent_connect is True
        assert toggled == [True]
    finally:
        svc.shutdown()
        app.processEvents()
