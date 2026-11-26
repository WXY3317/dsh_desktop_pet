# -*- coding: utf-8 -*-
"""Modern settings AI 设置页 _AiSettingsPage。

从 modern_settings_dialog.py 纯机械搬移。现位于 pet/chat/ 下，原 `from .chat.xxx`
相对导入改为 `from .xxx`（级别变化）。
"""
from __future__ import annotations

import threading
from datetime import datetime

from PySide6.QtCore import Qt, QTimer, Signal
from PySide6.QtGui import QColor, QPalette
from PySide6.QtWidgets import (
    QAbstractItemView,
    QComboBox,
    QDialog,
    QDialogButtonBox,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QMessageBox,
    QPlainTextEdit,
    QPushButton,
    QSpinBox,
    QScrollArea,
    QSizePolicy,
    QTableWidget,
    QTableWidgetItem,
    QVBoxLayout,
    QWidget,
)

from ..config import ROLEPLAY_CAST_MAX_CHARS, ROLEPLAY_SCENE_MAX_CHARS
from ..settings_widgets import (
    ModernSelect,
    _line_edit,
    BrowserSpinBox,
    BrowserDoubleSpinBox,
    ToggleSwitch,
    ResourcePathPicker,
    ResponsiveActionRow,
    SettingsSection,
    SettingRow,
    SettingsCard,
)
from .memory import LAYERS, ChatMemory, layer_of, memory_path
from .memory_recall import LAYER_LABELS, is_archived
from .themes import CHAT_UI_STYLE_LABELS, CHAT_UI_VIEW_ASPECT, theme_names
from .utils import _safe_emit


class _AiSettingsPage(QWidget):
    test_done = Signal(bool, str)
    workbuddy_login_done = Signal(bool, str)
    workbuddy_models_loaded = Signal(list)

    def __init__(self, config, parent=None):
        super().__init__(parent)
        self.setObjectName("aiSettingsContent")
        self.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Preferred)
        # No-chat bundles exclude pet.chat and never construct this optional page.
        from .models import ProviderConfig, SecretStore, WEB_SEARCH_KEYED_ENGINES
        from .providers import test_connection
        from .web_search import ENGINE_LABELS

        self.config = config
        self._provider_config_type = ProviderConfig
        self._secret_store_type = SecretStore
        self._test_connection = test_connection
        self.settings = config.chat_settings()
        provider = self.settings.active_config
        self._test_thread = None
        self._wb_login_thread = None
        self._wb_login_cancel: threading.Event | None = None
        self._wb_models_thread = None
        self._wb_models: list[dict[str, str]] = []
        self._loading_wb_models = False
        self._provider_drafts: dict[str, dict] = {}
        self._deleted_provider_ids: set[str] = set()
        self._loading_provider = False
        self.test_done.connect(self._on_test_done)
        self.workbuddy_login_done.connect(self._on_workbuddy_login_done)
        self.workbuddy_models_loaded.connect(self._on_workbuddy_models_loaded)

        self.provider_combo = ModernSelect(self, width=230)
        self.add_provider_btn = QPushButton("添加新 API", self)
        self.add_provider_btn.setToolTip("新增一个独立的 API 配置（不覆盖已有的）；添加后在下方表格里能看到两行")
        self.delete_provider_btn = QPushButton("删除当前", self)
        self.delete_provider_btn.setToolTip("删除下拉框当前选中的 API；也可在下方表格里直接点对应行的「删除」")
        for pid, provider_item in self.settings.providers.items():
            self.provider_combo.addItem(self._provider_label(provider_item), pid)
        self.provider_combo.setCurrentData(self.settings.active_provider)

        # 后端类型：DSH Agent（默认）、WorkBuddy 或 OpenAI 兼容 API
        from .models import BACKENDS, DSH_PERMISSION_MODES
        self.backend = ModernSelect(self, width=230)
        self.backend.addItem("DSH Agent", "dsh")
        self.backend.addItem("WorkBuddy", "workbuddy")
        self.backend.addItem("OpenAI 兼容 API", "openai")
        self.backend.setCurrentData(provider.backend if provider.backend in BACKENDS else "dsh")
        self.name = _line_edit(provider.name)
        self.url = _line_edit(provider.base_url)
        self.model = _line_edit(provider.model)
        self.key = _line_edit(password=True)
        # DSH 专属配置
        self.dsh_workspace = _line_edit(provider.dsh_workspace)
        self.dsh_workspace.setPlaceholderText("留空为用户主目录；DSH 仅能在此目录内读写")
        self.dsh_permission = ModernSelect(self, width=230)
        for mode, label in zip(DSH_PERMISSION_MODES, ("仅可查看", "工作区内修改（推荐）", "完全权限")):
            self.dsh_permission.addItem(label, mode)
        self.dsh_permission.setCurrentData(provider.dsh_permission_mode)
        self.dsh_bin = _line_edit(provider.dsh_bin)
        self.dsh_bin.setPlaceholderText("可选：dsh 可执行文件路径")
        self.dsh_sdk_path = _line_edit(provider.dsh_sdk_path)
        self.dsh_sdk_path.setPlaceholderText("可选：deepseek-harness/python/sdk 目录")
        # WorkBuddy 专属配置
        self.workbuddy_workspace = _line_edit(provider.workbuddy_workspace)
        self.workbuddy_workspace.setPlaceholderText("留空为用户主目录；WorkBuddy 在此目录运行")
        self.workbuddy_permission = ModernSelect(self, width=230)
        for mode, label in zip(DSH_PERMISSION_MODES, ("仅可查看（plan）", "工作区内修改（推荐）", "完全权限")):
            self.workbuddy_permission.addItem(label, mode)
        self.workbuddy_permission.setCurrentData(provider.dsh_permission_mode)
        self.workbuddy_model = ModernSelect(self, width=230)
        self.workbuddy_model.setToolTip("实时同步自 WorkBuddy 的可用模型列表；可点击右侧「刷新」拉取云端最新模型")
        self.workbuddy_model_refresh_btn = QPushButton("刷新", self)
        self.workbuddy_model_refresh_btn.setProperty("variant", "ghost")
        self.workbuddy_model_refresh_btn.setToolTip("从 WorkBuddy 云端实时同步最新可用模型")
        self.workbuddy_model_refresh_btn.clicked.connect(lambda: self._refresh_workbuddy_models_async(force_cloud=True))
        self.workbuddy_model_control = QWidget(self)
        wb_model_lay = QHBoxLayout(self.workbuddy_model_control)
        wb_model_lay.setContentsMargins(0, 0, 0, 0)
        wb_model_lay.setSpacing(6)
        wb_model_lay.addWidget(self.workbuddy_model, 1)
        wb_model_lay.addWidget(self.workbuddy_model_refresh_btn)
        self._populate_workbuddy_models(selected_id=provider.workbuddy_model)
        self.workbuddy_model.currentIndexChanged.connect(self._on_workbuddy_model_changed)
        self.workbuddy_bin = _line_edit(provider.workbuddy_bin)
        self.workbuddy_bin.setPlaceholderText("可选：留空自动探测本机 WorkBuddy / CodeBuddy CLI")
        self.workbuddy_login_status = QLabel(self)
        self.workbuddy_login_status.setObjectName("workbuddyLoginStatusBadge")
        self.workbuddy_login_status.hide()
        self.workbuddy_login_btn = QPushButton("账号登录…", self)
        self.workbuddy_login_btn.setProperty("variant", "ghost")
        self.workbuddy_login_btn.setToolTip("通过浏览器 OAuth 登录 WorkBuddy 账号（支持微信 / Google / GitHub / iOA）")
        self.workbuddy_login_btn.clicked.connect(self._open_workbuddy_login)
        self.workbuddy_login_control = QWidget(self)
        wb_login_lay = QHBoxLayout(self.workbuddy_login_control)
        wb_login_lay.setContentsMargins(0, 0, 0, 0)
        wb_login_lay.setSpacing(8)
        wb_login_lay.addWidget(self.workbuddy_login_status)
        wb_login_lay.addWidget(self.workbuddy_login_btn)
        self._syncing_permission = False
        self.dsh_permission.currentIndexChanged.connect(self._sync_permission_from_dsh)
        self.workbuddy_permission.currentIndexChanged.connect(self._sync_permission_from_workbuddy)
        self.prompt = QPlainTextEdit(self.settings.default_system_prompt)
        self.prompt.setMinimumSize(240, 80)
        self.timeout = BrowserSpinBox()
        self.timeout.setRange(1, 600)
        self.timeout.setSuffix(" 秒")
        self.timeout.setValue(int(provider.timeout))
        self.temperature = BrowserDoubleSpinBox()
        self.temperature.setRange(0.0, 2.0)
        self.temperature.setSingleStep(0.1)
        self.temperature.setValue(provider.temperature)
        self.tokens = BrowserSpinBox()
        self.tokens.setRange(1, 131072)
        self.tokens.setValue(provider.max_tokens)
        self.skip_ssl = ToggleSwitch()
        self.skip_ssl.setChecked(not provider.verify_ssl)
        # 深度思考（按 provider 保存）
        self.thinking_mode = ModernSelect(self, width=230)
        self.thinking_mode.addItem("跟随模型默认", "auto")
        self.thinking_mode.addItem("开启深度思考", "enabled")
        self.thinking_mode.addItem("关闭深度思考", "disabled")
        self.thinking_mode.setCurrentData(provider.thinking)
        self.reasoning_effort = ModernSelect(self, width=230)
        self.reasoning_effort.addItem("低（更快）", "low")
        self.reasoning_effort.addItem("高（默认）", "high")
        self.reasoning_effort.addItem("最大（最慢、最深入）", "max")
        self.reasoning_effort.setCurrentData(provider.reasoning_effort)
        # 联网搜索（全局，所有 provider 共用）
        self._web_keyed_engines = WEB_SEARCH_KEYED_ENGINES
        web = self.settings.web_search
        self.web_search_enabled = ToggleSwitch()
        self.web_search_enabled.setChecked(bool(web.enabled))
        self.web_search_engine = ModernSelect(self, width=230)
        for engine_id, engine_label in ENGINE_LABELS.items():
            self.web_search_engine.addItem(engine_label, engine_id)
        self.web_search_engine.setCurrentData(web.engine)
        self.web_search_key = _line_edit(password=True)
        self.web_search_key.setPlaceholderText("已保存则留空；输入新值将覆盖")
        self.web_search_results = BrowserSpinBox()
        self.web_search_results.setRange(1, 10)
        self.web_search_results.setSuffix(" 条")
        self.web_search_results.setValue(int(web.max_results))
        self.web_search_fetch = ToggleSwitch()
        self.web_search_fetch.setChecked(bool(web.fetch_pages))
        # 助手回复朗读（全局，默认关）：复用语音报时那条音频通道，只念对话不念歌词。
        self.chat_reply_voice = ToggleSwitch()
        self.chat_reply_voice.setChecked(bool(config.get("chat_reply_voice_enabled", False)))
        # 对话全局记忆（档 A 手动钉，全局，默认开）：注入总开关 + 记忆管理入口。
        self.chat_memory_enabled = ToggleSwitch()
        self.chat_memory_enabled.setChecked(bool(config.get("chat_memory_enabled", True)))
        # 档 B 自动提炼（默认开：被动形成；文案如实写明会多用模型调用）。
        self.chat_memory_auto_extract = ToggleSwitch()
        self.chat_memory_auto_extract.setChecked(bool(config.get("chat_memory_auto_extract", True)))
        self.chat_memory_extract_interval = QSpinBox()
        self.chat_memory_extract_interval.setRange(1, 20)
        self.chat_memory_extract_interval.setValue(int(config.get("chat_memory_extract_interval", 5) or 5))
        self.chat_memory_manage_btn = QPushButton("查看与管理…", self)
        self.chat_memory_manage_btn.setProperty("variant", "ghost")
        self.chat_memory_manage_btn.clicked.connect(self._open_memory_manager)
        self.system_notify_check = ToggleSwitch()
        # 系统通知键：构造期快照无条件回写会把打开期间外部（老聊天设置即存入口
        # settings_dialog.py:437）对该键的改动静默回滚，所以只在用户实际拨动过
        # （脏标记）时才写；toggled 连接晚于这里的 setChecked，构造期不会误标。
        self._system_notify_dirty = False
        self.system_notify_check.setChecked(bool(config.get("system_notifications_enabled", True)))
        self.chat_ui_style = ModernSelect(self, width=190)
        # 展示名与顺序（modern 在前 classic 在后）都取自 themes 的单一来源
        for style_id, style_label in CHAT_UI_STYLE_LABELS.items():
            self.chat_ui_style.addItem(style_label, style_id)
        self.chat_ui_style.setCurrentData(str(config.get("chat_ui_style", "modern")))
        # 对话主题（modern 窗口明暗）：浅色/深色/跟随系统；system 由窗口监听
        # colorSchemeChanged 实时跟随 Windows 深浅色（themes.resolve_chat_surface_mode）。
        self.theme_mode_select = ModernSelect(self, width=190)
        self.theme_mode_select.addItem("跟随系统", "system")
        self.theme_mode_select.addItem("浅色", "light")
        self.theme_mode_select.addItem("深色", "dark")
        self.theme_mode_select.setCurrentData(
            str(config.get("modern_chat_theme_mode", "system") or "system"))
        self.vision_same = ToggleSwitch()
        self.vision_same.setChecked(bool(provider.vision_same_as_chat))
        self.vision_model = _line_edit(provider.vision_model)
        self.vision_url = _line_edit(provider.vision_base_url)
        self.vision_key = _line_edit(password=True)
        # 场景扮演（每宠键）：人设决定「它是谁」，场景卡决定「在哪演」，两组互独立。
        # 真值走 config.get/set 的每宠路由，不塞进 chat 全局段。
        self.roleplay_enabled = ToggleSwitch()
        self.roleplay_enabled.setChecked(bool(config.get("roleplay_enabled", False)))
        self._roleplay_scene = str(config.get("roleplay_scene") or "")
        self._roleplay_cast = str(config.get("roleplay_cast") or "")
        self.roleplay_scene_btn = QPushButton("场景卡…", self)
        self.roleplay_scene_btn.clicked.connect(self._edit_roleplay_scene)

        self._background_themes = list(theme_names())
        self._background_values = {
            "classic": str(config.get("chat_background", "") or ""),
            "modern": str(config.get("modern_chat_background", "") or ""),
        }
        self._background_display = {
            "classic": {
                "opacity": int(config.get("chat_background_opacity", 100) or 100),
                "fill": str(config.get("chat_background_fill", "cover") or "cover"),
            },
            "modern": {
                "opacity": int(config.get("modern_chat_background_opacity", 100) or 100),
                "fill": str(config.get("modern_chat_background_fill", "cover") or "cover"),
            },
        }
        self._background_style = str(self.chat_ui_style.currentData() or "modern")
        self.background_select = ModernSelect(self, width=180)
        self.background_picker = ResourcePathPicker(
            "",
            parent=self,
        )
        self.background_opacity = BrowserSpinBox(self)
        self.background_opacity.setRange(10, 100)
        self.background_opacity.setSuffix(" %")
        self.message_card_opacity = BrowserSpinBox(self)
        self.message_card_opacity.setRange(10, 100)
        self.message_card_opacity.setSuffix(" %")
        self.message_card_opacity.setValue(
            int(config.get("modern_chat_card_opacity", 84) or 84)
        )
        self.background_fill = ModernSelect(self, width=160)
        self.background_fill.addItem("填充裁剪", "cover")
        self.background_fill.addItem("完整适应", "contain")
        self.background_fill.addItem("拉伸铺满", "stretch")
        # 裁切取景：编辑器结果按背景值记成编辑集（值为 None = 重置删除），save()
        # 时读磁盘最新配置后只合并编辑过的背景——整字典快照回写会把主设置窗打开
        # 期间外部（老聊天设置即存入口）对其他背景的裁切改动静默回滚。本页风格键
        # 的落盘粒度只到"按风格脏标记"（见下），裁切这一路才是按背景值合并。
        self._bg_crop_edits: dict[str, list | None] = {}
        # 背景风格键（两种对话风格各自的图片/不透明度/填充）同理：构造期快照无条件
        # 回写会把打开期间外部对另一风格的即存改动静默回滚，所以按风格脏标记只回写
        # 本窗口实际编辑过的风格；组内三键仍是整组回写，不承诺按键粒度。
        # _loading_background 挡住程序化赋值的误标。
        self._bg_edited_styles: set[str] = set()
        self._loading_background = False
        self.background_crop_btn = QPushButton("裁切取景…", self)
        self.background_crop_btn.clicked.connect(self._crop_background)
        self._populate_background_options(self._background_style)
        self.chat_ui_style.currentIndexChanged.connect(self._on_chat_ui_style_changed)
        self.background_select.currentIndexChanged.connect(self._on_background_edited)
        self.background_picker.edit.textChanged.connect(self._on_background_edited)
        # 路径变化要重新评估裁切按钮可用性：禁用后修好路径必须恢复可点
        self.background_picker.edit.textChanged.connect(self._update_background_visibility)
        self.background_opacity.valueChanged.connect(self._on_background_edited)
        self.background_fill.currentIndexChanged.connect(self._on_background_edited)
        # 填充方式改动要重估裁切行可见性：contain/stretch 下取景框不生效（themes.py 的 fill 语义）
        self.background_fill.currentIndexChanged.connect(self._update_background_visibility)
        self.test_button = QPushButton("测试连接")
        self.test_button.clicked.connect(self._run_test)
        self.save_api_button = QPushButton("保存 API")
        self.save_api_button.setObjectName("saveApiButton")
        self.save_api_button.setAccessibleName("保存当前 API")
        self.save_api_button.setToolTip("立即把当前填写的 API 保存到配置文件（不关闭设置窗口）")
        self.save_api_button.clicked.connect(self._save_api_now)
        self.test_result = QLabel("验证当前 Provider、API 地址和凭据是否可用。")
        self.test_result.setWordWrap(True)

        root = QVBoxLayout(self)
        root.setContentsMargins(0, 0, 0, 0)
        root.setSpacing(18)
        provider_row = ResponsiveActionRow(
            self.provider_combo,
            [self.add_provider_btn, self.delete_provider_btn],
        )
        # API Key 清单：每个 API 一行，Key 只显示后 4 位；行内可直接切换/删除。
        # 第 6 列放操作按钮，用户不必靠上方下拉框猜当前在编辑哪一个。
        self.provider_table = QTableWidget(0, 6, self)
        self.provider_table.setMinimumHeight(150)
        self.provider_table.setHorizontalHeaderLabels(
            ["名称", "模型", "后端", "API Key", "状态", "操作"]
        )
        self.provider_table.verticalHeader().setVisible(False)
        self.provider_table.setEditTriggers(QAbstractItemView.EditTrigger.NoEditTriggers)
        # 当前使用的 API 由行内淡色底 + 强调色标记表示，不借用 Qt 的选中态：
        # 默认选中色是整行深色块，压在设置窗的浅色卡片上既突兀又盖住文字。
        self.provider_table.setSelectionMode(QAbstractItemView.SelectionMode.NoSelection)
        self.provider_table.setAlternatingRowColors(False)
        self.provider_table.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Minimum)
        hh = self.provider_table.horizontalHeader()
        hh.setSectionResizeMode(0, QHeaderView.ResizeMode.Stretch)
        hh.setSectionResizeMode(1, QHeaderView.ResizeMode.ResizeToContents)
        hh.setSectionResizeMode(2, QHeaderView.ResizeMode.ResizeToContents)
        hh.setSectionResizeMode(3, QHeaderView.ResizeMode.ResizeToContents)
        hh.setSectionResizeMode(4, QHeaderView.ResizeMode.ResizeToContents)
        hh.setSectionResizeMode(5, QHeaderView.ResizeMode.ResizeToContents)
        self.provider_table.cellClicked.connect(self._on_provider_table_clicked)

        root.addWidget(SettingsSection("API 列表", [
            SettingRow(
                "provider_list", "API 列表",
                "选择要编辑/切换的模型服务；保存后当前选中项会作为 active_provider 生效。",
                provider_row,
            ),
            SettingRow(
                "provider_table", "已添加的 API",
                "每个 API 单独一行，新增不会覆盖已有项；Key 仅显示后 4 位。"
                "淡色底 +「使用中」标记当前 API，点「切换」换用其它项，「删除」会连同保存的 Key 一起移除。",
                self.provider_table, stacked=True,
            ),
        ], self))
        connection_actions = ResponsiveActionRow(
            self.test_button,
            [self.save_api_button],
        )
        self._api_endpoint_rows = [
            SettingRow("api_url", "API 地址", "OpenAI Chat Completions 兼容服务地址；DSH 模式下可留默认。", self.url),
            SettingRow("model", "模型", "发送请求时使用的模型标识。", self.model),
            SettingRow("api_key", "API Key", "凭据优先保存到系统钥匙串；DSH 模式下为 DSH 侧模型密钥。", self.key),
        ]
        root.addWidget(SettingsSection("模型与连接", [
            SettingRow(
                "backend", "对话后端",
                "DSH Agent 使用本机 DeepSeek Harness 工具链；WorkBuddy 接入本机 WorkBuddy / CodeBuddy CLI（含其技能与 MCP）；"
                "OpenAI 兼容 API 直接调用远端模型接口。",
                self.backend,
            ),
            SettingRow("provider_name", "Provider 名称", "用于区分当前使用的模型服务。", self.name),
            *self._api_endpoint_rows,
            SettingRow("system_prompt", "System Prompt", "定义桌宠对话时的身份、语气和行为。", self.prompt, stacked=True),
            SettingRow(
                "connection_test", "连接测试",
                "验证当前 API 是否可用；「保存 API」可立即把填写内容落盘，无需退出设置。",
                connection_actions,
            ),
        ], self))
        self._dsh_rows = [
            SettingRow("dsh_workspace", "工作目录", "DSH 读写的根目录；危险操作仍会弹窗确认。", self.dsh_workspace),
            SettingRow("dsh_permission", "权限档位", "只读最安全；完全访问开放全部工具，操作前仍会请求确认。", self.dsh_permission),
            SettingRow("dsh_bin", "dsh 命令路径", "可选：本机 dsh 可执行文件；留空则从 PATH 或 SDK 运行时查找。", self.dsh_bin),
            SettingRow("dsh_sdk_path", "DSH SDK 目录", "可选：deepseek-harness/python/sdk 源码目录（未 pip 安装 SDK 时填写）。", self.dsh_sdk_path),
        ]
        root.addWidget(SettingsSection("DSH Agent 设置", self._dsh_rows, self))
        self._workbuddy_rows = [
            SettingRow("workbuddy_workspace", "工作目录", "WorkBuddy 执行任务时的根目录；留空默认为用户主目录。", self.workbuddy_workspace),
            SettingRow("workbuddy_permission", "权限档位", "对应 WorkBuddy 的 plan / acceptEdits / bypassPermissions，聊天窗口左下角也能随时切换。", self.workbuddy_permission),
            SettingRow("workbuddy_model", "WorkBuddy 模型", "随 WorkBuddy 实时同步可用模型；选「自动（Auto）」由 WorkBuddy 自动调度。", self.workbuddy_model_control),
            SettingRow("workbuddy_bin", "WorkBuddy CLI 路径", "可选：自动探测本机 WorkBuddy 客户端内置 CLI 或 PATH 中的 codebuddy / workbuddy。", self.workbuddy_bin),
            SettingRow("workbuddy_login", "账号登录", "首次使用 WorkBuddy 需先授权登录一次：点击后会拉起浏览器完成登录（推荐微信登录）。", self.workbuddy_login_control),
        ]
        self._workbuddy_login_row = self._workbuddy_rows[-1]
        self._refresh_workbuddy_login_status()
        root.addWidget(SettingsSection("WorkBuddy 设置", self._workbuddy_rows, self))
        self.backend.currentIndexChanged.connect(self._update_backend_visibility)
        self._update_backend_visibility()
        root.addWidget(SettingsSection("场景扮演", [
            SettingRow(
                "roleplay_enabled", "场景扮演",
                "开启后 AI 会演这个场景：动作 + 台词，并且自己带出环境细节、在场其他人的动静和"
                "场景推进，不再只是你一句我一句。场景卡约定在哪演、现场有谁；人设决定它是谁，"
                "两组互不影响。",
                self.roleplay_enabled,
            ),
            SettingRow(
                "roleplay_scene", "场景卡",
                "留空则只开启扮演格式，不约束设定。",
                self.roleplay_scene_btn,
            ),
        ], self))
        thinking_web_rows = [
            SettingRow(
                "thinking_mode", "深度思考",
                "DeepSeek V4 等思考模型会先推理再回答，思考过程显示在回复上方（可折叠）。"
                "「跟随模型默认」不额外发送参数；开启后建议把「最大输出 Token」调到 8192 以上。",
                self.thinking_mode,
            ),
            SettingRow("reasoning_effort", "思考强度", "仅在「开启深度思考」时发送；强度越高越慢、越耗 Token。", self.reasoning_effort),
            SettingRow(
                "web_search_enabled", "联网搜索",
                "回答前先由模型判断是否需要查资料，需要时自动搜索并阅读网页，再结合结果回答；闲聊不会触发搜索。",
                self.web_search_enabled,
            ),
            SettingRow(
                "web_search_engine", "搜索引擎",
                "百度适合国内直连，DuckDuckGo 通常需要代理，两者互为备用；免 Key 引擎搜索过于频繁会被要求人机验证。需要稳定联网请选博查或 Tavily（付费 API）。",
                self.web_search_engine,
            ),
            SettingRow("web_search_key", "搜索 API Key", "博查 / Tavily 的 API Key，优先保存到系统钥匙串。", self.web_search_key),
            SettingRow("web_search_max_results", "每次搜索结果数", "单次搜索交给模型的结果条数。", self.web_search_results),
            SettingRow("web_search_fetch_pages", "允许阅读网页正文", "搜索摘要不够时，允许模型打开网页读取正文（更准，但更慢）。", self.web_search_fetch),
        ]
        root.addWidget(SettingsSection("深度思考与联网", thinking_web_rows, self))
        self._reasoning_effort_row = thinking_web_rows[1]
        self._web_detail_rows = thinking_web_rows[3:]
        self._web_key_row = thinking_web_rows[4]
        self.thinking_mode.currentIndexChanged.connect(self._update_thinking_web_visibility)
        self.web_search_enabled.toggled.connect(self._update_thinking_web_visibility)
        self.web_search_engine.currentIndexChanged.connect(self._update_thinking_web_visibility)
        self._update_thinking_web_visibility()
        root.addWidget(SettingsSection("系统通知", [
            SettingRow(
                "system_notifications_enabled", "系统通知",
                "对话完成 / 生成失败 / 需要授权时，即使切走窗口也会在桌面右下角提醒。",
                self.system_notify_check,
            ),
        ], self))
        root.addWidget(SettingsSection("助手回复朗读", [
            SettingRow(
                "chat_reply_voice_enabled", "念出回复",
                "AI 回复到达后按句念出来（含识图提问的回答）。与语音报时共用同一条"
                "音频通道，因此不会叠音；只念对话内容，不念歌词与代码。默认关闭。",
                self.chat_reply_voice,
            ),
        ], self))
        root.addWidget(SettingsSection("记忆", [
            SettingRow(
                "chat_memory_enabled", "记住用户的事",
                "开启后，每次对话都会带上你的记忆：偏好恒注，事实/教训/话题按需命中。"
                "对话里可说「记住：……」（事实）、「记住偏好：……」「记住教训：……」"
                "「记住话题：……」，或点消息气泡上的图钉添加；关闭只是不再带入，"
                "已存的记忆保留。默认开启。",
                self.chat_memory_enabled,
            ),
            SettingRow(
                "chat_memory_auto_extract", "自动整理记忆",
                "回复后自动整理记忆（会多用一点模型调用）：每轮对话后在后台静默提炼"
                "值得长期记住的事，不打断对话、失败不打扰；关闭后只保留手动钉的记忆。默认开启。",
                self.chat_memory_auto_extract,
            ),
            SettingRow(
                "chat_memory_extract_interval", "提炼频率",
                "每几轮回复整理一次记忆：1 = 每轮都整理，5 = 每 5 轮整理一次（默认，"
                "模型调用更少）；几轮里的内容会合在一起提炼，不影响记忆效果。",
                self.chat_memory_extract_interval,
            ),
            SettingRow(
                "chat_memory_manage", "记忆管理",
                "按角色保存在本地（最多 100 条 / 4000 字），按四层分组；可单条改层、"
                "删除、恢复已归档的话题，或一键清空全部四层。",
                self.chat_memory_manage_btn,
            ),
        ], self))
        vision_rows = [
            SettingRow("vision_same", "视觉模型复用聊天模型", "开启后自动选择兼容的视觉模型，用于“看看屏幕”。", self.vision_same, parent=self),
            SettingRow("vision_model", "视觉模型", "关闭复用后使用的多模态模型标识；留空则自动推导。", self.vision_model, parent=self),
            SettingRow("vision_url", "视觉 API 地址", "留空复用聊天服务地址。", self.vision_url, parent=self),
            SettingRow("vision_key", "视觉 API Key", "留空复用聊天服务凭据。", self.vision_key, parent=self),
        ]
        root.addWidget(SettingsSection("视觉能力", vision_rows, self))
        self._vision_override_rows = vision_rows[1:]
        self.vision_same.toggled.connect(self._update_vision_visibility)
        self._update_vision_visibility(self.vision_same.isChecked())
        # 用户拨动系统通知开关才置脏；连接晚于构造期 setChecked，程序化赋值不置脏。
        self.system_notify_check.toggled.connect(self._on_system_notify_edited)
        self._test_row = self.findChild(SettingRow, "settingRow_connection_test")
        if self._test_row is not None:
            self.test_result = self._test_row.hint_label
        root.addWidget(SettingsSection("生成参数（高级）", [
            SettingRow("timeout", "请求超时", "等待模型服务响应的最长时间。", self.timeout),
            SettingRow("temperature", "Temperature", "数值越高，回答越随机。", self.temperature),
            SettingRow("max_tokens", "最大输出 Token", "限制模型单次回复的最大长度；开启深度思考时思考过程也计入，建议 8192 以上。", self.tokens),
            SettingRow("skip_ssl", "跳过 SSL 证书验证", "仅用于本地网关或自签名证书。", self.skip_ssl),
        ], self, advanced=True))
        self.provider_combo.currentIndexChanged.connect(self._on_provider_changed)
        self.add_provider_btn.clicked.connect(self._add_provider)
        self.delete_provider_btn.clicked.connect(self._delete_provider)
        self.key.textChanged.connect(lambda *_: self._refresh_provider_table())
        self._update_provider_buttons()
        self._refresh_provider_table()
        root.addStretch(1)

    def appearance_rows(self) -> list[SettingRow]:
        """Controls visually owned by the Appearance page, persisted with AI settings.

        行建在 ``_AiSettingsPage`` 上（``parent=self``）：下面那句
        ``_update_background_visibility`` 在返回之前就按当前背景值决定详情行显隐——
        无父控件的 ``setVisible(True)`` 会当场开出一个顶层窗口（用户看到的无标题
        小窗），进卡片之前无人回收。
        """
        rows = [
            SettingRow(
                "chat_ui_style", "对话窗口",
                "肥鱼版 DeepSeek 提供宽屏现代体验；肥鱼牌小手机保留紧凑经典体验。",
                self.chat_ui_style,
                parent=self,
            ),
            SettingRow(
                "modern_chat_theme_mode", "对话主题",
                "肥鱼版 DeepSeek 窗口的明暗外观；「跟随系统」随 Windows 深浅色模式实时切换，已设壁纸时壁纸优先、仅面板配色随明暗变化。",
                self.theme_mode_select,
                parent=self,
            ),
            SettingRow(
                "chat_background", "对话背景",
                "肥鱼版 DeepSeek 与肥鱼牌小手机均支持纯色、内置主题或自定义图片。",
                self.background_select,
                parent=self,
            ),
            SettingRow("chat_background_file", "自定义背景图片", "支持常见图片格式，使用绝对路径。", self.background_picker, parent=self),
            SettingRow("chat_background_opacity", "图片不透明度", "调节背景图可见强度；消息卡片会独立保证正文可读。", self.background_opacity, parent=self),
            SettingRow("chat_background_fill", "填充方式", "选择裁剪铺满、完整显示或拉伸铺满窗口；仅「填充裁剪」支持自定义取景。", self.background_fill, parent=self),
            SettingRow("chat_bg_crops", "裁切取景", "拖拽移动 + 滚轮缩放选区，决定背景取哪一块；不裁则按主题默认主体取景。", self.background_crop_btn, parent=self),
            SettingRow(
                "modern_chat_card_opacity", "消息卡片不透明度",
                "调节肥鱼版 DeepSeek 消息卡片透出背景的程度。",
                self.message_card_opacity,
                parent=self,
            ),
        ]
        self._background_file_row = rows[-5]
        self._background_detail_rows = rows[-4:-1]
        self._background_crop_row = self._background_detail_rows[-1]
        self._message_card_opacity_row = rows[-1]
        self.background_select.currentIndexChanged.connect(self._update_background_visibility)
        self._update_background_visibility()
        return rows

    def _current_background_value(self) -> str:
        value = self.background_select.currentData()
        return self.background_picker.text() if value == "custom" else str(value or "")

    def _capture_background_value(self) -> None:
        self._background_values[self._background_style] = self._current_background_value()
        self._background_display[self._background_style] = {
            "opacity": self.background_opacity.value(),
            "fill": str(self.background_fill.currentData() or "cover"),
        }

    def _populate_background_options(self, style: str) -> None:
        self._loading_background = True  # 程序化赋值不得误标脏
        try:
            self.background_select.clear()
            self.background_select.addItem("纯色背景", "")
            # 内置主题两种对话窗口风格都可用（肥鱼版 DeepSeek 与肥鱼牌小手机一致）
            for key, label in self._background_themes:
                self.background_select.addItem(label, f"builtin:{key}")
            self.background_select.addItem("自定义图片", "custom")
            value = str(self._background_values.get(style, "") or "")
            if value.startswith("builtin:") and self.background_select.findData(value) >= 0:
                self.background_select.setCurrentData(value)
                self.background_picker.setText("")
            elif value:
                self.background_select.setCurrentData("custom")
                self.background_picker.setText(value)
            else:
                self.background_select.setCurrentData("")
                self.background_picker.setText("")
            display = self._background_display.get(style, {})
            self.background_opacity.setValue(int(display.get("opacity", 100)))
            self.background_fill.setCurrentData(str(display.get("fill", "cover")))
        finally:
            self._loading_background = False
        self._update_background_visibility()

    def _on_background_edited(self, *_args) -> None:
        """用户在当前风格上动了背景控件 → 该风格落盘脏标记（程序化赋值除外）。"""
        if not self._loading_background:
            self._bg_edited_styles.add(self._background_style)

    def _on_system_notify_edited(self, _checked: bool = False) -> None:
        """用户拨动系统通知开关 → 该键落盘脏标记（未拨动则保留外部即存值）。"""
        self._system_notify_dirty = True

    def _on_chat_ui_style_changed(self, _index: int = -1) -> None:
        self._capture_background_value()
        self._background_style = str(self.chat_ui_style.currentData() or "modern")
        self._populate_background_options(self._background_style)

    def _sync_permission_from_dsh(self, *_args) -> None:
        if self._syncing_permission:
            return
        self._syncing_permission = True
        try:
            self.workbuddy_permission.setCurrentData(self.dsh_permission.currentData())
        finally:
            self._syncing_permission = False

    def _sync_permission_from_workbuddy(self, *_args) -> None:
        if self._syncing_permission:
            return
        self._syncing_permission = True
        try:
            self.dsh_permission.setCurrentData(self.workbuddy_permission.currentData())
        finally:
            self._syncing_permission = False

    def _open_workbuddy_login(self) -> None:
        if self._wb_login_thread is not None and self._wb_login_thread.is_alive():
            if self._wb_login_cancel is not None:
                self._wb_login_cancel.set()
            return
        from PySide6.QtWidgets import QMenu
        from .workbuddy_provider import WORKBUDDY_AUTH_METHODS

        menu = QMenu(self)
        menu.setAttribute(Qt.WidgetAttribute.WA_DeleteOnClose, True)
        for method_id, label in WORKBUDDY_AUTH_METHODS:
            action = menu.addAction(label)
            action.triggered.connect(lambda _c=False, mid=method_id: self._start_workbuddy_login(mid))
        menu.popup(self.workbuddy_login_btn.mapToGlobal(self.workbuddy_login_btn.rect().bottomLeft()))

    def _set_workbuddy_login_feedback(self, state: str, badge_text: str, hint_text: str) -> None:
        """在「账号登录」行就地展示状态徽章和提示文案（不用上滚找连接测试）。"""
        styles = {
            "ok": (
                "QLabel#workbuddyLoginStatusBadge { color: #16843b; background: rgba(22, 132, 59, 0.12); "
                "border-radius: 6px; padding: 3px 8px; font-weight: 600; }",
                "color: #16843b;",
            ),
            "pending": (
                "QLabel#workbuddyLoginStatusBadge { color: #0a66c2; background: rgba(10, 102, 194, 0.12); "
                "border-radius: 6px; padding: 3px 8px; font-weight: 600; }",
                "color: #0a66c2;",
            ),
            "error": (
                "QLabel#workbuddyLoginStatusBadge { color: #c9362b; background: rgba(201, 54, 43, 0.12); "
                "border-radius: 6px; padding: 3px 8px; font-weight: 600; }",
                "color: #c9362b;",
            ),
            "idle": ("", ""),
        }
        badge_qss, hint_qss = styles.get(state, styles["idle"])
        if badge_text:
            self.workbuddy_login_status.setText(badge_text)
            self.workbuddy_login_status.setStyleSheet(badge_qss)
            self.workbuddy_login_status.show()
        else:
            self.workbuddy_login_status.hide()
        row = getattr(self, "_workbuddy_login_row", None)
        if row is not None:
            row.hint_label.setText(hint_text)
            row.hint_label.setStyleSheet(hint_qss)

    def _refresh_workbuddy_login_status(self) -> None:
        from .workbuddy_provider import read_workbuddy_login_state
        state = read_workbuddy_login_state()
        if state:
            name = str(state.get("user_name") or "").strip()
            badge = f"● 已登录 · {name}" if name else "● 已登录"
            detail = f"已登录账号：{name}，现在可以直接使用 WorkBuddy 对话或点击上方「测试连接」验证。" if name else "WorkBuddy 已登录，现在可以直接对话或点击上方「测试连接」验证。"
            self.workbuddy_login_btn.setText("切换账号…")
            self._set_workbuddy_login_feedback("ok", badge, detail)
        else:
            self.workbuddy_login_btn.setText("账号登录…")
            self._set_workbuddy_login_feedback(
                "idle",
                "",
                "首次使用 WorkBuddy 需先授权登录一次：点击后会拉起浏览器完成登录（推荐微信登录）。",
            )

    def _start_workbuddy_login(self, method_id: str) -> None:
        if self._wb_login_thread is not None and self._wb_login_thread.is_alive():
            return
        cancel = threading.Event()
        self._wb_login_cancel = cancel
        self.destroyed.connect(cancel.set)
        self.workbuddy_login_btn.setText("取消登录")
        self.workbuddy_login_btn.setToolTip("点击可取消本次浏览器登录等待")
        self._set_workbuddy_login_feedback(
            "pending",
            "等待浏览器授权…",
            "已拉起浏览器，请在弹出的网页里确认授权（完成后这里会自动显示已登录）。",
        )
        self.test_result.setText("正在拉起浏览器进行 WorkBuddy 登录，请在浏览器中完成授权…")
        self.test_result.setStyleSheet("")
        custom_bin = self.workbuddy_bin.text().strip()
        self._wb_login_thread = threading.Thread(
            target=self._run_workbuddy_login_worker,
            args=(custom_bin, method_id, cancel),
            daemon=True,
            name="pet-workbuddy-oauth-login",
        )
        self._wb_login_thread.start()

    def _run_workbuddy_login_worker(self, custom_bin: str, method_id: str, cancel: threading.Event) -> None:
        from .workbuddy_provider import authenticate_workbuddy
        ok, msg = authenticate_workbuddy(custom_bin=custom_bin, method_id=method_id, timeout=180.0, cancel_event=cancel)
        _safe_emit(self, "workbuddy_login_done", ok, msg)

    def _current_workbuddy_model(self) -> str:
        val = self.workbuddy_model.currentData()
        return str(val or "").strip()

    def _set_workbuddy_model(self, model_id: str) -> None:
        target = str(model_id or "").strip()
        if target.lower() == "auto":
            target = ""
        self._loading_wb_models = True
        try:
            idx = self.workbuddy_model.findData(target)
            if idx < 0 and target:
                self.workbuddy_model.addItem(target, target)
            self.workbuddy_model.setCurrentData(target)
        finally:
            self._loading_wb_models = False

    def _populate_workbuddy_models(self, models: list[dict[str, str]] | None = None, *, selected_id: str | None = None) -> None:
        if models is None:
            from .workbuddy_provider import discover_workbuddy_models
            models = discover_workbuddy_models(refresh=False)
        current = self._current_workbuddy_model() if selected_id is None else str(selected_id or "").strip()
        if current.lower() == "auto":
            current = ""
        self._wb_models = list(models or []) or [{"id": "", "name": "Auto", "label": "自动（Auto）"}]
        self._loading_wb_models = True
        try:
            self.workbuddy_model.clear()
            for item in self._wb_models:
                self.workbuddy_model.addItem(str(item.get("label") or item.get("id") or "自动（Auto）"), str(item.get("id") or ""))
            if current and self.workbuddy_model.findData(current) < 0:
                self.workbuddy_model.addItem(current, current)
            self.workbuddy_model.setCurrentData(current)
        finally:
            self._loading_wb_models = False

    def _refresh_workbuddy_models_async(self, *, force_cloud: bool = True) -> None:
        if self._wb_models_thread is not None and self._wb_models_thread.is_alive():
            return
        self.workbuddy_model_refresh_btn.setEnabled(False)
        self.workbuddy_model_refresh_btn.setText("同步中…")
        custom_bin = self.workbuddy_bin.text().strip() if hasattr(self, "workbuddy_bin") else ""

        def _worker() -> None:
            from .workbuddy_provider import discover_workbuddy_models
            models = discover_workbuddy_models(custom_bin=custom_bin, refresh=force_cloud)
            _safe_emit(self, "workbuddy_models_loaded", models)

        self._wb_models_thread = threading.Thread(target=_worker, daemon=True, name="pet-workbuddy-models-sync")
        self._wb_models_thread.start()

    def _on_workbuddy_models_loaded(self, models: list) -> None:
        self._wb_models_thread = None
        self.workbuddy_model_refresh_btn.setEnabled(True)
        self.workbuddy_model_refresh_btn.setText("刷新")
        self._populate_workbuddy_models(models)
        self._refresh_provider_table()

    def _on_workbuddy_model_changed(self, *_args) -> None:
        if self._loading_wb_models or self._loading_provider:
            return
        self._capture_current_draft()
        self._refresh_provider_combo_labels()
        self._refresh_provider_table()

    def _workbuddy_model_display(self, model_id: str) -> str:
        mid = str(model_id or "").strip()
        if not mid or mid.lower() == "auto":
            return "auto"
        for item in getattr(self, "_wb_models", ()):
            if item.get("id") == mid:
                return str(item.get("name") or mid)
        return mid

    def _refresh_provider_combo_labels(self) -> None:
        if not hasattr(self, "provider_combo"):
            return
        active = self.settings.active_provider
        entries: list[tuple[str, str]] = []
        for pid, p in self.settings.providers.items():
            draft = self._provider_drafts.get(pid, {})
            if pid == active and hasattr(self, "backend"):
                backend_id = str(self.backend.currentData() or p.backend)
                name = self.name.text().strip() or str(p.name or pid)
                model = (self._workbuddy_model_display(self._current_workbuddy_model())
                         if backend_id == "workbuddy" else (self.model.text().strip() or p.model))
            else:
                backend_id = str(draft.get("backend", p.backend) or p.backend)
                name = str(draft.get("name") or p.name or pid)
                model = (self._workbuddy_model_display(draft.get("workbuddy_model", p.workbuddy_model))
                         if backend_id == "workbuddy" else str(draft.get("model") or p.model or ""))
            entries.append((f"{name} · {model}" if model else name, pid))
        prev_loading = self._loading_provider
        self._loading_provider = True
        try:
            self.provider_combo.clear()
            for label, pid in entries:
                self.provider_combo.addItem(label, pid)
            if active in self.settings.providers:
                self.provider_combo.setCurrentData(active)
        finally:
            self._loading_provider = prev_loading

    def _on_workbuddy_login_done(self, ok: bool, message: str) -> None:
        self.workbuddy_login_btn.setToolTip("通过浏览器 OAuth 登录 WorkBuddy 账号（支持微信 / Google / GitHub / iOA）")
        self.test_result.setText(message)
        self.test_result.setStyleSheet("color: #16843b;" if ok else "color: #c9362b;")
        self._wb_login_thread = None
        self._wb_login_cancel = None
        if ok:
            self._refresh_workbuddy_login_status()
            self._refresh_workbuddy_models_async(force_cloud=False)
        else:
            self.workbuddy_login_btn.setText("账号登录…")
            self._set_workbuddy_login_feedback("error", "未登录", message)

    @staticmethod
    def _set_rows_group_visible(rows: list, visible: bool) -> None:
        for row in rows:
            row.setVisible(visible)
        card = rows[0].parentWidget() if rows else None
        if isinstance(card, SettingsCard):
            card.refresh_separators()
            section = card.parentWidget()
            if isinstance(section, SettingsSection):
                section.setVisible(visible)

    def _update_backend_visibility(self, *_args) -> None:
        backend = str(self.backend.currentData() or "dsh")
        is_dsh = backend == "dsh"
        is_wb = backend == "workbuddy"
        for row in self._api_endpoint_rows:
            row.setVisible(not is_wb)
        api_card = self._api_endpoint_rows[0].parentWidget() if self._api_endpoint_rows else None
        if isinstance(api_card, SettingsCard):
            api_card.refresh_separators()
        self._set_rows_group_visible(self._dsh_rows, is_dsh)
        self._set_rows_group_visible(self._workbuddy_rows, is_wb)
        if is_dsh:
            self.test_result.setText("DSH 模式：连接测试将启动本机 DSH 运行时，请确认已安装 SDK 与运行时。")
        elif is_wb:
            self._populate_workbuddy_models()
            self.test_result.setText("WorkBuddy 模式：无需填写 API 地址、模型与 Key，请在下方登录账号并选择模型。")
        else:
            self.test_result.setText("验证当前 Provider、API 地址和凭据是否可用。")
        self._refresh_provider_combo_labels()

    def _update_thinking_web_visibility(self, *_args) -> None:
        self._reasoning_effort_row.setVisible(self.thinking_mode.currentData() == "enabled")
        web_on = self.web_search_enabled.isChecked()
        for row in self._web_detail_rows:
            row.setVisible(web_on)
        self._web_key_row.setVisible(web_on and self.web_search_engine.currentData() in self._web_keyed_engines)
        card = self._reasoning_effort_row.parentWidget()
        if isinstance(card, SettingsCard):
            card.refresh_separators()

    def _update_vision_visibility(self, reuse_chat_model: bool) -> None:
        for row in self._vision_override_rows:
            row.setVisible(not reuse_chat_model)
        card = self._vision_override_rows[0].parentWidget() if self._vision_override_rows else None
        if isinstance(card, SettingsCard):
            card.refresh_separators()

    def _background_style_label(self) -> str:
        """当前对话窗口风格的展示名（裁切行标签、编辑器标题共用）。"""
        return CHAT_UI_STYLE_LABELS.get(self._background_style, self._background_style)

    def _background_fill_mode(self) -> str:
        return str(self.background_fill.currentData() or "cover")

    def _update_background_visibility(self, _index: int = -1) -> None:
        crop_row = getattr(self, "_background_crop_row", None)
        row = getattr(self, "_background_file_row", None)
        if row is not None:
            row.setVisible(self.background_select.currentData() == "custom")
            has_image = bool(self.background_select.currentData())
            for detail_row in getattr(self, "_background_detail_rows", []):
                detail_row.setVisible(has_image)
            # contain/stretch 下取景框被渲染路径整体忽略（见 themes.py 的 fill 语义），
            # 裁切入口一并隐藏，免得用户存下一个不生效的框。
            if crop_row is not None:
                crop_row.setVisible(has_image and self._background_fill_mode() == "cover")
            card = row.parentWidget()
            if isinstance(card, SettingsCard):
                card.refresh_separators()
        card_opacity_row = getattr(self, "_message_card_opacity_row", None)
        if card_opacity_row is not None:
            card_opacity_row.setVisible(self._background_style == "modern")
        if crop_row is not None:
            title = f"裁切取景（{self._background_style_label()}）"
            if crop_row.label.text() != title:
                crop_row.label.setText(title)
                crop_row.control.setAccessibleName(title)
        if getattr(self, "background_crop_btn", None) is not None:
            self.background_crop_btn.setText("裁切取景…")
            self.background_crop_btn.setEnabled(True)

    def _crop_background(self) -> None:
        """打开裁切取景编辑器：结果记入 _bg_crop_edits，save() 时按背景值合并落盘。"""
        from .crop_dialog import CropDialog
        from .themes import get_theme
        from .widgets import resolve_bg_pixmap

        self.config.reload()  # 打开期间外部可能即存改动：初始框必须读磁盘最新
        value = self._current_background_value()
        pix = resolve_bg_pixmap(value) if value else None
        if pix is None:
            self.background_crop_btn.setText("无可裁背景")
            self.background_crop_btn.setEnabled(False)
            return
        _unset = object()
        initial = self._bg_crop_edits.get(value, _unset)
        if initial is _unset:  # 会话编辑集里没有才读配置（上面已 reload 到磁盘最新）
            initial = (self.config.get('chat_bg_crops', {}) or {}).get(value)
        if initial is None and value.startswith("builtin:"):
            theme = get_theme(value[8:])
            initial = tuple(theme["focus"]) if theme else None
        aspect = CHAT_UI_VIEW_ASPECT.get(self._background_style, CHAT_UI_VIEW_ASPECT["classic"])
        dlg = CropDialog(pix, initial, self, self._background_style_label(), aspect)
        accepted = dlg.exec()
        reset, box = dlg.result_box() if accepted else (False, None)
        dlg.deleteLater()  # 延迟析构：对话框持有整张背景 QPixmap，不随使用次数累积
        if accepted:
            self._bg_crop_edits[value] = None if reset else [round(float(v), 4) for v in box]

    # ------------------------------------------------------------ API 列表管理
    @staticmethod
    def _provider_label(p) -> str:
        name = str(p.name or p.provider_id)
        if getattr(p, 'backend', 'dsh') == 'workbuddy':
            wb_model = str(getattr(p, 'workbuddy_model', '') or '').strip() or 'auto'
            return f"{name} · {wb_model}"
        model = str(p.model or '').strip()
        return f"{name} · {model}" if model else name

    @staticmethod
    def _blend(base: QColor, tint: QColor, ratio: float) -> QColor:
        """把强调色按低比例混进底色，得到随主题自适应的淡色行底。"""
        return QColor(
            round(base.red() * (1 - ratio) + tint.red() * ratio),
            round(base.green() * (1 - ratio) + tint.green() * ratio),
            round(base.blue() * (1 - ratio) + tint.blue() * ratio),
        )

    def _active_row_palette(self) -> tuple[QColor, QColor]:
        """当前行的 (淡色底, 强调色前景)。从控件 palette 取值，深浅主题自动适配。"""
        pal = self.provider_table.palette()
        base = pal.color(self.provider_table.backgroundRole())
        accent = pal.color(QPalette.ColorRole.Highlight)
        # 强调色在浅底上常偏亮，压暗一档保证文字对比度；深色主题下则提亮
        if base.lightness() > 128:
            accent = accent.darker(115)
        else:
            accent = accent.lighter(115)
        return self._blend(base, accent, 0.12), accent

    def _refresh_provider_table(self) -> None:
        """列出所有已添加的 API（每个一行，互不覆盖），Key 仅显示后 4 位；
        当前使用的 API 用淡色行底 + 强调色名称 + 状态徽章标识，不使用 Qt 选中态。"""
        if not hasattr(self, 'provider_table'):
            return
        store = self._secret_store_type()
        table = self.provider_table
        active = self.settings.active_provider
        row_bg, accent = self._active_row_palette()
        # 状态徽章用红色，随底色深浅选对比度足够的红；QSS 的 QTableView{color}
        # 会盖掉 item 的 setForeground，所以下面用独立控件 + ID 选择器强制着色。
        status_red = QColor("#c5221f") if row_bg.lightness() > 128 else QColor("#ff8a80")
        pid_to_row: dict[str, int] = {}
        table.setRowCount(len(self.settings.providers))
        for row, (pid, p) in enumerate(self.settings.providers.items()):
            pid_to_row[pid] = row
            is_active = pid == active
            draft = self._provider_drafts.get(pid, {})
            # Key 读取优先级：当前输入框(正在编辑) -> 草稿 -> keyring -> 明文回退
            key = ''
            if is_active and hasattr(self, 'key'):
                key = self.key.text().strip()
            if not key:
                key = str(draft.get('key') or '')
            if not key:
                key = store.get(getattr(p, 'api_key_ref', '')) or str(getattr(p, 'api_key', '') or '')
            backend_id = (
                str(self.backend.currentData() or getattr(p, 'backend', 'openai'))
                if is_active and hasattr(self, 'backend')
                else str(draft.get('backend', getattr(p, 'backend', 'openai')))
            )
            backend = {'dsh': 'DSH', 'workbuddy': 'WorkBuddy'}.get(backend_id, 'OpenAI')
            masked = '账号登录' if backend_id == 'workbuddy' else (('••••' + key[-4:]) if len(key) >= 4 else ('••••' if key else '—'))
            wb_model_id = (
                self._current_workbuddy_model()
                if is_active and hasattr(self, 'workbuddy_model')
                else str(draft.get('workbuddy_model', getattr(p, 'workbuddy_model', '')) or '')
            )
            display_model = (
                self._workbuddy_model_display(wb_model_id)
                if backend_id == 'workbuddy'
                else str(p.model or '—')
            )
            values = [
                str(p.name or pid),
                display_model,
                backend,
                masked,
                '● 使用中' if is_active else '',
            ]
            for col, text in enumerate(values):
                item = QTableWidgetItem(text)
                item.setToolTip(text)
                if is_active:
                    item.setBackground(row_bg)
                    if col == 0:
                        item.setForeground(accent)
                        font = item.font()
                        font.setBold(True)
                        item.setFont(font)
                table.setItem(row, col, item)

            # 状态列：用独立 QLabel 徽章显示红色「使用中」。QSS 里
            # `QTableView { color: #202020 }` 会盖掉 QTableWidgetItem 的
            # setForeground，ID 选择器优先级更高，红色才会真正显示。
            if is_active:
                badge = QLabel("● 使用中", table)
                badge.setObjectName("apiStatusBadge")
                badge.setAlignment(Qt.AlignmentFlag.AlignCenter)
                badge.setStyleSheet(
                    f"QLabel#apiStatusBadge {{ color: {status_red.name()}; "
                    f"font-weight: 600; background: {row_bg.name()}; "
                    f"border-radius: 4px; padding: 1px 6px; }}"
                )
                table.setCellWidget(row, 4, badge)
            else:
                # 切换后旧徽章会残留在 cellWidget 里，非当前行必须清空
                table.setCellWidget(row, 4, None)

            # 操作列：切换 + 删除，绑定 pid 避免行号变化后错删
            actions = QWidget(table)
            lay = QHBoxLayout(actions)
            lay.setContentsMargins(4, 2, 4, 2)
            lay.setSpacing(4)
            switch_btn = QPushButton("使用中" if is_active else "切换", actions)
            switch_btn.setProperty("variant", "ghost")
            switch_btn.setToolTip("当前正在使用的 API" if is_active else "设为当前使用的 API")
            switch_btn.setEnabled(not is_active)
            switch_btn.clicked.connect(lambda _c=False, x=pid: self._switch_to_provider(x))
            delete_btn = QPushButton("删除", actions)
            delete_btn.setProperty("variant", "ghost")
            delete_btn.setToolTip("删除这个 API 及其保存的 Key")
            delete_btn.setEnabled(len(self.settings.providers) > 1)
            delete_btn.clicked.connect(lambda _c=False, x=pid: self._delete_provider_by_id(x))
            lay.addWidget(switch_btn)
            lay.addWidget(delete_btn)
            lay.addStretch(1)
            if is_active:
                # 只染容器本身：无选择器的 setStyleSheet 会级联到子按钮，把「使用中/删除」
                # 也染成同色；用 objectName 限定后按钮保留各自的 ghost 样式。
                actions.setObjectName("apiActiveRowActions")
                actions.setStyleSheet(
                    f"QWidget#apiActiveRowActions {{ background: {row_bg.name()}; }}"
                )
            table.setCellWidget(row, 5, actions)

        self._provider_table_row_map = pid_to_row

    def _switch_to_provider(self, provider_id: str) -> None:
        """切换到指定 API：先保存当前编辑，再加载目标配置并标记 active。"""
        if provider_id not in self.settings.providers:
            return
        self._capture_current_draft()
        self._loading_provider = True
        try:
            self.provider_combo.setCurrentData(provider_id)
        finally:
            self._loading_provider = False
        self._load_provider_ui(provider_id)  # 内部会设 active_provider
        self._refresh_provider_table()

    def _delete_provider_by_id(self, provider_id: str) -> None:
        """删除指定 API（带确认），并清理其 keyring 凭据。"""
        p = self.settings.providers.get(provider_id)
        if p is None or len(self.settings.providers) <= 1:
            QMessageBox.information(self, "无法删除", "至少需要保留一个 API 配置。")
            return
        label = str(p.name or provider_id)
        reply = QMessageBox.question(
            self, "删除 API",
            f"确定删除「{label}」吗？\n它的 API Key 也会从系统凭据中移除，此操作不可撤销。",
            QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
            QMessageBox.StandardButton.No,
        )
        if reply != QMessageBox.StandardButton.Yes:
            return
        # 清理 keyring 里该 provider 的 Key（含视觉 Key）
        store = self._secret_store_type()
        for ref in (getattr(p, 'api_key_ref', ''), getattr(p, 'vision_api_key_ref', '')):
            if ref:
                store.delete(ref)
        self.settings.providers.pop(provider_id, None)
        self._provider_drafts.pop(provider_id, None)
        self._deleted_provider_ids.add(provider_id)
        next_pid = next(iter(self.settings.providers))
        self._loading_provider = True
        try:
            self.provider_combo.clear()
            for item in self.settings.providers.values():
                self.provider_combo.addItem(self._provider_label(item), item.provider_id)
            self.provider_combo.setCurrentData(next_pid)
        finally:
            self._loading_provider = False
        self._load_provider_ui(next_pid)
        self._update_provider_buttons()
        self._refresh_provider_table()

    def _on_provider_table_clicked(self, row: int, col: int) -> None:
        # 操作列有独立按钮，点它本身不触发切换
        if col == 5:
            return
        reverse = {v: k for k, v in getattr(self, '_provider_table_row_map', {}).items()}
        clicked_pid = reverse.get(row)
        if clicked_pid and clicked_pid != self.provider_combo.currentData():
            self._switch_to_provider(clicked_pid)
        # 点击 WorkBuddy 行的「模型」单元格，直接弹出实时 WorkBuddy 模型菜单方便快速切换
        if col == 1 and clicked_pid:
            p = self.settings.providers.get(clicked_pid)
            draft = self._provider_drafts.get(clicked_pid, {})
            backend_id = (
                str(self.backend.currentData() or getattr(p, 'backend', 'dsh'))
                if clicked_pid == self.settings.active_provider
                else str(draft.get('backend', getattr(p, 'backend', 'dsh')))
            )
            if backend_id == 'workbuddy':
                self._show_workbuddy_model_popup(row, col)

    def _show_workbuddy_model_popup(self, row: int, col: int) -> None:
        from PySide6.QtWidgets import QMenu

        self._populate_workbuddy_models()
        menu = QMenu(self)
        menu.setAttribute(Qt.WidgetAttribute.WA_DeleteOnClose, True)
        current = self._current_workbuddy_model()
        for item in self._wb_models:
            mid = str(item.get("id") or "")
            label = str(item.get("label") or mid or "自动（Auto）")
            text = f"{label}  ✓" if mid == current else label
            action = menu.addAction(text)
            action.triggered.connect(lambda _c=False, m=mid: self._select_workbuddy_model_from_menu(m))
        menu.addSeparator()
        refresh_act = menu.addAction("↻ 刷新 WorkBuddy 实时模型列表")
        refresh_act.triggered.connect(lambda _c=False: self._refresh_workbuddy_models_async(force_cloud=True))
        rect = self.provider_table.visualRect(self.provider_table.model().index(row, col))
        menu.popup(self.provider_table.viewport().mapToGlobal(rect.bottomLeft()))

    def _select_workbuddy_model_from_menu(self, model_id: str) -> None:
        self._set_workbuddy_model(model_id)
        self._on_workbuddy_model_changed()

    def _capture_current_draft(self) -> None:
        pid = self.settings.active_provider
        if not pid or pid not in self.settings.providers:
            return
        existing = self._provider_drafts.get(pid, {})
        key_text = self.key.text()
        vkey_text = self.vision_key.text()
        self._provider_drafts[pid] = {
            "backend": str(self.backend.currentData() or "dsh"),
            "name": self.name.text().strip(),
            "base_url": self.url.text().strip(),
            "model": self.model.text().strip(),
            # 输入框为空表示“不修改/不覆盖”，保留草稿里已录入但尚未保存的 Key；
            # 否则 _load_provider_ui() 清空输入框后会把草稿 Key 覆盖成空。
            "key": key_text if key_text else existing.get("key", ""),
            "timeout": float(self.timeout.value()),
            "temperature": float(self.temperature.value()),
            "max_tokens": int(self.tokens.value()),
            "vision_model": self.vision_model.text().strip(),
            "vision_same_as_chat": self.vision_same.isChecked(),
            "vision_base_url": self.vision_url.text().strip(),
            "vision_key": vkey_text if vkey_text else existing.get("vision_key", ""),
            "verify_ssl": not self.skip_ssl.isChecked(),
            "thinking": str(self.thinking_mode.currentData() or "auto"),
            "reasoning_effort": str(self.reasoning_effort.currentData() or "high"),
            "dsh_workspace": self.dsh_workspace.text().strip(),
            "dsh_permission_mode": str(self.dsh_permission.currentData() or "workspace-write"),
            "dsh_bin": self.dsh_bin.text().strip(),
            "dsh_sdk_path": self.dsh_sdk_path.text().strip(),
            "workbuddy_workspace": self.workbuddy_workspace.text().strip(),
            "workbuddy_model": self._current_workbuddy_model(),
            "workbuddy_bin": self.workbuddy_bin.text().strip(),
        }

    def _load_provider_ui(self, provider_id: str) -> None:
        p = self.settings.providers.get(provider_id)
        if p is None:
            return
        draft = self._provider_drafts.get(provider_id, {})
        self.settings.active_provider = provider_id
        self.backend.setCurrentData(draft.get("backend", p.backend))
        self.name.setText(draft.get("name") if draft.get("name") is not None else p.name)
        self.url.setText(draft.get("base_url") if draft.get("base_url") is not None else p.base_url)
        self.model.setText(draft.get("model") if draft.get("model") is not None else p.model)
        self.key.clear()
        self.timeout.setValue(int(draft.get("timeout", p.timeout)))
        self.temperature.setValue(float(draft.get("temperature", p.temperature)))
        self.tokens.setValue(int(draft.get("max_tokens", p.max_tokens)))
        self.vision_model.setText(draft.get("vision_model", p.vision_model))
        self.vision_same.setChecked(bool(draft.get("vision_same_as_chat", p.vision_same_as_chat)))
        self.vision_url.setText(draft.get("vision_base_url", p.vision_base_url))
        self.vision_key.clear()
        self.skip_ssl.setChecked(not bool(draft.get("verify_ssl", p.verify_ssl)))
        self.thinking_mode.setCurrentData(draft.get("thinking", p.thinking))
        self.reasoning_effort.setCurrentData(draft.get("reasoning_effort", p.reasoning_effort))
        self.dsh_workspace.setText(draft.get("dsh_workspace", p.dsh_workspace))
        self.dsh_permission.setCurrentData(draft.get("dsh_permission_mode", p.dsh_permission_mode))
        self.workbuddy_permission.setCurrentData(draft.get("dsh_permission_mode", p.dsh_permission_mode))
        self.dsh_bin.setText(draft.get("dsh_bin", p.dsh_bin))
        self.dsh_sdk_path.setText(draft.get("dsh_sdk_path", p.dsh_sdk_path))
        self.workbuddy_workspace.setText(draft.get("workbuddy_workspace", p.workbuddy_workspace))
        self._set_workbuddy_model(draft.get("workbuddy_model", p.workbuddy_model))
        self.workbuddy_bin.setText(draft.get("workbuddy_bin", p.workbuddy_bin))
        self._update_backend_visibility()
        self._update_thinking_web_visibility()
        self._update_provider_buttons()

    def _on_provider_changed(self, _index: int = -1) -> None:
        if self._loading_provider:
            return
        self._capture_current_draft()
        pid = self.provider_combo.currentData()
        if pid and pid in self.settings.providers:
            self._load_provider_ui(pid)
        self._refresh_provider_table()

    def _new_provider_id(self) -> str:
        # 避免复用已删除的 provider_id：否则保存合并时新建项会被删除集合过滤掉。
        used = set(self.settings.providers) | set(self._deleted_provider_ids)
        i = len(self.settings.providers) + 1
        while f"api-{i}" in used:
            i += 1
        return f"api-{i}"

    def _add_provider(self) -> None:
        self._capture_current_draft()
        base = self.settings.active_config
        new_id = self._new_provider_id()
        new = self._provider_config_type(
            new_id,
            name=f"新 API {len(self.settings.providers) + 1}",
            base_url=base.base_url,
            chat_path=base.chat_path,
            model=base.model,
            api_key_ref=f"provider/{new_id}",
            timeout=base.timeout,
            temperature=base.temperature,
            max_tokens=base.max_tokens,
            vision_model=base.vision_model,
            vision_same_as_chat=base.vision_same_as_chat,
            vision_base_url=base.vision_base_url,
            vision_api_key_ref=f"provider/{new_id}/vision",
            verify_ssl=base.verify_ssl,
            thinking=base.thinking,
            reasoning_effort=base.reasoning_effort,
            backend=base.backend,
            dsh_workspace=base.dsh_workspace,
            dsh_permission_mode=base.dsh_permission_mode,
            dsh_bin=base.dsh_bin,
            dsh_sdk_path=base.dsh_sdk_path,
            workbuddy_workspace=base.workbuddy_workspace,
            workbuddy_model=base.workbuddy_model,
            workbuddy_bin=base.workbuddy_bin,
        )
        self.settings.providers[new_id] = new
        self._provider_drafts[new_id] = {
            "backend": new.backend,
            "name": new.name,
            "base_url": new.base_url,
            "model": new.model,
            "key": "",
            "timeout": new.timeout,
            "temperature": new.temperature,
            "max_tokens": new.max_tokens,
            "vision_model": new.vision_model,
            "vision_same_as_chat": new.vision_same_as_chat,
            "vision_base_url": new.vision_base_url,
            "vision_key": "",
            "verify_ssl": new.verify_ssl,
            "thinking": new.thinking,
            "reasoning_effort": new.reasoning_effort,
            "dsh_workspace": new.dsh_workspace,
            "dsh_permission_mode": new.dsh_permission_mode,
            "dsh_bin": new.dsh_bin,
            "dsh_sdk_path": new.dsh_sdk_path,
            "workbuddy_workspace": new.workbuddy_workspace,
            "workbuddy_model": new.workbuddy_model,
            "workbuddy_bin": new.workbuddy_bin,
        }
        self._loading_provider = True
        try:
            self.provider_combo.addItem(self._provider_label(new), new_id)
            self.provider_combo.setCurrentIndex(self.provider_combo.count() - 1)
        finally:
            self._loading_provider = False
        self.settings.active_provider = new_id
        self._load_provider_ui(new_id)
        self._update_provider_buttons()
        self._refresh_provider_table()

    def _delete_provider(self) -> None:
        pid = self.provider_combo.currentData()
        if pid:
            self._delete_provider_by_id(pid)

    def _update_provider_buttons(self) -> None:
        self.delete_provider_btn.setEnabled(len(self.settings.providers) > 1)

    def _apply_draft_to_provider(self, provider_id: str) -> None:
        p = self.settings.providers.get(provider_id)
        draft = self._provider_drafts.get(provider_id)
        if p is None or not draft:
            return
        if draft.get("name"):
            p.name = draft["name"]
        p.base_url = draft.get("base_url") or p.base_url
        p.model = draft.get("model") or p.model
        p.timeout = float(draft.get("timeout", p.timeout))
        p.temperature = float(draft.get("temperature", p.temperature))
        p.max_tokens = int(draft.get("max_tokens", p.max_tokens))
        p.vision_model = draft.get("vision_model", p.vision_model)
        p.vision_same_as_chat = bool(draft.get("vision_same_as_chat", p.vision_same_as_chat))
        p.vision_base_url = draft.get("vision_base_url", p.vision_base_url)
        p.verify_ssl = bool(draft.get("verify_ssl", p.verify_ssl))
        p.thinking = str(draft.get("thinking", p.thinking) or "auto")
        p.reasoning_effort = str(draft.get("reasoning_effort", p.reasoning_effort) or "high")
        p.backend = str(draft.get("backend", p.backend) or "dsh")
        p.dsh_workspace = str(draft.get("dsh_workspace", p.dsh_workspace) or "")
        p.dsh_permission_mode = str(draft.get("dsh_permission_mode", p.dsh_permission_mode) or "workspace-write")
        p.dsh_bin = str(draft.get("dsh_bin", p.dsh_bin) or "")
        p.dsh_sdk_path = str(draft.get("dsh_sdk_path", p.dsh_sdk_path) or "")
        p.workbuddy_workspace = str(draft.get("workbuddy_workspace", p.workbuddy_workspace) or "")
        p.workbuddy_model = str(draft.get("workbuddy_model", p.workbuddy_model) or "")
        p.workbuddy_bin = str(draft.get("workbuddy_bin", p.workbuddy_bin) or "")
        key = str(draft.get("key") or "")
        if key:
            p.api_key_ref = p.api_key_ref or f"provider/{provider_id}"
            if not self._secret_store_type().set(p.api_key_ref, key):
                p.api_key = key
                QMessageBox.warning(self, "安全存储不可用", "无法使用系统安全存储，Key 仅本次运行保留，重启需重输。")
        vkey = str(draft.get("vision_key") or "")
        if vkey:
            p.vision_api_key_ref = p.vision_api_key_ref or f"provider/{provider_id}/vision"
            if not self._secret_store_type().set(p.vision_api_key_ref, vkey):
                p.vision_api_key = vkey
                QMessageBox.warning(self, "安全存储不可用", "无法使用系统安全存储，Key 仅本次运行保留，重启需重输。")

    def _apply_web_search_settings(self) -> None:
        web = self.settings.web_search
        web.enabled = self.web_search_enabled.isChecked()
        web.engine = str(self.web_search_engine.currentData() or "baidu")
        web.max_results = int(self.web_search_results.value())
        web.fetch_pages = self.web_search_fetch.isChecked()
        key = self.web_search_key.text().strip()
        if key:
            web.api_key_ref = web.api_key_ref or "websearch/api"
            if self._secret_store_type().set(web.api_key_ref, key):
                web.api_key = ""
            else:
                web.api_key = key
                QMessageBox.warning(self, "安全存储不可用", "无法使用系统安全存储，搜索 API Key 仅本次运行保留，重启需重输。")
            self.web_search_key.clear()
        self.settings.attach_runtime()

    def provisional_config(self):
        provider = self.settings.active_config
        return self._provider_config_type(
            provider.provider_id,
            self.name.text().strip() or provider.name,
            self.url.text().strip(),
            provider.chat_path,
            self.model.text().strip(),
            provider.api_key_ref,
            # 表单未填时回退钥匙串：凭据默认存系统钥匙串，直接读 api_key 为空
            self.key.text() or provider.api_key or self._secret_store_type().get(provider.api_key_ref),
            float(self.timeout.value()),
            float(self.temperature.value()),
            int(self.tokens.value()),
            verify_ssl=not self.skip_ssl.isChecked(),
            thinking=str(self.thinking_mode.currentData() or "auto"),
            reasoning_effort=str(self.reasoning_effort.currentData() or "high"),
            backend=str(self.backend.currentData() or "dsh"),
            dsh_workspace=self.dsh_workspace.text().strip(),
            dsh_permission_mode=str(self.dsh_permission.currentData() or "workspace-write"),
            dsh_bin=self.dsh_bin.text().strip(),
            dsh_sdk_path=self.dsh_sdk_path.text().strip(),
            workbuddy_workspace=self.workbuddy_workspace.text().strip(),
            workbuddy_model=self._current_workbuddy_model(),
            workbuddy_bin=self.workbuddy_bin.text().strip(),
        )

    def _run_test(self) -> None:
        if self._test_thread is not None and self._test_thread.is_alive():
            return
        self.test_button.setEnabled(False)
        self.test_button.setText("测试中…")
        self.test_result.setText("正在连接模型服务…")
        self._test_thread = threading.Thread(
            target=self._run_test_worker,
            args=(self.provisional_config(),),
            daemon=True,
            name="pet-modern-settings-connection-test",
        )
        self._test_thread.start()

    def _run_test_worker(self, provider) -> None:
        backend = getattr(provider, 'backend', 'dsh')
        if backend == 'dsh':
            from .providers import test_connection_dsh
            result = test_connection_dsh(provider, timeout=30.0)
        elif backend == 'workbuddy':
            from .providers import test_connection_workbuddy
            result = test_connection_workbuddy(provider, timeout=40.0)
        else:
            result = self._test_connection(provider, timeout=10.0)
        # 对话框可能在测试在飞时被关闭销毁（WA_DeleteOnClose）：直接
        # self.test_done.emit 会对已删 C++ 对象 RuntimeError。
        _safe_emit(self, "test_done", *result)

    def _on_test_done(self, ok: bool, message: str) -> None:
        self.test_button.setEnabled(True)
        self.test_button.setText("测试连接")
        self.test_result.setText(message)
        self.test_result.setStyleSheet("color: #16843b;" if ok else "color: #c9362b;")
        self._test_thread = None
        if self.backend.currentData() == "workbuddy":
            self._refresh_workbuddy_login_status()

    def _edit_roleplay_scene(self) -> None:
        """打开场景卡编辑窗；结果先留在本页，随宿主的 save() 一起按每宠键落盘。"""
        dialog = RoleplaySceneDialog(self._roleplay_scene, self._roleplay_cast, self)
        accepted = dialog.exec()
        if accepted == QDialog.DialogCode.Accepted:
            self._roleplay_scene, self._roleplay_cast = dialog.values()
        dialog.deleteLater()

    def _save_api_now(self) -> None:
        """把当前填写的 API 立即落盘（不关闭设置窗口）。

        只提交 ``chat`` 段：调用全页 ``save()`` 会把设置窗口里其它分页尚未确认的
        控件值也一起写进去。这里以 config 内存快照为基底合并本页的新增/删除/草稿，
        再由 ``Config.save()`` 的三路合并写盘——未改动的键不会被旧快照回滚。
        """
        pid = self.provider_combo.currentData()
        if not pid or pid not in self.settings.providers:
            self._show_api_save_result(False, "当前没有可保存的 API。")
            return
        self.settings.active_provider = pid
        self._capture_current_draft()

        old_settings = self.settings
        settings = self.config.chat_settings()
        for provider_id in list(settings.providers):
            if provider_id in self._deleted_provider_ids:
                settings.providers.pop(provider_id, None)
        for provider_id, provider in old_settings.providers.items():
            if (provider_id not in settings.providers
                    and provider_id not in self._deleted_provider_ids):
                settings.providers[provider_id] = provider
        settings.active_provider = pid if pid in settings.providers else next(iter(settings.providers))
        settings.default_system_prompt = self.prompt.toPlainText().strip()
        self.settings = settings
        for provider_id in list(settings.providers):
            self._apply_draft_to_provider(provider_id)
        self.config.set_chat_settings(settings)
        ok = bool(self.config.save())

        if ok:
            # Key 已写入钥匙串，清掉输入框与草稿里的明文，避免重复写入/残留
            self.key.clear()
            draft = self._provider_drafts.get(pid)
            if draft:
                draft["key"] = ""
            self._refresh_provider_table()
            self._show_api_save_result(True, f"已保存「{settings.providers[pid].name}」，可继续添加或切换 API。")
        else:
            self._show_api_save_result(False, "保存失败：配置文件写入被拒绝，请稍后重试或用「保存并退出」。")

    def _show_api_save_result(self, ok: bool, message: str) -> None:
        label = getattr(self, "test_result", None)
        if label is not None:
            label.setText(message)
            label.setStyleSheet("color: #16843b;" if ok else "color: #c9362b;")
        if ok:
            self.save_api_button.setText("已保存")
            QTimer.singleShot(2200, lambda: self.save_api_button.setText("保存 API"))

    def save(self) -> None:
        # 保存前基于磁盘最新配置重取快照：另一个设置窗口（AI 设置/桌宠设置 AI 页）
        # 可能在本窗口打开期间改过 Provider 结构；先保留本窗口的 provider 草稿/
        # 新增/删除，再与磁盘快照合并，避免覆盖其它窗口新增的结构。
        old_settings = self.settings
        self._capture_current_draft()
        self.settings = self.config.chat_settings()
        for pid in list(self.settings.providers):
            if pid in self._deleted_provider_ids:
                self.settings.providers.pop(pid, None)
        for pid, provider in old_settings.providers.items():
            if pid not in self.settings.providers and pid not in self._deleted_provider_ids:
                self.settings.providers[pid] = provider
        active_pid = self.provider_combo.currentData()
        if active_pid in self.settings.providers:
            self.settings.active_provider = active_pid
        elif self.settings.providers:
            self.settings.active_provider = next(iter(self.settings.providers))
        for pid in list(self.settings.providers):
            self._apply_draft_to_provider(pid)
        self.settings.default_system_prompt = self.prompt.toPlainText().strip()
        # 场景扮演三键是每宠键：SlotRoutedConfig 会把它们写进这只宠的 slot 档案。
        self.config.set("roleplay_enabled", self.roleplay_enabled.isChecked())
        self.config.set("roleplay_scene", self._roleplay_scene)
        self.config.set("roleplay_cast", self._roleplay_cast)
        self._apply_web_search_settings()
        self.config.set("chat_ui_style", self.chat_ui_style.currentData())
        theme_mode = str(self.theme_mode_select.currentData() or "system")
        if theme_mode not in ("light", "dark", "system"):
            theme_mode = "system"
        self.config.set("modern_chat_theme_mode", theme_mode)
        self._capture_background_value()
        # 按风格脏标记合并：只回写本窗口编辑过的风格，未触风格保持磁盘最新值
        # （宿主 save 前已 reload），打开期间外部对它们的即存改动不被快照回滚。
        # 粒度是风格而非按键：动过某风格即整组写回该风格的三个键。
        if "classic" in self._bg_edited_styles:
            self.config.set("chat_background", self._background_values["classic"])
            self.config.set("chat_background_opacity", self._background_display["classic"]["opacity"])
            self.config.set("chat_background_fill", self._background_display["classic"]["fill"])
        if "modern" in self._bg_edited_styles:
            self.config.set("modern_chat_background", self._background_values["modern"])
            self.config.set("modern_chat_background_opacity", self._background_display["modern"]["opacity"])
            self.config.set("modern_chat_background_fill", self._background_display["modern"]["fill"])
        if self._bg_crop_edits:
            # save() 跑在宿主 config.reload() 之后，这里读到的是磁盘最新：只覆盖
            # 本窗口编辑/重置过的键，外部对其他背景的即存改动原样保留。
            # 注意：此处绝不能再 reload()——本页 save 之前宿主已写入其它页的键，
            # reload 会把它们全部冲掉。
            crops = dict(self.config.get("chat_bg_crops", {}) or {})
            for key, box in self._bg_crop_edits.items():
                if box is None:
                    crops.pop(key, None)
                else:
                    crops[key] = box
            self.config.set("chat_bg_crops", crops)
            self._bg_crop_edits.clear()  # 落盘后编辑集失效：页面若复用，None 删除标记不得再次删外部新写入
        self.config.set("modern_chat_card_opacity", self.message_card_opacity.value())
        # 系统通知按脏标记合并：未拨动开关保持磁盘最新值（宿主 save 前已 reload），
        # 打开期间外部（老聊天设置即存）对该键的改动不被构造期快照回滚。
        if self._system_notify_dirty:
            self.config.set("system_notifications_enabled", self.system_notify_check.isChecked())
        self.config.set("chat_reply_voice_enabled", self.chat_reply_voice.isChecked())
        self.config.set("chat_memory_enabled", self.chat_memory_enabled.isChecked())
        self.config.set("chat_memory_auto_extract", self.chat_memory_auto_extract.isChecked())
        self.config.set("chat_memory_extract_interval", int(self.chat_memory_extract_interval.value()))
        self.config.set_chat_settings(self.settings)

    def _chat_memory(self) -> ChatMemory:
        """当前角色的对话全局记忆（与聊天窗同一份文件；设置页常是独立进程，
        跨进程互斥在 ChatMemory 的 QLockFile 层）。"""
        character = str(self.config.get("character") or "")
        return ChatMemory(memory_path(self.config.dir, getattr(self.config, "instance_id", ""), character))

    def _open_memory_manager(self):
        dialog = ChatMemoryDialog(self._chat_memory(), self)
        dialog.setAttribute(Qt.WidgetAttribute.WA_DeleteOnClose, True)
        dialog.show()
        return dialog


class RoleplaySceneDialog(QDialog):
    """场景卡编辑窗：场景描述多行 + 在场人物多行（每行一个「名字：描述」）。"""

    SCENE_PLACEHOLDER = "示例：雨夜的便利店，灯管忽明忽暗，货架上只剩最后一盒草莓牛奶。"
    CAST_PLACEHOLDER = "示例：店员阿澈：总在擦同一个杯子，说话前先叹口气。"

    def __init__(self, scene: str = "", cast: str = "", parent=None):
        super().__init__(parent)
        self.setObjectName("roleplay-scene-dialog")
        self.setWindowTitle("场景卡")
        self.setMinimumWidth(520)
        root = QVBoxLayout(self)
        root.setContentsMargins(18, 18, 18, 18)
        root.setSpacing(10)

        intro = QLabel(
            "场景卡决定「在哪演」，人设决定「它是谁」，两组互不影响。"
            "留空则只开启扮演格式，不约束设定。",
            self,
        )
        intro.setWordWrap(True)
        root.addWidget(intro)

        scene_label = QLabel(f"场景描述（时间 / 地点 / 氛围，≤{ROLEPLAY_SCENE_MAX_CHARS} 字）", self)
        root.addWidget(scene_label)
        self.scene_edit = QPlainTextEdit(self)
        self.scene_edit.setPlaceholderText(self.SCENE_PLACEHOLDER)
        self.scene_edit.setPlainText(str(scene or ""))
        self.scene_edit.setMinimumHeight(100)
        root.addWidget(self.scene_edit)
        self.scene_counter = QLabel(self)
        self.scene_counter.setObjectName("roleplay-scene-counter")
        root.addWidget(self.scene_counter)

        cast_label = QLabel(
            f"在场人物（每行一个「名字：一句辨识度描述」，≤{ROLEPLAY_CAST_MAX_CHARS} 字）",
            self,
        )
        root.addWidget(cast_label)
        self.cast_edit = QPlainTextEdit(self)
        self.cast_edit.setPlaceholderText(self.CAST_PLACEHOLDER)
        self.cast_edit.setPlainText(str(cast or ""))
        self.cast_edit.setMinimumHeight(120)
        root.addWidget(self.cast_edit)
        self.cast_counter = QLabel(self)
        self.cast_counter.setObjectName("roleplay-cast-counter")
        root.addWidget(self.cast_counter)

        self.truncation_hint = QLabel(self)
        self.truncation_hint.setObjectName("roleplay-truncation-hint")
        self.truncation_hint.setWordWrap(True)
        self.truncation_hint.setStyleSheet("color: #c9362b;")
        self.truncation_hint.hide()
        root.addWidget(self.truncation_hint)

        buttons = QDialogButtonBox(
            QDialogButtonBox.StandardButton.Save | QDialogButtonBox.StandardButton.Cancel,
            parent=self,
        )
        self.save_button = buttons.button(QDialogButtonBox.StandardButton.Save)
        self.save_button.setText("保存")
        buttons.button(QDialogButtonBox.StandardButton.Cancel).setText("取消")
        buttons.accepted.connect(self._on_save_clicked)
        buttons.rejected.connect(self.reject)
        root.addWidget(buttons)

        self._truncated = False       # 本次 values() 是否发生了截断（防御分支用）
        self.scene_edit.textChanged.connect(self._on_edited)
        self.cast_edit.textChanged.connect(self._on_edited)
        self._update_counters()

    @staticmethod
    def _truncate_scene(text: str) -> tuple[str, bool]:
        """场景按字符截断，保留末尾 ``…``（总长仍不超过上限）。"""
        if len(text) <= ROLEPLAY_SCENE_MAX_CHARS:
            return text, False
        return text[: ROLEPLAY_SCENE_MAX_CHARS - 1] + "…", True

    @staticmethod
    def _truncate_cast(text: str) -> tuple[str, bool]:
        """人物按整行截断：放不下的整行直接不要，绝不从某一行中间切断。"""
        kept: list[str] = []
        used = 0
        for line in text.split("\n"):
            extra = len(line) + (1 if kept else 0)
            if used + extra > ROLEPLAY_CAST_MAX_CHARS:
                return "\n".join(kept), True
            kept.append(line)
            used += extra
        return text, False

    @staticmethod
    def _set_counter(label: QLabel, length: int, limit: int) -> bool:
        label.setText(f"{length}/{limit}")
        over = length > limit
        label.setStyleSheet("color: #c9362b;" if over else "color: rgba(128,128,128,0.9);")
        return over

    def _update_counters(self) -> None:
        # 计数与禁用判据必须和 values() 的落盘口径一致：先 strip 再算长度。
        # 否则尾随空行会让计数超限、保存按钮被锁死，而 values() 实际存的是合规内容。
        scene_over = self._set_counter(
            self.scene_counter, len(self.scene_edit.toPlainText().strip()),
            ROLEPLAY_SCENE_MAX_CHARS)
        cast_over = self._set_counter(
            self.cast_counter, len(self.cast_edit.toPlainText().strip()),
            ROLEPLAY_CAST_MAX_CHARS)
        over = scene_over or cast_over
        if over:
            # 超限就不让保存：用户看得见红计数与这句话，自己删到范围内。
            # 不做「保存时静默截断」——那是把用户写的内容无声丢掉。
            self.truncation_hint.setText("超出上限，请删减到上限以内再保存（不会自动截断）")
            self.truncation_hint.show()
        else:
            self.truncation_hint.hide()
        self.save_button.setEnabled(not over)

    def _on_edited(self) -> None:
        self._update_counters()

    def _show_truncation(self, scene_cut: bool, cast_cut: bool) -> None:
        parts: list[str] = []
        if scene_cut:
            parts.append(f"场景描述超出 {ROLEPLAY_SCENE_MAX_CHARS} 字，已截断并补「…」。")
        if cast_cut:
            parts.append(
                f"在场人物超出 {ROLEPLAY_CAST_MAX_CHARS} 字，已按整行截断（没有切断某一行）。")
        self.truncation_hint.setText(" ".join(parts))
        self.truncation_hint.show()

    def _on_save_clicked(self) -> None:
        """保存。内容超限时保存按钮是禁用的（见 ``_update_counters``），点不动。

        下面这条 ``_truncated`` 分支只是防御：万一外部代码绕开按钮直接 accept，
        也不会把截断后的内容当成用户原样内容静默存下去。
        """
        self.values()
        if self._truncated:
            return
        self.accept()

    def values(self) -> tuple[str, str]:
        """返回 (场景描述, 在场人物)，多行内部换行原样保留。

        正常路径（用户在对话框里操作）不会走到截断：超限时保存按钮禁用，用户必须先删。
        这里的截断只是**防御性兜底**（外部代码直接调 values 时），场景按字符截断并补
        ``…``、人物按整行截断，一旦发生就把提示摆出来。
        """
        scene_raw = self.scene_edit.toPlainText().strip()
        cast_raw = self.cast_edit.toPlainText().strip()
        scene, scene_cut = self._truncate_scene(scene_raw)
        cast, cast_cut = self._truncate_cast(cast_raw)
        self._truncated = scene_cut or cast_cut
        if self._truncated:
            self._show_truncation(scene_cut, cast_cut)
        return scene, cast


class ChatMemoryDialog(QDialog):
    """「记忆管理」对话框：四层分组 / 单条改层 / 删除 / 归档 topic 恢复 / 全部清空。

    每次操作后从 ChatMemory 重读重排：本对话框（可能在独立设置进程）与主进程
    聊天窗的「记住：……」/「钉为记忆」写同一个 memory.json，展示以盘上为准。
    """

    def __init__(self, memory: ChatMemory, parent=None):
        super().__init__(parent)
        self.memory = memory
        self._rows: list[QWidget] = []  # 只数条目行（组标题不计），兼容旧测试口径
        self.setObjectName("chat-memory-dialog")
        self.setWindowTitle("记忆管理")
        self.setMinimumWidth(460)
        root = QVBoxLayout(self)
        root.setContentsMargins(16, 16, 16, 16)
        root.setSpacing(10)

        self.scroll = QScrollArea(self)
        self.scroll.setWidgetResizable(True)
        self.scroll.setMinimumHeight(180)
        self.scroll.setMaximumHeight(380)
        self.host = QWidget()
        self.host_layout = QVBoxLayout(self.host)
        self.host_layout.setContentsMargins(0, 0, 0, 0)
        self.host_layout.setSpacing(6)
        self.scroll.setWidget(self.host)
        root.addWidget(self.scroll, 1)

        footer = QHBoxLayout()
        footer.setContentsMargins(0, 0, 0, 0)
        self.count_label = QLabel(self)
        self.count_label.setObjectName("chat-memory-count")
        footer.addWidget(self.count_label)
        footer.addStretch(1)
        self.clear_btn = QPushButton("全部清空…", self)
        self.clear_btn.setProperty("variant", "ghost")
        self.clear_btn.clicked.connect(self._clear_all)
        footer.addWidget(self.clear_btn)
        close_btn = QPushButton("关闭", self)
        close_btn.clicked.connect(self.accept)
        footer.addWidget(close_btn)
        root.addLayout(footer)
        self._reload()

    def _row_count(self) -> int:
        return len(self._rows)

    def _reload(self) -> None:
        # 清空所有布局项（含上一次的 stretch），避免反复改层/恢复后残留 spacer。
        while self.host_layout.count():
            item = self.host_layout.takeAt(0)
            widget = item.widget()
            if widget is not None:
                widget.deleteLater()
        self._rows = []
        groups = self.memory.load_grouped()
        now = datetime.now().astimezone()
        total = sum(len(entries) for entries in groups.values())
        if not total:
            empty = QLabel(
                "还没有记忆。在对话里说「记住：……」「记住偏好：……」「记住教训：……」"
                "「记住话题：……」，或点消息气泡上的图钉添加。",
                self.host,
            )
            empty.setWordWrap(True)
            self.host_layout.addWidget(empty)
            self._rows.append(empty)
        for layer in LAYERS:
            entries = groups[layer]
            if not entries:
                continue
            header = QLabel(f"{LAYER_LABELS[layer]}（{len(entries)}）", self.host)
            header.setObjectName(f"chat-memory-group-{layer}")
            header.setStyleSheet(
                "font-weight: 600; color: rgba(160,160,160,0.95); margin-top: 4px;")
            self.host_layout.addWidget(header)
            for entry in entries:
                row = self._entry_row(entry, layer, now)
                self.host_layout.addWidget(row)
                self._rows.append(row)
        self.host_layout.addStretch(1)
        self.count_label.setText(
            f"共 {total} 条（上限 100 条 / 4000 字）" if total else "")
        self.clear_btn.setEnabled(total > 0)

    def _entry_row(self, entry: dict, layer: str, now: datetime) -> QWidget:
        row = QWidget(self.host)
        layout = QHBoxLayout(row)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.setSpacing(8)
        # 来源标记：manual = 手动钉（档 A），auto = 回复后自动提炼（档 B）
        source_badge = QLabel("自动" if str(entry.get("source")) == "auto" else "手动", row)
        source_badge.setObjectName("chat-memory-source")
        source_badge.setStyleSheet(
            "color: rgba(128,128,128,0.9); font-size: 11px;"
            "border: 1px solid rgba(128,128,128,0.35); border-radius: 4px; padding: 0 4px;")
        layout.addWidget(source_badge, 0, Qt.AlignmentFlag.AlignTop)
        archived = layer == "topic" and is_archived(entry, now)
        text = QLabel(str(entry.get("text", "")), row)
        text.setWordWrap(True)
        text.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
        if archived:
            text.setStyleSheet("color: rgba(128,128,128,0.6);")
        layout.addWidget(text, 1)
        entry_id = str(entry.get("id", ""))
        if not archived:
            # 单条改层：四层下拉（改层立即落盘并重排）。归档行不渲染层下拉
            # （v2b E：`update_layer` 会清 archived，等于第二条静默恢复通道），
            # 只保留「恢复」按钮。
            layer_combo = QComboBox(row)
            layer_combo.setObjectName(f"chat-memory-layer-{entry_id}")
            layer_combo.setFixedWidth(92)
            for name in LAYERS:
                layer_combo.addItem(LAYER_LABELS[name], name)
            layer_combo.setCurrentIndex(LAYERS.index(layer_of(entry)))
            layer_combo.currentIndexChanged.connect(
                lambda _index, eid=entry_id, combo=layer_combo: self._change_layer(
                    eid, str(combo.currentData())))
            layout.addWidget(layer_combo, 0, Qt.AlignmentFlag.AlignTop)
        if archived:
            restore_btn = QPushButton("恢复", row)
            restore_btn.setObjectName(f"chat-memory-restore-{entry_id}")
            restore_btn.setProperty("variant", "ghost")
            restore_btn.clicked.connect(
                lambda _checked=False, eid=entry_id: self._restore_entry(eid))
            layout.addWidget(restore_btn, 0, Qt.AlignmentFlag.AlignTop)
        delete_btn = QPushButton("删除", row)
        delete_btn.setProperty("variant", "ghost")
        delete_btn.clicked.connect(lambda _checked=False, eid=entry_id: self._delete_entry(eid))
        layout.addWidget(delete_btn)
        return row

    def _change_layer(self, entry_id: str, layer: str) -> None:
        if not self.memory.update_layer(entry_id, layer):
            QMessageBox.warning(self, "改层失败", "记忆文件正被占用，请稍后再试。")
        self._reload()

    def _restore_entry(self, entry_id: str) -> None:
        if not self.memory.restore_topic(entry_id):
            QMessageBox.warning(self, "恢复失败", "记忆文件正被占用，请稍后再试。")
        self._reload()

    def _delete_entry(self, entry_id: str) -> None:
        if not self.memory.remove(entry_id):
            QMessageBox.warning(self, "删除失败", "记忆文件正被占用，请稍后再试。")
        self._reload()

    def _clear_all(self) -> None:
        entries = self.memory.load()
        if not entries:
            return
        answer = QMessageBox.question(
            self,
            "清空全部记忆",
            f"确定删除全部 {len(entries)} 条记忆吗？此操作不可撤销。",
            QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
            QMessageBox.StandardButton.No,
        )
        if answer != QMessageBox.StandardButton.Yes:
            return
        # clear() 返回本次是否真的清空：拿不到跨进程锁（主进程正在写）= 这次没清，
        # 必须如实提示，不能无条件报"已清空"（同 proactive_memory 设置页口径）。
        if not self.memory.clear():
            QMessageBox.warning(self, "记忆清空失败", "记忆文件正被占用，请稍后再试。")
        self._reload()
