# -*- coding: utf-8 -*-
"""岛仔（Daozai）原生风格展开面板（PySide6），内嵌在主项目 ``DynamicIsland`` 内。

交互与视觉严格对齐 ``xiaotang-daozai`` 原版：
- **无顶部文字标签栏**：通过 **鼠标滚轮**、两侧 **`<` / `>` 圆形箭头** 或底部 **小圆点指示器** 切换页面；
- **顶栏**：左侧双色页标题（如 `当地天气`）+ 居中日期实时时钟（`11月26日 周四 21:42:02`）+ 右侧快捷操作（`刷新` / `⚙`）；
- **紧凑横向比例（456×218）**：紧贴刘海底部，无多余黑底留白；
- 主项目代理概览与岛仔功能页共用一个窗口；专注、饮水、待办已拆为独立页，
  旧合并日常页继续兼容已有配置。
"""
from __future__ import annotations

import datetime as _dt
import calendar as _calendar
import json
import subprocess
import sys
import threading
import time
from pathlib import Path

from PySide6.QtCore import QPointF, QRectF, Qt, QTimer, Signal
from PySide6.QtGui import QColor, QFont, QPainter, QPainterPath, QPen, QPixmap, QPolygonF
from PySide6.QtWidgets import (
    QApplication,
    QCheckBox,
    QFrame,
    QGridLayout,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QProgressBar,
    QPushButton,
    QScrollArea,
    QStackedWidget,
    QVBoxLayout,
    QWidget,
)

from .daozai_services import (
    ClipboardShelfStore,
    DailyStore,
    MediaControlService,
    MediaSnapshot,
    QuotaAggregator,
    QuotaItem,
    WeatherService,
    WeatherSnapshot,
    _default_data_dir,
)

# (tab_id, 前缀白字, 高亮主词)
TAB_SPECS: tuple[tuple[str, str, str], ...] = (
    ("overview", "代理", "概览"),
    ("music", "正在", "音乐"),
    ("focus", "番茄", "专注"),
    ("water", "饮水", "打卡"),
    ("todo", "待办", "清单"),
    ("weather", "当地", "天气"),
    ("daily", "专注", "日常"),
    ("shelf", "置物", "剪贴"),
    ("quota", "AI ", "额度"),
    ("calendar", "本月", "日程"),
    ("performance", "系统", "性能"),
    ("wireless", "无线", "设备"),
)

HEADER_HEIGHT = 22
DOTS_HEIGHT = 12
FEATURE_PAGE_WIDTH = 446
FEATURE_PAGE_HEIGHT = 152

_WEEKDAY_ZH = ("周一", "周二", "周三", "周四", "周五", "周六", "周日")


class _VectorMediaBtn(QPushButton):
    """岛仔风格纯白矢量播放控制图标（避免 Windows 把 Unicode 符号渲染成蓝色 emoji 方块）。"""

    def __init__(self, kind: str, parent: QWidget | None = None) -> None:
        super().__init__("", parent)
        self._kind = kind  # prev / play / pause / next / volume
        self._fg = QColor(255, 255, 255)
        self._hovered = False
        self.setFixedSize(28, 24)
        self.setCursor(Qt.CursorShape.PointingHandCursor)
        self.setStyleSheet("background: transparent; border: none;")

    def set_kind(self, kind: str) -> None:
        if self._kind != kind:
            self._kind = kind
            self.update()

    def set_fg(self, color: QColor) -> None:
        self._fg = QColor(color)
        self.update()

    def enterEvent(self, event) -> None:  # noqa: N802
        self._hovered = True
        self.update()
        super().enterEvent(event)

    def leaveEvent(self, event) -> None:  # noqa: N802
        self._hovered = False
        self.update()
        super().leaveEvent(event)

    def paintEvent(self, _event) -> None:  # noqa: N802
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
        if self._hovered:
            bg = QColor(self._fg)
            bg.setAlpha(32)
            p.setPen(Qt.PenStyle.NoPen)
            p.setBrush(bg)
            p.drawRoundedRect(self.rect(), 6, 6)
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(self._fg)
        cx, cy = self.width() / 2.0, self.height() / 2.0
        if self._kind == "pause":
            p.drawRoundedRect(QRectF(cx - 5.2, cy - 6.0, 3.6, 12.0), 1.0, 1.0)
            p.drawRoundedRect(QRectF(cx + 1.6, cy - 6.0, 3.6, 12.0), 1.0, 1.0)
        elif self._kind == "play":
            tri = QPolygonF([
                QPointF(cx - 4.0, cy - 6.2),
                QPointF(cx + 6.0, cy),
                QPointF(cx - 4.0, cy + 6.2),
            ])
            p.drawPolygon(tri)
        elif self._kind == "prev":
            for dx in (-6.5, 0.2):
                tri = QPolygonF([
                    QPointF(cx + dx, cy),
                    QPointF(cx + dx + 6.0, cy - 4.8),
                    QPointF(cx + dx + 6.0, cy + 4.8),
                ])
                p.drawPolygon(tri)
        elif self._kind == "next":
            for dx in (-6.2, 0.5):
                tri = QPolygonF([
                    QPointF(cx + dx, cy - 4.8),
                    QPointF(cx + dx + 6.0, cy),
                    QPointF(cx + dx, cy + 4.8),
                ])
                p.drawPolygon(tri)
        elif self._kind == "volume":
            body = QPolygonF([
                QPointF(cx - 6.5, cy - 2.6),
                QPointF(cx - 3.2, cy - 2.6),
                QPointF(cx + 0.8, cy - 5.8),
                QPointF(cx + 0.8, cy + 5.8),
                QPointF(cx - 3.2, cy + 2.6),
                QPointF(cx - 6.5, cy + 2.6),
            ])
            p.drawPolygon(body)
            pen = QPen(self._fg, 1.4, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap)
            p.setPen(pen)
            p.setBrush(Qt.BrushStyle.NoBrush)
            p.drawArc(QRectF(cx - 0.8, cy - 3.5, 5.0, 7.0), -45 * 16, 90 * 16)
            p.drawArc(QRectF(cx + 0.2, cy - 5.5, 7.2, 11.0), -45 * 16, 90 * 16)
        p.end()


class DaozaiHubWidget(QWidget):
    """岛仔原生风格多页容器：顶栏 + 左右翻页箭头 + QStackedWidget + 底部圆点指示器。"""

    tab_changed = Signal(str)
    capsule_hint_changed = Signal()
    settings_requested = Signal()
    _media_loaded = Signal(object)
    _weather_loaded = Signal(object)
    _quota_loaded = Signal(object)
    _wireless_loaded = Signal(object)

    def __init__(self, config, overview_page: QWidget, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)
        self.setStyleSheet("background: transparent;")
        self.setAcceptDrops(True)

        self._config = config
        data_dir = _default_data_dir(config)
        self.media_service = MediaControlService()
        self.weather_service = WeatherService(data_dir)
        self.daily_store = DailyStore(data_dir)
        self.shelf_store = ClipboardShelfStore(data_dir)
        self.quota_aggregator = QuotaAggregator(config)

        self._media_snap = MediaSnapshot()
        self._weather_snap = self.weather_service.cached_snapshot() or WeatherSnapshot()
        self._quota_items: list[QuotaItem] = []
        self._current_tab = "overview"
        self._default_tab = "overview"
        self._enabled_tabs: list[str] = [spec[0] for spec in TAB_SPECS]
        self._clock_24h = True
        self._clipboard_enabled = True
        self._shelf_mode = "clipboard"
        self._ignore_next_clipboard = False
        self._weather_fetching = False
        self._media_polling = False
        self._quota_fetching = False
        self._last_wheel_at = 0.0
        self._net_sample: tuple[float, int, int] | None = None
        self._host_island = None
        self._calendar_month = _dt.date.today().replace(day=1)

        self._primary_color = QColor(255, 255, 255)
        self._secondary_color = QColor(178, 178, 186)
        self._accent_color = QColor(62, 172, 248)
        self._is_light = False

        root = QVBoxLayout(self)
        root.setContentsMargins(0, 0, 0, 0)
        root.setSpacing(6)

        # ---- 1. 岛仔风格顶栏：左双色标题 · 中日期时钟 · 右刷新/设置 ----
        self._header_bar = QWidget(self)
        self._header_bar.setFixedHeight(HEADER_HEIGHT)
        hl = QHBoxLayout(self._header_bar)
        hl.setContentsMargins(6, 0, 6, 0)
        hl.setSpacing(8)

        self._header_title_lbl = QLabel(self._header_bar)
        self._header_title_lbl.setTextFormat(Qt.TextFormat.RichText)
        self._header_clock_lbl = QLabel(self._header_bar)
        self._header_clock_lbl.setAlignment(Qt.AlignmentFlag.AlignCenter)

        self._header_refresh_btn = QPushButton("刷新", self._header_bar)
        self._header_refresh_btn.setCursor(Qt.CursorShape.PointingHandCursor)
        self._header_refresh_btn.setFixedHeight(20)
        self._header_refresh_btn.clicked.connect(self._on_header_refresh)

        self._header_settings_btn = QPushButton("⚙", self._header_bar)
        self._header_settings_btn.setCursor(Qt.CursorShape.PointingHandCursor)
        self._header_settings_btn.setFixedSize(22, 20)
        self._header_settings_btn.setToolTip("打开灵动岛设置")
        self._header_settings_btn.clicked.connect(self.settings_requested.emit)

        hl.addWidget(self._header_title_lbl, 0)
        hl.addWidget(self._header_clock_lbl, 1)
        hl.addWidget(self._header_refresh_btn, 0)
        hl.addWidget(self._header_settings_btn, 0)
        root.addWidget(self._header_bar)

        # ---- 2. 中部主体：左翻页箭头 + 内容堆叠 + 右翻页箭头 ----
        mid_row = QHBoxLayout()
        mid_row.setContentsMargins(0, 0, 0, 0)
        mid_row.setSpacing(4)

        self._prev_page_btn = QPushButton("‹", self)
        self._prev_page_btn.setFixedSize(18, 22)
        self._prev_page_btn.setCursor(Qt.CursorShape.PointingHandCursor)
        self._prev_page_btn.setToolTip("上一页（也可滚动鼠标滚轮）")
        self._prev_page_btn.clicked.connect(lambda: self.step_tab(-1))

        self._stack = QStackedWidget(self)
        self._stack.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)
        self._stack.setStyleSheet("background: transparent;")
        self._tab_indices: dict[str, int] = {}
        self._tab_indices["overview"] = self._stack.addWidget(overview_page)
        self._tab_indices["music"] = self._stack.addWidget(self._build_music_page())
        self._tab_indices["focus"] = self._stack.addWidget(self._build_focus_page())
        self._tab_indices["water"] = self._stack.addWidget(self._build_water_page())
        self._tab_indices["todo"] = self._stack.addWidget(self._build_todo_page())
        self._tab_indices["weather"] = self._stack.addWidget(self._build_weather_page())
        self._tab_indices["daily"] = self._stack.addWidget(self._build_daily_page())
        self._tab_indices["shelf"] = self._stack.addWidget(self._build_shelf_page())
        self._tab_indices["quota"] = self._stack.addWidget(self._build_quota_page())
        self._tab_indices["calendar"] = self._stack.addWidget(self._build_calendar_page())
        self._tab_indices["performance"] = self._stack.addWidget(self._build_performance_page())
        self._tab_indices["wireless"] = self._stack.addWidget(self._build_wireless_page())

        self._next_page_btn = QPushButton("›", self)
        self._next_page_btn.setFixedSize(18, 22)
        self._next_page_btn.setCursor(Qt.CursorShape.PointingHandCursor)
        self._next_page_btn.setToolTip("下一页（也可滚动鼠标滚轮）")
        self._next_page_btn.clicked.connect(lambda: self.step_tab(1))

        mid_row.addWidget(self._prev_page_btn, 0, Qt.AlignmentFlag.AlignVCenter)
        mid_row.addWidget(self._stack, 1)
        mid_row.addWidget(self._next_page_btn, 0, Qt.AlignmentFlag.AlignVCenter)
        root.addLayout(mid_row, 1)

        # ---- 3. 底部圆点分页指示器（复刻岛仔 • • ▬ • • •）----
        self._dots_bar = QWidget(self)
        self._dots_bar.setFixedHeight(DOTS_HEIGHT)
        dots_lay = QHBoxLayout(self._dots_bar)
        dots_lay.setContentsMargins(0, 2, 0, 0)
        dots_lay.setSpacing(5)
        dots_lay.addStretch(1)
        self._tab_buttons: dict[str, QPushButton] = {}
        for tab_id, pre, main in TAB_SPECS:
            dot = QPushButton("", self._dots_bar)
            dot.setCheckable(True)
            dot.setCursor(Qt.CursorShape.PointingHandCursor)
            dot.setToolTip(f"{pre}{main}")
            dot.clicked.connect(lambda _c=False, tid=tab_id: self.set_current_tab(tid))
            self._tab_buttons[tab_id] = dot
            dots_lay.addWidget(dot)
        dots_lay.addStretch(1)
        root.addWidget(self._dots_bar)

        # 异步回调信号
        self._media_loaded.connect(self._on_media_loaded)
        self._weather_loaded.connect(self._on_weather_loaded)
        self._quota_loaded.connect(self._on_quota_loaded)
        self._wireless_loaded.connect(self._on_wireless_loaded)

        # 番茄专注 1 秒节拍器
        self._pomo_timer = QTimer(self)
        self._pomo_timer.setInterval(1000)
        self._pomo_timer.timeout.connect(self._on_pomo_tick)

        cb = QApplication.clipboard()
        if cb is not None:
            try:
                cb.dataChanged.connect(self._on_clipboard_changed)
            except Exception:
                pass

        self.apply_config(config)
        self._sync_header_and_dots()
        self._render_weather()
        self._render_daily()
        self._render_shelf()
        self._render_calendar()

    # ------------------------------------------------------------------ 公共状态与滚轮切换
    @property
    def current_tab(self) -> str:
        return self._current_tab

    @property
    def default_tab(self) -> str:
        return self._default_tab if self._default_tab in self._enabled_tabs else "overview"

    def step_tab(self, delta: int) -> None:
        """按顺序切到上一页（delta < 0）或下一页（delta > 0），循环翻页。"""
        tabs = self._enabled_tabs or ["overview"]
        if len(tabs) <= 1:
            return
        try:
            idx = tabs.index(self._current_tab)
        except ValueError:
            idx = 0
        next_idx = (idx + (1 if delta > 0 else -1)) % len(tabs)
        self.set_current_tab(tabs[next_idx])

    def handle_wheel_delta(self, delta_y: int) -> bool:
        """响应鼠标滚轮翻页（120ms 防抖，向上翻上一页、向下翻下一页）。"""
        if delta_y == 0 or len(self._enabled_tabs) <= 1:
            return False
        now = time.monotonic()
        if now - self._last_wheel_at < 0.12:
            return True
        self._last_wheel_at = now
        self.step_tab(-1 if delta_y > 0 else 1)
        return True

    def wheelEvent(self, event) -> None:  # noqa: N802
        dy = event.angleDelta().y()
        if dy == 0:
            dy = event.angleDelta().x()
        if self.handle_wheel_delta(dy):
            event.accept()
            return
        super().wheelEvent(event)

    def apply_config(self, config) -> None:
        """从主项目 ``config['daozai_island']`` 同步页签、天气、番茄、饮水与剪贴板设置。"""
        if config is None:
            return
        from ..config import _clean_daozai_island_data

        cfg = _clean_daozai_island_data(config.get("daozai_island", {}))
        self._features_cfg = cfg
        self._clock_24h = bool(cfg.get("clock_24h", True))
        enabled_set = {"overview", *cfg["enabled_tabs"]}
        # 功能开关决定页面是否存在；页面管理只决定已开启功能的展示顺序。
        # 否则在设置里关闭音乐、天气或额度后，展开岛仍会显示对应页面。
        for tab_id, setting_key in (
            ("music", "music_enabled"),
            ("weather", "weather_enabled"),
            ("quota", "quota_enabled"),
            ("calendar", "calendar_enabled"),
            ("wireless", "wireless_enabled"),
        ):
            if not cfg[setting_key]:
                enabled_set.discard(tab_id)
        if not cfg["clipboard_enabled"] and not cfg["file_shelf_enabled"]:
            enabled_set.discard("shelf")
        self._enabled_tabs = [spec[0] for spec in TAB_SPECS if spec[0] in enabled_set]
        for tid, btn in self._tab_buttons.items():
            btn.setVisible(tid in enabled_set)
        multi = len(self._enabled_tabs) > 1
        self._prev_page_btn.setVisible(multi)
        self._next_page_btn.setVisible(multi)
        self._dots_bar.setVisible(multi)

        self._default_tab = str(cfg.get("default_tab") or "overview")
        if self._current_tab not in enabled_set:
            self.set_current_tab("overview")

        city = str(cfg.get("weather_city") or "")
        if city != self.weather_service.configured_city:
            self.weather_service.set_city(city)
            self._weather_city_edit.setText(city)

        ds = self.daily_store
        focus_min = int(cfg["pomo_focus_minutes"])
        break_min = int(cfg["pomo_break_minutes"])
        pomo_changed = (ds.pomo_focus_min != focus_min or ds.pomo_break_min != break_min)
        ds.pomo_focus_min = focus_min
        ds.pomo_break_min = break_min
        if pomo_changed and not ds.pomo_running:
            ds.pomo_reset()

        water_changed = (
            ds.water_goal_ml != int(cfg["water_goal_ml"])
            or ds.water_step_ml != int(cfg["water_step_ml"])
        )
        ds.water_goal_ml = int(cfg["water_goal_ml"])
        ds.water_step_ml = int(cfg["water_step_ml"])
        if water_changed:
            ds.save()

        self._clipboard_enabled = bool(cfg["clipboard_enabled"])
        self.shelf_store.set_max_clips(int(cfg["clipboard_max_items"]))
        self._render_daily()
        self._sync_header_and_dots()

    def has_active_input(self) -> bool:
        fw = QApplication.focusWidget()
        return isinstance(fw, QLineEdit) and self.isAncestorOf(fw)

    def capsule_override_text(self, info_mode: str) -> str | None:
        pomo = self.daily_store.pomo_capsule_text()
        if pomo:
            return pomo
        options = self._features_cfg
        if info_mode == "weather":
            if not options["weather_enabled"] or not options["weather_resident"]:
                return None
            if self._weather_snap.temp is None and not self._weather_fetching:
                self.refresh_weather(force=False)
            return self._weather_snap.capsule_text()
        if info_mode == "music":
            if not options["music_enabled"] or not options["music_island_lyric"]:
                return None
            return self._media_snap.short_text()
        return None

    def set_current_tab(self, tab_id: str) -> None:
        if tab_id not in self._tab_indices:
            return
        self._current_tab = tab_id
        self._stack.setCurrentIndex(self._tab_indices[tab_id])
        self._sync_header_and_dots()
        if tab_id == "music":
            self.refresh_media()
        elif tab_id == "weather":
            self.refresh_weather(force=False)
        elif tab_id in ("daily", "focus", "water", "todo"):
            self._render_daily()
        elif tab_id == "shelf":
            self._render_shelf()
        elif tab_id == "quota":
            self.refresh_quota(live_probe=False)
        elif tab_id == "performance":
            self._render_performance()
        elif tab_id == "calendar":
            self._render_calendar()
        elif tab_id == "wireless":
            self.refresh_wireless()
        self.tab_changed.emit(tab_id)

    def _on_header_refresh(self) -> None:
        if self._current_tab == "weather":
            self.refresh_weather(force=True)
        elif self._current_tab == "music":
            self.refresh_media()
        elif self._current_tab == "quota":
            self.refresh_quota(live_probe=True)

    def _sync_header_and_dots(self) -> None:
        now = _dt.datetime.now()
        wd = _WEEKDAY_ZH[now.weekday()]
        time_fmt = "%H:%M:%S" if self._clock_24h else "%I:%M:%S"
        p = self._primary_color.name()
        s = self._secondary_color.name()
        a = self._accent_color.name()

        prefix, accent_word = "代理", "概览"
        for tid, pre, main in TAB_SPECS:
            if tid == self._current_tab:
                prefix, accent_word = pre, main
                break
        self._header_title_lbl.setVisible(self._current_tab != "music")
        self._header_title_lbl.setText(
            f"<span style='color:{p}; font-size:13px; font-weight:700;'>{prefix}</span>"
            f"<span style='color:{a}; font-size:13px; font-weight:700;'>{accent_word}</span>"
        )
        self._header_clock_lbl.setText(
            f"<span style='color:{s}; font-size:11px;'>{now.month}月{now.day}日 {wd}</span>"
            f"&nbsp;&nbsp;<span style='color:{p}; font-size:12px; font-weight:600;'>{now.strftime(time_fmt)}</span>"
        )
        self._header_refresh_btn.setVisible(self._current_tab in ("weather", "quota"))

        for tid, dot in self._tab_buttons.items():
            active = tid == self._current_tab
            dot.setChecked(active)
            dot.setFixedSize(14 if active else 5, 5)
            dot.setStyleSheet(
                f"QPushButton {{ background: {p if active else s};"
                f" border: none; border-radius: 2px; opacity: {1.0 if active else 0.45}; }}"
            )

    def on_card_tick(self) -> None:
        self._sync_header_and_dots()
        if self._current_tab == "music" and not self._media_polling:
            self.refresh_media()
        elif self._current_tab == "performance":
            self._render_performance()

    def handle_dropped_files(self, paths: list[str]) -> bool:
        added = self.shelf_store.add_files(paths)
        if added:
            self._shelf_mode = "files"
            self._render_shelf()
            return True
        return False

    def dragEnterEvent(self, event) -> None:
        mime = event.mimeData()
        if mime is not None and mime.hasUrls():
            event.acceptProposedAction()
            return
        super().dragEnterEvent(event)

    def dropEvent(self, event) -> None:
        mime = event.mimeData()
        if mime is not None and mime.hasUrls():
            paths = [u.toLocalFile() for u in mime.urls() if u.isLocalFile()]
            if paths:
                self.handle_dropped_files(paths)
                self.set_current_tab("shelf")
                event.acceptProposedAction()
                return
        super().dropEvent(event)

    # ------------------------------------------------------------------ 主题同步
    def apply_theme(
        self,
        primary: QColor,
        secondary: QColor,
        accent: QColor,
        is_light: bool,
        *,
        skin: str = "dark",
    ) -> None:
        from .daozai_style import skin_tokens

        tokens = skin_tokens(skin)
        self._skin = skin
        self._skin_tokens = tokens
        self._primary_color = QColor(tokens.primary)
        self._secondary_color = QColor(tokens.secondary)
        self._accent_color = QColor(tokens.accent if skin in ("cream", "glass", "cloud") else accent)
        self._is_light = tokens.is_light
        self._apply_chrome_styles()
        self._apply_panel_styles()
        self._sync_header_and_dots()

    def _apply_chrome_styles(self) -> None:
        from .daozai_style import skin_tokens

        tokens = getattr(self, "_skin_tokens", skin_tokens("dark"))
        p = self._primary_color.name()
        s = self._secondary_color.name()
        nav_btn_style = (
            f"QPushButton {{ color: {s}; background: {tokens.btn_bg}; border: none;"
            f" border-radius: 9px; font-size: 13px; font-weight: 700; padding: 0; }}"
            f"QPushButton:hover {{ color: {p}; background: {tokens.btn_hover}; }}"
        )
        self._prev_page_btn.setStyleSheet(nav_btn_style)
        self._next_page_btn.setStyleSheet(nav_btn_style)
        hdr_btn_style = (
            f"QPushButton {{ color: {s}; background: transparent; border: none;"
            f" border-radius: 6px; font-size: 11px; padding: 1px 5px; }}"
            f"QPushButton:hover {{ color: {p}; background: {tokens.btn_hover}; }}"
        )
        self._header_refresh_btn.setStyleSheet(hdr_btn_style)
        self._header_settings_btn.setStyleSheet(hdr_btn_style)
        if hasattr(self, "_music_lrc_toggle"):
            self._music_lrc_toggle.setStyleSheet(
                f"QPushButton {{ color: {p}; background: transparent; border: none;"
                " font-size: 13px; font-weight: 700; padding: 2px 6px; }"
                f"QPushButton:!checked {{ color: {s}; }}"
            )
            for vbtn in (self._music_prev_btn, self._music_play_btn, self._music_next_btn, self._music_vol_btn):
                vbtn.set_fg(self._primary_color)

    def _apply_panel_styles(self) -> None:
        from .daozai_style import skin_tokens

        tokens = getattr(self, "_skin_tokens", skin_tokens("dark"))
        p = self._primary_color.name()
        s = self._secondary_color.name()
        a = self._accent_color
        a_rgb = f"{a.red()}, {a.green()}, {a.blue()}"
        track_bg = "rgba(15, 38, 64, 0.85)" if not tokens.is_light else "rgba(62, 172, 248, 0.18)"

        sheet = (
            f"QLabel {{ color: {p}; background: transparent; }}"
            f"QLabel[muted='true'] {{ color: {s}; font-size: 10px; }}"
            f"QLabel[title='true'] {{ color: {p}; font-size: 13px; font-weight: 600; }}"
            f"QLabel[big='true'] {{ color: {p}; font-size: 28px; font-weight: 700; }}"
            f"QWidget[card='true'] {{ background: {tokens.card_bg}; border-radius: 12px; border: none; }}"
            f"QLineEdit {{ color: {p}; background: {tokens.input_bg}; border: 1px solid {tokens.border_css};"
            f" border-radius: 8px; padding: 3px 8px; font-size: 11px; }}"
            f"QPushButton[action='true'] {{ color: {p}; background: {tokens.btn_bg};"
            f" border: none; border-radius: 9px; padding: 3px 10px; font-size: 11px; font-weight: 600; }}"
            f"QPushButton[action='true']:hover {{ background: {tokens.btn_hover}; }}"
            f"QPushButton[mini='true'] {{ color: {s}; background: {tokens.btn_bg}; border: none;"
            f" border-radius: 7px; padding: 2px 6px; font-size: 10px; }}"
            f"QPushButton[mini='true']:hover {{ color: {p}; background: {tokens.btn_hover}; }}"
            f"QCheckBox {{ color: {p}; font-size: 11px; spacing: 6px; }}"
            f"QProgressBar {{ background: {track_bg}; border: none; border-radius: 4px; height: 7px; text-align: center; }}"
            f"QProgressBar::chunk {{ background: rgb({a_rgb}); border-radius: 4px; }}"
            f"QScrollArea {{ background: transparent; border: none; }}"
        )
        for idx in range(1, self._stack.count()):
            page = self._stack.widget(idx)
            if page is not None:
                page.setStyleSheet(sheet)

    # ------------------------------------------------------------------ 1. 音乐页（1:1 复刻岛仔布局）
    def _build_music_page(self) -> QWidget:
        page = QWidget(self._stack)
        lay = QVBoxLayout(page)
        lay.setContentsMargins(2, 2, 2, 0)
        lay.setSpacing(8)

        # 上半区：左（封面+歌名歌手+进度条+时间） | 1px 竖线 | 右（三行同步歌词）
        split = QHBoxLayout()
        split.setContentsMargins(2, 0, 2, 0)
        split.setSpacing(12)

        left_col = QVBoxLayout()
        left_col.setSpacing(7)

        info_row = QHBoxLayout()
        info_row.setSpacing(10)
        self._music_cover_lbl = QLabel("♪", page)
        self._music_cover_lbl.setFixedSize(48, 48)
        self._music_cover_lbl.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self._music_cover_lbl.setStyleSheet(
            "background: #242428; color: #8e8e99; border-radius: 10px; font-size: 20px;"
        )
        meta_col = QVBoxLayout()
        meta_col.setSpacing(2)
        self._music_title_lbl = QLabel("未在播放", page)
        self._music_title_lbl.setStyleSheet("font-size: 13px; font-weight: 700; background: transparent;")
        self._music_artist_lbl = QLabel("打开音乐播放器后自动同步", page)
        self._music_artist_lbl.setProperty("muted", True)
        meta_col.addStretch(1)
        meta_col.addWidget(self._music_title_lbl)
        meta_col.addWidget(self._music_artist_lbl)
        meta_col.addStretch(1)
        info_row.addWidget(self._music_cover_lbl, 0)
        info_row.addLayout(meta_col, 1)
        left_col.addLayout(info_row)

        self._music_progress = QProgressBar(page)
        self._music_progress.setTextVisible(False)
        self._music_progress.setFixedHeight(4)
        self._music_progress.setRange(0, 1000)
        self._music_progress.setValue(0)
        self._music_progress.setStyleSheet(
            "QProgressBar { background: rgba(255,255,255,0.18); border: none; border-radius: 2px; }"
            "QProgressBar::chunk { background: #ffffff; border-radius: 2px; }"
        )
        left_col.addWidget(self._music_progress)

        time_row = QHBoxLayout()
        time_row.setContentsMargins(0, 0, 0, 0)
        self._music_elapsed_lbl = QLabel("00:00", page)
        self._music_elapsed_lbl.setProperty("muted", True)
        self._music_remain_lbl = QLabel("-00:00", page)
        self._music_remain_lbl.setProperty("muted", True)
        time_row.addWidget(self._music_elapsed_lbl)
        time_row.addStretch(1)
        time_row.addWidget(self._music_remain_lbl)
        left_col.addLayout(time_row)

        self._music_divider = QFrame(page)
        self._music_divider.setFixedWidth(1)
        self._music_divider.setStyleSheet("background: rgba(255,255,255,0.12); border: none;")

        # 右侧三行同步歌词
        self._music_lyric_box = QWidget(page)
        ll = QVBoxLayout(self._music_lyric_box)
        ll.setContentsMargins(0, 2, 0, 2)
        ll.setSpacing(6)
        self._music_lyric_prev = QLabel("", self._music_lyric_box)
        self._music_lyric_prev.setProperty("muted", True)
        self._music_lyric_lbl = QLabel("暂无歌词", self._music_lyric_box)
        self._music_lyric_lbl.setStyleSheet("font-size: 13px; font-weight: 700; background: transparent;")
        self._music_lyric_next = QLabel("", self._music_lyric_box)
        self._music_lyric_next.setProperty("muted", True)
        ll.addStretch(1)
        ll.addWidget(self._music_lyric_prev)
        ll.addWidget(self._music_lyric_lbl)
        ll.addWidget(self._music_lyric_next)
        ll.addStretch(1)

        split.addLayout(left_col, 11)
        split.addWidget(self._music_divider)
        split.addWidget(self._music_lyric_box, 10)
        lay.addLayout(split, 1)

        # 底部纯图标播放控制栏：词 | ⏮  ⏸  ⏭ | 岛上歌词 🔊
        ctrl_row = QHBoxLayout()
        ctrl_row.setContentsMargins(4, 0, 4, 0)
        ctrl_row.setSpacing(10)
        self._music_lrc_toggle = QPushButton("词", page)
        self._music_lrc_toggle.setCheckable(True)
        self._music_lrc_toggle.setChecked(True)
        self._music_lrc_toggle.setCursor(Qt.CursorShape.PointingHandCursor)
        self._music_lrc_toggle.setStyleSheet(
            "QPushButton { background: transparent; border: none; font-size: 13px; font-weight: 700; padding: 2px 6px; }"
        )
        self._music_lrc_toggle.toggled.connect(self._toggle_music_lyric_col)

        self._music_prev_btn = _VectorMediaBtn("prev", page)
        self._music_play_btn = _VectorMediaBtn("pause", page)
        self._music_next_btn = _VectorMediaBtn("next", page)
        for btn, cmd in (
            (self._music_prev_btn, "prev"),
            (self._music_play_btn, "toggle"),
            (self._music_next_btn, "next"),
        ):
            btn.clicked.connect(lambda _c=False, a=cmd: self._send_music_cmd(a))

        self._music_island_lyric_btn = QPushButton("岛上歌词", page)
        self._music_island_lyric_btn.setProperty("mini", True)
        self._music_island_lyric_btn.setCheckable(True)
        self._music_island_lyric_btn.setChecked(True)
        self._music_island_lyric_btn.setCursor(Qt.CursorShape.PointingHandCursor)

        self._music_vol_btn = _VectorMediaBtn("volume", page)
        self._music_vol_btn.setFixedSize(24, 24)

        ctrl_row.addWidget(self._music_lrc_toggle)
        ctrl_row.addStretch(1)
        ctrl_row.addWidget(self._music_prev_btn)
        ctrl_row.addWidget(self._music_play_btn)
        ctrl_row.addWidget(self._music_next_btn)
        ctrl_row.addStretch(1)
        ctrl_row.addWidget(self._music_island_lyric_btn)
        ctrl_row.addWidget(self._music_vol_btn)
        lay.addLayout(ctrl_row)
        self._cover_pixmap_hash: int = 0
        return page

    def _toggle_music_lyric_col(self, show: bool) -> None:
        self._music_divider.setVisible(show)
        self._music_lyric_box.setVisible(show)

    @staticmethod
    def _fmt_mmss(seconds: float) -> str:
        s = max(0, int(round(seconds)))
        return f"{s // 60:02d}:{s % 60:02d}"

    @staticmethod
    def _rounded_cover_pixmap(raw: bytes, size: int = 48, radius: int = 10) -> QPixmap | None:
        if not raw:
            return None
        src = QPixmap()
        if not src.loadFromData(raw):
            return None
        scaled = src.scaled(
            size, size,
            Qt.AspectRatioMode.KeepAspectRatioByExpanding,
            Qt.TransformationMode.SmoothTransformation,
        )
        x = max(0, (scaled.width() - size) // 2)
        y = max(0, (scaled.height() - size) // 2)
        cropped = scaled.copy(x, y, size, size)
        out = QPixmap(size, size)
        out.fill(Qt.GlobalColor.transparent)
        p = QPainter(out)
        p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
        path = QPainterPath()
        path.addRoundedRect(0, 0, size, size, radius, radius)
        p.setClipPath(path)
        p.drawPixmap(0, 0, cropped)
        p.end()
        return out

    def refresh_media(self) -> None:
        if self._media_polling:
            return
        self._media_polling = True

        def _worker() -> None:
            snap = self.media_service.poll()
            self._media_loaded.emit(snap)

        threading.Thread(target=_worker, name="island-media-poll", daemon=True).start()

    def _on_media_loaded(self, snap: MediaSnapshot) -> None:
        self._media_polling = False
        self._media_snap = snap
        if snap.active:
            title = snap.title if len(snap.title) <= 16 else snap.title[:16] + "…"
            self._music_title_lbl.setText(title)
            self._music_artist_lbl.setText(snap.artist or snap.album or snap.app_id)
            self._music_play_btn.set_kind("pause" if snap.playing else "play")

            pos = float(snap.position or 0.0)
            dur = float(snap.duration or 0.0)
            self._music_elapsed_lbl.setText(self._fmt_mmss(pos))
            if dur > 0.0:
                self._music_remain_lbl.setText(f"-{self._fmt_mmss(max(0.0, dur - pos))}")
                self._music_progress.setValue(min(1000, int((pos / dur) * 1000)))
            else:
                self._music_remain_lbl.setText("--:--")
                self._music_progress.setValue(0)

            self._music_lyric_prev.setText(snap.lyric_prev[:18] + ("…" if len(snap.lyric_prev) > 18 else ""))
            self._music_lyric_lbl.setText((snap.lyric_line or snap.title)[:18])
            self._music_lyric_next.setText(snap.lyric_next[:18] + ("…" if len(snap.lyric_next) > 18 else ""))

            h = hash(snap.cover_bytes) if snap.cover_bytes else 0
            if h != self._cover_pixmap_hash:
                self._cover_pixmap_hash = h
                pm = self._rounded_cover_pixmap(snap.cover_bytes, 48, 10)
                if pm is not None:
                    self._music_cover_lbl.setPixmap(pm)
                    self._music_cover_lbl.setStyleSheet("background: transparent;")
                else:
                    self._music_cover_lbl.setPixmap(QPixmap())
                    self._music_cover_lbl.setText("♪")
                    self._music_cover_lbl.setStyleSheet(
                        "background: #242428; color: #8e8e99; border-radius: 10px; font-size: 20px;"
                    )
        else:
            self._music_title_lbl.setText("未在播放")
            self._music_artist_lbl.setText("打开音乐播放器后自动同步")
            self._music_play_btn.set_kind("play")
            self._music_elapsed_lbl.setText("00:00")
            self._music_remain_lbl.setText("-00:00")
            self._music_progress.setValue(0)
            self._music_lyric_prev.setText("")
            self._music_lyric_lbl.setText("暂无歌词")
            self._music_lyric_next.setText("")
        self.capsule_hint_changed.emit()

    def _send_music_cmd(self, action: str) -> None:
        def _worker() -> None:
            self.media_service.send_command(action)
            snap = self.media_service.poll()
            self._media_loaded.emit(snap)

        threading.Thread(target=_worker, name=f"island-media-{action}", daemon=True).start()

    # ------------------------------------------------------------------ 2. 天气页（复刻岛仔原版布局）
    def _build_weather_page(self) -> QWidget:
        page = QWidget(self._stack)
        lay = QVBoxLayout(page)
        lay.setContentsMargins(2, 0, 2, 0)
        lay.setSpacing(6)

        # 上半区：左实况大温 + 右 2x2 指标卡片
        top_row = QHBoxLayout()
        top_row.setSpacing(8)

        left_box = QVBoxLayout()
        left_box.setSpacing(2)
        hero_row = QHBoxLayout()
        hero_row.setSpacing(6)
        self._weather_icon_lbl = QLabel("🌡", page)
        self._weather_icon_lbl.setStyleSheet("font-size: 28px; background: transparent;")
        self._weather_temp_lbl = QLabel("--°", page)
        self._weather_temp_lbl.setProperty("big", True)
        hero_row.addWidget(self._weather_icon_lbl)
        hero_row.addWidget(self._weather_temp_lbl)
        hero_row.addStretch(1)
        left_box.addLayout(hero_row)

        self._weather_desc_lbl = QLabel("未获取", page)
        self._weather_desc_lbl.setStyleSheet("font-size: 11px; font-weight: 600;")
        self._weather_city_btn = QPushButton("📍 点击设置城市 ▾", page)
        self._weather_city_btn.setCursor(Qt.CursorShape.PointingHandCursor)
        self._weather_city_btn.setStyleSheet(
            "text-align: left; border: none; background: transparent; font-size: 10px; padding: 0;"
        )
        self._weather_city_btn.clicked.connect(self._toggle_weather_city_bar)
        left_box.addWidget(self._weather_desc_lbl)
        left_box.addWidget(self._weather_city_btn)
        top_row.addLayout(left_box, 1)

        # 右侧 2x2 指标卡片（体感 / 湿度 / 风速 / 数据源）
        grid = QGridLayout()
        grid.setSpacing(5)
        self._w_feel_val = self._make_stat_tile(page, "🌡 体感", "--°", grid, 0, 0)
        self._w_hum_val = self._make_stat_tile(page, "💧 湿度", "--%", grid, 0, 1)
        self._w_wind_val = self._make_stat_tile(page, "💨 风速", "-- km/h", grid, 1, 0)
        self._w_src_val = self._make_stat_tile(page, "☁ 状态", "Open-Meteo", grid, 1, 1)
        top_row.addLayout(grid, 1)
        lay.addLayout(top_row)

        # 可折叠城市搜索行（默认隐藏，点击城市名展开，保持岛仔清爽界面）
        self._weather_search_bar = QWidget(page)
        sr = QHBoxLayout(self._weather_search_bar)
        sr.setContentsMargins(0, 0, 0, 0)
        sr.setSpacing(4)
        self._weather_city_edit = QLineEdit(self._weather_search_bar)
        self._weather_city_edit.setPlaceholderText("输入城市名（留空自动定位）")
        self._weather_city_edit.setText(self.weather_service.configured_city)
        self._weather_city_edit.returnPressed.connect(self._on_weather_city_apply)
        apply_btn = QPushButton("确定", self._weather_search_bar)
        apply_btn.setProperty("action", True)
        apply_btn.clicked.connect(self._on_weather_city_apply)
        auto_btn = QPushButton("自动定位", self._weather_search_bar)
        auto_btn.setProperty("mini", True)
        auto_btn.clicked.connect(self._on_weather_auto_locate)
        sr.addWidget(self._weather_city_edit, 1)
        sr.addWidget(apply_btn)
        sr.addWidget(auto_btn)
        self._weather_search_bar.hide()
        lay.addWidget(self._weather_search_bar)

        # 下半区：5 天预报横向条
        self._weather_days_box = QWidget(page)
        self._weather_days_box.setProperty("card", True)
        self._weather_days_layout = QHBoxLayout(self._weather_days_box)
        self._weather_days_layout.setContentsMargins(8, 6, 8, 6)
        self._weather_days_layout.setSpacing(4)
        lay.addWidget(self._weather_days_box)
        return page

    @staticmethod
    def _make_stat_tile(parent: QWidget, label: str, initial: str, grid: QGridLayout, r: int, c: int) -> QLabel:
        tile = QWidget(parent)
        tile.setProperty("card", True)
        tl = QVBoxLayout(tile)
        tl.setContentsMargins(8, 4, 8, 4)
        tl.setSpacing(1)
        k = QLabel(label, tile)
        k.setProperty("muted", True)
        v = QLabel(initial, tile)
        v.setStyleSheet("font-size: 12px; font-weight: 700;")
        tl.addWidget(k)
        tl.addWidget(v)
        grid.addWidget(tile, r, c)
        return v

    def _toggle_weather_city_bar(self) -> None:
        show = not self._weather_search_bar.isVisible()
        self._weather_search_bar.setVisible(show)
        if show:
            self._weather_city_edit.setFocus()

    def _on_weather_city_apply(self) -> None:
        self.weather_service.set_city(self._weather_city_edit.text().strip())
        self._weather_search_bar.hide()
        self.refresh_weather(force=True)

    def _on_weather_auto_locate(self) -> None:
        self._weather_city_edit.setText("")
        self.weather_service.set_city("")
        self._weather_search_bar.hide()
        self.refresh_weather(force=True)

    def refresh_weather(self, *, force: bool = False) -> None:
        if self._weather_fetching:
            return
        self._weather_fetching = True
        self._w_src_val.setText("更新中…")

        def _worker() -> None:
            snap = self.weather_service.fetch(force=force)
            self._weather_loaded.emit(snap)

        threading.Thread(target=_worker, name="island-weather-fetch", daemon=True).start()

    def _on_weather_loaded(self, snap: WeatherSnapshot) -> None:
        self._weather_fetching = False
        self._weather_snap = snap
        self._render_weather()
        self.capsule_hint_changed.emit()

    def _render_weather(self) -> None:
        snap = self._weather_snap
        if snap.temp is not None:
            self._weather_icon_lbl.setText(snap.icon)
            self._weather_temp_lbl.setText(f"{round(snap.temp)}°")
            hi_lo = ""
            if snap.daily:
                hi_lo = f"  {round(snap.daily[0].temp_max)}° / {round(snap.daily[0].temp_min)}°"
            self._weather_desc_lbl.setText(f"{snap.desc}{hi_lo}")
            self._weather_city_btn.setText(f"📍 {snap.city or '本地'} ▾")
            self._w_feel_val.setText(f"{round(snap.apparent_temp)}°" if snap.apparent_temp is not None else "--°")
            self._w_hum_val.setText(f"{snap.humidity}%" if snap.humidity is not None else "--%")
            self._w_wind_val.setText(f"{snap.wind_kmh:.0f} km/h" if snap.wind_kmh is not None else "--")
            self._w_src_val.setText("缓存" if snap.stale else "Open-Meteo")
        else:
            self._weather_icon_lbl.setText("🌡")
            self._weather_temp_lbl.setText("--°")
            self._weather_desc_lbl.setText(snap.error or "点击右上角刷新")
            self._weather_city_btn.setText("📍 设置城市 ▾")

        while self._weather_days_layout.count():
            item = self._weather_days_layout.takeAt(0)
            if item.widget():
                item.widget().deleteLater()
        for day in snap.daily[:5]:
            col = QWidget(self._weather_days_box)
            v = QVBoxLayout(col)
            v.setContentsMargins(2, 2, 2, 2)
            v.setSpacing(1)
            l_date = QLabel(day.date, col)
            l_date.setProperty("muted", True)
            l_date.setAlignment(Qt.AlignmentFlag.AlignCenter)
            l_icon = QLabel(day.icon, col)
            l_icon.setAlignment(Qt.AlignmentFlag.AlignCenter)
            l_hi = QLabel(f"{round(day.temp_max)}° / {round(day.temp_min)}°", col)
            l_hi.setAlignment(Qt.AlignmentFlag.AlignCenter)
            l_hi.setStyleSheet("font-size: 10px; font-weight: 600;")
            v.addWidget(l_date)
            v.addWidget(l_icon)
            v.addWidget(l_hi)
            self._weather_days_layout.addWidget(col, 1)

    # ------------------------------------------------------------------ 岛仔独立日常页；旧合并页保留给已有配置
    def _build_focus_page(self) -> QWidget:
        page = QWidget(self._stack)
        lay = QVBoxLayout(page)
        lay.setContentsMargins(12, 4, 12, 4)
        self._focus_summary = QLabel(page)
        self._focus_summary.setProperty("muted", True)
        self._focus_clock = QLabel(page)
        self._focus_clock.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self._focus_clock.setStyleSheet("font-size: 32px; font-weight: 700;")
        controls = QHBoxLayout()
        start = QPushButton("开始", page)
        start.setProperty("action", True)
        start.clicked.connect(self._on_pomo_toggle)
        reset = QPushButton("重置", page)
        reset.setProperty("mini", True)
        reset.clicked.connect(self._on_pomo_reset)
        controls.addWidget(start)
        controls.addWidget(reset)
        self._focus_start = start
        lay.addWidget(self._focus_summary)
        lay.addWidget(self._focus_clock, 1)
        lay.addLayout(controls)
        return page

    def _build_water_page(self) -> QWidget:
        page = QWidget(self._stack)
        lay = QVBoxLayout(page)
        lay.setContentsMargins(12, 4, 12, 4)
        self._water_summary = QLabel(page)
        self._water_summary.setStyleSheet("font-size: 18px; font-weight: 700;")
        self._water_progress = QProgressBar(page)
        self._water_progress.setTextVisible(False)
        controls = QHBoxLayout()
        drink = QPushButton("记录饮水", page)
        drink.setProperty("action", True)
        drink.clicked.connect(self._on_drink_water)
        undo = QPushButton("撤销", page)
        undo.setProperty("mini", True)
        undo.clicked.connect(self._on_undo_water)
        controls.addWidget(drink)
        controls.addWidget(undo)
        self._water_add = drink
        lay.addWidget(self._water_summary)
        lay.addWidget(self._water_progress)
        lay.addStretch(1)
        lay.addLayout(controls)
        return page

    def _build_todo_page(self) -> QWidget:
        page = QWidget(self._stack)
        lay = QVBoxLayout(page)
        lay.setContentsMargins(8, 2, 8, 2)
        row = QHBoxLayout()
        self._todo_page_input = QLineEdit(page)
        self._todo_page_input.setPlaceholderText("添加待办…")
        self._todo_page_input.returnPressed.connect(self._on_add_todo_page)
        add = QPushButton("添加", page)
        add.setProperty("action", True)
        add.clicked.connect(self._on_add_todo_page)
        row.addWidget(self._todo_page_input, 1)
        row.addWidget(add)
        lay.addLayout(row)
        scroll = QScrollArea(page)
        scroll.setWidgetResizable(True)
        container = QWidget(scroll)
        self._todo_page_list = QVBoxLayout(container)
        self._todo_page_list.setContentsMargins(0, 0, 0, 0)
        self._todo_page_list.addStretch(1)
        scroll.setWidget(container)
        lay.addWidget(scroll, 1)
        return page

    def _on_add_todo_page(self) -> None:
        if self.daily_store.add_todo(self._todo_page_input.text().strip()) is not None:
            self._todo_page_input.clear()
            self._render_daily()

    # ------------------------------------------------------------------ 旧合并日常页（番茄 + 饮水 + 待办）
    def _build_daily_page(self) -> QWidget:
        page = QWidget(self._stack)
        lay = QHBoxLayout(page)
        lay.setContentsMargins(2, 0, 2, 0)
        lay.setSpacing(8)

        # 左侧竖排：番茄专注 + 饮水打卡
        left_col = QVBoxLayout()
        left_col.setSpacing(6)

        pomo_card = QWidget(page)
        pomo_card.setProperty("card", True)
        pl = QVBoxLayout(pomo_card)
        pl.setContentsMargins(10, 6, 10, 6)
        pl.setSpacing(3)
        self._pomo_title_lbl = QLabel("🍅 专注 · 今日 0 次", pomo_card)
        self._pomo_title_lbl.setProperty("muted", True)
        self._pomo_time_lbl = QLabel("25:00", pomo_card)
        self._pomo_time_lbl.setStyleSheet("font-size: 20px; font-weight: 700;")
        p_btns = QHBoxLayout()
        p_btns.setSpacing(4)
        self._pomo_toggle_btn = QPushButton("开始", pomo_card)
        self._pomo_toggle_btn.setProperty("action", True)
        self._pomo_toggle_btn.clicked.connect(self._on_pomo_toggle)
        pomo_reset_btn = QPushButton("重置", pomo_card)
        pomo_reset_btn.setProperty("mini", True)
        pomo_reset_btn.clicked.connect(self._on_pomo_reset)
        p_btns.addWidget(self._pomo_toggle_btn, 1)
        p_btns.addWidget(pomo_reset_btn)
        pl.addWidget(self._pomo_title_lbl)
        pl.addWidget(self._pomo_time_lbl)
        pl.addLayout(p_btns)

        water_card = QWidget(page)
        water_card.setProperty("card", True)
        wl = QVBoxLayout(water_card)
        wl.setContentsMargins(10, 6, 10, 6)
        wl.setSpacing(4)
        self._water_lbl = QLabel("💧 0 / 2000 ml", water_card)
        self._water_lbl.setProperty("muted", True)
        self._water_bar = QProgressBar(water_card)
        self._water_bar.setTextVisible(False)
        w_btns = QHBoxLayout()
        w_btns.setSpacing(4)
        self._water_drink_btn = QPushButton("+250ml", water_card)
        self._water_drink_btn.setProperty("action", True)
        self._water_drink_btn.clicked.connect(self._on_drink_water)
        undo_btn = QPushButton("撤销", water_card)
        undo_btn.setProperty("mini", True)
        undo_btn.clicked.connect(self._on_undo_water)
        w_btns.addWidget(self._water_drink_btn, 1)
        w_btns.addWidget(undo_btn)
        wl.addWidget(self._water_lbl)
        wl.addWidget(self._water_bar)
        wl.addLayout(w_btns)

        left_col.addWidget(pomo_card, 1)
        left_col.addWidget(water_card, 1)
        lay.addLayout(left_col, 4)

        # 右侧：待办输入 + 列表
        right_col = QVBoxLayout()
        right_col.setSpacing(5)
        add_row = QHBoxLayout()
        add_row.setSpacing(4)
        self._todo_input = QLineEdit(page)
        self._todo_input.setPlaceholderText("记一条待办，回车添加…")
        self._todo_input.returnPressed.connect(self._on_add_todo)
        add_btn = QPushButton("+", page)
        add_btn.setProperty("action", True)
        add_btn.setFixedWidth(28)
        add_btn.clicked.connect(self._on_add_todo)
        add_row.addWidget(self._todo_input, 1)
        add_row.addWidget(add_btn)
        right_col.addLayout(add_row)

        scroll = QScrollArea(page)
        scroll.setWidgetResizable(True)
        self._todo_container = QWidget(scroll)
        self._todo_list_layout = QVBoxLayout(self._todo_container)
        self._todo_list_layout.setContentsMargins(0, 0, 0, 0)
        self._todo_list_layout.setSpacing(3)
        self._todo_list_layout.addStretch(1)
        scroll.setWidget(self._todo_container)
        right_col.addWidget(scroll, 1)
        lay.addLayout(right_col, 5)
        return page

    def _on_pomo_toggle(self) -> None:
        running = self.daily_store.pomo_toggle()
        if running:
            self._pomo_timer.start()
        else:
            self._pomo_timer.stop()
        self._render_daily()
        self.capsule_hint_changed.emit()

    def _on_pomo_reset(self) -> None:
        self._pomo_timer.stop()
        self.daily_store.pomo_reset()
        self._render_daily()
        self.capsule_hint_changed.emit()

    def _on_pomo_tick(self) -> None:
        finished = self.daily_store.pomo_tick()
        if finished:
            self._pomo_timer.stop()
        self._render_daily()
        self.capsule_hint_changed.emit()

    def _on_drink_water(self) -> None:
        self.daily_store.drink_water()
        self._render_daily()

    def _on_undo_water(self) -> None:
        self.daily_store.undo_water()
        self._render_daily()

    def _on_add_todo(self) -> None:
        text = self._todo_input.text().strip()
        if self.daily_store.add_todo(text) is not None:
            self._todo_input.clear()
            self._render_daily()

    def _render_daily(self) -> None:
        ds = self.daily_store
        mode_name = "专注" if ds.pomo_mode == "focus" else "休息"
        self._focus_summary.setText(f"{mode_name}阶段 · 今日完成 {ds.pomo_completed_today} 次")
        self._focus_clock.setText(ds.pomo_text())
        self._focus_start.setText("暂停" if ds.pomo_running else "开始")
        self._water_summary.setText(f"今日饮水 {ds.water_total_ml} / {ds.water_goal_ml} ml")
        self._water_progress.setRange(0, ds.water_goal_ml)
        self._water_progress.setValue(min(ds.water_total_ml, ds.water_goal_ml))
        self._water_add.setText(f"+{ds.water_step_ml} ml")
        while self._todo_page_list.count() > 1:
            item = self._todo_page_list.takeAt(0)
            if item.widget():
                item.widget().deleteLater()
        for todo in ds.todos[:20]:
            row = QWidget(self._todo_page_input.parentWidget())
            line = QHBoxLayout(row)
            line.setContentsMargins(3, 1, 3, 1)
            check = QCheckBox(todo.text, row)
            check.setChecked(todo.done)
            check.toggled.connect(
                lambda _checked, tid=todo.id: (self.daily_store.toggle_todo(tid), self._render_daily())
            )
            remove = QPushButton("×", row)
            remove.setProperty("mini", True)
            remove.clicked.connect(
                lambda _checked=False, tid=todo.id: (self.daily_store.remove_todo(tid), self._render_daily())
            )
            line.addWidget(check, 1)
            line.addWidget(remove)
            self._todo_page_list.insertWidget(self._todo_page_list.count() - 1, row)
        self._pomo_title_lbl.setText(f"🍅 {mode_name} · 今日 {ds.pomo_completed_today} 次")
        self._pomo_time_lbl.setText(ds.pomo_text())
        self._pomo_toggle_btn.setText("暂停" if ds.pomo_running else "开始")

        total = ds.water_total_ml
        goal = ds.water_goal_ml
        self._water_lbl.setText(f"💧 {total} / {goal} ml")
        self._water_bar.setRange(0, goal)
        self._water_bar.setValue(min(total, goal))
        if hasattr(self, "_water_drink_btn"):
            self._water_drink_btn.setText(f"+{ds.water_step_ml}ml")

        while self._todo_list_layout.count() > 1:
            item = self._todo_list_layout.takeAt(0)
            if item.widget():
                item.widget().deleteLater()
        if not ds.todos:
            empty = QLabel("暂无待办", self._todo_container)
            empty.setProperty("muted", True)
            self._todo_list_layout.insertWidget(0, empty)
            return
        for todo in ds.todos[:20]:
            row = QWidget(self._todo_container)
            rl = QHBoxLayout(row)
            rl.setContentsMargins(2, 1, 2, 1)
            rl.setSpacing(4)
            cb = QCheckBox(todo.text, row)
            cb.setChecked(todo.done)
            font = QFont(cb.font())
            font.setStrikeOut(todo.done)
            cb.setFont(font)
            cb.toggled.connect(lambda _c, tid=todo.id: (self.daily_store.toggle_todo(tid), self._render_daily()))
            del_btn = QPushButton("×", row)
            del_btn.setProperty("mini", True)
            del_btn.setFixedWidth(20)
            del_btn.clicked.connect(lambda _c=False, tid=todo.id: (self.daily_store.remove_todo(tid), self._render_daily()))
            rl.addWidget(cb, 1)
            rl.addWidget(del_btn)
            self._todo_list_layout.insertWidget(self._todo_list_layout.count() - 1, row)

    # ------------------------------------------------------------------ 4. 置物架 & 剪贴板
    def _build_shelf_page(self) -> QWidget:
        page = QWidget(self._stack)
        lay = QVBoxLayout(page)
        lay.setContentsMargins(2, 0, 2, 0)
        lay.setSpacing(5)

        sub_row = QHBoxLayout()
        sub_row.setSpacing(6)
        self._shelf_clip_btn = QPushButton("剪贴板历史", page)
        self._shelf_file_btn = QPushButton("文件置物架", page)
        for btn, mode in ((self._shelf_clip_btn, "clipboard"), (self._shelf_file_btn, "files")):
            btn.setProperty("action", True)
            btn.clicked.connect(lambda _c=False, m=mode: self._set_shelf_mode(m))
            sub_row.addWidget(btn, 1)
        lay.addLayout(sub_row)

        scroll = QScrollArea(page)
        scroll.setWidgetResizable(True)
        self._shelf_container = QWidget(scroll)
        self._shelf_list_layout = QVBoxLayout(self._shelf_container)
        self._shelf_list_layout.setContentsMargins(0, 0, 0, 0)
        self._shelf_list_layout.setSpacing(4)
        self._shelf_list_layout.addStretch(1)
        scroll.setWidget(self._shelf_container)
        lay.addWidget(scroll, 1)
        return page

    def _set_shelf_mode(self, mode: str) -> None:
        self._shelf_mode = mode
        self._render_shelf()

    def _on_clipboard_changed(self) -> None:
        if not self._clipboard_enabled:
            return
        if self._ignore_next_clipboard:
            self._ignore_next_clipboard = False
            return
        cb = QApplication.clipboard()
        if cb is None:
            return
        text = cb.text()
        if text and self.shelf_store.record_clip(text):
            if self._current_tab == "shelf" and self._shelf_mode == "clipboard":
                self._render_shelf()

    def _copy_clip_back(self, text: str) -> None:
        cb = QApplication.clipboard()
        if cb is not None:
            self._ignore_next_clipboard = True
            cb.setText(text)

    def _render_shelf(self) -> None:
        while self._shelf_list_layout.count() > 1:
            item = self._shelf_list_layout.takeAt(0)
            if item.widget():
                item.widget().deleteLater()

        if self._shelf_mode == "clipboard":
            clips = self.shelf_store.clips
            if not clips:
                empty = QLabel("复制任意文字后会自动记录在此", self._shelf_container)
                empty.setProperty("muted", True)
                self._shelf_list_layout.insertWidget(0, empty)
                return
            for idx, entry in enumerate(clips[:20]):
                row = QWidget(self._shelf_container)
                row.setProperty("card", True)
                rl = QHBoxLayout(row)
                rl.setContentsMargins(8, 3, 6, 3)
                rl.setSpacing(4)
                preview = entry.text.replace("\n", " ").strip()
                if len(preview) > 48:
                    preview = preview[:48] + "…"
                prefix = "📌 " if entry.pinned else ""
                copy_btn = QPushButton(f"{prefix}{preview}", row)
                copy_btn.setStyleSheet("text-align: left; border: none; background: transparent; font-size: 11px;")
                copy_btn.setCursor(Qt.CursorShape.PointingHandCursor)
                copy_btn.clicked.connect(lambda _c=False, t=entry.text: self._copy_clip_back(t))
                pin_btn = QPushButton("取消" if entry.pinned else "固定", row)
                pin_btn.setProperty("mini", True)
                pin_btn.clicked.connect(lambda _c=False, i=idx: (self.shelf_store.toggle_pin_clip(i), self._render_shelf()))
                del_btn = QPushButton("×", row)
                del_btn.setProperty("mini", True)
                del_btn.setFixedWidth(20)
                del_btn.clicked.connect(lambda _c=False, i=idx: (self.shelf_store.remove_clip(i), self._render_shelf()))
                rl.addWidget(copy_btn, 1)
                rl.addWidget(pin_btn)
                rl.addWidget(del_btn)
                self._shelf_list_layout.insertWidget(self._shelf_list_layout.count() - 1, row)
        else:
            files = self.shelf_store.files
            if not files:
                empty = QLabel("将任意文件拖放到灵动岛即可临时暂存", self._shelf_container)
                empty.setProperty("muted", True)
                self._shelf_list_layout.insertWidget(0, empty)
                return
            for raw_p in files[:20]:
                p = Path(raw_p)
                row = QWidget(self._shelf_container)
                row.setProperty("card", True)
                rl = QHBoxLayout(row)
                rl.setContentsMargins(8, 3, 6, 3)
                rl.setSpacing(4)
                open_btn = QPushButton(f"📄 {p.name}", row)
                open_btn.setToolTip(raw_p)
                open_btn.setStyleSheet("text-align: left; border: none; background: transparent; font-size: 11px;")
                open_btn.setCursor(Qt.CursorShape.PointingHandCursor)
                open_btn.clicked.connect(lambda _c=False, path=raw_p: self.shelf_store.open_file(path))
                loc_btn = QPushButton("定位", row)
                loc_btn.setProperty("mini", True)
                loc_btn.clicked.connect(lambda _c=False, path=raw_p: self.shelf_store.reveal_file(path))
                del_btn = QPushButton("×", row)
                del_btn.setProperty("mini", True)
                del_btn.setFixedWidth(20)
                del_btn.clicked.connect(lambda _c=False, path=raw_p: (self.shelf_store.remove_file(path), self._render_shelf()))
                rl.addWidget(open_btn, 1)
                rl.addWidget(loc_btn)
                rl.addWidget(del_btn)
                self._shelf_list_layout.insertWidget(self._shelf_list_layout.count() - 1, row)

    # ------------------------------------------------------------------ 5. AI 额度页
    def _build_quota_page(self) -> QWidget:
        page = QWidget(self._stack)
        lay = QVBoxLayout(page)
        lay.setContentsMargins(2, 0, 2, 0)
        lay.setSpacing(5)

        scroll = QScrollArea(page)
        scroll.setWidgetResizable(True)
        self._quota_container = QWidget(scroll)
        self._quota_list_layout = QVBoxLayout(self._quota_container)
        self._quota_list_layout.setContentsMargins(0, 0, 0, 0)
        self._quota_list_layout.setSpacing(5)
        self._quota_list_layout.addStretch(1)
        scroll.setWidget(self._quota_container)
        lay.addWidget(scroll, 1)
        return page

    def refresh_quota(self, *, live_probe: bool = False) -> None:
        if self._quota_fetching:
            return
        self._quota_fetching = True
        self._header_refresh_btn.setText("刷新中…")

        def _worker() -> None:
            items = self.quota_aggregator.collect(live_probe=live_probe)
            self._quota_loaded.emit(items)

        threading.Thread(target=_worker, name="island-quota-fetch", daemon=True).start()

    def _on_quota_loaded(self, items: list[QuotaItem]) -> None:
        self._quota_fetching = False
        self._header_refresh_btn.setText("刷新")
        self._quota_items = items
        self._render_quota()

    def _render_quota(self) -> None:
        while self._quota_list_layout.count() > 1:
            item = self._quota_list_layout.takeAt(0)
            if item.widget():
                item.widget().deleteLater()
        for q in self._quota_items:
            row = QWidget(self._quota_container)
            row.setProperty("card", True)
            rl = QHBoxLayout(row)
            rl.setContentsMargins(10, 5, 10, 5)
            left = QVBoxLayout()
            left.setSpacing(1)
            name_lbl = QLabel(q.provider, row)
            name_lbl.setStyleSheet("font-weight: 600; font-size: 12px;")
            left.addWidget(name_lbl)
            if q.detail:
                det_lbl = QLabel(q.detail, row)
                det_lbl.setProperty("muted", True)
                left.addWidget(det_lbl)
            val_lbl = QLabel(q.value, row)
            if q.low:
                val_lbl.setStyleSheet("color: #f23046; font-weight: 700; font-size: 12px;")
            else:
                val_lbl.setStyleSheet("font-weight: 700; font-size: 12px;")
            rl.addLayout(left, 1)
            rl.addWidget(val_lbl)
            self._quota_list_layout.insertWidget(self._quota_list_layout.count() - 1, row)

    # ------------------------------------------------------------------ 日程页
    def _build_calendar_page(self) -> QWidget:
        page = QWidget(self._stack)
        layout = QVBoxLayout(page)
        layout.setContentsMargins(8, 2, 8, 2)
        layout.setSpacing(4)
        top = QHBoxLayout()
        prev = QPushButton("‹", page)
        prev.setProperty("mini", True)
        prev.clicked.connect(lambda: self._shift_calendar_month(-1))
        self._calendar_title = QLabel(page)
        self._calendar_title.setAlignment(Qt.AlignmentFlag.AlignCenter)
        following = QPushButton("›", page)
        following.setProperty("mini", True)
        following.clicked.connect(lambda: self._shift_calendar_month(1))
        top.addWidget(prev)
        top.addWidget(self._calendar_title, 1)
        top.addWidget(following)
        layout.addLayout(top)
        grid_host = QWidget(page)
        self._calendar_grid = QGridLayout(grid_host)
        self._calendar_grid.setContentsMargins(0, 0, 0, 0)
        self._calendar_grid.setHorizontalSpacing(2)
        self._calendar_grid.setVerticalSpacing(1)
        layout.addWidget(grid_host, 1)
        return page

    def _shift_calendar_month(self, delta: int) -> None:
        month = self._calendar_month.month - 1 + delta
        year = self._calendar_month.year + month // 12
        self._calendar_month = _dt.date(year, month % 12 + 1, 1)
        self._render_calendar()

    def _render_calendar(self) -> None:
        grid = self._calendar_grid
        while grid.count():
            item = grid.takeAt(0)
            if item.widget():
                item.widget().deleteLater()
        day = self._calendar_month
        self._calendar_title.setText(f"{day.year} 年 {day.month} 月")
        for col, name in enumerate(("一", "二", "三", "四", "五", "六", "日")):
            header = QLabel(name, self)
            header.setAlignment(Qt.AlignmentFlag.AlignCenter)
            header.setProperty("muted", True)
            grid.addWidget(header, 0, col)
        today = _dt.date.today()
        for row, week in enumerate(_calendar.monthcalendar(day.year, day.month), 1):
            for col, number in enumerate(week):
                label = QLabel(str(number) if number else "", self)
                label.setAlignment(Qt.AlignmentFlag.AlignCenter)
                if number and (day.year, day.month, number) == (today.year, today.month, today.day):
                    label.setStyleSheet("background:#3b82f6; color:white; border-radius:6px; font-weight:700;")
                grid.addWidget(label, row, col)

    # ------------------------------------------------------------------ 无线设备页
    def _build_wireless_page(self) -> QWidget:
        page = QWidget(self._stack)
        layout = QVBoxLayout(page)
        layout.setContentsMargins(8, 2, 8, 2)
        layout.setSpacing(5)
        self._wireless_status = QLabel("正在读取设备…", page)
        self._wireless_status.setProperty("muted", True)
        layout.addWidget(self._wireless_status)
        scroll = QScrollArea(page)
        scroll.setWidgetResizable(True)
        container = QWidget(scroll)
        self._wireless_list = QVBoxLayout(container)
        self._wireless_list.setContentsMargins(0, 0, 0, 0)
        self._wireless_list.addStretch(1)
        scroll.setWidget(container)
        layout.addWidget(scroll, 1)
        return page

    def refresh_wireless(self) -> None:
        self._wireless_status.setText("正在读取 Windows 蓝牙设备…")

        def worker() -> None:
            if sys.platform != "win32":
                self._wireless_loaded.emit([])
                return
            script = (
                "Get-PnpDevice -Class Bluetooth -PresentOnly | "
                "Where-Object {$_.Status -eq 'OK'} | "
                "Select-Object -ExpandProperty FriendlyName | ConvertTo-Json -Compress"
            )
            try:
                result = subprocess.run(
                    ["powershell", "-NoProfile", "-Command", script],
                    capture_output=True, text=True, timeout=8, check=False,
                    creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
                )
                data = json.loads(result.stdout) if result.returncode == 0 and result.stdout.strip() else []
                names = [data] if isinstance(data, str) else data if isinstance(data, list) else []
                self._wireless_loaded.emit([str(name) for name in names if name][:20])
            except (OSError, ValueError, subprocess.TimeoutExpired):
                self._wireless_loaded.emit([])

        threading.Thread(target=worker, name="island-wireless-read", daemon=True).start()

    def _on_wireless_loaded(self, names: list[str]) -> None:
        while self._wireless_list.count() > 1:
            item = self._wireless_list.takeAt(0)
            if item.widget():
                item.widget().deleteLater()
        self._wireless_status.setText(f"已识别 {len(names)} 个蓝牙设备" if names else "没有读取到蓝牙设备")
        for name in names:
            label = QLabel(name, self)
            label.setProperty("card", True)
            self._wireless_list.insertWidget(self._wireless_list.count() - 1, label)

    # ------------------------------------------------------------------ 系统性能页
    def _build_performance_page(self) -> QWidget:
        page = QWidget(self._stack)
        layout = QVBoxLayout(page)
        layout.setContentsMargins(4, 2, 4, 2)
        layout.setSpacing(8)
        self._performance_top = QLabel("正在读取系统性能…", page)
        self._performance_top.setStyleSheet("font-size: 12px; font-weight: 600;")
        layout.addWidget(self._performance_top)
        self._performance_bars: dict[str, tuple[QLabel, QProgressBar]] = {}
        for key, title in (("cpu", "CPU"), ("memory", "内存"), ("disk", "磁盘"), ("gpu", "GPU")):
            row = QWidget(page)
            row.setProperty("card", True)
            line = QHBoxLayout(row)
            line.setContentsMargins(8, 5, 8, 5)
            name = QLabel(title, row)
            name.setFixedWidth(38)
            bar = QProgressBar(row)
            bar.setRange(0, 100)
            bar.setTextVisible(False)
            value = QLabel("--%", row)
            value.setFixedWidth(40)
            line.addWidget(name)
            line.addWidget(bar, 1)
            line.addWidget(value)
            layout.addWidget(row)
            self._performance_bars[key] = (value, bar)
        self._performance_network = QLabel("网络  ↓ --  ↑ --", page)
        self._performance_network.setProperty("muted", True)
        layout.addWidget(self._performance_network)
        layout.addStretch(1)
        return page

    def _render_performance(self) -> None:
        try:
            import psutil

            values = {
                "cpu": psutil.cpu_percent(interval=None),
                "memory": psutil.virtual_memory().percent,
                "disk": psutil.disk_usage(str(Path.home().anchor)).percent,
            }
            gpu_sample = getattr(self._host_island, "_gpu_sample", None)
            if gpu_sample is not None and gpu_sample.percent is not None:
                values["gpu"] = gpu_sample.percent
            for key, (label, bar) in self._performance_bars.items():
                if key not in values:
                    label.setText("--")
                    bar.setValue(0)
                    continue
                value = max(0, min(100, round(values[key])))
                label.setText(f"{value}%")
                bar.setValue(value)
            self._performance_top.setText("CPU · 内存 · 磁盘")
            counters = psutil.net_io_counters()
            now = time.monotonic()
            if counters and self._net_sample is not None:
                then, recv, sent = self._net_sample
                elapsed = max(0.001, now - then)
                down = max(0, counters.bytes_recv - recv) / elapsed / 1024
                up = max(0, counters.bytes_sent - sent) / elapsed / 1024
                self._performance_network.setText(
                    f"网络  ↓ {down:.0f} KB/s  ↑ {up:.0f} KB/s"
                )
            if counters:
                self._net_sample = (now, counters.bytes_recv, counters.bytes_sent)
        except (ImportError, OSError, ValueError):
            self._performance_top.setText("系统性能暂不可用")
