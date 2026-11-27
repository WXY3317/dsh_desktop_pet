# -*- coding: utf-8 -*-
"""设置页「岛仔功能与日常」控件创建、行装配与保存。

归属「桌面组件」域，与 ``settings_network.py`` 同款模式：
- 控件与 SettingRow 全部在本模块构建，保持 ``modern_settings_dialog.py`` 精简；
- 保存时写入 ``config["daozai_island"]``，主进程 ``DynamicIsland.refresh_from_config()``
  实时热同步页签显隐、默认展开页、天气城市、番茄专注时长、饮水目标与剪贴板监听开关。
"""
from __future__ import annotations

from PySide6.QtWidgets import QLineEdit

from . import feature_activation
from .config import DAOZAI_OPTIONAL_TABS, _clean_daozai_island_data
from .settings_widgets import (
    BrowserSpinBox,
    ModernSelect,
    SettingRow,
    ToggleSwitch,
)

_TAB_TOGGLE_SPECS: tuple[tuple[str, str, str, str], ...] = (
    ("music", "daozai_tab_music", "岛仔页签 · 音乐", "在灵动岛展开面板显示音乐播放控制（Windows SMTC 切歌与暂停）。"),
    ("focus", "daozai_tab_focus", "岛仔页签 · 专注", "番茄专注计时与休息切换。"),
    ("water", "daozai_tab_water", "岛仔页签 · 饮水", "饮水进度与快速打卡。"),
    ("todo", "daozai_tab_todo", "岛仔页签 · 待办", "待办清单与完成状态。"),
    ("weather", "daozai_tab_weather", "岛仔页签 · 天气", "在灵动岛展开面板显示 Open-Meteo 实时天气与未来 5 天预报。"),
    ("daily", "daozai_tab_daily", "岛仔页签 · 日常", "在灵动岛展开面板显示番茄专注、饮水打卡与待办清单。"),
    ("shelf", "daozai_tab_shelf", "岛仔页签 · 置物", "在灵动岛展开面板显示文字剪贴板历史与文件临时置物架。"),
    ("quota", "daozai_tab_quota", "岛仔页签 · 额度", "在灵动岛展开面板聚合展示 DeepSeek / WorkBuddy / Codex / Claude 等 AI 额度。"),
    ("performance", "daozai_tab_performance", "岛仔页签 · 性能", "在灵动岛展开面板显示系统性能读数。"),
    ("calendar", "daozai_tab_calendar", "岛仔页签 · 日程", "查看本地月份日历。"),
    ("wireless", "daozai_tab_wireless", "岛仔页签 · 无线设备", "查看 Windows 已识别的蓝牙设备。"),
)

_DEFAULT_TAB_LABELS: tuple[tuple[str, str], ...] = (
    ("overview", "概览（代理与指标）"),
    ("music", "音乐"),
    ("focus", "专注"),
    ("water", "饮水"),
    ("todo", "待办"),
    ("performance", "系统性能"),
    ("calendar", "日程"),
    ("wireless", "无线设备"),
    ("weather", "天气"),
    ("daily", "日常（番茄/饮水/待办）"),
    ("shelf", "置物（剪贴板/文件）"),
    ("quota", "AI 额度"),
)


def build_daozai_rows(dialog) -> list[SettingRow]:
    """构建岛仔功能设置控件并返回 SettingRow 列表。"""
    cfg = _clean_daozai_island_data(dialog.config.get("daozai_island", {}))
    enabled_tabs = set(cfg.get("enabled_tabs") or [])

    rows: list[SettingRow] = []
    dialog.daozai_tab_checks = {}
    for tab_id, row_key, label, hint in _TAB_TOGGLE_SPECS:
        toggle = ToggleSwitch(dialog)
        toggle.setChecked(tab_id in enabled_tabs)
        dialog.daozai_tab_checks[tab_id] = toggle
        rows.append(SettingRow(row_key, label, hint, toggle))

    dialog.daozai_default_tab_select = ModernSelect(dialog, width=180)
    for value, label in _DEFAULT_TAB_LABELS:
        dialog.daozai_default_tab_select.addItem(label, value)
    dialog.daozai_default_tab_select.setCurrentData(str(cfg.get("default_tab") or "overview"))
    rows.append(
        SettingRow(
            "daozai_default_tab",
            "默认展开页签",
            "单击灵动岛展开卡片时默认打开的功能页（若该页签已关闭则回退到概览）。",
            dialog.daozai_default_tab_select,
        )
    )

    dialog.daozai_weather_city_edit = QLineEdit(dialog)
    dialog.daozai_weather_city_edit.setFixedWidth(180)
    dialog.daozai_weather_city_edit.setPlaceholderText("留空自动定位")
    dialog.daozai_weather_city_edit.setText(str(cfg.get("weather_city") or ""))
    rows.append(
        SettingRow(
            "daozai_weather_city",
            "天气默认城市",
            "填写城市名（中英文均可，如「上海」）；留空则按网络自动定位。",
            dialog.daozai_weather_city_edit,
        )
    )

    dialog.daozai_pomo_focus_spin = BrowserSpinBox(dialog)
    dialog.daozai_pomo_focus_spin.setRange(5, 90)
    dialog.daozai_pomo_focus_spin.setSuffix(" 分钟")
    dialog.daozai_pomo_focus_spin.setValue(int(cfg.get("pomo_focus_minutes", 25)))
    rows.append(
        SettingRow(
            "daozai_pomo_focus",
            "番茄专注时长",
            "单次专注倒计时长度（5~90 分钟），运行中会在灵动岛胶囊实时显示。",
            dialog.daozai_pomo_focus_spin,
        )
    )

    dialog.daozai_pomo_break_spin = BrowserSpinBox(dialog)
    dialog.daozai_pomo_break_spin.setRange(1, 30)
    dialog.daozai_pomo_break_spin.setSuffix(" 分钟")
    dialog.daozai_pomo_break_spin.setValue(int(cfg.get("pomo_break_minutes", 5)))
    rows.append(
        SettingRow(
            "daozai_pomo_break",
            "番茄休息时长",
            "专注结束后的休息倒计时长度（1~30 分钟）。",
            dialog.daozai_pomo_break_spin,
        )
    )

    dialog.daozai_water_goal_spin = BrowserSpinBox(dialog)
    dialog.daozai_water_goal_spin.setRange(500, 5000)
    dialog.daozai_water_goal_spin.setSingleStep(100)
    dialog.daozai_water_goal_spin.setSuffix(" ml")
    dialog.daozai_water_goal_spin.setValue(int(cfg.get("water_goal_ml", 2000)))
    rows.append(
        SettingRow(
            "daozai_water_goal",
            "每日饮水目标",
            "日常页饮水打卡的每日目标量（500~5000 ml），跨日自动归零。",
            dialog.daozai_water_goal_spin,
        )
    )

    dialog.daozai_water_step_spin = BrowserSpinBox(dialog)
    dialog.daozai_water_step_spin.setRange(50, 1000)
    dialog.daozai_water_step_spin.setSingleStep(50)
    dialog.daozai_water_step_spin.setSuffix(" ml")
    dialog.daozai_water_step_spin.setValue(int(cfg.get("water_step_ml", 250)))
    rows.append(
        SettingRow(
            "daozai_water_step",
            "单次喝水增量",
            "点击日常页喝水打卡按钮时每次记录的饮水量（50~1000 ml）。",
            dialog.daozai_water_step_spin,
        )
    )

    dialog.daozai_clipboard_enabled_check = ToggleSwitch(dialog)
    dialog.daozai_clipboard_enabled_check.setChecked(bool(cfg.get("clipboard_enabled", True)))
    rows.append(
        SettingRow(
            "daozai_clipboard_enabled",
            "自动记录剪贴板历史",
            "开启后自动记录最近复制的文字到「置物」页，可一键重新复制或固定；关闭可保护隐私。",
            dialog.daozai_clipboard_enabled_check,
        )
    )

    dialog.daozai_clipboard_max_spin = BrowserSpinBox(dialog)
    dialog.daozai_clipboard_max_spin.setRange(10, 100)
    dialog.daozai_clipboard_max_spin.setSingleStep(5)
    dialog.daozai_clipboard_max_spin.setSuffix(" 条")
    dialog.daozai_clipboard_max_spin.setValue(int(cfg.get("clipboard_max_items", 30)))
    rows.append(
        SettingRow(
            "daozai_clipboard_max",
            "剪贴板最大保留条数",
            "剪贴板历史最多保留的记录数量（10~100 条），置顶条目优先保留。",
            dialog.daozai_clipboard_max_spin,
        )
    )

    return rows


def save_daozai_settings(dialog) -> None:
    """将岛仔功能设置写回 ``dialog.config['daozai_island']``。"""
    if not hasattr(dialog, "daozai_tab_checks"):
        return
    if not feature_activation.is_active("dynamic_island"):
        return
    enabled_tabs = [
        tab_id
        for tab_id in DAOZAI_OPTIONAL_TABS
        if dialog.daozai_tab_checks[tab_id].isChecked()
    ]
    payload = _clean_daozai_island_data(
        {
            "enabled_tabs": enabled_tabs,
            "default_tab": str(dialog.daozai_default_tab_select.currentData() or "overview"),
            "weather_city": dialog.daozai_weather_city_edit.text().strip(),
            "pomo_focus_minutes": int(dialog.daozai_pomo_focus_spin.value()),
            "pomo_break_minutes": int(dialog.daozai_pomo_break_spin.value()),
            "water_goal_ml": int(dialog.daozai_water_goal_spin.value()),
            "water_step_ml": int(dialog.daozai_water_step_spin.value()),
            "clipboard_enabled": dialog.daozai_clipboard_enabled_check.isChecked(),
            "clipboard_max_items": int(dialog.daozai_clipboard_max_spin.value()),
        }
    )
    dialog.config.set("daozai_island", payload)
