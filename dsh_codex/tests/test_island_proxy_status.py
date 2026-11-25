from PySide6.QtWidgets import QApplication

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
