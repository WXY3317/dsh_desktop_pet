# -*- coding: utf-8 -*-
"""设置页「接入 AI」：CrossPet 风格的钩子接入 / 换装跟随。

对话框只做三处接线：控件创建、域导航挂页、保存委托（与文件识别同规）。
接入动作直接调 ``crosspet_integrate`` → ``crosspet/tools/integrate.py``。
"""
from __future__ import annotations

import logging

from PySide6.QtCore import Qt, QThread, Signal
from PySide6.QtWidgets import (
    QFrame,
    QHBoxLayout,
    QLabel,
    QMessageBox,
    QPushButton,
    QVBoxLayout,
    QWidget,
)

from . import crosspet_integrate as integrate
from .settings_widgets import SettingRow, SettingsSection, ToggleSwitch

log = logging.getLogger(__name__)

INFO_LINE = (
    "把本机的 Claude Code / Codex / Cursor 等接到桌宠：点「接入」写入 CrossPet 钩子，"
    "AI 干活时她会换装、跟工具换姿态、名牌显示额度。撤销只删 CrossPet 自己的条目。"
    "Codex 接入后需在 CLI 里用 /hooks 信任一次；Cursor / 多数工具要新开会话才生效。"
)


def _format_follow_diag() -> str:
    """最近一次跟随快照 + 额度探针状态（只读）。"""
    try:
        from .crosspet_follow import follow_diagnostics
        from .crosspet_quota import prober_status

        d = follow_diagnostics()
        q = prober_status()
    except Exception:
        return "跟随尚未启动，或诊断模块不可用。"
    if not d:
        return "还没有读到跟随状态。请先接入 AI 并让它干点活（读文件 / 跑命令）。"
    cid = d.get("character") or d.get("name") or "-"
    pose = d.get("pose") or "-"
    fx = d.get("fx_pose") or pose
    tool = d.get("tool") or "-"
    quota = d.get("quota") or "-"
    age = d.get("age_sec")
    age_s = f"{age:.0f}s 前" if isinstance(age, (int, float)) else "-"
    host = d.get("foreground_host") or "-"
    lines = [
        f"角色 {cid} · 姿态 {pose}"
        + (f"（特效 {fx}）" if fx and fx != pose else "")
        + f" · 工具 {tool}",
        f"状态年龄 {age_s} · 前台宿主 {host}",
        f"名牌额度：{quota}",
    ]
    if q:
        bits = []
        if q.get("deepseek"):
            bits.append("DeepSeek 已写入")
        if q.get("gpt"):
            bits.append("GPT 已写入")
        if q.get("codex_bin"):
            bits.append(f"Codex={q['codex_bin']}")
        if bits:
            lines.append("探针：" + " · ".join(bits))
        elif q.get("at"):
            lines.append("探针已跑过，本轮未写入额度（未登录 / 无 Key / 无 CLI 时正常）")
    return "\n".join(lines)


class _IntegrateWorker(QThread):
    finished_ok = Signal(object)  # IntegrateResult

    def __init__(self, action: str, target: str, parent=None):
        super().__init__(parent)
        self.action = action
        self.target = target

    def run(self) -> None:
        if self.action == "install":
            result = integrate.install(self.target)
        else:
            result = integrate.uninstall(self.target)
        self.finished_ok.emit(result)


class IntegrationCard(QFrame):
    """一行接入卡：名称 / 说明 / 状态标签 / 接入|更新 / 撤销。"""

    def __init__(self, parent=None):
        super().__init__(parent)
        self.setObjectName("aiIntegrateCard")
        self.target_id = ""
        self._busy = False

        outer = QHBoxLayout(self)
        outer.setContentsMargins(14, 12, 14, 12)
        outer.setSpacing(12)

        main = QVBoxLayout()
        main.setContentsMargins(0, 0, 0, 0)
        main.setSpacing(4)
        self.title = QLabel("", self)
        self.title.setObjectName("settingLabel")
        main.addWidget(self.title)
        self.detail = QLabel("", self)
        self.detail.setObjectName("settingHint")
        self.detail.setWordWrap(True)
        main.addWidget(self.detail)
        outer.addLayout(main, 1)

        right = QHBoxLayout()
        right.setContentsMargins(0, 0, 0, 0)
        right.setSpacing(8)
        self.tag = QLabel("", self)
        self.tag.setObjectName("settingHint")
        self.tag.setMinimumWidth(88)
        self.tag.setAlignment(Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter)
        right.addWidget(self.tag)
        self.install_btn = QPushButton("接入", self)
        self.install_btn.setObjectName("settingsActionButton")
        self.install_btn.setCursor(Qt.CursorShape.PointingHandCursor)
        right.addWidget(self.install_btn)
        self.revoke_btn = QPushButton("撤销", self)
        self.revoke_btn.setObjectName("settingsActionButton")
        self.revoke_btn.setCursor(Qt.CursorShape.PointingHandCursor)
        right.addWidget(self.revoke_btn)
        outer.addLayout(right)

        self.install_btn.clicked.connect(self._on_install)
        self.revoke_btn.clicked.connect(self._on_revoke)
        self._worker: _IntegrateWorker | None = None
        self._on_done = None  # callable

    def set_on_done(self, callback) -> None:
        self._on_done = callback

    def apply_status(self, status: integrate.IntegrationStatus) -> None:
        self.target_id = status.id
        self.title.setText(status.label)
        self.detail.setText(status.detail or "")
        self.detail.setVisible(bool(status.detail))
        warn = status.tip_kind in ("update", "restart", "never")
        self.detail.setProperty("warnHint", warn)
        self.detail.style().unpolish(self.detail)
        self.detail.style().polish(self.detail)
        self.tag.setText(status.status_tag)
        ok = status.installed and status.tip_kind is None
        self.tag.setStyleSheet(
            "color: #1a7f37; font-weight: 600;" if ok else
            ("color: #b54708; font-weight: 600;" if warn else "color: #5f6368;")
        )
        self.install_btn.setText("更新" if status.installed else "接入")
        self.revoke_btn.setEnabled(status.installed and not self._busy)
        self.install_btn.setEnabled(not self._busy)

    def _set_busy(self, busy: bool) -> None:
        self._busy = busy
        self.install_btn.setEnabled(not busy)
        self.revoke_btn.setEnabled(not busy and self.revoke_btn.isEnabled())

    def _on_install(self) -> None:
        self._start("install")

    def _on_revoke(self) -> None:
        self._start("uninstall")

    def _start(self, action: str) -> None:
        if self._busy or not self.target_id:
            return
        self._set_busy(True)
        verb = "接入" if action == "install" else "撤销"
        self.tag.setText(f"正在{verb}…")
        self._worker = _IntegrateWorker(action, self.target_id, self)
        self._worker.finished_ok.connect(self._finished)
        self._worker.start()

    def _finished(self, result: integrate.IntegrateResult) -> None:
        self._set_busy(False)
        title = "已接入" if result.action == "install" and result.ok else (
            "已撤销" if result.action == "uninstall" and result.ok else "没有完成"
        )
        if "没找到" in (result.output or ""):
            title = "没有接入：没找到这个 AI 的配置"
        parent = self.window()
        QMessageBox.information(parent, title, result.output or title)
        if callable(self._on_done):
            self._on_done()


class AiIntegratePage(QWidget):
    """「接入 AI」域整页内容。"""

    def __init__(self, dialog, parent=None):
        super().__init__(parent)
        self.dialog = dialog
        layout = QVBoxLayout(self)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.setSpacing(18)

        tip = QLabel(INFO_LINE, self)
        tip.setObjectName("settingHint")
        tip.setWordWrap(True)
        layout.addWidget(tip)

        # 主开关 + CrossPet 换装（从旧 Agent 联动挪过来）
        auto_rows = []
        if getattr(dialog, "ai_autostart_check", None) is not None:
            auto_rows.append(
                SettingRow(
                    "ai_autostart",
                    "AI 开始工作时自动出现",
                    "接入的 AI 开始干活时，桌宠若被隐藏会自己出来；"
                    "从菜单退出后，要等重新打开 AI 或重启电脑才会再自己出现。"
                    "（与 CrossPet 共用同一开关文件）",
                    dialog.ai_autostart_check,
                )
            )
        follow_rows = []
        if getattr(dialog, "crosspet_follow_check", None) is not None:
            follow_rows = [
                SettingRow(
                    "crosspet_follow_character",
                    "按 Agent 换装（CrossPet）",
                    "跟着当前 AI / 前台宿主换成 Claude、GPT、Grok 等立绘；DeepSeek 仍用肥鱼动画。",
                    dialog.crosspet_follow_check,
                ),
                SettingRow(
                    "crosspet_follow_apps",
                    "跟着前台 AI 换人",
                    "切到 Cursor / Codex / Claude 等窗口时优先换成对应角色。",
                    dialog.crosspet_follow_apps_check,
                ),
                SettingRow(
                    "crosspet_follow_events",
                    "跟着干活事件换人",
                    "后台 Agent 在干活时也可以把她换成正在干活的那家（前台 AI 优先）。",
                    dialog.crosspet_follow_events_check,
                ),
                SettingRow(
                    "crosspet_show_gpt_quota",
                    "显示 GPT 额度",
                    "换装到 GPT / ChatGPT / Codex 时，在脚下显示额度（如「今日剩余 xx% ｜ 本周剩余 xx%」）。"
                    "默认关闭；不显示角色名，只显示额度一行。需本机能查到 Codex 额度。",
                    dialog.crosspet_show_gpt_quota_check,
                ),
            ]
        if auto_rows:
            layout.addWidget(SettingsSection("自动出现", auto_rows, self))
        if follow_rows:
            layout.addWidget(SettingsSection("换装跟随", follow_rows, self))
        self.follow_rows = list(follow_rows)
        self.auto_rows = list(auto_rows)

        diag_head = QHBoxLayout()
        diag_head.setContentsMargins(0, 0, 0, 0)
        diag_title = QLabel("跟随自检", self)
        diag_title.setObjectName("sectionTitle")
        diag_head.addWidget(diag_title, 1)
        self.diag_refresh_btn = QPushButton("刷新自检", self)
        self.diag_refresh_btn.setCursor(Qt.CursorShape.PointingHandCursor)
        self.diag_refresh_btn.clicked.connect(self.refresh_diag)
        diag_head.addWidget(self.diag_refresh_btn)
        layout.addLayout(diag_head)
        self.diag_label = QLabel("", self)
        self.diag_label.setObjectName("settingHint")
        self.diag_label.setWordWrap(True)
        layout.addWidget(self.diag_label)
        self.refresh_diag()

        head = QHBoxLayout()
        head.setContentsMargins(0, 0, 0, 0)
        title = QLabel("接入列表", self)
        title.setObjectName("sectionTitle")
        head.addWidget(title, 1)
        self.refresh_btn = QPushButton("刷新状态", self)
        self.refresh_btn.setCursor(Qt.CursorShape.PointingHandCursor)
        self.refresh_btn.clicked.connect(self.refresh)
        head.addWidget(self.refresh_btn)
        layout.addLayout(head)

        self.list_host = QWidget(self)
        self.list_layout = QVBoxLayout(self.list_host)
        self.list_layout.setContentsMargins(0, 0, 0, 0)
        self.list_layout.setSpacing(8)
        layout.addWidget(self.list_host)
        layout.addStretch(1)

        self._cards: list[IntegrationCard] = []
        self.refresh()

    def claimed_rows(self) -> list[SettingRow]:
        return list(self.auto_rows) + list(self.follow_rows)

    def refresh_diag(self) -> None:
        try:
            self.diag_label.setText(_format_follow_diag())
        except Exception:
            log.debug("刷新跟随自检失败", exc_info=True)
            self.diag_label.setText("自检刷新失败。")

    def refresh(self) -> None:
        self.refresh_diag()
        while self.list_layout.count():
            item = self.list_layout.takeAt(0)
            w = item.widget()
            if w is not None:
                w.deleteLater()
        self._cards.clear()
        try:
            statuses = integrate.list_integration_status()
        except Exception:
            log.exception("读取接入状态失败")
            err = QLabel("读取接入状态失败。请确认旁边有 crosspet 仓库。", self.list_host)
            err.setObjectName("settingHint")
            err.setWordWrap(True)
            self.list_layout.addWidget(err)
            return
        if integrate.crosspet_root() is None:
            warn = QLabel(
                "未找到 crosspet/tools/integrate.py。请把 crosspet 放在工作区旁，"
                "或设置 CROSSPET_ROOT。",
                self.list_host,
            )
            warn.setObjectName("settingHint")
            warn.setWordWrap(True)
            self.list_layout.addWidget(warn)
        for status in statuses:
            card = IntegrationCard(self.list_host)
            card.apply_status(status)
            card.set_on_done(self.refresh)
            self.list_layout.addWidget(card)
            self._cards.append(card)


def create_ai_integrate_controls(dialog) -> None:
    """在对话框上创建本域自有控件（CrossPet 换装开关仍由 settings_pet_controls 创建）。"""
    if getattr(dialog, "ai_autostart_check", None) is not None:
        return
    dialog.ai_autostart_check = ToggleSwitch(dialog)
    dialog.ai_autostart_check.setChecked(integrate.ai_autostart_enabled())


def build_ai_integrate_page(dialog) -> QWidget:
    page = AiIntegratePage(dialog)
    dialog._ai_integrate_page = page
    return page


def save_ai_integrate_settings(dialog) -> None:
    """写回自动出现开关 + CrossPet 换装键（不再依赖 agent_link 模块激活）。"""
    if getattr(dialog, "ai_autostart_check", None) is not None:
        integrate.set_ai_autostart(dialog.ai_autostart_check.isChecked())
    if getattr(dialog, "crosspet_follow_check", None) is None:
        return
    agent_cfg = dict(dialog.config.get("agent_link", {}))
    if not isinstance(agent_cfg, dict):
        agent_cfg = {}
    agent_cfg["crosspet_follow_character"] = dialog.crosspet_follow_check.isChecked()
    agent_cfg["crosspet_follow_apps"] = dialog.crosspet_follow_apps_check.isChecked()
    agent_cfg["crosspet_follow_events"] = dialog.crosspet_follow_events_check.isChecked()
    if getattr(dialog, "crosspet_show_gpt_quota_check", None) is not None:
        agent_cfg["crosspet_show_gpt_quota"] = dialog.crosspet_show_gpt_quota_check.isChecked()
    # 保证 CrossPet 状态桥可被 Agent 联动读到（扁平键）
    agent_cfg.setdefault("crosspet", True)
    dialog.config.set("agent_link", agent_cfg)
