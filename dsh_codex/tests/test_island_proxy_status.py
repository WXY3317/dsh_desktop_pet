from PySide6.QtWidgets import QApplication

from pet import clash_integration
from pet.clash_integration import proxy_status
from pet.config import Config
from pet.island.dynamic_island import DynamicIsland


def test_island_status_dot_follows_proxy_connection(tmp_path):
    app = QApplication.instance() or QApplication([])
    island = DynamicIsland(Config(base=tmp_path))
    try:
        proxy_status.set_connected(False)
        assert island._status_dot_style()[1].name() == "#f2777a"
        assert island._card_status_text() == "代理未连接"
        proxy_status.set_connected(True)
        assert island._status_dot_style()[1].name() == "#50dc78"
        assert island._card_status_text() == "代理已连接"
    finally:
        proxy_status.set_connected(False)
        island.close()
        app.processEvents()


def test_island_card_shows_node_and_delay_instead_of_balance(tmp_path):
    app = QApplication.instance() or QApplication([])
    island = DynamicIsland(Config(base=tmp_path))
    try:
        proxy_status.set_node("日本", "03", 260)
        proxy_status.set_connected(True)
        assert island._card_node_text() == "日本 · 03"
        assert island._card_delay_text() == "延迟 260 ms"
        island._sync_card_labels()
        assert island._card_node_label.text() == "日本 · 03"
        assert island._card_delay_label.text() == "延迟 260 ms"

        # 0 与 None 在 mihomo 里都表示"没测到"，不能显示成 0 ms。
        proxy_status.set_node("日本", "03", 0)
        assert island._card_delay_text() == "延迟待测"

        # 断开后主读数不留空行，否则整张卡看着像坏了。
        proxy_status.set_connected(False)
        assert island._card_node_text() == "未选择节点"
        assert island._card_delay_text() == "延迟 --"
    finally:
        proxy_status.set_node("", "", None)
        proxy_status.set_connected(False)
        island.close()
        app.processEvents()


def test_island_card_node_text_does_not_repeat_region(tmp_path):
    app = QApplication.instance() or QApplication([])
    island = DynamicIsland(Config(base=tmp_path))
    try:
        proxy_status.set_connected(True)
        proxy_status.set_node("日本", "日本 03", 88)
        assert island._card_node_text() == "日本 03"
        # 节点名缺失时退回地区名，而不是留空。
        proxy_status.set_node("日本", "", None)
        assert island._card_node_text() == "日本"
    finally:
        proxy_status.set_node("", "", None)
        proxy_status.set_connected(False)
        island.close()
        app.processEvents()


def test_island_card_proxy_button_follows_connection(tmp_path):
    app = QApplication.instance() or QApplication([])
    island = DynamicIsland(Config(base=tmp_path))
    try:
        proxy_status.set_busy(False)
        proxy_status.set_connected(False)
        island._sync_card_labels()
        assert island._card_proxy_btn.text() == "连接代理"

        # 连接态翻转发信号 → 按钮立刻跟着变，不等下一秒 tick。
        proxy_status.set_connected(True)
        assert island._card_proxy_btn.text() == "断开代理"
        assert island._card_proxy_btn.isEnabled()

        # 异步连/断期间写进行态并置灰，避免连点。
        proxy_status.set_busy(True)
        assert island._card_proxy_btn.text() == "断开中…"
        assert not island._card_proxy_btn.isEnabled()
        proxy_status.set_busy(False)
        proxy_status.set_connected(False)
        proxy_status.set_busy(True)
        assert island._card_proxy_btn.text() == "连接中…"
        proxy_status.set_busy(False)
        assert island._card_proxy_btn.text() == "连接代理"
        assert island._card_proxy_btn.isEnabled()
    finally:
        proxy_status.set_busy(False)
        proxy_status.set_connected(False)
        island.close()
        app.processEvents()


def test_island_card_proxy_button_toggles_same_service(tmp_path, monkeypatch):
    app = QApplication.instance() or QApplication([])
    toggled = []

    class StubService:
        def toggle(self):
            toggled.append(True)

    monkeypatch.setattr(clash_integration, "service", lambda: StubService())
    island = DynamicIsland(Config(base=tmp_path))
    try:
        chats = []
        island.open_chat_requested.connect(lambda: chats.append(True))
        island._card_proxy_btn.click()
        assert toggled == [True]
        assert chats == []  # 旧「聊天」按钮的语义不再由这颗键触发
    finally:
        island.close()
        app.processEvents()
