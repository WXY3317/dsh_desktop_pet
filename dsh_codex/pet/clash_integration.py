"""Use the bundled mihomo engine from the desktop pet UI (Clash Verge Rev style).

The engine lives in ``clash_engine/`` inside this project and owns its own
core/data/settings.  Connections use Windows WinINET System Proxy by default
(no administrator privileges required), preserve the subscription's native
proxy-groups and rules, and support optional TUN mode.
"""
from __future__ import annotations

import json
import re
import sys
import time
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from email.message import Message
from pathlib import Path
from urllib.parse import unquote, urlsplit

import shiboken6
from PySide6.QtCore import QObject, QSignalBlocker, Signal, Qt, QTimer
from PySide6.QtWidgets import (
    QApplication, QCheckBox, QFileDialog, QHBoxLayout, QLabel,
    QLineEdit, QListWidget, QMessageBox, QPushButton, QVBoxLayout, QWidget,
)

from . import http_util


def _modules():
    """加载项目内置的代理引擎（Clash Verge Rev 连接方式）。"""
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


def _allowances_path(core):
    return Path(core.SETTINGS_PATH).with_name("allowances.json")


def _load_allowances(core):
    """上次刷到的订阅余量：{订阅URL: {"remaining": "24.19 GB", "updated": 时间戳}}。"""
    try:
        data = json.loads(_allowances_path(core).read_text(encoding="utf-8"))
    except Exception:
        return {}
    return data if isinstance(data, dict) else {}


def _persist_allowances(core, entries):
    """把成功读到的余量并进 allowances.json（原子写；失败静默——余量只是展示）。"""
    path = _allowances_path(core)
    try:
        store = _load_allowances(core)
        now = int(time.time())
        for url, remaining in entries.items():
            store[url] = {"remaining": str(remaining), "updated": now}
        tmp = path.with_suffix(".json.tmp")
        tmp.write_text(json.dumps(store, ensure_ascii=False, indent=2),
                       encoding="utf-8")
        tmp.replace(path)
    except Exception:
        pass


def _good_allowances(pairs, core):
    """[(source, text)] -> {url: text}，只保留成功读到余量的条目。"""
    good = {}
    for source, text in pairs:
        if text and text not in ("更新失败", "未提供"):
            url = core.subscription_url(source)
            if url:
                good[url] = text
    return good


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
    """岛卡片 / 右键菜单读的代理状态快照：连接态 + 忙标志 + 当前线路（地区 / 节点 / 延迟）。"""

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
    polled = Signal(object, object)
    allowance_ready = Signal(object)

    def __init__(self):
        super().__init__()
        self.core, self.countries = _modules()
        from usage import SessionUsage
        self.settings = self.core.load_settings()
        self._settings_mtime = self._settings_timestamp()
        self.engine = self.core.ClashCore()
        self._usage = SessionUsage()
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
        self.proxy_mode = self.settings.get("proxy_mode", "rule")
        self.primary_group = ""
        self.current_selection = ""
        self.cached_nodes: list[dict] = []
        self.session_bytes = 0
        self.error = ""
        self._silent_connect = False
        self.changed.connect(self._publish_proxy_status)
        self.completed.connect(self._finished)
        self.polled.connect(self._apply_poll)
        self.poll_timer = QTimer(self)
        self.poll_timer.setTimerType(Qt.TimerType.CoarseTimer)
        self.poll_timer.setInterval(20000)
        self.poll_timer.timeout.connect(self.poll)
        self.poll_timer.start()
        self.settings_timer = QTimer(self)
        self.settings_timer.setTimerType(Qt.TimerType.CoarseTimer)
        self.settings_timer.setInterval(5000)
        self.settings_timer.timeout.connect(self._sync_external_settings)
        self.settings_timer.start()
        self.allowance_timer = QTimer(self)
        self.allowance_timer.setInterval(3 * 60 * 60 * 1000)
        self.allowance_timer.timeout.connect(self._refresh_allowances)
        self.allowance_timer.start()
        QTimer.singleShot(2000, self._refresh_allowances)
        app = QApplication.instance()
        if app is not None:
            app.aboutToQuit.connect(self.shutdown)

    def _publish_proxy_status(self):
        proxy_status.set_busy(self.busy)
        proxy_status.set_node(self.region, self.node, self.delay)
        proxy_status.set_connected(self.connected)

    def _settings_timestamp(self):
        try:
            return Path(self.core.SETTINGS_PATH).stat().st_mtime_ns
        except OSError:
            return None

    def _snapshot_runtime(self):
        """Read current active node, group node list, mode, and traffic from mihomo."""
        proxies = self.engine.get_proxies()
        mode = self.engine.get_mode()
        group = self.engine.primary_group(proxies, mode=mode)
        region, node, delay = self.engine.resolve_active_node(proxies, group=group)
        if delay is None and node and node not in self.core.BUILTINS:
            delay = self.engine.test_node_delay(node)
        _, current_sel, nodes = self.engine.list_nodes(group=group)
        up, down = self.engine.get_connections_traffic()
        total = self._usage.sample(up, down, self.engine.generation)
        return {
            "region": region,
            "node": node,
            "delay": delay,
            "mode": mode,
            "group": group,
            "selection": current_sel,
            "nodes": nodes,
            "session_bytes": total,
        }

    def _apply_snapshot(self, snap: dict):
        if not isinstance(snap, dict):
            return
        self.region = snap.get("region", "")
        self.node = snap.get("node", "")
        self.delay = snap.get("delay")
        self.proxy_mode = snap.get("mode", self.proxy_mode)
        self.primary_group = snap.get("group", "")
        self.current_selection = snap.get("selection", "")
        self.cached_nodes = list(snap.get("nodes") or [])
        if "session_bytes" in snap:
            self.session_bytes = snap["session_bytes"]

    def _sync_external_settings(self):
        timestamp = self._settings_timestamp()
        if timestamp == self._settings_mtime or self.busy or self.closing:
            return
        self._settings_mtime = timestamp
        updated = self.core.load_settings()
        if updated == self.settings:
            return
        self.settings = updated
        self.proxy_mode = updated.get("proxy_mode", "rule")
        self.changed.emit()
        if self.engine.is_running():
            was_connected = self.connected

            def reload():
                if was_connected and _active_sources(self.core, self.settings):
                    self.engine.start(self.settings)
                    self.engine.connect(self.settings)
                    self._select_preferred_country_node()
                    return self._snapshot_runtime()
                self.engine.stop()
                return None

            self._submit("reload", reload)

    def _submit(self, kind, operation):
        if self.busy or self.closing:
            return
        self.busy = True
        self.status = {
            "connect": "连接中",
            "disconnect": "断开中",
            "switch": "切换中",
            "mode": "切换模式中",
            "reload": "应用设置中",
            "source": "切换订阅中",
            "refresh": "刷新订阅中",
            "delay": "测速中",
            "tun": "切换 TUN 中",
        }.get(kind, "处理中")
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

    def auto_connect(self):
        """Connect automatically on pet startup if an active subscription exists."""
        if self.connected or self.busy or self.closing:
            return False
        if not _active_sources(self.core, self.settings):
            return False
        self._silent_connect = True
        self.toggle()
        return True

    def toggle(self, country=None):
        """Connect or disconnect via Clash Verge Rev Windows System Proxy (no admin required)."""
        if self.busy or self.closing:
            return
        if self.connected:
            def disconnect():
                self.engine.disconnect()
                return None
            self._submit("disconnect", disconnect)
            return
        if not _active_sources(self.core, self.settings):
            self._silent_connect = False
            QMessageBox.information(None, "请先启用订阅", "请在桌宠设置 → 代理中勾选要使用的订阅并保存。")
            return

        def connect():
            try:
                self.engine.connect(self.settings)
                if country:
                    self._select_country_node(country)
                else:
                    self._select_preferred_country_node()
                snap = self._snapshot_runtime()
                return snap
            except Exception:
                try:
                    self.engine.disconnect()
                except Exception:
                    pass
                raise

        self._submit("connect", connect)

    def _select_preferred_country_node(self):
        """Pick the fastest reachable node following the configured country priority."""
        codes = self.countries.normalize_priority(self.settings.get("country_priority"))
        for code in codes:
            try:
                self._select_country_node(code)
                return
            except RuntimeError:
                continue

    def _select_country_node(self, code: str):
        pattern = self.countries.country_pattern(code)
        label = self.countries.country_name(code)
        group, _, nodes = self.engine.list_nodes()
        if not group:
            raise RuntimeError("当前订阅没有可切换的策略组")
        all_matches = [n for n in nodes if re.search(pattern, n["name"])]
        leaf_matches = [
            n for n in all_matches
            if n.get("type") not in self.core.GROUP_TYPES
            and n["name"] not in self.core.BUILTINS
        ]
        matches = leaf_matches or all_matches
        if not matches:
            raise RuntimeError(f"当前订阅中没有「{label}」可用节点，已保留当前线路")

        # Two-pass concurrent latency probe: pass 1 filters & warms TLS/VLESS,
        # pass 2 confirms the top candidates to eliminate cold-start jitter.
        if len(matches) == 1:
            target = matches[0]["name"]
            self.engine.test_node_delay(target, timeout=3000)
        else:
            def _probe(entry):
                live = self.engine.test_node_delay(entry["name"], timeout=3000)
                return (entry["name"], live, entry.get("delay"))

            with ThreadPoolExecutor(max_workers=min(8, len(matches))) as pool:
                probed = list(pool.map(_probe, matches))

            live_ok = [(name, d) for name, d, _ in probed if isinstance(d, (int, float)) and d > 0]
            if live_ok:
                live_ok.sort(key=lambda item: item[1])
                top = [name for name, _ in live_ok[:3]]
                if len(top) > 1:
                    with ThreadPoolExecutor(max_workers=len(top)) as pool:
                        confirmed = list(
                            pool.map(
                                lambda n: (n, self.engine.test_node_delay(n, timeout=3000)),
                                top,
                            )
                        )
                    confirmed_ok = [
                        (n, d) for n, d in confirmed if isinstance(d, (int, float)) and d > 0
                    ]
                    if confirmed_ok:
                        confirmed_ok.sort(key=lambda item: item[1])
                        target = confirmed_ok[0][0]
                    else:
                        target = live_ok[0][0]
                else:
                    target = live_ok[0][0]
            else:
                cached_ok = [
                    (name, d) for name, _, d in probed if isinstance(d, (int, float)) and d > 0
                ]
                if cached_ok:
                    cached_ok.sort(key=lambda item: item[1])
                    target = cached_ok[0][0]
                else:
                    raise RuntimeError(f"「{label}」节点均测速超时，已保留当前线路")

        self.engine.select_node(group, target)
        self._remember_node(group, target)

    def _remember_node(self, group: str, node_name: str):
        try:
            updated = dict(self.settings)
            selected = dict(updated.get("selected_nodes") or {})
            selected[group] = node_name
            updated["selected_nodes"] = selected
            self.core.save_settings(updated)
            self.settings = self.core.load_settings()
            self._settings_mtime = self._settings_timestamp()
        except OSError:
            pass

    def switch_node(self, group: str, node_name: str):
        if self.busy or self.closing or not self.connected:
            return

        def switch():
            self.engine.select_node(group, node_name)
            self._remember_node(group, node_name)
            return self._snapshot_runtime()

        self._submit("switch", switch)

    def switch_country(self, code):
        if self.busy or self.closing:
            return
        if not self.connected:
            self.toggle(code)
            return

        def switch():
            self._select_country_node(code)
            return self._snapshot_runtime()

        self._submit("switch", switch)

    def switch_mode(self, mode: str):
        if self.busy or self.closing:
            return
        mode = str(mode or "rule").strip().lower()
        if mode not in self.core.VALID_MODES:
            return
        try:
            updated = dict(self.settings, proxy_mode=mode)
            self.core.save_settings(updated)
            self.settings = self.core.load_settings()
            self._settings_mtime = self._settings_timestamp()
        except OSError:
            pass
        self.proxy_mode = mode
        if not self.connected:
            self.changed.emit()
            return

        def apply_mode():
            self.engine.set_mode(mode)
            return self._snapshot_runtime()

        self._submit("mode", apply_mode)

    def test_delays(self):
        if self.busy or self.closing or not self.connected:
            return

        def run_test():
            self.engine.test_group_delay()
            return self._snapshot_runtime()

        self._submit("delay", run_test)

    def refresh_subscription(self):
        if self.busy or self.closing:
            return
        if not _active_sources(self.core, self.settings):
            return

        def refresh():
            self.engine.start(self.settings, force_refresh=True)
            if self.connected:
                self.engine.connect(self.settings)
                return self._snapshot_runtime()
            return None

        self._submit("refresh", refresh)

    def toggle_tun(self, enabled: bool):
        if self.busy or self.closing:
            return
        enabled = bool(enabled)
        if enabled and not self.core.is_admin():
            QMessageBox.warning(
                None,
                "TUN 模式需要管理员权限",
                "当前的系统代理模式无需管理员权限即可正常使用。\n"
                "如需开启 TUN 虚拟网卡接管非代理应用，请以管理员身份运行桌宠。",
            )
            return
        try:
            updated = dict(self.settings, tun_mode=enabled)
            self.core.save_settings(updated)
            self.settings = self.core.load_settings()
            self._settings_mtime = self._settings_timestamp()
        except OSError:
            pass
        if not self.connected:
            self.changed.emit()
            return

        def apply_tun():
            self.engine.set_tun(enabled)
            return self._snapshot_runtime()

        self._submit("tun", apply_tun)

    def switch_source(self, index):
        """换一条订阅：它成为唯一启用项，已连接时用新订阅热重载内核。"""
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
            if not self.connected:
                if self.engine.is_running():
                    self.engine.stop()
                return None
            try:
                self.engine.start(self.settings)
                self.engine.connect(self.settings)
                self._select_preferred_country_node()
                return self._snapshot_runtime()
            except Exception as exc:
                raise RuntimeError(f"已切到「{name}」，但新订阅连不上：{exc}") from exc

        self._submit("source", apply)

    def _finished(self, kind, value, error):
        if self.closing:
            return
        silent = self._silent_connect
        self._silent_connect = False
        self.busy = False
        self.error = error or ""
        if error:
            if kind in ("connect", "reload", "source"):
                self.connected = False
        elif kind in ("connect", "switch", "mode", "delay", "tun") or (
            kind in ("reload", "source", "refresh") and value
        ):
            self.connected = True
            self._apply_snapshot(value)
        elif kind in ("disconnect", "reload", "source"):
            self.connected = False
        self.status = "已连接" if self.connected else ("连接失败" if error else "未连接")
        http_util.reset_transport()
        self.changed.emit()
        if error and not silent:
            QMessageBox.warning(None, "代理操作失败", error[:400])

    def poll(self):
        if not self.connected or self.busy or self.closing or self.poll_pending:
            return
        self.poll_pending = True

        def read():
            return self._snapshot_runtime()

        future = self.pool.submit(read)

        def done(f):
            try:
                value, error = f.result(), None
            except Exception as exc:
                value, error = None, str(exc)
            self.polled.emit(value, error)

        future.add_done_callback(done)

    def _apply_poll(self, value, error):
        self.poll_pending = False
        if self.closing or not self.connected:
            return
        if not self.engine.is_running():
            self.connected = False
            self.status = "内核已停止"
            self.error = "mihomo 进程已退出"
            try:
                self.engine.disconnect()
            except Exception:
                pass
            http_util.reset_transport()
            self.changed.emit()
            return
        if error:
            self.error = "暂时无法读取代理状态"
        else:
            self._apply_snapshot(value)
            self.error = ""
        self.changed.emit()

    def _refresh_allowances(self):
        if self.closing:
            return
        sources = [s for s in _stored_sources(self.settings)
                   if s.get("type") == "http"]
        if not sources:
            return

        def read():
            from usage import Allowances
            allowances = Allowances()
            return [(source, allowances.read(self.core.subscription_url(source)))
                    for source in sources]

        future = self.checks.submit(read)

        def done(f):
            try:
                result = f.result()
            except Exception:
                return
            good = _good_allowances(result, self.core)
            if good:
                _persist_allowances(self.core, good)

        future.add_done_callback(done)

    def shutdown(self):
        if self.closing:
            return
        self.closing = True
        proxy_status.set_busy(False)
        proxy_status.set_node("", "", None)
        proxy_status.set_connected(False)
        self.poll_timer.stop()
        self.settings_timer.stop()
        self.allowance_timer.stop()
        try:
            self.engine.stop()
        finally:
            http_util.reset_transport()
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

        self.direct = QCheckBox("国内域名/IP 直连（无自带规则的订阅生效）")
        self.direct.setChecked(bool(self.settings.get("direct_cn", True)))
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
        self._apply_stored_allowances()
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
                try:
                    good = _good_allowances(result, self.core)
                except Exception:
                    good = {}
                if good:
                    _persist_allowances(self.core, good)
                self.allowance_ready.emit(result)

        future.add_done_callback(done)

    def _show_allowances(self, values):
        for i in range(self.sources.count()):
            item = self.sources.item(i)
            source = item.data(Qt.ItemDataRole.UserRole)
            label = source.get("label") or source.get("url") or source.get("path") or "订阅"
            remaining = next((amount for s, amount in values if s == source), None)
            item.setText(f"{label} · 剩余 {remaining}" if remaining else str(label))

    def _apply_stored_allowances(self):
        store = _load_allowances(self.core)
        if not store:
            return
        for i in range(self.sources.count()):
            item = self.sources.item(i)
            source = item.data(Qt.ItemDataRole.UserRole)
            info = store.get(str(source.get("url") or ""))
            remaining = str((info or {}).get("remaining") or "")
            if remaining:
                label = source.get("label") or source.get("url") or source.get("path") or "订阅"
                item.setText(f"{label} · 剩余 {remaining}")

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
        current.update(
            sources=sources,
            source=active[0] if active else None,
            direct_cn=self.direct.isChecked(),
            country_priority=priority,
            proxy_mode="rule",
            tun_mode=True,
        )
        self.core.save_settings(current)
        self.settings = current
        self._settings_mtime = self._settings_timestamp()

    def _refresh(self):
        self.status.setText("Clash Verge 规则模式（系统代理 + 默认启用 TUN） · 连接与切换国家请查看右键「代理」菜单")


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


def auto_connect_on_startup() -> bool:
    """Best-effort proxy auto-connect triggered after the desktop pet finishes starting."""
    if sys.platform != "win32":
        return False
    try:
        return bool(service().auto_connect())
    except Exception:
        return False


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
        parts = [current.status]
        if current.region:
            parts.append(current.region)
        if current.node:
            parts.append(current.node)
        parts.append(delay)
        title = " · ".join(parts)
    status = proxy.addAction(title)
    status.setEnabled(False)
    if current.connected:
        usage = proxy.addAction(f"本次流量：{_format_bytes(current.session_bytes)}")
        usage.setEnabled(False)
    toggle = proxy.addAction("断开代理" if current.connected else "连接代理")
    toggle.setEnabled(not current.busy)
    toggle.triggered.connect(lambda: current.toggle())

    if hasattr(current, "switch_country"):
        country_codes = current.countries.normalize_priority(
            (getattr(current, "settings", None) or {}).get("country_priority")
        )
        if country_codes:
            countries = proxy.addMenu("切换国家")
            for code in country_codes:
                label = current.countries.country_name(code)
                action = countries.addAction(label)
                action.setCheckable(True)
                action.setChecked(bool(current.connected and current.region == label))
                action.setEnabled(not current.busy)
                action.setProperty("closeOnTrigger", True)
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
        action.setProperty("closeOnTrigger", True)
        action.triggered.connect(lambda _checked=False, i=index: current.switch_source(i))
    return menu
