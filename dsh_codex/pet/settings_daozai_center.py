# -*- coding: utf-8 -*-
"""岛仔完整设置中心（嵌入桌宠设置侧栏「灵动岛」域）。

按岛仔原版 14 项导航分组构建（双栏布局：左侧分组导航 + 右侧圆角卡片详情）：
- 岛仔：通用 / 外观 / 位置 / 页面管理
- 功能：音乐 / 专注与健康 / 待办与置物 / 消息提醒 / 邮箱 / 日程 / AI 额度 / 天气 / 系统性能 / 无线设备
"""
from __future__ import annotations

from PySide6.QtCore import QRectF, Qt, Signal
from PySide6.QtGui import QColor, QFont, QIcon, QPainter, QPixmap
from PySide6.QtWidgets import (
    QFrame,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QPushButton,
    QScrollArea,
    QStackedWidget,
    QVBoxLayout,
    QWidget,
)

from .config import (
    DAOZAI_OPTIONAL_TABS,
    DAOZAI_QUOTA_PROVIDERS,
    _clean_daozai_island_data,
    _clean_dynamic_island_data,
    _clean_island_metrics,
)
from .island import segments as island_segments
from .settings_widgets import (
    BrowserDoubleSpinBox,
    BrowserSpinBox,
    ModernSelect,
    ToggleSwitch,
)

# 左侧 14 项导航定义：(分组, tab_id, 标题, 徽章底色, 徽章符号, 副标题)
DAOZAI_NAV_ITEMS: tuple[tuple[str, str, str, str, str, str], ...] = (
    ("岛仔", "general", "通用", "#8E8E93", "⚙", "灵动岛基础开关、交互方式与系统行为"),
    ("岛仔", "appearance", "外观", "#8B5CF6", "◐", "岛体形态、五款原生皮肤、主题色与透明度"),
    ("岛仔", "position", "位置", "#3B82F6", "▢", "停靠边缘、靠边半隐藏、果冻墙与缩放比例"),
    ("岛仔", "pages", "页面管理", "#60A5FA", "⊞", "展开面板页签开关、默认展开页与常驻信息"),
    ("功能", "music", "音乐", "#F43F5E", "♪", "Windows SMTC 媒体控制与岛上单行歌词"),
    ("功能", "focus_health", "专注与健康", "#F97316", "⏱", "番茄专注计时器、每日饮水目标与久坐提醒"),
    ("功能", "todo_shelf", "待办与置物", "#22C55E", "✓", "待办清单、文字剪贴板历史与文件临时置物架"),
    ("功能", "notifications", "消息提醒", "#3B82F6", "🔔", "微信、QQ 未读消息提醒与验证码遮罩"),
    ("功能", "mail", "邮箱", "#14B8A6", "✉", "多邮箱收信、验证码识别与自动隐藏设置"),
    ("功能", "calendar", "日程", "#F59E0B", "📅", "本机与远程日历同步及会前提醒"),
    ("功能", "quota", "AI 额度", "#10B981", "✦", "DeepSeek、WorkBuddy、Codex、Claude 等额度监控"),
    ("功能", "weather", "天气", "#38BDF8", "☀", "Open-Meteo 免费天气源、城市定位与常驻温度"),
    ("功能", "performance", "系统性能", "#0D9488", "∿", "在灵动岛常驻显示网络速率、CPU、内存与 GPU"),
    ("功能", "wireless", "无线设备", "#2563EB", "ᛒ", "查看蓝牙电量与 2.4G 接收器状态"),
)


class _SegmentedControl(QWidget):
    """岛仔风格分段胶囊选择器（如「环 + 数字 | 只显示环」、「自动 | 自定义」）。"""

    value_changed = Signal(str)

    def __init__(self, options: list[tuple[str, str]], initial: str, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self._value = str(initial)
        self._buttons: dict[str, QPushButton] = {}
        self.setObjectName("daozaiSegmented")
        self.setStyleSheet(
            "QWidget#daozaiSegmented { background: #e8eaef; border-radius: 9px; padding: 2px; }"
            "QPushButton { background: transparent; color: #5f6368; border: none;"
            " border-radius: 7px; padding: 4px 12px; font-size: 12px; font-weight: 500; }"
            "QPushButton:checked { background: #ffffff; color: #1f2328; font-weight: 600; }"
        )
        lay = QHBoxLayout(self)
        lay.setContentsMargins(2, 2, 2, 2)
        lay.setSpacing(2)
        for val, label in options:
            btn = QPushButton(label, self)
            btn.setCheckable(True)
            btn.setCursor(Qt.CursorShape.PointingHandCursor)
            btn.clicked.connect(lambda _c=False, v=val: self.set_value(v))
            self._buttons[val] = btn
            lay.addWidget(btn)
        if self._value not in self._buttons and options:
            self._value = options[0][0]
        self._sync_checks()

    def value(self) -> str:
        return self._value

    def set_value(self, val: str) -> None:
        if val not in self._buttons:
            return
        self._value = val
        self._sync_checks()
        self.value_changed.emit(val)

    def _sync_checks(self) -> None:
        for v, btn in self._buttons.items():
            btn.setChecked(v == self._value)


def _icon_badge(symbol: str, bg_hex: str, size: int = 24, radius: int = 6, font_px: int = 12) -> QLabel:
    lbl = QLabel(symbol)
    lbl.setAlignment(Qt.AlignmentFlag.AlignCenter)
    lbl.setFixedSize(size, size)
    lbl.setStyleSheet(
        f"background: {bg_hex}; color: #ffffff; border-radius: {radius}px;"
        f" font-size: {font_px}px; font-weight: 700;"
    )
    return lbl


def badge_icon(symbol: str, bg_hex: str, size: int = 20) -> QIcon:
    """绘制岛仔风格彩色圆角方形 QIcon，用于统一侧栏导航项。"""
    pm = QPixmap(size, size)
    pm.fill(Qt.GlobalColor.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(QColor(bg_hex))
    p.drawRoundedRect(QRectF(0.0, 0.0, float(size), float(size)), 5.0, 5.0)
    p.setPen(QColor("#ffffff"))
    f = QFont("Segoe UI", max(8, int(size * 0.52)))
    f.setBold(True)
    p.setFont(f)
    p.drawText(pm.rect(), Qt.AlignmentFlag.AlignCenter, symbol)
    p.end()
    return QIcon(pm)


def _make_card(parent: QWidget, rows: list[QWidget]) -> QFrame:
    card = QFrame(parent)
    card.setObjectName("daozaiCard")
    card.setStyleSheet(
        "QFrame#daozaiCard { background: #ffffff; border-radius: 14px; border: 1px solid #eceef2; }"
    )
    lay = QVBoxLayout(card)
    lay.setContentsMargins(16, 10, 16, 10)
    lay.setSpacing(0)
    for idx, row in enumerate(rows):
        if idx > 0:
            line = QFrame(card)
            line.setFixedHeight(1)
            line.setStyleSheet("background: #eef0f4; border: none;")
            lay.addWidget(line)
        lay.addWidget(row)
    return card


def _make_row(title: str, subtitle: str, control: QWidget) -> QWidget:
    w = QWidget()
    w.setStyleSheet("background: transparent;")
    lay = QHBoxLayout(w)
    lay.setContentsMargins(0, 10, 0, 10)
    lay.setSpacing(12)
    text_col = QVBoxLayout()
    text_col.setContentsMargins(0, 0, 0, 0)
    text_col.setSpacing(2)
    t = QLabel(title, w)
    t.setStyleSheet("color: #1f2328; font-size: 13px; font-weight: 600; background: transparent;")
    text_col.addWidget(t)
    if subtitle:
        s = QLabel(subtitle, w)
        s.setWordWrap(True)
        s.setStyleSheet("color: #6b7280; font-size: 11px; background: transparent;")
        text_col.addWidget(s)
    lay.addLayout(text_col, 1)
    lay.addWidget(control, 0, Qt.AlignmentFlag.AlignVCenter)
    return w


def _section_label(text: str) -> QLabel:
    lbl = QLabel(text)
    lbl.setStyleSheet("color: #6b7280; font-size: 11px; font-weight: 600; padding: 6px 2px 2px 2px;")
    return lbl


class DaozaiSettingsCenter(QWidget):
    """完整岛仔设置中心（14 项分组导航 + 原版风格详情页）。"""

    def __init__(self, config, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.config = config
        self._island_cfg = _clean_dynamic_island_data(config.get("dynamic_island", {}))
        self._dz_cfg = _clean_daozai_island_data(config.get("daozai_island", {}))
        self._metrics = set(_clean_island_metrics(config.get("island_metrics", [])))

        self._nav_buttons: dict[str, QPushButton] = {}
        self._page_indices: dict[str, int] = {}
        self._current_tab = "general"

        root = QHBoxLayout(self)
        root.setContentsMargins(0, 0, 0, 0)
        root.setSpacing(12)

        # ---- 左侧子导航栏（复刻岛仔设置红框区）----
        nav_frame = QFrame(self)
        nav_frame.setFixedWidth(164)
        nav_frame.setObjectName("daozaiSubNav")
        nav_frame.setStyleSheet(
            "QFrame#daozaiSubNav { background: #f3f4f6; border-radius: 14px; border: 1px solid #e6e8ec; }"
        )
        nav_scroll = QScrollArea(nav_frame)
        nav_scroll.setWidgetResizable(True)
        nav_scroll.setFrameShape(QFrame.Shape.NoFrame)
        nav_scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        nav_scroll.setStyleSheet("background: transparent;")

        nav_inner = QWidget(nav_scroll)
        nav_inner.setStyleSheet("background: transparent;")
        nav_lay = QVBoxLayout(nav_inner)
        nav_lay.setContentsMargins(8, 10, 8, 10)
        nav_lay.setSpacing(3)

        last_group = ""
        for group, tab_id, title, color, sym, _sub in DAOZAI_NAV_ITEMS:
            if group != last_group:
                if last_group:
                    nav_lay.addSpacing(8)
                g_lbl = QLabel(group, nav_inner)
                g_lbl.setStyleSheet("color: #8c919b; font-size: 11px; font-weight: 600; padding: 2px 6px;")
                nav_lay.addWidget(g_lbl)
                last_group = group

            btn = QPushButton(nav_inner)
            btn.setCheckable(True)
            btn.setCursor(Qt.CursorShape.PointingHandCursor)
            btn.setFixedHeight(32)
            btn.setStyleSheet(
                "QPushButton { background: transparent; border: none; border-radius: 8px; text-align: left; padding: 0 6px; }"
                "QPushButton:hover { background: rgba(0, 0, 0, 0.05); }"
                "QPushButton:checked { background: #e2e6ee; }"
            )
            bl = QHBoxLayout(btn)
            bl.setContentsMargins(6, 0, 6, 0)
            bl.setSpacing(8)
            bl.addWidget(_icon_badge(sym, color, size=20, radius=5, font_px=11))
            txt = QLabel(title, btn)
            txt.setStyleSheet("color: #1f2328; font-size: 12px; font-weight: 500; background: transparent;")
            bl.addWidget(txt, 1)
            btn.clicked.connect(lambda _c=False, tid=tab_id: self.select_tab(tid))
            self._nav_buttons[tab_id] = btn
            nav_lay.addWidget(btn)

        nav_lay.addStretch(1)
        nav_scroll.setWidget(nav_inner)
        nav_outer = QVBoxLayout(nav_frame)
        nav_outer.setContentsMargins(0, 0, 0, 0)
        if self._standalone_daozai_running():
            warning = QLabel(
                "独立岛仔正在运行。这里的设置控制主项目灵动岛；请从系统托盘退出独立岛仔，"
                "并确认主项目已通过 run.bat 启动。", nav_frame,
            )
            warning.setWordWrap(True)
            warning.setStyleSheet(
                "color:#9a3412; background:#fff7ed; border:1px solid #fed7aa;"
                "border-radius:8px; padding:8px; font-size:11px;"
            )
            nav_outer.addWidget(warning)
        nav_outer.addWidget(nav_scroll)
        root.addWidget(nav_frame)

        # ---- 右侧详情堆栈 ----
        self._stack = QStackedWidget(self)
        self._stack.setStyleSheet("background: transparent;")
        builders = {
            "general": self._build_general_page,
            "appearance": self._build_appearance_page,
            "position": self._build_position_page,
            "pages": self._build_pages_page,
            "music": self._build_music_page,
            "focus_health": self._build_focus_health_page,
            "todo_shelf": self._build_todo_shelf_page,
            "notifications": self._build_notifications_page,
            "mail": self._build_mail_page,
            "calendar": self._build_calendar_page,
            "quota": self._build_quota_page,
            "weather": self._build_weather_page,
            "performance": self._build_performance_page,
            "wireless": self._build_wireless_page,
        }
        for _group, tab_id, title, color, sym, subtitle in DAOZAI_NAV_ITEMS:
            page = self._wrap_detail_page(title, color, sym, subtitle, builders[tab_id])
            self._page_indices[tab_id] = self._stack.addWidget(page)
        root.addWidget(self._stack, 1)

        self.select_tab("general")
        self._ever_modified = False
        self._initial_snapshot = self._collect_snapshot()

    @staticmethod
    def _standalone_daozai_running() -> bool:
        """辨别屏幕上的原版岛仔，避免把独立程序误认作主项目灵动岛。"""
        try:
            import psutil
        except ImportError:
            return False
        try:
            return any(
                str(proc.info.get("name") or "").lower() == "daozai.exe"
                for proc in psutil.process_iter(["name"])
            )
        except (OSError, psutil.Error):
            return False

    def _collect_snapshot(self) -> tuple[dict, dict, tuple[str, ...]]:
        island_part = {
            "enabled": self.dz_enabled.isChecked(),
            "click_action": self.dz_click_action.value(),
            "hidden_chat": self.dz_hidden_chat.isChecked(),
            "shape": self.dz_shape.value(),
            "style": str(self.dz_skin.currentData() or "dark"),
            "opacity": float(self.dz_opacity.value()),
            "accent": str(self.dz_accent.currentData() or "blue"),
            "show_icon": self.dz_show_icon.isChecked(),
            "show_name": self.dz_show_name.isChecked(),
            "show_info": self.dz_show_info.isChecked(),
            "show_status": self.dz_show_status.isChecked(),
            "dock_edge": self.dz_dock_edge.value(),
            "edge_dock": self.dz_edge_dock.isChecked(),
            "collision_enabled": self.dz_collision.isChecked(),
            "info_mode": str(self.dz_info_mode.currentData() or "time"),
            "custom_text": self.dz_custom_text.text().strip(),
        }
        enabled_tabs = [
            tid for tid in DAOZAI_OPTIONAL_TABS if self.dz_tab_checks[tid].isChecked()
        ]
        quota_providers = [
            pid for pid in DAOZAI_QUOTA_PROVIDERS if self.dz_quota_checks[pid].isChecked()
        ]
        daozai_part = _clean_daozai_island_data({
            "clock_24h": self.dz_clock_24h.isChecked(),
            "exclude_from_capture": self.dz_capture_exclude.isChecked(),
            "auto_hide_fullscreen": self.dz_fullscreen_hide.isChecked(),
            "island_scale": int(self.dz_scale.value()),
            "oled_pixel_shift": self.dz_oled_shift.isChecked(),
            "enabled_tabs": enabled_tabs,
            "default_tab": str(self.dz_default_tab.currentData() or "overview"),
            "music_enabled": self.dz_music_enabled.isChecked(),
            "music_island_lyric": self.dz_music_lyric.isChecked(),
            "pomo_focus_minutes": int(self.dz_pomo_focus.value()),
            "pomo_break_minutes": int(self.dz_pomo_break.value()),
            "water_goal_ml": int(self.dz_water_goal.value()),
            "water_step_ml": int(self.dz_water_step.value()),
            "sit_reminder_enabled": self.dz_sit_enabled.isChecked(),
            "sit_reminder_minutes": int(self.dz_sit_min.value()),
            "clipboard_enabled": self.dz_clip_enabled.isChecked(),
            "clipboard_max_items": int(self.dz_clip_max.value()),
            "file_shelf_enabled": self.dz_shelf_enabled.isChecked(),
            "notify_enabled": self.dz_notify_enabled.isChecked(),
            "notify_wechat": self.dz_notify_wechat.isChecked(),
            "notify_qq": self.dz_notify_qq.isChecked(),
            "notify_preview_body": self.dz_notify_preview.isChecked(),
            "notify_mask_otp": self.dz_notify_mask.isChecked(),
            "mail_enabled": self.dz_mail_enabled.isChecked(),
            "mail_provider": str(self.dz_mail_provider.currentData() or "qq"),
            "mail_address": self.dz_mail_address.text().strip(),
            "mail_otp_hide_seconds": int(self.dz_mail_otp_hide.value()),
            "calendar_enabled": self.dz_cal_enabled.isChecked(),
            "calendar_source": str(self.dz_cal_source.currentData() or "local"),
            "calendar_remind_minutes": int(self.dz_cal_remind.value()),
            "quota_enabled": self.dz_quota_enabled.isChecked(),
            "quota_providers": quota_providers,
            "quota_refresh_minutes": int(self.dz_quota_refresh.value()),
            "weather_enabled": self.dz_weather_enabled.isChecked(),
            "weather_source": self.dz_weather_source.value(),
            "weather_city": self.dz_weather_city.text().strip(),
            "weather_resident": self.dz_weather_resident.isChecked(),
            "wireless_enabled": self.dz_wireless_enabled.isChecked(),
            "wireless_resident_battery": self.dz_wireless_resident.isChecked(),
            "wireless_resident_style": self.dz_wireless_style.value(),
            "wireless_resident_mode": self.dz_wireless_mode.value(),
            "wireless_power_alert": self.dz_wireless_alert.isChecked(),
        })
        metrics_part = tuple(mid for mid, chk in self.dz_metric_checks.items() if chk.isChecked())
        return island_part, daozai_part, metrics_part

    def has_changes(self) -> bool:
        if self._ever_modified or self._collect_snapshot() != self._initial_snapshot:
            self._ever_modified = True
            return True
        return False

    def select_tab(self, tab_id: str) -> None:
        if tab_id not in self._page_indices:
            return
        self._current_tab = tab_id
        for tid, btn in self._nav_buttons.items():
            btn.setChecked(tid == tab_id)
        self._stack.setCurrentIndex(self._page_indices[tab_id])

    @property
    def current_tab(self) -> str:
        return self._current_tab

    def detach_pages(self) -> list[tuple[str, str, str, str, str, QWidget]]:
        """拆出全部 14 个岛仔详情页供主设置窗统一挂载到单层侧栏（消除双层嵌套侧栏）。"""
        pages: list[tuple[str, str, str, str, str, QWidget]] = []
        for group, tab_id, title, color, sym, _sub in DAOZAI_NAV_ITEMS:
            idx = self._page_indices.get(tab_id)
            if idx is None:
                continue
            widget = self._stack.widget(idx)
            if widget is not None:
                pages.append((group, tab_id, title, color, sym, widget))
        for _g, _tid, _t, _c, _s, widget in pages:
            self._stack.removeWidget(widget)
        self.hide()
        return pages

    def _wrap_detail_page(self, title: str, color: str, sym: str, subtitle: str, builder) -> QWidget:
        scroll = QScrollArea(self._stack)
        scroll.setWidgetResizable(True)
        scroll.setFrameShape(QFrame.Shape.NoFrame)
        scroll.setStyleSheet("background: transparent;")

        container = QWidget(scroll)
        container.setStyleSheet("background: transparent;")
        lay = QVBoxLayout(container)
        lay.setContentsMargins(6, 4, 10, 16)
        lay.setSpacing(10)

        h1 = QLabel(title, container)
        h1.setStyleSheet("color: #111827; font-size: 20px; font-weight: 700; padding-bottom: 2px;")
        lay.addWidget(h1)

        # 顶部功能状态 Banner 卡片（复刻岛仔设置页顶部横幅）
        banner = QFrame(container)
        banner.setObjectName("daozaiCard")
        banner.setStyleSheet(
            "QFrame#daozaiCard { background: #ffffff; border-radius: 14px; border: 1px solid #eceef2; }"
        )
        bl = QHBoxLayout(banner)
        bl.setContentsMargins(14, 12, 14, 12)
        bl.setSpacing(12)
        bl.addWidget(_icon_badge(sym, color, size=36, radius=10, font_px=18))
        bt = QVBoxLayout()
        bt.setSpacing(2)
        b_title = QLabel(title, banner)
        b_title.setStyleSheet("color: #1f2328; font-size: 14px; font-weight: 700; background: transparent;")
        b_sub = QLabel(subtitle, banner)
        b_sub.setWordWrap(True)
        b_sub.setStyleSheet("color: #6b7280; font-size: 11px; background: transparent;")
        bt.addWidget(b_title)
        bt.addWidget(b_sub)
        bl.addLayout(bt, 1)
        lay.addWidget(banner)

        builder(container, lay)
        lay.addStretch(1)
        scroll.setWidget(container)
        return scroll

    # ------------------------------------------------------------------ 1. 通用
    def _build_general_page(self, parent: QWidget, lay: QVBoxLayout) -> None:
        self.dz_enabled = ToggleSwitch(parent)
        self.dz_enabled.setChecked(bool(self._island_cfg.get("enabled", True)))
        self.dz_click_action = _SegmentedControl(
            [("expand", "展开面板"), ("toggle_pet", "显隐桌宠")],
            str(self._island_cfg.get("click_action") or "expand"),
            parent,
        )
        self.dz_hidden_chat = ToggleSwitch(parent)
        self.dz_hidden_chat.setChecked(bool(self._island_cfg.get("hidden_chat", True)))
        self.dz_clock_24h = ToggleSwitch(parent)
        self.dz_clock_24h.setChecked(bool(self._dz_cfg.get("clock_24h", True)))
        self.dz_fullscreen_hide = ToggleSwitch(parent)
        self.dz_fullscreen_hide.setChecked(bool(self._dz_cfg.get("auto_hide_fullscreen", True)))
        self.dz_capture_exclude = ToggleSwitch(parent)
        self.dz_capture_exclude.setChecked(bool(self._dz_cfg.get("exclude_from_capture", False)))

        lay.addWidget(_section_label("基础行为"))
        lay.addWidget(_make_card(parent, [
            _make_row("启用灵动岛", "在桌面顶部常驻显示岛仔风格灵动岛，桌宠隐藏后仍可使用。", self.dz_enabled),
            _make_row("单击行为", "单击收起态灵动岛时展开多功能面板或切换桌宠显隐。", self.dz_click_action),
            _make_row("隐藏时对话气泡", "桌宠隐藏后单击灵动岛可直接弹出 AI 对话气泡。", self.dz_hidden_chat),
            _make_row("24 小时制时钟", "关闭后按 12 小时制显示时间。", self.dz_clock_24h),
            _make_row("全屏自动避让", "全屏游戏或视频时自动收起灵动岛，不遮挡画面。", self.dz_fullscreen_hide),
            _make_row("截图和录屏隐藏", "对系统截图与录屏工具隐藏灵动岛窗口。", self.dz_capture_exclude),
        ]))

    # ------------------------------------------------------------------ 2. 外观
    def _build_appearance_page(self, parent: QWidget, lay: QVBoxLayout) -> None:
        self.dz_shape = _SegmentedControl(
            [("notch", "刘海"), ("pill", "胶囊")],
            str(self._island_cfg.get("shape") or "notch"),
            parent,
        )
        self.dz_skin = ModernSelect(parent, width=168)
        for label, val in (
            ("经典黑", "dark"),
            ("奶油", "cream"),
            ("毛玻璃·浅", "glass"),
            ("毛玻璃·深", "glass_dark"),
            ("悬浮云", "cloud"),
            ("纯白", "light"),
        ):
            self.dz_skin.addItem(label, val)
        self.dz_skin.setCurrentData(str(self._island_cfg.get("style") or "dark"))

        self.dz_opacity = BrowserDoubleSpinBox(parent)
        self.dz_opacity.setRange(0.4, 1.0)
        self.dz_opacity.setSingleStep(0.05)
        self.dz_opacity.setDecimals(2)
        self.dz_opacity.setValue(float(self._island_cfg.get("opacity", 1.0)))

        self.dz_accent = ModernSelect(parent, width=168)
        for label, val in (
            ("海洋蓝", "blue"), ("草绿", "green"), ("葡萄紫", "purple"),
            ("樱花粉", "pink"), ("落日橙", "orange"),
        ):
            self.dz_accent.addItem(label, val)
        self.dz_accent.setCurrentData(str(self._island_cfg.get("accent") or "blue"))

        self.dz_show_icon = ToggleSwitch(parent)
        self.dz_show_icon.setChecked(bool(self._island_cfg.get("show_icon", True)))
        self.dz_show_name = ToggleSwitch(parent)
        self.dz_show_name.setChecked(bool(self._island_cfg.get("show_name", True)))
        self.dz_show_info = ToggleSwitch(parent)
        self.dz_show_info.setChecked(bool(self._island_cfg.get("show_info", True)))
        self.dz_show_status = ToggleSwitch(parent)
        self.dz_show_status.setChecked(bool(self._island_cfg.get("show_status", True)))

        lay.addWidget(_section_label("形态与皮肤"))
        lay.addWidget(_make_card(parent, [
            _make_row("岛体形态", "刘海带顶部外翻凹肩，胶囊为全圆角悬浮形态。", self.dz_shape),
            _make_row("岛体皮肤", "五款岛仔原生皮肤；悬浮云带跟随鼠标移动的流光光晕。", self.dz_skin),
            _make_row("背景不透明度", "调节岛体底色通透程度（0.40 ~ 1.00）。", self.dz_opacity),
            _make_row("主题强调色", "选中页签、图标底圈与状态动效的点缀色。", self.dz_accent),
        ]))
        lay.addWidget(_section_label("收起态元素"))
        lay.addWidget(_make_card(parent, [
            _make_row("显示图标", "在灵动岛左侧显示角色头像或图标。", self.dz_show_icon),
            _make_row("显示名称", "显示当前桌宠角色名称。", self.dz_show_name),
            _make_row("显示中间信息栏", "显示时间、天气、音乐或番茄倒计时。", self.dz_show_info),
            _make_row("显示代理状态灯", "右侧圆点实时指示代理已连接/未连接。", self.dz_show_status),
        ]))

    # ------------------------------------------------------------------ 3. 位置
    def _build_position_page(self, parent: QWidget, lay: QVBoxLayout) -> None:
        self.dz_dock_edge = _SegmentedControl(
            [("none", "自由"), ("top", "顶部"), ("left", "左侧"), ("right", "右侧")],
            str(self._island_cfg.get("dock_edge") or "none"),
            parent,
        )
        self.dz_edge_dock = ToggleSwitch(parent)
        self.dz_edge_dock.setChecked(bool(self._island_cfg.get("edge_dock", True)))
        self.dz_collision = ToggleSwitch(parent)
        self.dz_collision.setChecked(bool(self._island_cfg.get("collision_enabled", True)))
        self.dz_scale = BrowserSpinBox(parent)
        self.dz_scale.setRange(80, 140)
        self.dz_scale.setSingleStep(5)
        self.dz_scale.setSuffix(" %")
        self.dz_scale.setValue(int(self._dz_cfg.get("island_scale", 100)))
        self.dz_oled_shift = ToggleSwitch(parent)
        self.dz_oled_shift.setChecked(bool(self._dz_cfg.get("oled_pixel_shift", False)))

        lay.addWidget(_section_label("停靠与尺寸"))
        lay.addWidget(_make_card(parent, [
            _make_row("停靠位置", "选择自由摆放或贴靠屏幕顶部、左侧、右侧。", self.dz_dock_edge),
            _make_row("靠边半隐藏", "拖到屏幕边缘自动收成细条，鼠标靠近滑出。", self.dz_edge_dock),
            _make_row("岛体大小比例", "支持 80% ~ 140% 缩放。", self.dz_scale),
            _make_row("果冻墙碰撞", "桌宠被甩到灵动岛上会弹开，岛体产生果冻形变。", self.dz_collision),
            _make_row("OLED 像素偏移", "收起静止时沿停靠边缓慢微移像素，减轻烧屏风险。", self.dz_oled_shift),
        ]))

    # ------------------------------------------------------------------ 4. 页面管理
    def _build_pages_page(self, parent: QWidget, lay: QVBoxLayout) -> None:
        enabled = set(self._dz_cfg.get("enabled_tabs") or [])
        self.dz_tab_checks: dict[str, ToggleSwitch] = {}
        tab_rows = []
        for tid, label, desc in (
            ("music", "音乐页", "媒体播放控制与曲目歌词"),
            ("focus", "专注页", "番茄专注计时与休息切换"),
            ("water", "饮水页", "饮水进度与快速打卡"),
            ("todo", "待办页", "待办清单与完成状态"),
            ("weather", "天气页", "实况温度与未来 5 天预报"),
            ("daily", "日常页", "番茄专注、饮水打卡与待办清单"),
            ("shelf", "置物页", "剪贴板历史与文件临时置物架"),
            ("quota", "AI 额度页", "DeepSeek / WorkBuddy / Codex / Claude 等额度总览"),
            ("calendar", "日程页", "本地月份日历与日期查看"),
            ("performance", "系统性能页", "CPU、内存、磁盘、GPU 与网络实时读数"),
            ("wireless", "无线设备页", "查看 Windows 已识别的蓝牙设备"),
        ):
            t = ToggleSwitch(parent)
            t.setChecked(tid in enabled)
            self.dz_tab_checks[tid] = t
            tab_rows.append(_make_row(label, desc, t))

        self.dz_default_tab = ModernSelect(parent, width=168)
        for label, val in (
            ("概览（代理与指标）", "overview"),
            ("音乐", "music"),
            ("专注", "focus"),
            ("饮水", "water"),
            ("待办", "todo"),
            ("天气", "weather"),
            ("日常", "daily"),
            ("置物", "shelf"),
            ("AI 额度", "quota"),
            ("日程", "calendar"),
            ("系统性能", "performance"),
            ("无线设备", "wireless"),
        ):
            self.dz_default_tab.addItem(label, val)
        self.dz_default_tab.setCurrentData(str(self._dz_cfg.get("default_tab") or "overview"))

        self.dz_info_mode = ModernSelect(parent, width=168)
        for label, val in (
            ("当前时间", "time"),
            ("实时天气", "weather"),
            ("音乐播放", "music"),
            ("余额峰谷", "balance_tier"),
            ("余额数值", "balance"),
            ("自定义短文本", "custom"),
        ):
            self.dz_info_mode.addItem(label, val)
        self.dz_info_mode.setCurrentData(str(self._island_cfg.get("info_mode") or "time"))

        self.dz_custom_text = QLineEdit(parent)
        self.dz_custom_text.setFixedWidth(168)
        self.dz_custom_text.setPlaceholderText("自定义短文本内容")
        self.dz_custom_text.setText(str(self._island_cfg.get("custom_text") or ""))

        lay.addWidget(_section_label("展开面板页签"))
        lay.addWidget(_make_card(parent, tab_rows))
        lay.addWidget(_section_label("默认视图与常驻栏"))
        lay.addWidget(_make_card(parent, [
            _make_row("默认展开页签", "单击灵动岛展开时默认进入的功能页。", self.dz_default_tab),
            _make_row("收起态信息栏", "选择灵动岛收起时中间信息栏常驻显示的内容。", self.dz_info_mode),
            _make_row("自定义短文本", "信息栏选择「自定义短文本」时显示的文字。", self.dz_custom_text),
        ]))

    # ------------------------------------------------------------------ 5. 音乐
    def _build_music_page(self, parent: QWidget, lay: QVBoxLayout) -> None:
        self.dz_music_enabled = ToggleSwitch(parent)
        self.dz_music_enabled.setChecked(bool(self._dz_cfg.get("music_enabled", True)))
        self.dz_music_lyric = ToggleSwitch(parent)
        self.dz_music_lyric.setChecked(bool(self._dz_cfg.get("music_island_lyric", True)))
        lay.addWidget(_section_label("媒体与歌词"))
        lay.addWidget(_make_card(parent, [
            _make_row("启用音乐媒体会话", "自动连接 Windows SMTC（兼容网易云、QQ 音乐、Spotify、酷狗）。", self.dz_music_enabled),
            _make_row("岛上单行歌词", "听歌时在灵动岛收起态与音乐页显示当前歌词行。", self.dz_music_lyric),
        ]))

    # ------------------------------------------------------------------ 6. 专注与健康
    def _build_focus_health_page(self, parent: QWidget, lay: QVBoxLayout) -> None:
        self.dz_pomo_focus = BrowserSpinBox(parent)
        self.dz_pomo_focus.setRange(5, 90)
        self.dz_pomo_focus.setSuffix(" 分钟")
        self.dz_pomo_focus.setValue(int(self._dz_cfg.get("pomo_focus_minutes", 25)))

        self.dz_pomo_break = BrowserSpinBox(parent)
        self.dz_pomo_break.setRange(1, 30)
        self.dz_pomo_break.setSuffix(" 分钟")
        self.dz_pomo_break.setValue(int(self._dz_cfg.get("pomo_break_minutes", 5)))

        self.dz_water_goal = BrowserSpinBox(parent)
        self.dz_water_goal.setRange(500, 5000)
        self.dz_water_goal.setSingleStep(100)
        self.dz_water_goal.setSuffix(" ml")
        self.dz_water_goal.setValue(int(self._dz_cfg.get("water_goal_ml", 2000)))

        self.dz_water_step = BrowserSpinBox(parent)
        self.dz_water_step.setRange(50, 1000)
        self.dz_water_step.setSingleStep(50)
        self.dz_water_step.setSuffix(" ml")
        self.dz_water_step.setValue(int(self._dz_cfg.get("water_step_ml", 250)))

        self.dz_sit_enabled = ToggleSwitch(parent)
        self.dz_sit_enabled.setChecked(bool(self._dz_cfg.get("sit_reminder_enabled", False)))
        self.dz_sit_min = BrowserSpinBox(parent)
        self.dz_sit_min.setRange(15, 180)
        self.dz_sit_min.setSingleStep(5)
        self.dz_sit_min.setSuffix(" 分钟")
        self.dz_sit_min.setValue(int(self._dz_cfg.get("sit_reminder_minutes", 45)))

        lay.addWidget(_section_label("番茄专注"))
        lay.addWidget(_make_card(parent, [
            _make_row("专注时长", "单次专注倒计时，运行中在灵动岛常驻显示。", self.dz_pomo_focus),
            _make_row("休息时长", "专注结束后的短休时长。", self.dz_pomo_break),
        ]))
        lay.addWidget(_section_label("饮水与久坐"))
        lay.addWidget(_make_card(parent, [
            _make_row("每日饮水目标", "跨日自动归零，日常页展示进度条。", self.dz_water_goal),
            _make_row("单次喝水增量", "点击打卡按钮一次记录的饮水量。", self.dz_water_step),
            _make_row("久坐起身提醒", "连续工作超过设定时长后在岛上温和提醒。", self.dz_sit_enabled),
            _make_row("久坐提醒间隔", "每次久坐提醒的时间间隔（15 ~ 180 分钟）。", self.dz_sit_min),
        ]))

    # ------------------------------------------------------------------ 7. 待办与置物
    def _build_todo_shelf_page(self, parent: QWidget, lay: QVBoxLayout) -> None:
        self.dz_clip_enabled = ToggleSwitch(parent)
        self.dz_clip_enabled.setChecked(bool(self._dz_cfg.get("clipboard_enabled", True)))
        self.dz_clip_max = BrowserSpinBox(parent)
        self.dz_clip_max.setRange(10, 100)
        self.dz_clip_max.setSingleStep(5)
        self.dz_clip_max.setSuffix(" 条")
        self.dz_clip_max.setValue(int(self._dz_cfg.get("clipboard_max_items", 30)))
        self.dz_shelf_enabled = ToggleSwitch(parent)
        self.dz_shelf_enabled.setChecked(bool(self._dz_cfg.get("file_shelf_enabled", True)))

        lay.addWidget(_section_label("剪贴板与文件置物架"))
        lay.addWidget(_make_card(parent, [
            _make_row("自动记录文字剪贴板", "记录最近复制的文字，支持一键重新复制与置顶固定。", self.dz_clip_enabled),
            _make_row("最大保留条数", "剪贴板历史最多保存条数（10 ~ 100 条）。", self.dz_clip_max),
            _make_row("文件临时置物架", "允许将任意文件拖放到灵动岛暂存，移除不删原文件。", self.dz_shelf_enabled),
        ]))

    # ------------------------------------------------------------------ 8. 消息提醒
    def _build_notifications_page(self, parent: QWidget, lay: QVBoxLayout) -> None:
        self.dz_notify_enabled = ToggleSwitch(parent)
        self.dz_notify_enabled.setChecked(bool(self._dz_cfg.get("notify_enabled", True)))
        self.dz_notify_wechat = ToggleSwitch(parent)
        self.dz_notify_wechat.setChecked(bool(self._dz_cfg.get("notify_wechat", True)))
        self.dz_notify_qq = ToggleSwitch(parent)
        self.dz_notify_qq.setChecked(bool(self._dz_cfg.get("notify_qq", False)))
        self.dz_notify_preview = ToggleSwitch(parent)
        self.dz_notify_preview.setChecked(bool(self._dz_cfg.get("notify_preview_body", False)))
        self.dz_notify_mask = ToggleSwitch(parent)
        self.dz_notify_mask.setChecked(bool(self._dz_cfg.get("notify_mask_otp", True)))

        lay.addWidget(_section_label("通知来源与隐私"))
        lay.addWidget(_make_card(parent, [
            _make_row("开启消息提醒", "有新消息时在灵动岛边缘亮起提示图标。", self.dz_notify_enabled),
            _make_row("微信新消息提醒", "根据任务栏闪动提醒，不读取聊天正文。", self.dz_notify_wechat),
            _make_row("QQ 新消息提醒", "配合 Windows 系统通知提醒 QQ 未读消息。", self.dz_notify_qq),
            _make_row("显示通知正文预览", "默认隐藏正文保护隐私；开启后在岛上显示摘要。", self.dz_notify_preview),
            _make_row("自动遮罩验证码", "开启预览时仍自动遮罩识别出的短信/应用验证码。", self.dz_notify_mask),
        ]))

    # ------------------------------------------------------------------ 9. 邮箱
    def _build_mail_page(self, parent: QWidget, lay: QVBoxLayout) -> None:
        self.dz_mail_enabled = ToggleSwitch(parent)
        self.dz_mail_enabled.setChecked(bool(self._dz_cfg.get("mail_enabled", False)))
        self.dz_mail_provider = ModernSelect(parent, width=168)
        for label, val in (
            ("QQ 邮箱", "qq"), ("网易 163", "163"), ("网易 126", "126"),
            ("腾讯企业邮", "exmail"), ("iCloud", "icloud"), ("Gmail", "gmail"), ("自定义 IMAP", "imap"),
        ):
            self.dz_mail_provider.addItem(label, val)
        self.dz_mail_provider.setCurrentData(str(self._dz_cfg.get("mail_provider") or "qq"))
        self.dz_mail_address = QLineEdit(parent)
        self.dz_mail_address.setFixedWidth(180)
        self.dz_mail_address.setPlaceholderText("name@example.com")
        self.dz_mail_address.setText(str(self._dz_cfg.get("mail_address") or ""))
        self.dz_mail_otp_hide = _SegmentedControl(
            [("30", "30 秒"), ("60", "60 秒"), ("300", "300 秒")],
            str(self._dz_cfg.get("mail_otp_hide_seconds", 60)),
            parent,
        )

        lay.addWidget(_section_label("IMAP 邮箱与验证码"))
        lay.addWidget(_make_card(parent, [
            _make_row("开启邮箱收信", "在岛上接收来信与一键复制邮件验证码。", self.dz_mail_enabled),
            _make_row("邮箱服务商", "支持主流国内/海外邮箱及自定义 IMAP。", self.dz_mail_provider),
            _make_row("邮箱账号", "用于 IMAP 收信的邮箱地址。", self.dz_mail_address),
            _make_row("验证码自动隐藏", "识别出验证码后自动隐藏的倒计时。", self.dz_mail_otp_hide),
        ]))

    # ------------------------------------------------------------------ 10. 日程
    def _build_calendar_page(self, parent: QWidget, lay: QVBoxLayout) -> None:
        self.dz_cal_enabled = ToggleSwitch(parent)
        self.dz_cal_enabled.setChecked(bool(self._dz_cfg.get("calendar_enabled", False)))
        self.dz_cal_source = ModernSelect(parent, width=168)
        for label, val in (
            ("本机日程", "local"), ("飞书日历", "feishu"), ("钉钉日历", "dingtalk"),
            ("企业微信", "wecom"), ("CalDAV", "caldav"),
        ):
            self.dz_cal_source.addItem(label, val)
        self.dz_cal_source.setCurrentData(str(self._dz_cfg.get("calendar_source") or "local"))
        self.dz_cal_remind = BrowserSpinBox(parent)
        self.dz_cal_remind.setRange(0, 60)
        self.dz_cal_remind.setSuffix(" 分钟")
        self.dz_cal_remind.setValue(int(self._dz_cfg.get("calendar_remind_minutes", 10)))

        lay.addWidget(_section_label("日程与会议提醒"))
        lay.addWidget(_make_card(parent, [
            _make_row("开启日程模块", "在灵动岛查看当日时间线与会议提醒。", self.dz_cal_enabled),
            _make_row("日程数据源", "支持本机日程或接入飞书、钉钉、企业微信、CalDAV。", self.dz_cal_source),
            _make_row("会前提前提醒", "会议开始前在灵动岛弹出提醒（0 表示不提前）。", self.dz_cal_remind),
        ]))

    # ------------------------------------------------------------------ 11. AI 额度
    def _build_quota_page(self, parent: QWidget, lay: QVBoxLayout) -> None:
        self.dz_quota_enabled = ToggleSwitch(parent)
        self.dz_quota_enabled.setChecked(bool(self._dz_cfg.get("quota_enabled", True)))
        self.dz_quota_refresh = BrowserSpinBox(parent)
        self.dz_quota_refresh.setRange(1, 60)
        self.dz_quota_refresh.setSuffix(" 分钟")
        self.dz_quota_refresh.setValue(int(self._dz_cfg.get("quota_refresh_minutes", 5)))

        active_p = set(self._dz_cfg.get("quota_providers") or [])
        self.dz_quota_checks: dict[str, ToggleSwitch] = {}
        p_rows = []
        for pid, label in (
            ("deepseek", "DeepSeek 余额"),
            ("workbuddy", "WorkBuddy 积分"),
            ("gpt", "Codex / GPT 额度"),
            ("claude", "Claude 用量"),
            ("gemini", "Gemini 额度"),
            ("glm", "GLM Coding Plan"),
        ):
            t = ToggleSwitch(parent)
            t.setChecked(pid in active_p)
            self.dz_quota_checks[pid] = t
            p_rows.append(_make_row(label, f"在灵动岛「额度」页展示 {label}。", t))

        lay.addWidget(_section_label("额度监控"))
        lay.addWidget(_make_card(parent, [
            _make_row("开启 AI 额度面板", "抬眼查看本机各 AI 订阅额度与 API 余额。", self.dz_quota_enabled),
            _make_row("自动刷新间隔", "后台轮询刷新间隔（1 ~ 60 分钟）。", self.dz_quota_refresh),
        ]))
        lay.addWidget(_section_label("已启用的服务"))
        lay.addWidget(_make_card(parent, p_rows))

    # ------------------------------------------------------------------ 12. 天气
    def _build_weather_page(self, parent: QWidget, lay: QVBoxLayout) -> None:
        self.dz_weather_enabled = ToggleSwitch(parent)
        self.dz_weather_enabled.setChecked(bool(self._dz_cfg.get("weather_enabled", True)))
        self.dz_weather_source = _SegmentedControl(
            [("open_meteo", "Open-Meteo（免费）"), ("qweather", "和风天气")],
            str(self._dz_cfg.get("weather_source") or "open_meteo"),
            parent,
        )
        self.dz_weather_city = QLineEdit(parent)
        self.dz_weather_city.setFixedWidth(168)
        self.dz_weather_city.setPlaceholderText("留空自动定位")
        self.dz_weather_city.setText(str(self._dz_cfg.get("weather_city") or ""))
        self.dz_weather_resident = ToggleSwitch(parent)
        self.dz_weather_resident.setChecked(bool(self._dz_cfg.get("weather_resident", True)))

        lay.addWidget(_section_label("天气源与定位"))
        lay.addWidget(_make_card(parent, [
            _make_row("开启天气模块", "每 15 分钟自动更新实况与未来 5 天预报，断网保留缓存。", self.dz_weather_enabled),
            _make_row("天气数据源", "Open-Meteo 免费免密钥，也可选配和风天气。", self.dz_weather_source),
            _make_row("默认城市", "填写城市名（中英文均可），留空自动按网络定位。", self.dz_weather_city),
            _make_row("收起态常驻天气", "在灵动岛信息栏选择「实时天气」时展示温度图标。", self.dz_weather_resident),
        ]))

    # ------------------------------------------------------------------ 13. 系统性能
    def _build_performance_page(self, parent: QWidget, lay: QVBoxLayout) -> None:
        self.dz_metric_checks: dict[str, ToggleSwitch] = {}
        rows = []
        for mid, label, desc in (
            (island_segments.NETWORK, "网络速率与延迟", "显示 ↓下行 / ↑上行速率与实时延迟"),
            (island_segments.CPU, "CPU 占用", "1 秒一次后台采样，关闭零开销"),
            (island_segments.MEM, "内存占用", "显示系统内存使用百分比"),
            (island_segments.GPU, "GPU 占用", "显示当前最忙 GPU 引擎负载"),
            (island_segments.FPS, "游戏帧率（FPS）", "监控前台游戏或指定进程帧率"),
        ):
            t = ToggleSwitch(parent)
            t.setChecked(mid in self._metrics)
            self.dz_metric_checks[mid] = t
            rows.append(_make_row(label, desc, t))

        lay.addWidget(_section_label("岛上硬件与网络指标"))
        lay.addWidget(_make_card(parent, rows))

    # ------------------------------------------------------------------ 14. 无线设备
    def _build_wireless_page(self, parent: QWidget, lay: QVBoxLayout) -> None:
        self.dz_wireless_enabled = ToggleSwitch(parent)
        self.dz_wireless_enabled.setChecked(bool(self._dz_cfg.get("wireless_enabled", True)))
        self.dz_wireless_resident = ToggleSwitch(parent)
        self.dz_wireless_resident.setChecked(bool(self._dz_cfg.get("wireless_resident_battery", True)))
        self.dz_wireless_style = _SegmentedControl(
            [("ring_num", "环 + 数字"), ("ring_only", "只显示环")],
            str(self._dz_cfg.get("wireless_resident_style") or "ring_num"),
            parent,
        )
        self.dz_wireless_mode = _SegmentedControl(
            [("auto", "自动"), ("custom", "自定义")],
            str(self._dz_cfg.get("wireless_resident_mode") or "auto"),
            parent,
        )
        self.dz_wireless_alert = ToggleSwitch(parent)
        self.dz_wireless_alert.setChecked(bool(self._dz_cfg.get("wireless_power_alert", True)))

        lay.addWidget(_section_label("岛上常驻"))
        lay.addWidget(_make_card(parent, [
            _make_row("启用无线设备监控", "查看蓝牙设备电量与 2.4G 接收器状态。", self.dz_wireless_enabled),
            _make_row("无线设备电量", "收起时显示，最多两台。", self.dz_wireless_resident),
            _make_row("常驻样式", "显示电量环和百分比，或只显示紧凑电量环。", self.dz_wireless_style),
            _make_row("常驻设备", "自动挑电量最低的设备常驻，或自定义设备。", self.dz_wireless_mode),
        ]))
        lay.addWidget(_section_label("电量提醒"))
        lay.addWidget(_make_card(parent, [
            _make_row("岛上提示", "接上电源、充满或电量偏低时在灵动岛提醒。", self.dz_wireless_alert),
        ]))

    # ------------------------------------------------------------------ 保存回配置
    def save_to_config(self, config) -> None:
        """将 14 个标签页的全部设置写回 ``dynamic_island``、``daozai_island`` 与 ``island_metrics``。"""
        existing_island = dict(config.get("dynamic_island", {}) or {})
        existing_island.update({
            "enabled": self.dz_enabled.isChecked(),
            "click_action": self.dz_click_action.value(),
            "hidden_chat": self.dz_hidden_chat.isChecked(),
            "shape": self.dz_shape.value(),
            "style": str(self.dz_skin.currentData() or "dark"),
            "opacity": float(self.dz_opacity.value()),
            "accent": str(self.dz_accent.currentData() or "blue"),
            "show_icon": self.dz_show_icon.isChecked(),
            "show_name": self.dz_show_name.isChecked(),
            "show_info": self.dz_show_info.isChecked(),
            "show_status": self.dz_show_status.isChecked(),
            "dock_edge": self.dz_dock_edge.value(),
            "edge_dock": self.dz_edge_dock.isChecked(),
            "collision_enabled": self.dz_collision.isChecked(),
            "info_mode": str(self.dz_info_mode.currentData() or "time"),
            "custom_text": self.dz_custom_text.text().strip(),
        })
        config.set("dynamic_island", _clean_dynamic_island_data(existing_island))

        enabled_tabs = [
            tid for tid in DAOZAI_OPTIONAL_TABS if self.dz_tab_checks[tid].isChecked()
        ]
        quota_providers = [
            pid for pid in DAOZAI_QUOTA_PROVIDERS if self.dz_quota_checks[pid].isChecked()
        ]
        daozai_payload = _clean_daozai_island_data({
            "clock_24h": self.dz_clock_24h.isChecked(),
            "exclude_from_capture": self.dz_capture_exclude.isChecked(),
            "auto_hide_fullscreen": self.dz_fullscreen_hide.isChecked(),
            "island_scale": int(self.dz_scale.value()),
            "oled_pixel_shift": self.dz_oled_shift.isChecked(),
            "enabled_tabs": enabled_tabs,
            "default_tab": str(self.dz_default_tab.currentData() or "overview"),
            "music_enabled": self.dz_music_enabled.isChecked(),
            "music_island_lyric": self.dz_music_lyric.isChecked(),
            "pomo_focus_minutes": int(self.dz_pomo_focus.value()),
            "pomo_break_minutes": int(self.dz_pomo_break.value()),
            "water_goal_ml": int(self.dz_water_goal.value()),
            "water_step_ml": int(self.dz_water_step.value()),
            "sit_reminder_enabled": self.dz_sit_enabled.isChecked(),
            "sit_reminder_minutes": int(self.dz_sit_min.value()),
            "clipboard_enabled": self.dz_clip_enabled.isChecked(),
            "clipboard_max_items": int(self.dz_clip_max.value()),
            "file_shelf_enabled": self.dz_shelf_enabled.isChecked(),
            "notify_enabled": self.dz_notify_enabled.isChecked(),
            "notify_wechat": self.dz_notify_wechat.isChecked(),
            "notify_qq": self.dz_notify_qq.isChecked(),
            "notify_preview_body": self.dz_notify_preview.isChecked(),
            "notify_mask_otp": self.dz_notify_mask.isChecked(),
            "mail_enabled": self.dz_mail_enabled.isChecked(),
            "mail_provider": str(self.dz_mail_provider.currentData() or "qq"),
            "mail_address": self.dz_mail_address.text().strip(),
            "mail_otp_hide_seconds": int(self.dz_mail_otp_hide.value()),
            "calendar_enabled": self.dz_cal_enabled.isChecked(),
            "calendar_source": str(self.dz_cal_source.currentData() or "local"),
            "calendar_remind_minutes": int(self.dz_cal_remind.value()),
            "quota_enabled": self.dz_quota_enabled.isChecked(),
            "quota_providers": quota_providers,
            "quota_refresh_minutes": int(self.dz_quota_refresh.value()),
            "weather_enabled": self.dz_weather_enabled.isChecked(),
            "weather_source": self.dz_weather_source.value(),
            "weather_city": self.dz_weather_city.text().strip(),
            "weather_resident": self.dz_weather_resident.isChecked(),
            "wireless_enabled": self.dz_wireless_enabled.isChecked(),
            "wireless_resident_battery": self.dz_wireless_resident.isChecked(),
            "wireless_resident_style": self.dz_wireless_style.value(),
            "wireless_resident_mode": self.dz_wireless_mode.value(),
            "wireless_power_alert": self.dz_wireless_alert.isChecked(),
        })
        config.set("daozai_island", daozai_payload)

        # 同步系统性能指标到 island_metrics（保留原有顺序，勾选新增追尾、取消移除）
        existing_metrics = list(_clean_island_metrics(config.get("island_metrics", [])))
        covered = set(self.dz_metric_checks.keys())
        checked = {mid for mid, chk in self.dz_metric_checks.items() if chk.isChecked()}
        kept = [m for m in existing_metrics if m not in covered or m in checked]
        for mid in self.dz_metric_checks:
            if mid in checked and mid not in kept:
                kept.append(mid)
        config.set("island_metrics", kept)
        self._initial_snapshot = self._collect_snapshot()
