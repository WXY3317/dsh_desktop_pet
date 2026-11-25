"""Use the bundled mihomo engine from the desktop pet UI.

The engine lives in ``clash_engine/`` inside this project and owns its own
core/data/settings.  No separate ClashOne tree, window, tray icon or pet
artwork is required.
"""
from __future__ import annotations

import sys
import urllib.request
from email.message import Message
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from urllib.parse import unquote, urlsplit

import shiboken6
from PySide6.QtCore import QObject, QSignalBlocker, Signal, Qt, QTimer
from PySide6.QtWidgets import (
    QApplication, QCheckBox, QFileDialog, QHBoxLayout, QLabel,
    QLineEdit, QListWidget, QMessageBox, QPushButton, QVBoxLayout, QWidget,
)


def _modules():
    """加载项目内置的代理引擎（原 ClashOne 的运行时部分）。

    四个模块之间用顶层模块名互相 import（``from countries import ...``），
    所以仍要把 ``clash_engine/src`` 加进 ``sys.path``；路径相对本文件解析，
    不再依赖仓库根下那个独立的 ClashOne 目录。
    """
    source = Path(__file__).resolve().parents[1] / "clash_engine" / "src"
    if not source.is_dir():
        raise RuntimeError(f"找不到内置代理引擎：{source}")
    if str(source) not in sys.path:
        sys.path.insert(0, str(source))
    import core
    import countries
    return core, countries


def _format_bytes(value):
    for unit in ("B", "KB", "MB", "GB", "TB"):
        if value < 1024 or unit == "TB":
            return f"{value:.1f} {unit}" if unit != "B" else f"{int(value)} B"
        value /= 1024


def _subscription_host(url):
    return (urlsplit(url).hostname or "订阅").removeprefix("www.")


def _subscription_name_from_headers(headers):
    disposition = headers.get("Content-Disposition", "")
    if disposition:
        message = Message()
        message["Content-Disposition"] = disposition
        filename = message.get_filename()
        if filename:
            name = Path(unquote(filename)).stem.strip()
            if name and name.lower() not in {"subscribe", "subscription", "config", "clash", "profile"}:
                return name[:80]
    title = headers.get("Profile-Title", "").strip()
    if title:
        return unquote(title)[:80]
    return ""


def _detect_subscription_name(url):
    request = urllib.request.Request(url, headers={"User-Agent": "clash-verge/v2.4.2"})
    with urllib.request.urlopen(request, timeout=8) as response:
        return _subscription_name_from_headers(response.headers)


def _stored_sources(settings):
    sources = settings.get("sources")
    if not isinstance(sources, list):
        sources = [settings["source"]] if settings.get("source") else []
    return [dict(source) for source in sources if isinstance(source, dict)]


def _active_sources(core, settings):
    selected = [source for source in _stored_sources(settings)
                if source.get("enabled", True)]
    return core.normalize_sources({"sources": selected, "source": None})


def _source_label(source):
    """菜单里显示的名字：有 label 用 label，否则退回域名 / 文件名。"""
    label = str(source.get("label") or "").strip()
    if label:
        return label
    url = str(source.get("url") or "").strip()
    if url:
        return _subscription_host(url)
    path = str(source.get("path") or "").strip()
    return Path(path).stem if path else "订阅"


def _source_key(source):
    """同一条订阅的稳定身份，与 ``core.normalize_sources`` 去重口径一致。"""
    url = str(source.get("url") or "").strip()
    if url:
        return ("http", url)
    path = str(source.get("path") or "").strip()
    return ("file", path) if path else None


def _with_source_enabled(settings, index):
    """把第 index 条订阅设为唯一启用项，返回新的 settings；无需改动时返回 None。

    纯函数（不写盘）：菜单、设置页、测试共用同一套「当前使用哪一条」的语义。
    """
    sources = _stored_sources(settings)
    if not 0 <= index < len(sources):
        return None
    if all(bool(source.get("enabled", True)) == (i == index)
           for i, source in enumerate(sources)):
        return None
    updated = dict(settings)
    updated["sources"] = [dict(source, enabled=(i == index))
                          for i, source in enumerate(sources)]
    updated["source"] = dict(updated["sources"][index])
    return updated


class _ProxyStatus(QObject):
    """岛卡片 / 右键菜单读的代理状态快照：连接态 + 忙标志 + 当前线路（地区 / 节点 / 延迟）。

    故意不提供"节点变了"的信号：卡片展开时本来就有每秒 tick 走
    ``_sync_card_labels``，收起时那张卡没人看；为 10 秒一次的轮询再加一条信号，
    只会白刷一次看不见的界面。连接态与忙标志翻转才值得发信号——前者点灯改文案，
    后者让岛卡上的代理开关在异步连接期间置灰，避免连点。
    """

    changed = Signal(bool)
    busy_changed = Signal(bool)

    def __init__(self):
        super().__init__()
        self.connected = False
        self.busy = False
        self.region = ""
        self.node = ""
        self.delay = None

    def set_connected(self, connected):
        connected = bool(connected)
        if connected != self.connected:
            self.connected = connected
            self.changed.emit(connected)

    def set_busy(self, busy):
        busy = bool(busy)
        if busy != self.busy:
            self.busy = busy
            self.busy_changed.emit(busy)

    def set_node(self, region, node, delay):
        """记录当前线路。延迟只认正数：0 与 None 在 mihomo 里都表示"没测到"。"""
        self.region = str(region or "")
        self.node = str(node or "")
        self.delay = delay if isinstance(delay, (int, float)) and delay > 0 else None


proxy_status = _ProxyStatus()


class ClashService(QObject):
    changed = Signal()
    completed = Signal(str, object, object)
    monitored = Signal(object)
    allowance_ready = Signal(object)

    def __init__(self):
        super().__init__()
        self.core, self.countries = _modules()
        self.settings = self.core.load_settings()
        self._settings_mtime = self._settings_timestamp()
        self.engine = self.core.Core()
        self.pool = ThreadPoolExecutor(max_workers=1, thread_name_prefix="pet-clash")
        self.checks = ThreadPoolExecutor(max_workers=1, thread_name_prefix="pet-clash-quota")
        self.connected = False
        self.busy = False
        self.poll_pending = False
        self.closing = False
        self.status = "未连接"
        self.node = ""
        self.region = ""
        self.delay = None
        self.session_bytes = 0
        self.error = ""
        self.changed.connect(self._publish_proxy_status)
        self.completed.connect(self._finished)
        self.polled.connect(self._apply_poll)
        self.monitored.connect(self._apply_monitor)
        self.poll_timer = QTimer(self)
        self.poll_timer.setInterval(10000)
        self.poll_timer.timeout.connect(self.poll)
        self.poll_timer.start()
        self.monitor_timer = QTimer(self)
        self.monitor_timer.setInterval(45000)
        self.monitor_timer.timeout.connect(self.monitor)
        self.monitor_timer.start()
        self.settings_timer = QTimer(self)
        self.settings_timer.setInterval(2000)
        self.settings_timer.timeout.connect(self._sync_external_settings)
        self.settings_timer.start()
        app = QApplication.instance()
        if app is not None:
            app.aboutToQuit.connect(self.shutdown)

    def _publish_proxy_status(self):
        """把当前线路与连接态同步进全局快照（岛卡片 / 右键菜单读它）。

        先写线路再写连接态：``set_connected`` 是唯一会点灯的那个，翻成"已连接"
        的那一刻卡片拿到的必须是同一批新线路，不能先看到上一条。
        """
        proxy_status.set_busy(self.busy)
        proxy_status.set_node(self.region, self.node, self.delay)
        proxy_status.set_connected(self.connected)

    def _settings_timestamp(self):
        try:
            return Path(self.core.SETTINGS_PATH).stat().st_mtime_ns
        except OSError:
            return None

    def _sync_external_settings(self):
        timestamp = self._settings_timestamp()
        if timestamp == self._settings_mtime or self.busy or self.closing:
            return
        self._settings_mtime = timestamp
        updated = self.core.load_settings()
        if updated == self.settings:
            return
        self.settings = updated
        self.changed.emit()
        if self.engine.alive():
            was_connected = self.connected

            def reload():
                self.engine.stop()
                if was_connected and _active_sources(self.core, self.settings):
                    picked = self._prepare()
                    self.engine.set_tun(True)
                    if not self.engine.tun_on():
                        raise RuntimeError("虚拟网卡未开启")
                    return picked
                return None

            self._submit("reload", reload)

    def _submit(self, kind, operation):
        if self.busy or self.closing:
            return
        self.busy = True
        self.status = {"connect": "连接中", "disconnect": "断开中",
                       "switch": "切换中", "reload": "应用设置中",
                       "source": "切换订阅中"}[kind]
        self.error = ""
        self.changed.emit()
        future = self.pool.submit(operation)

        def done(f):
            try:
                value, error = f.result(), None
            except Exception as exc:
                value, error = None, str(exc)
            self.completed.emit(kind, value, error)

        future.add_done_callback(done)

    def _prepare(self, country=None):
        sources = _active_sources(self.core, self.settings)
        if not sources:
            raise RuntimeError("请先添加并启用订阅")
        if not self.engine.alive():
            self.engine.write_config(
                sources, bool(self.settings.get("direct_cn")),
                country_priority=self.settings.get("country_priority"))
            self.engine.start()
            self.engine.wait_ready(20)
        picked = self.engine.pick_best(budget=3, priority=[country] if country else None)
        if not picked[1] or not self.engine.select_node(picked[1]):
            raise RuntimeError("没有可用节点，请检查订阅和国家优先级")
        return picked

    def toggle(self, country=None):
        if self.busy or self.closing:
            return
        if self.connected:
            def disconnect():
                self.engine.set_tun(False)
            self._submit("disconnect", disconnect)
            return
        if not _active_sources(self.core, self.settings):
            QMessageBox.information(None, "请先启用订阅", "请在桌宠设置 → 代理中勾选要使用的订阅并保存。")
            return
        if not self.core.is_admin():
            QMessageBox.warning(None, "代理需要管理员权限", "请以管理员身份启动桌宠后再连接。")
            return

        def connect():
            try:
                if self.engine.alive() and self.node and country is None:
                    picked = (self.region, self.node, self.delay)
                else:
                    picked = self._prepare(country)
                try:
                    self.engine.set_tun(True)
                    if not self.engine.tun_on():
                        raise RuntimeError("虚拟网卡未开启")
                except Exception:
                    self.engine.stop()
                    self.engine.write_config(
                        _active_sources(self.core, self.settings),
                        bool(self.settings.get("direct_cn")), tun_on=True,
                        country_priority=self.settings.get("country_priority"))
                    self.engine.start()
                    self.engine.wait_ready(20)
                    picked = self.engine.pick_best(budget=4, priority=[country] if country else None)
                    if not picked[1] or not self.engine.select_node(picked[1]) or not self.engine.tun_on():
                        raise RuntimeError("连接失败，请检查权限和订阅")
                return picked
            except Exception:
                self.engine.stop()
                raise
        self._submit("connect", connect)

    def switch_country(self, code):
        if self.busy or self.closing:
            return
        if not self.connected:
            self.toggle(code)
            return

        def switch():
            picked = self.engine.pick_best(budget=3, priority=[code])
            if not picked[1] or not self.engine.select_node(picked[1]):
                raise RuntimeError("该国家没有可用节点，已保留当前线路")
            return picked
        self._submit("switch", switch)

    def switch_source(self, index):
        """换一条订阅：它成为唯一启用项，已连接时用新订阅重建内核。

        与设置页是同一份真相——只改 ``settings.json``，界面上的勾选由文件变更回读；
        已连接时内核配置是从旧订阅写出来的，必须停了重写，光改勾选不生效。
        """
        if self.busy or self.closing:
            return
        sources = _stored_sources(self.settings)
        if not 0 <= index < len(sources):
            return
        name = _source_label(sources[index])
        updated = _with_source_enabled(self.settings, index)
        if updated is None:
            return
        try:
            self.core.save_settings(updated)
        except OSError as exc:
            QMessageBox.warning(None, "切换订阅失败", f"写入订阅设置失败：{exc}"[:400])
            return
        self.settings = self.core.load_settings()
        self._settings_mtime = self._settings_timestamp()
        self.changed.emit()

        def apply():
            if not self.engine.alive():
                return None
            self.engine.stop()
            if not self.connected:
                # 断开状态只需把旧内核收掉：下次连接会按新订阅重写配置。
                return None
            try:
                picked = self._prepare()
                self.engine.set_tun(True)
                if not self.engine.tun_on():
                    raise RuntimeError("虚拟网卡未开启")
            except Exception as exc:  # 附带"已切到哪条"的上下文再上抛
                raise RuntimeError(f"已切到「{name}」，但新订阅连不上：{exc}") from exc
            return picked

        self._submit("source", apply)

    def _finished(self, kind, value, error):
        if self.closing:
            return
        self.busy = False
        self.error = error or ""
        if error:
            if kind in ("connect", "reload", "source"):
                self.connected = False
        elif kind in ("connect", "switch") or (kind in ("reload", "source") and value):
            self.connected = True
            self.region, self.node, self.delay = value
        elif kind in ("disconnect", "reload", "source"):
            self.connected = False
        self.status = "已连接" if self.connected else ("连接失败" if error else "未连接")
        self.changed.emit()
        if error:
            QMessageBox.warning(None, "代理操作失败", error[:400])

    def poll(self):
        if not self.connected or self.busy or self.closing or self.poll_pending:
            return
        self.poll_pending = True
        # No Qt state is touched by this worker; the GUI receives one queued result.
        def read():
            return self.engine.state(), self.engine.traffic_total()
        future = self.pool.submit(read)

        def done(f):
            try:
                value, error = f.result(), None
            except Exception as exc:
                value, error = None, str(exc)
            self.polled.emit(value, error)

        future.add_done_callback(done)

    polled = Signal(object, object)

    def _apply_poll(self, value, error):
        self.poll_pending = False
        if self.closing or not self.connected:
            return
        if not self.engine.alive():
            self.connected = False
            self.status = "内核已停止"
            self.error = "mihomo 进程已退出"
            self.changed.emit()
            return
        if error:
            self.error = "暂时无法读取代理状态"
        else:
            state, self.session_bytes = value
            self.region, self.node, self.delay = state[:3]
            self.error = ""
        self.changed.emit()

    def monitor(self):
        if not self.connected or self.busy or self.closing:
            return

        def check():
            if self.core.probe_via_mixed() or self.core.probe_via_mixed():
                return None
            old = self.engine.state()[1]
            delays = self.engine.provider_nodes()
            delays.pop(old, None)
            picked = self.engine._best_in(delays)
            if picked[1] and self.engine.select_node(picked[1]):
                return picked
            return None

        future = self.pool.submit(check)

        def done(f):
            try:
                picked = f.result()
            except Exception:
                picked = None
            self.monitored.emit(picked)

        future.add_done_callback(done)

    def _apply_monitor(self, picked):
        if picked and self.connected and not self.closing:
            self.region, self.node, self.delay = picked
            self.changed.emit()

    def shutdown(self):
        if self.closing:
            return
        self.closing = True
        proxy_status.set_busy(False)
        proxy_status.set_node("", "", None)
        proxy_status.set_connected(False)
        self.poll_timer.stop()
        self.monitor_timer.stop()
        self.settings_timer.stop()
        self.engine.shutdown()
        self.pool.shutdown(wait=False, cancel_futures=True)
        self.checks.shutdown(wait=False, cancel_futures=True)


class ClashSettingsPanel(QWidget):
    allowance_ready = Signal(object)
    name_ready = Signal(str, str, str)

    def __init__(self, parent=None):
        super().__init__(parent)
        self.core, self.countries = _modules()
        self.settings = self.core.load_settings()
        self.checks = ThreadPoolExecutor(max_workers=1, thread_name_prefix="pet-clash-quota")
        self.destroyed.connect(lambda *_: self.checks.shutdown(wait=False, cancel_futures=True))
        layout = QVBoxLayout(self)
        self.status = QLabel()
        layout.addWidget(self.status)
        self.sources = QListWidget()
        layout.addWidget(QLabel("订阅（勾选当前使用；其他订阅会保留，右键「代理 → 切换订阅」同效）"))
        layout.addWidget(self.sources)
        selected = False
        for source in _stored_sources(self.settings):
            enabled = bool(source.get("enabled", True)) and not selected
            self._add_source(source, enabled)
            selected |= enabled
        self.sources.itemChanged.connect(self._select_source)
        quota = QPushButton("刷新订阅剩余流量")
        quota.clicked.connect(self._refresh_allowances)
        layout.addWidget(quota)
        row = QHBoxLayout()
        self.url = QLineEdit()
        self.url.setPlaceholderText("https://订阅地址")
        row.addWidget(self.url)
        add = QPushButton("添加链接")
        add.clicked.connect(self._add_url)
        row.addWidget(add)
        layout.addLayout(row)
        row = QHBoxLayout()
        for title, callback in (("导入 YAML", self._add_file),
                                ("识别名称", self._detect_selected_name),
                                ("重命名", self._rename), ("移除选中", self._remove)):
            button = QPushButton(title)
            button.clicked.connect(callback)
            row.addWidget(button)
        layout.addLayout(row)
        self.direct = QCheckBox("国内域名/IP 直连")
        self.direct.setChecked(bool(self.settings.get("direct_cn")))
        layout.addWidget(self.direct)
        layout.addWidget(QLabel("国家优先级（选中后上移/下移）"))
        self.priority = QListWidget()
        self.priority.setMaximumHeight(135)
        for code in self.countries.normalize_priority(self.settings.get("country_priority")):
            self._add_priority_item(code)
        layout.addWidget(self.priority)
        row = QHBoxLayout()
        for title, callback in (("添加国家", self._add_country), ("上移", lambda: self._move(-1)),
                                ("下移", lambda: self._move(1)), ("移除", self._remove_country)):
            button = QPushButton(title)
            button.clicked.connect(callback)
            row.addWidget(button)
        layout.addLayout(row)
        layout.addWidget(QLabel("修改后使用桌宠设置窗口左侧的「保存」按钮。"))
        self.allowance_ready.connect(self._show_allowances)
        self.name_ready.connect(self._apply_detected_name)
        self._refresh()
        # 订阅也可能在别处被改（右键「代理 → 切换订阅」、或另一个设置进程）：
        # 盯 settings.json 的 mtime，把蓝色对勾跟到盘上的启用项。
        self._settings_mtime = self._settings_timestamp()
        self._watch = QTimer(self)
        self._watch.setInterval(2000)
        self._watch.timeout.connect(self._sync_external_selection)
        self._watch.start()
        for index in range(self.sources.count()):
            source = self.sources.item(index).data(Qt.ItemDataRole.UserRole)
            if source.get("type") == "http" and source.get("label") in (
                "", source.get("url"), _subscription_host(source.get("url", ""))
            ):
                self._queue_name_detection(source["url"], source.get("label", ""))

    def _add_source(self, source, enabled):
        from PySide6.QtWidgets import QListWidgetItem
        label = source.get("label") or source.get("url") or source.get("path") or "订阅"
        item = QListWidgetItem(str(label))
        item.setData(Qt.ItemDataRole.UserRole, source)
        item.setFlags(item.flags() | Qt.ItemFlag.ItemIsUserCheckable)
        item.setCheckState(Qt.CheckState.Checked if enabled else Qt.CheckState.Unchecked)
        self.sources.addItem(item)

    def _settings_timestamp(self):
        try:
            return Path(self.core.SETTINGS_PATH).stat().st_mtime_ns
        except OSError:
            return None

    def _sync_external_selection(self):
        """外部改了订阅选择：只搬勾选态，不重建列表（别把用户未保存的编辑冲掉）。

        盘上没有启用项时按兵不动——那种状态多来自「刚加了链接还没保存」，
        这时动手只会把用户正勾着的新条目清掉。
        """
        stamp = self._settings_timestamp()
        if stamp == self._settings_mtime:
            return
        self._settings_mtime = stamp
        settings = self.core.load_settings()
        active = {_source_key(source) for source in _stored_sources(settings)
                  if source.get("enabled", True)}
        if not active:
            return
        self.settings = settings
        with QSignalBlocker(self.sources):
            for index in range(self.sources.count()):
                item = self.sources.item(index)
                source = item.data(Qt.ItemDataRole.UserRole)
                checked = _source_key(source) in active
                item.setCheckState(Qt.CheckState.Checked if checked
                                   else Qt.CheckState.Unchecked)
                item.setData(Qt.ItemDataRole.UserRole, dict(source, enabled=checked))

    def _select_source(self, selected):
        if selected.checkState() != Qt.CheckState.Checked:
            return
        with QSignalBlocker(self.sources):
            for index in range(self.sources.count()):
                item = self.sources.item(index)
                if item is not selected:
                    item.setCheckState(Qt.CheckState.Unchecked)

    def _add_url(self):
        url = self.url.text().strip()
        if not url.startswith(("http://", "https://")):
            QMessageBox.warning(self, "订阅地址", "请输入 http:// 或 https:// 地址")
            return
        fallback = _subscription_host(url)
        self._add_source({"type": "http", "url": url, "label": fallback}, True)
        self._select_source(self.sources.item(self.sources.count() - 1))
        self.url.clear()
        self._queue_name_detection(url, fallback)

    def _queue_name_detection(self, url, expected_label):
        future = self.checks.submit(_detect_subscription_name, url)

        def done(f):
            try:
                name = f.result()
            except Exception:
                name = ""
            if shiboken6.isValid(self):
                self.name_ready.emit(url, expected_label, name)

        future.add_done_callback(done)

    def _detect_selected_name(self):
        for item in self.sources.selectedItems():
            source = item.data(Qt.ItemDataRole.UserRole)
            if source.get("type") == "http":
                self._queue_name_detection(source["url"], source.get("label", ""))

    def _apply_detected_name(self, url, fallback, name):
        name = name or _subscription_host(url)
        for index in range(self.sources.count()):
            item = self.sources.item(index)
            source = item.data(Qt.ItemDataRole.UserRole)
            if source.get("url") == url and source.get("label") == fallback:
                source = dict(source, label=name)
                item.setData(Qt.ItemDataRole.UserRole, source)
                item.setText(name)

    def _rename(self):
        from PySide6.QtWidgets import QInputDialog
        item = self.sources.currentItem()
        if item is None:
            return
        source = item.data(Qt.ItemDataRole.UserRole)
        name, ok = QInputDialog.getText(self, "订阅名称", "名称", text=source.get("label", ""))
        if ok and name.strip():
            source = dict(source, label=name.strip()[:80])
            item.setData(Qt.ItemDataRole.UserRole, source)
            item.setText(source["label"])

    def _add_file(self):
        path, _ = QFileDialog.getOpenFileName(self, "选择 Clash YAML", "", "YAML (*.yaml *.yml)")
        if path:
            self._add_source({"type": "file", "path": path, "label": Path(path).stem}, True)
            self._select_source(self.sources.item(self.sources.count() - 1))

    def _remove(self):
        for item in self.sources.selectedItems():
            self.sources.takeItem(self.sources.row(item))

    def _refresh_allowances(self):
        sources = [self.sources.item(i).data(Qt.ItemDataRole.UserRole)
                   for i in range(self.sources.count())]

        def read():
            from usage import Allowances
            allowances = Allowances()
            return [(source, allowances.read(self.core.subscription_url(source)))
                    for source in sources if source.get("type") == "http"]

        future = self.checks.submit(read)

        def done(f):
            try:
                result = f.result()
            except Exception:
                result = []
            if shiboken6.isValid(self):
                self.allowance_ready.emit(result)

        future.add_done_callback(done)

    def _show_allowances(self, values):
        for i in range(self.sources.count()):
            item = self.sources.item(i)
            source = item.data(Qt.ItemDataRole.UserRole)
            label = source.get("label") or source.get("url") or source.get("path") or "订阅"
            remaining = next((amount for s, amount in values if s == source), None)
            item.setText(f"{label} · 剩余 {remaining}" if remaining else str(label))

    def _add_country(self):
        from PySide6.QtWidgets import QInputDialog
        options = [f"{name} ({code})" for code, name, _ in self.countries.CATALOG]
        choice, ok = QInputDialog.getItem(self, "添加国家", "国家", options, 0, False)
        if ok:
            code = choice.rsplit("(", 1)[-1].rstrip(")")
            if code not in [self.priority.item(i).data(Qt.ItemDataRole.UserRole)
                            for i in range(self.priority.count())]:
                self._add_priority_item(code)

    def _add_priority_item(self, code):
        from PySide6.QtWidgets import QListWidgetItem
        name = self.countries.country_name(code)
        label = f"{name}({code})" if code in self.countries.BY_CODE else name
        item = QListWidgetItem(label)
        item.setData(Qt.ItemDataRole.UserRole, code)
        self.priority.addItem(item)

    def _move(self, offset):
        row = self.priority.currentRow()
        target = row + offset
        if row >= 0 and 0 <= target < self.priority.count():
            self.priority.insertItem(target, self.priority.takeItem(row))
            self.priority.setCurrentRow(target)

    def _remove_country(self):
        row = self.priority.currentRow()
        if row >= 0:
            self.priority.takeItem(row)

    def save(self):
        sources = []
        for index in range(self.sources.count()):
            item = self.sources.item(index)
            source = dict(item.data(Qt.ItemDataRole.UserRole))
            source["enabled"] = item.checkState() == Qt.CheckState.Checked
            sources.append(source)
        priority = [self.priority.item(i).data(Qt.ItemDataRole.UserRole)
                    for i in range(self.priority.count())]
        for source in sources:
            if source.get("type") == "file" and not Path(self.core.source_path(source["path"])).is_file():
                raise ValueError(f"订阅文件不存在：{source['path']}")
        current = self.core.load_settings()
        if (sources == _stored_sources(current)
                and self.direct.isChecked() == bool(current.get("direct_cn"))
                and priority == self.countries.normalize_priority(current.get("country_priority"))):
            return
        active = [source for source in sources if source["enabled"]]
        current.update(sources=sources, source=active[0] if active else None,
                       direct_cn=self.direct.isChecked(), country_priority=priority)
        self.core.save_settings(current)
        self.settings = current
        self._settings_mtime = self._settings_timestamp()

    def _refresh(self):
        self.status.setText("订阅与路由设置 · 连接状态请查看桌宠右键「代理」菜单")


def build_proxy_settings_content(parent=None):
    if sys.platform != "win32":
        return None
    try:
        return ClashSettingsPanel(parent)
    except Exception as exc:
        panel = QWidget(parent)
        layout = QVBoxLayout(panel)
        layout.addWidget(QLabel(f"代理引擎暂不可用：{exc}"))
        return panel


_service = None


def service():
    global _service
    if _service is None or _service.closing:
        _service = ClashService()
    return _service


def add_proxy_menu(menu):
    """Build a fresh menu snapshot; callbacks resolve the process singleton."""
    proxy = menu.addMenu("代理")
    try:
        current = service()
    except Exception as exc:
        action = proxy.addAction(f"代理引擎不可用：{exc}")
        action.setEnabled(False)
        return proxy
    title = current.status
    if current.connected:
        delay = f"{current.delay} ms" if isinstance(current.delay, (int, float)) and current.delay > 0 else "延迟待测"
        title += f" · {current.region} · {current.node} · {delay}"
    status = proxy.addAction(title)
    status.setEnabled(False)
    if current.connected:
        usage = proxy.addAction(f"本次流量：{_format_bytes(current.session_bytes)}")
        usage.setEnabled(False)
    toggle = proxy.addAction("断开代理" if current.connected else "连接代理")
    toggle.setEnabled(not current.busy)
    toggle.triggered.connect(lambda: current.toggle())
    if current.connected:
        countries = proxy.addMenu("切换国家")
        for code in current.countries.normalize_priority(current.settings.get("country_priority")):
            label = current.countries.country_name(code)
            action = countries.addAction(label)
            action.setEnabled(not current.busy)
            action.triggered.connect(lambda _checked=False, c=code: current.switch_country(c))
    _add_source_menu(proxy, current)
    return proxy


def _add_source_menu(proxy, current):
    """「切换订阅」：勾选态的蓝色对勾与设置页那份列表同源（settings.json）。"""
    sources = _stored_sources(getattr(current, "settings", None) or {})
    if not sources:
        return None
    menu = proxy.addMenu("切换订阅")
    for index, source in enumerate(sources):
        action = menu.addAction(_source_label(source))
        action.setCheckable(True)
        action.setChecked(bool(source.get("enabled", True)))
        action.setEnabled(not current.busy)
        # 触发即收菜单：这是一次提交，不像音乐开关那样连点调整。
        action.setProperty("closeOnTrigger", True)
        action.triggered.connect(lambda _checked=False, i=index: current.switch_source(i))
    return menu
