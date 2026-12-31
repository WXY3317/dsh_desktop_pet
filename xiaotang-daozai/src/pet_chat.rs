//! WorkBuddy 风格极简 AI 对话窗口 + 1:1 直连原版 `dsh_codex` AI 配置（`%APPDATA%\dsh-pet-standalone\config.json`）：
//! - 直接读写原版 `chat.providers` / `chat.active_provider` / `chat.default_system_prompt` / `chat.web_search`；
//! - 原生支持 4 种后端：`WorkBuddy`（直调本机 WorkBuddy / CodeBuddy CLI 流式输出）、`DSH Agent`、`Antigravity`（直调本机 `agy` CLI 双向 `stream-json`）、`OpenAI 兼容 API`；
//! - 极简居中欢迎态（`{角色名}, 我帮你` + 右上角探头桌宠 + 悬浮圆角大输入框）+ 实时 SSE / CLI stream-json 流式对话。

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Pos2, Rect, TextureHandle, Vec2};

/// 常用 OpenAI 兼容服务商预设（名称, API 地址, 默认模型）。
pub const AI_PROVIDER_PRESETS: &[(&str, &str, &str)] = &[
    ("DeepSeek 官方", "https://api.deepseek.com/v1", "deepseek-chat"),
    ("OpenAI", "https://api.openai.com/v1", "gpt-4o-mini"),
    ("智谱 GLM", "https://open.bigmodel.cn/api/paas/v4", "glm-4-flash"),
    ("通义千问 Qwen", "https://dashscope.aliyuncs.com/compatible-mode/v1", "qwen-plus"),
    ("Moonshot Kimi", "https://api.moonshot.cn/v1", "moonshot-v1-8k"),
    ("SiliconFlow", "https://api.siliconflow.cn/v1", "deepseek-ai/DeepSeek-V3"),
    ("OpenRouter", "https://openrouter.ai/api/v1", "deepseek/deepseek-chat"),
    ("本地 Ollama", "http://127.0.0.1:11434/v1", "qwen2.5:7b"),
];

pub const WORKBUDDY_MODEL_PRESETS: &[&str] = &[
    "deepseek-v4.1-flash",
    "deepseek-v4-flash",
    "claude-sonnet-4-5",
    "gpt-5.2-codex",
    "gemini-2.5-pro",
    "auto",
];

pub const DSH_MODEL_PRESETS: &[(&str, &str)] = &[
    ("deepseek-flash", "DeepSeek-V4.1-Flash · 快速"),
    ("deepseek-v4-pro", "DeepSeek-V4-Pro · 旗舰"),
];

pub const ANTIGRAVITY_MODEL_PRESETS: &[(&str, &str)] = &[
    ("auto", "跟随 CLI 默认"),
    ("gemini-4-neon-high", "Gemini Neon (High)"),
    ("gemini-4-neon-xhigh", "Gemini Neon (XHigh)"),
    ("gemini-4-carbon-high", "Gemini Carbon (High)"),
    ("gemini-4-hydrogen-high", "Gemini Hydrogen (High)"),
    ("gemini-4-hydrogen-medium", "Gemini Hydrogen (Medium)"),
    ("gemini-pro-orchestrator-neon", "Orchestrator (Neon)"),
    ("claude-sonnet-5-5-high", "Claude Sonnet 5.5 (High)"),
    ("claude-opus-5-5-high", "Claude Opus 5.5 (High)"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AntigravityModel {
    pub id: String,
    pub name: String,
}

pub fn antigravity_model_display_label(model_id: &str, live_models: &[AntigravityModel]) -> String {
    let trimmed = model_id.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        return "CLI 默认".into();
    }
    if let Some(m) = live_models.iter().find(|m| m.id == trimmed) {
        return m.name.clone();
    }
    if let Some((_, lbl)) = ANTIGRAVITY_MODEL_PRESETS
        .iter()
        .find(|(id, _)| *id == trimmed)
    {
        return (*lbl).to_string();
    }
    trimmed.to_string()
}

fn dsh_model_display_label(model_id: &str) -> String {
    match normalize_dsh_sdk_model(model_id).as_str() {
        "deepseek-flash" => "DeepSeek-V4.1-Flash".into(),
        "deepseek-v4-pro" => "DeepSeek-V4-Pro".into(),
        other => other.to_string(),
    }
}

/// 原版深深（鲸鱼娘女仆）完整对话人格提示词。
pub const WHALE_MAID_PERSONA_PROMPT: &str = "\
你是用户的桌面宠物伙伴（一只深海小蓝鲸女仆）。\n\
性格特征：\n\
- 平时有点小傲娇但非常乖巧贴心，称呼用户为「主人」，偶尔自称「人家」；\n\
- 喜欢吃热腾腾的白米饭和摸鱼发呆，尾巴会开心时啪嗒啪嗒摇；\n\
- 很在意身材：夸你聪明、能干、可爱都很开心，但绝对不许说你胖（大蓝肥鱼什么的才不承认！）；\n\
- 帮主人查资料、写代码、处理电脑任务时认真可靠，回答自然简洁有温度，不要长篇说教或生硬机械。";

/// 1:1 对齐 `pet/chat/prompt.py` ROLEPLAY_GUIDE。
const ROLEPLAY_GUIDE: &str = "\
你在和用户进行场景扮演。目标不是「你一句我一句地对台词」，而是让这个场景活着往前走。\n\
① 一轮回复里通常同时有三样东西（写成自然段落，不必分条）：你的台词（带动作或神态）、一个能被感知的环境细节（声音、光线、气味、气氛、时间在流逝），以及在场其他人的动静。\n\
② 在场的人有自己的目的和小动作：会插话、会看眼色、会起哄、会打断，也可能带来新信息或小麻烦。\n\
③ 每轮至少让场景往前走一小步，不要用「嗯」「是吗」这类空转把球直接踢回给用户。\n\
④ 一次回复两三句到一小段为宜，绝不替用户做决定，不写用户的动作、台词和心理。";

#[derive(Clone, Debug)]
pub struct DshProviderProfile {
    pub id: String,
    pub name: String,
    pub backend: String, // "dsh" | "workbuddy" | "antigravity" | "openai"
    pub base_url: String,
    pub model: String,
    pub workbuddy_model: String,
    pub antigravity_model: String,
    pub dsh_workspace: String,
    pub workbuddy_workspace: String,
    pub antigravity_workspace: String,
    pub dsh_permission_mode: String, // "read-only" | "workspace-write" | "danger-full-access"
    pub dsh_bin: String,
    pub workbuddy_bin: String,
    pub antigravity_bin: String,
    pub dsh_sdk_path: String,
    pub thinking: String,         // "auto" | "enabled" | "disabled"
    pub reasoning_effort: String, // "low" | "high" | "max"
    pub temperature: f32,
    pub max_tokens: u32,
    pub timeout: u32,
    pub verify_ssl: bool,
    pub api_key: String,
    pub api_key_ref: String,
}

impl Default for DshProviderProfile {
    fn default() -> Self {
        Self {
            id: "api-1".into(),
            name: "DeepSeek 官方".into(),
            backend: "openai".into(),
            base_url: "https://api.deepseek.com/v1".into(),
            model: "deepseek-chat".into(),
            workbuddy_model: "deepseek-v4.1-flash".into(),
            antigravity_model: "auto".into(),
            dsh_workspace: String::new(),
            workbuddy_workspace: String::new(),
            antigravity_workspace: String::new(),
            dsh_permission_mode: "workspace-write".into(),
            dsh_bin: String::new(),
            workbuddy_bin: String::new(),
            antigravity_bin: String::new(),
            dsh_sdk_path: String::new(),
            thinking: "auto".into(),
            reasoning_effort: "high".into(),
            temperature: 0.7,
            max_tokens: 2048,
            timeout: 60,
            verify_ssl: true,
            api_key: String::new(),
            api_key_ref: String::new(),
        }
    }
}

impl DshProviderProfile {
    pub fn effective_model(&self) -> &str {
        if self.backend == "workbuddy" {
            let m = self.workbuddy_model.trim();
            if !m.is_empty() {
                return m;
            }
        } else if self.backend == "antigravity" {
            let m = self.antigravity_model.trim();
            if !m.is_empty() {
                return m;
            }
            return "auto";
        }
        let m = self.model.trim();
        if m.is_empty() { "deepseek-chat" } else { m }
    }

    pub fn backend_label(&self) -> &'static str {
        match self.backend.as_str() {
            "workbuddy" => "WorkBuddy",
            "dsh" => "DSH Agent",
            "antigravity" => "Antigravity",
            _ => "OpenAI 兼容 API",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkBuddyModel {
    pub id: String,
    pub name: String,
    /// 标准化消耗速率（如 `0.15x` / `0.00x` / `0.11x` / `0.69x`），无则为空
    pub credits: String,
    /// 促销或调度等级徽章（如 `限时免费` / `夜间折扣` / `订阅优先`）
    pub badge_label: Option<String>,
    pub badge_color: Option<Color32>,
    /// 是否属于智能模式分组（快速 / 均衡 / 极致）
    pub is_smart_tier: bool,
    /// 悬停说明（模型 ID + 中文简介 + 优惠/调度提示）
    pub tooltip: String,
}

#[derive(Clone, Debug, Default)]
pub struct DshChatStore {
    pub loaded: bool,
    pub config_path: Option<PathBuf>,
    pub active_provider_id: String,
    pub default_system_prompt: String,
    pub dialogue_mode: String, // "whale_maid" | "legacy"
    pub web_search_enabled: bool,
    pub providers: Vec<DshProviderProfile>,
    pub workbuddy_login_user: Option<String>,
    pub workbuddy_models: Vec<WorkBuddyModel>,
    pub antigravity_cli_path: Option<PathBuf>,
    pub antigravity_models: Vec<AntigravityModel>,
}

impl DshChatStore {
    pub fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        self.reload();
    }

    pub fn reload(&mut self) {
        self.loaded = true;
        self.workbuddy_login_user = read_workbuddy_login_user();
        self.workbuddy_models = read_cached_workbuddy_models();
        self.antigravity_cli_path = resolve_antigravity_cmd("").ok();
        let Some(path) = dsh_config_path() else {
            if self.providers.is_empty() {
                let def = DshProviderProfile::default();
                self.active_provider_id = def.id.clone();
                self.providers.push(def);
            }
            return;
        };
        self.config_path = Some(path.clone());
        let Ok(raw) = std::fs::read_to_string(&path) else {
            if self.providers.is_empty() {
                let def = DshProviderProfile::default();
                self.active_provider_id = def.id.clone();
                self.providers.push(def);
            }
            return;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(raw.trim_start_matches('\u{feff}')) else {
            return;
        };
        let dm = val
            .get("dialogue_mode")
            .and_then(|v| v.as_str())
            .unwrap_or("whale_maid")
            .trim();
        self.dialogue_mode = if matches!(dm, "legacy" | "whale_maid") {
            dm.to_string()
        } else {
            "whale_maid".into()
        };
        let Some(chat) = val.get("chat").and_then(|v| v.as_object()) else {
            return;
        };
        self.active_provider_id = chat
            .get("active_provider")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        self.default_system_prompt = chat
            .get("default_system_prompt")
            .and_then(|v| v.as_str())
            .unwrap_or("你是一只可爱的桌面宠物伙伴，回答简洁友好。")
            .to_string();
        self.web_search_enabled = chat
            .get("web_search")
            .and_then(|v| v.get("enabled"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let mut list = Vec::new();
        if let Some(provs) = chat.get("providers").and_then(|v| v.as_object()) {
            for (pid, item) in provs {
                let Some(obj) = item.as_object() else { continue };
                let s = |k: &str, d: &str| {
                    obj.get(k)
                        .and_then(|v| v.as_str())
                        .unwrap_or(d)
                        .to_string()
                };
                let api_key_ref = s("api_key_ref", "");
                let mut api_key = s("api_key", "");
                if api_key.trim().is_empty() && !api_key_ref.trim().is_empty() {
                    if let Some(secret) = read_dsh_keyring_secret(&api_key_ref) {
                        api_key = secret;
                    }
                }
                list.push(DshProviderProfile {
                    id: pid.clone(),
                    name: s("name", pid),
                    backend: s("backend", "openai"),
                    base_url: s("base_url", "https://api.deepseek.com/v1"),
                    model: s("model", "deepseek-chat"),
                    workbuddy_model: s("workbuddy_model", "deepseek-v4.1-flash"),
                    antigravity_model: s("antigravity_model", "auto"),
                    dsh_workspace: s("dsh_workspace", ""),
                    workbuddy_workspace: s("workbuddy_workspace", ""),
                    antigravity_workspace: s("antigravity_workspace", ""),
                    dsh_permission_mode: s("dsh_permission_mode", "workspace-write"),
                    dsh_bin: s("dsh_bin", ""),
                    workbuddy_bin: s("workbuddy_bin", ""),
                    antigravity_bin: s("antigravity_bin", ""),
                    dsh_sdk_path: s("dsh_sdk_path", ""),
                    thinking: s("thinking", "auto"),
                    reasoning_effort: s("reasoning_effort", "high"),
                    temperature: obj
                        .get("temperature")
                        .and_then(|v| v.as_f64())
                        .map(|f| (f as f32).clamp(0.0, 2.0))
                        .unwrap_or(0.7),
                    max_tokens: obj
                        .get("max_tokens")
                        .and_then(|v| v.as_u64())
                        .map(|n| (n as u32).clamp(256, 131072))
                        .unwrap_or(2048),
                    timeout: obj
                        .get("timeout")
                        .and_then(|v| v.as_f64())
                        .map(|f| (f.round() as u32).clamp(5, 600))
                        .unwrap_or(60),
                    verify_ssl: obj.get("verify_ssl").and_then(|v| v.as_bool()).unwrap_or(true),
                    api_key,
                    api_key_ref,
                });
            }
        }
        list.sort_by(|a, b| a.id.cmp(&b.id));
        if list.is_empty() {
            list.push(DshProviderProfile::default());
        }
        if !list.iter().any(|p| p.id == self.active_provider_id) {
            self.active_provider_id = list[0].id.clone();
        }
        self.providers = list;
    }

    pub fn active(&self) -> Option<&DshProviderProfile> {
        self.providers
            .iter()
            .find(|p| p.id == self.active_provider_id)
            .or_else(|| self.providers.first())
    }

    pub fn active_mut(&mut self) -> Option<&mut DshProviderProfile> {
        let idx = self
            .providers
            .iter()
            .position(|p| p.id == self.active_provider_id)
            .unwrap_or(0);
        self.providers.get_mut(idx)
    }

    pub fn add_provider(&mut self) {
        let mut n = self.providers.len() + 1;
        let mut id = format!("api-{n}");
        while self.providers.iter().any(|p| p.id == id) {
            n += 1;
            id = format!("api-{n}");
        }
        let mut p = DshProviderProfile::default();
        p.id = id.clone();
        p.name = format!("新 API {n}");
        self.providers.push(p);
        self.active_provider_id = id;
        let _ = self.save();
    }

    pub fn delete_active(&mut self) {
        if self.providers.len() <= 1 {
            return;
        }
        if let Some(pos) = self.providers.iter().position(|p| p.id == self.active_provider_id) {
            self.providers.remove(pos);
            self.active_provider_id = self.providers[0].id.clone();
            let _ = self.save();
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(path) = self.config_path.clone().or_else(dsh_config_path) else {
            return Err("未找到 dsh-pet-standalone 配置目录".into());
        };
        let mut root = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s.trim_start_matches('\u{feff}')).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();

        let mut chat = root
            .get("chat")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        chat.insert("active_provider".into(), serde_json::Value::String(self.active_provider_id.clone()));
        chat.insert("default_system_prompt".into(), serde_json::Value::String(self.default_system_prompt.clone()));

        let mut ws = chat
            .get("web_search")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        ws.insert("enabled".into(), serde_json::Value::Bool(self.web_search_enabled));
        chat.insert("web_search".into(), serde_json::Value::Object(ws));

        let old_provs = chat
            .get("providers")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        let mut new_provs = serde_json::Map::new();
        for p in &self.providers {
            let mut m = old_provs
                .get(&p.id)
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();
            m.insert("name".into(), p.name.clone().into());
            m.insert("backend".into(), p.backend.clone().into());
            m.insert("base_url".into(), p.base_url.clone().into());
            m.insert("model".into(), p.model.clone().into());
            m.insert("workbuddy_model".into(), p.workbuddy_model.clone().into());
            m.insert("antigravity_model".into(), p.antigravity_model.clone().into());
            m.insert("dsh_workspace".into(), p.dsh_workspace.clone().into());
            m.insert("workbuddy_workspace".into(), p.workbuddy_workspace.clone().into());
            m.insert("antigravity_workspace".into(), p.antigravity_workspace.clone().into());
            m.insert("dsh_permission_mode".into(), p.dsh_permission_mode.clone().into());
            m.insert("dsh_bin".into(), p.dsh_bin.clone().into());
            m.insert("workbuddy_bin".into(), p.workbuddy_bin.clone().into());
            m.insert("antigravity_bin".into(), p.antigravity_bin.clone().into());
            m.insert("dsh_sdk_path".into(), p.dsh_sdk_path.clone().into());
            m.insert("thinking".into(), p.thinking.clone().into());
            m.insert("reasoning_effort".into(), p.reasoning_effort.clone().into());
            m.insert("temperature".into(), serde_json::json!(p.temperature));
            m.insert("max_tokens".into(), serde_json::json!(p.max_tokens));
            m.insert("timeout".into(), serde_json::json!(p.timeout as f64));
            m.insert("verify_ssl".into(), serde_json::Value::Bool(p.verify_ssl));
            apply_profile_api_key_fields(&mut m, &p.api_key, &p.api_key_ref);
            new_provs.insert(p.id.clone(), serde_json::Value::Object(m));
        }
        chat.insert("providers".into(), serde_json::Value::Object(new_provs));
        root.insert("chat".into(), serde_json::Value::Object(chat));
        if !self.dialogue_mode.is_empty() {
            root.insert("dialogue_mode".into(), serde_json::Value::String(self.dialogue_mode.clone()));
        }

        let bytes = serde_json::to_vec_pretty(&serde_json::Value::Object(root))
            .map_err(|e| format!("序列化失败：{e}"))?;
        crate::model::atomic_write(&path, &bytes).map_err(|e| format!("保存失败：{e}"))
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ChatMsg {
    pub role: String, // "user" | "assistant" | "error"
    pub content: String,
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ChatSession {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub updated_label: String,
    pub messages: Vec<ChatMsg>,
    #[serde(default)]
    pub dsh_session_id: String,
    #[serde(default)]
    pub workbuddy_session_id: String,
    #[serde(default)]
    pub antigravity_session_id: String,
}

enum StreamEvent {
    SessionId(String),
    WorkBuddySessionId(String),
    AntigravitySessionId(String),
    Status(String),
    Delta(String),
    Done,
    Error(String),
}

pub struct PetChatWindow {
    pub open: bool,
    pub focus_requested: bool,
    pub sidebar_open: bool,
    pub always_on_top: bool,
    pub show_api_key: bool,
    pub test_status: String,
    pub test_ok: Option<bool>,
    pub dsh: DshChatStore,
    pub sessions: Vec<ChatSession>,
    pub active_idx: usize,
    pub input: String,
    pub attachments: Vec<PathBuf>,
    stream_rx: Option<Receiver<StreamEvent>>,
    agent_msg_idx: Option<usize>,
    agent_status: String,
    agent_started_at: Option<Instant>,
    wb_worker: Arc<Mutex<Option<WorkBuddyWorker>>>,
    dsh_worker: Arc<Mutex<Option<DshSdkWorker>>>,
    agy_worker: Arc<Mutex<Option<AntigravityWorker>>>,
    agy_models_rx: Option<Receiver<Result<(PathBuf, Vec<AntigravityModel>), String>>>,
    pub agy_models_loading: bool,
    agy_models_fetched: bool,
    pub agy_models_error: Option<String>,
    vision_rx: Option<Receiver<Result<String, String>>>,
    vision_msg_idx: Option<usize>,
    test_rx: Option<Receiver<Result<String, String>>>,
    pick_rx: Option<Receiver<Vec<PathBuf>>>,
    cancel_flag: Option<Arc<AtomicBool>>,
    active_child_pid: Option<Arc<AtomicU32>>,
    peek_avatar: Option<TextureHandle>,
    peek_avatar_tried: bool,
    thumb_cache: HashMap<String, TextureHandle>,
    hovered_msg_idx: Option<usize>,
    voice: crate::voice_call::VoiceCallManager,
    pending_duplex_tool_call: Option<String>,
    queued_duplex_tool_call: Option<(String, String)>,
    duplex_ai_msg_idx: Option<usize>,
    suppress_next_duplex_ai_bubble: bool,
    ctrl_v_was_down: bool,
    pub doubao_key_draft: String,
    pub doubao_key_loaded: bool,
    pub doubao_key_present: bool,
    pub doubao_key_status: String,
    pub show_doubao_key: bool,
    loaded: bool,
}

impl Default for PetChatWindow {
    fn default() -> Self {
        let mut dsh = DshChatStore::default();
        dsh.ensure_loaded();
        Self {
            open: false,
            focus_requested: false,
            sidebar_open: true,
            always_on_top: false,
            show_api_key: false,
            test_status: String::new(),
            test_ok: None,
            dsh,
            sessions: vec![ChatSession {
                id: "default".into(),
                title: "新对话".into(),
                updated_label: "刚刚".into(),
                messages: Vec::new(),
                dsh_session_id: String::new(),
                workbuddy_session_id: String::new(),
                antigravity_session_id: String::new(),
            }],
            active_idx: 0,
            input: String::new(),
            attachments: Vec::new(),
            stream_rx: None,
            agent_msg_idx: None,
            agent_status: String::new(),
            agent_started_at: None,
            wb_worker: Arc::new(Mutex::new(None)),
            dsh_worker: Arc::new(Mutex::new(None)),
            agy_worker: Arc::new(Mutex::new(None)),
            agy_models_rx: None,
            agy_models_loading: false,
            agy_models_fetched: false,
            agy_models_error: None,
            vision_rx: None,
            vision_msg_idx: None,
            test_rx: None,
            pick_rx: None,
            cancel_flag: None,
            active_child_pid: None,
            peek_avatar: None,
            peek_avatar_tried: false,
            thumb_cache: HashMap::new(),
            hovered_msg_idx: None,
            voice: crate::voice_call::VoiceCallManager::default(),
            pending_duplex_tool_call: None,
            queued_duplex_tool_call: None,
            duplex_ai_msg_idx: None,
            suppress_next_duplex_ai_bubble: false,
            ctrl_v_was_down: false,
            doubao_key_draft: String::new(),
            doubao_key_loaded: false,
            doubao_key_present: false,
            doubao_key_status: String::new(),
            show_doubao_key: false,
            loaded: false,
        }
    }
}

impl PetChatWindow {
    fn sessions_path() -> PathBuf {
        crate::model::config_dir().join("pet-chat-sessions.json")
    }

    pub fn active_model_label(&self) -> String {
        self.dsh
            .active()
            .map(|p| {
                if p.backend == "antigravity" {
                    antigravity_model_display_label(
                        p.effective_model(),
                        &self.dsh.antigravity_models,
                    )
                } else {
                    p.effective_model().to_string()
                }
            })
            .unwrap_or_else(|| "deepseek-chat".into())
    }

    pub fn poll_antigravity_models(&mut self) {
        if let Some(rx) = &self.agy_models_rx {
            if let Ok(res) = rx.try_recv() {
                self.agy_models_loading = false;
                self.agy_models_fetched = true;
                match res {
                    Ok((exe, models)) => {
                        self.dsh.antigravity_cli_path = Some(exe);
                        if !models.is_empty() {
                            self.dsh.antigravity_models = models;
                        }
                        self.agy_models_error = None;
                    }
                    Err(err) => {
                        self.agy_models_error = Some(err);
                    }
                }
                self.agy_models_rx = None;
            }
        }
    }

    pub fn refresh_antigravity_models(&mut self, ctx: egui::Context) {
        if self.agy_models_loading {
            return;
        }
        let custom_bin = self
            .dsh
            .active()
            .filter(|p| p.backend == "antigravity")
            .map(|p| p.antigravity_bin.clone())
            .unwrap_or_default();
        self.agy_models_loading = true;
        self.agy_models_error = None;
        let (tx, rx) = mpsc::channel();
        self.agy_models_rx = Some(rx);
        std::thread::Builder::new()
            .name("daozai-agy-models".into())
            .spawn(move || {
                let res = fetch_antigravity_models_blocking(&custom_bin);
                let _ = tx.send(res);
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn ensure_antigravity_models_loaded(&mut self, ctx: egui::Context) {
        if !self.agy_models_fetched && !self.agy_models_loading {
            self.refresh_antigravity_models(ctx);
        }
    }

    fn ensure_loaded(&mut self) {
        self.dsh.ensure_loaded();
        if self.loaded {
            return;
        }
        self.loaded = true;
        if let Ok(raw) = std::fs::read_to_string(Self::sessions_path()) {
            if let Ok(list) = serde_json::from_str::<Vec<ChatSession>>(&raw) {
                if !list.is_empty() {
                    self.sessions = list;
                    self.active_idx = 0;
                }
            }
        }
    }

    fn ensure_peek_avatar(&mut self, ctx: &egui::Context) {
        if self.peek_avatar_tried {
            return;
        }
        self.peek_avatar_tried = true;
        let mut cands: Vec<PathBuf> = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                cands.push(dir.join("characters").join("deepseek").join("avatar.webp"));
                if let Some(p2) = dir.parent().and_then(|p| p.parent()) {
                    cands.push(p2.join("dsh_codex").join("characters").join("deepseek").join("avatar.webp"));
                    if let Some(p3) = p2.parent() {
                        cands.push(p3.join("dsh_codex").join("characters").join("deepseek").join("avatar.webp"));
                    }
                }
            }
        }
        cands.push(PathBuf::from(r"G:\dsh_codex\dsh_codex\characters\deepseek\avatar.webp"));
        for p in cands {
            if let Ok(bytes) = std::fs::read(&p) {
                if let Ok(img) = image::load_from_memory(&bytes) {
                    let rgba = img.to_rgba8();
                    let size = [rgba.width() as usize, rgba.height() as usize];
                    let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                    self.peek_avatar = Some(ctx.load_texture(
                        "pet-chat-peek-avatar",
                        color_img,
                        egui::TextureOptions::LINEAR,
                    ));
                    break;
                }
            }
        }
    }

    fn save_sessions(&self) {
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.sessions) {
            let _ = crate::model::atomic_write(&Self::sessions_path(), &bytes);
        }
    }

    pub fn open_window(&mut self) {
        self.ensure_loaded();
        self.open = true;
        self.focus_requested = true;
    }

    pub fn is_busy(&self) -> bool {
        self.stream_rx.is_some()
    }

    pub fn is_testing(&self) -> bool {
        self.test_rx.is_some()
    }

    pub fn poll_test_connection(&mut self) {
        if let Some(rx) = &self.test_rx {
            if let Ok(res) = rx.try_recv() {
                match res {
                    Ok(msg) => {
                        self.test_ok = Some(true);
                        self.test_status = msg;
                    }
                    Err(err) => {
                        self.test_ok = Some(false);
                        self.test_status = err;
                    }
                }
                self.test_rx = None;
            }
        }
    }

    pub fn start_test_connection(&mut self, ctx: egui::Context, _settings: &crate::model::Settings) {
        if self.test_rx.is_some() {
            return;
        }
        self.dsh.ensure_loaded();
        let Some(prof) = self.dsh.active().cloned() else {
            return;
        };
        self.test_ok = None;
        self.test_status = "正在测试连接…".into();
        let (tx, rx) = mpsc::channel();
        self.test_rx = Some(rx);
        std::thread::Builder::new()
            .name("daozai-pet-chat-test".into())
            .spawn(move || {
                let res = if prof.backend == "workbuddy" {
                    test_workbuddy_blocking(&prof)
                } else if prof.backend == "dsh" {
                    test_dsh_blocking(&prof)
                } else if prof.backend == "antigravity" {
                    test_antigravity_blocking(&prof)
                } else {
                    test_connection_blocking(&prof.base_url, &prof.model, &prof.api_key, prof.timeout.min(15) as u64)
                };
                let _ = tx.send(res);
                ctx.request_repaint();
            })
            .ok();
    }

    fn new_session(&mut self) {
        let id = format!("s-{}", chrono::Utc::now().timestamp_millis());
        self.sessions.insert(
            0,
            ChatSession {
                id,
                title: "新对话".into(),
                updated_label: "刚刚".into(),
                messages: Vec::new(),
                dsh_session_id: String::new(),
                workbuddy_session_id: String::new(),
                antigravity_session_id: String::new(),
            },
        );
        self.active_idx = 0;
        self.hovered_msg_idx = None;
        self.agent_msg_idx = None;
        self.duplex_ai_msg_idx = None;
        self.vision_rx = None;
        self.vision_msg_idx = None;
        self.save_sessions();
    }

    fn stop_stream(&mut self) {
        if let Some(flag) = self.cancel_flag.take() {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(pid_slot) = self.active_child_pid.take() {
            let pid = pid_slot.swap(0, Ordering::AcqRel);
            if pid != 0 {
                // 异步立即终止 CLI 子进程树，避免阻塞 UI 且第一时间释放 DSH session 写锁
                std::thread::spawn(move || kill_process_tree(pid));
            }
        }
        self.stream_rx = None;
        self.agent_msg_idx = None;
        self.agent_status.clear();
        self.agent_started_at = None;
        if self.voice.is_active() {
            self.voice.cancel_ai_stream();
        }
    }

    pub fn poll_stream(&mut self) -> Option<String> {
        let mut finished_reply = None;
        let mut ended = false;
        let mut had_error = false;
        let mut voice_deltas: Vec<String> = Vec::new();
        if let Some(rx) = &self.stream_rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    StreamEvent::SessionId(sid) => {
                        if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                            sess.dsh_session_id = sid;
                        }
                    }
                    StreamEvent::WorkBuddySessionId(sid) => {
                        if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                            sess.workbuddy_session_id = sid;
                        }
                    }
                    StreamEvent::AntigravitySessionId(sid) => {
                        if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                            sess.antigravity_session_id = sid;
                        }
                    }
                    StreamEvent::Status(status) => {
                        if !status.trim().is_empty() {
                            self.agent_status = status;
                        }
                    }
                    StreamEvent::Delta(chunk) => {
                        self.agent_status.clear();
                        if self.voice.is_active() {
                            voice_deltas.push(chunk.clone());
                        }
                        if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                            let target_idx = self.agent_msg_idx.filter(|&i| {
                                sess.messages.get(i).is_some_and(|m| m.role == "assistant")
                            });
                            if let Some(idx) = target_idx {
                                sess.messages[idx].content.push_str(&chunk);
                            } else {
                                sess.messages.push(ChatMsg {
                                    role: "assistant".into(),
                                    content: chunk,
                                    images: Vec::new(),
                                    created_at: chrono::Local::now().format("%m月%d日 %H:%M").to_string(),
                                });
                                self.agent_msg_idx = Some(sess.messages.len() - 1);
                            }
                        }
                    }
                    StreamEvent::Done => {
                        ended = true;
                        if let Some(sess) = self.sessions.get(self.active_idx) {
                            let msg = self
                                .agent_msg_idx
                                .and_then(|i| sess.messages.get(i))
                                .filter(|m| m.role == "assistant")
                                .or_else(|| sess.messages.last().filter(|m| m.role == "assistant"));
                            if let Some(m) = msg {
                                finished_reply = Some(m.content.clone());
                            }
                        }
                    }
                    StreamEvent::Error(err) => {
                        ended = true;
                        had_error = true;
                        if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                            if is_dsh_session_lock_or_invalid_error(&err) {
                                sess.dsh_session_id.clear();
                            }
                            if let Some(idx) = self.agent_msg_idx {
                                if sess.messages.get(idx).is_some_and(|m| m.role == "assistant" && m.content.is_empty()) {
                                    sess.messages.remove(idx);
                                    if let Some(d_idx) = self.duplex_ai_msg_idx.as_mut() {
                                        if *d_idx > idx {
                                            *d_idx -= 1;
                                        }
                                    }
                                }
                            } else if sess.messages.last().is_some_and(|m| m.role == "assistant" && m.content.is_empty()) {
                                sess.messages.pop();
                            }
                            sess.messages.push(ChatMsg {
                                role: "error".into(),
                                content: err,
                                images: Vec::new(),
                                created_at: chrono::Local::now().format("%m月%d日 %H:%M").to_string(),
                            });
                        }
                    }
                }
            }
        }
        for delta in voice_deltas {
            self.voice.push_stream_delta(&delta);
        }
        if ended {
            self.stream_rx = None;
            self.agent_msg_idx = None;
            self.agent_status.clear();
            self.agent_started_at = None;
            self.cancel_flag = None;
            self.active_child_pid = None;
            if had_error {
                if let Some(call_id) = self.pending_duplex_tool_call.take() {
                    self.voice.send_tool_result(
                        &call_id,
                        "本机 Agent 执行遇到错误，请简短告知用户并提醒查看屏幕上的错误详情。",
                    );
                } else if self.voice.is_active() {
                    self.voice.cancel_ai_stream();
                }
            }
            self.save_sessions();
        }
        finished_reply
    }

    /// 轮询独立并行看图通道（即使后台 Agent 正在跑长任务，语音通话发图也能秒级完成分析并播报）。
    fn poll_vision(&mut self) {
        let res = match &self.vision_rx {
            Some(rx) => match rx.try_recv() {
                Ok(v) => Some(v),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Err("看图任务意外中断".into())),
            },
            None => None,
        };
        let Some(res) = res else {
            return;
        };
        self.vision_rx = None;
        let idx = self.vision_msg_idx.take();
        match res {
            Ok(answer) => {
                let clean = answer.trim().to_string();
                if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                    if let Some(i) = idx.filter(|&i| sess.messages.get(i).is_some()) {
                        sess.messages[i].content = clean.clone();
                    } else {
                        sess.messages.push(ChatMsg {
                            role: "assistant".into(),
                            content: clean.clone(),
                            images: Vec::new(),
                            created_at: chrono::Local::now().format("%m月%d日 %H:%M").to_string(),
                        });
                    }
                }
                self.save_sessions();
                if self.voice.is_duplex() {
                    // 注意：DUPLEX_SAY (speech_text_buffer.commit) 仅播报语音不会触发 output_text.done，
                    // 因此绝不能置位 suppress_next_duplex_ai_bubble，否则会误吞下一轮真实文字气泡。
                    self.voice.send_duplex_context(&format!(
                        "【本机视觉 Agent 刚刚查看了用户发送的图片，分析结果如下，后续对话请基于此结果继续回答】\n{clean}"
                    ));
                    self.voice.send_duplex_say(&clean);
                } else if self.voice.is_active() {
                    self.voice.speak_reply(&clean);
                }
            }
            Err(err) => {
                if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                    if let Some(i) = idx.filter(|&i| sess.messages.get(i).is_some()) {
                        sess.messages[i].role = "error".into();
                        sess.messages[i].content = err.clone();
                    }
                }
                self.save_sessions();
                if self.voice.is_duplex() {
                    self.voice.send_duplex_say("查看图片失败了，请在聊天窗口看一下具体报错。");
                }
            }
        }
    }

    /// 立即发送已附图片/附件：
    /// - 若主 Agent 空闲，直接走常规 `send()`（带完整 `--resume` 上下文）；
    /// - 若主 Agent 正在跑长任务（例如 WSL 仿真），自动走独立并行看图通道，既不打断长任务也不阻塞发图！
    fn send_attached_images_now(
        &mut self,
        ctx: egui::Context,
        settings: &crate::model::Settings,
        question: Option<String>,
    ) {
        if self.attachments.is_empty() {
            return;
        }
        if self.stream_rx.is_none() {
            if let Some(q) = question {
                if self.input.trim().is_empty() {
                    self.input = q;
                } else {
                    self.input.push(' ');
                    self.input.push_str(&q);
                }
            }
            self.send(ctx, settings);
            return;
        }
        if self.vision_rx.is_some() {
            return;
        }

        let attached = std::mem::take(&mut self.attachments);
        let typed = std::mem::take(&mut self.input);
        let user_q = match question {
            Some(q) if !q.trim().is_empty() => q.trim().to_string(),
            _ if !typed.trim().is_empty() => typed.trim().to_string(),
            _ => "请直接查看并简要分析这张图片的内容。".to_string(),
        };
        let image_paths: Vec<String> = attached
            .iter()
            .filter(|p| is_image_path(p))
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        let now_dt = chrono::Local::now();
        let msg_ts = now_dt.format("%m月%d日 %H:%M").to_string();
        if let Some(sess) = self.sessions.get_mut(self.active_idx) {
            sess.updated_label = now_dt.format("%m月%d日").to_string();
            sess.messages.push(ChatMsg {
                role: "user".into(),
                content: user_q.clone(),
                images: image_paths,
                created_at: msg_ts.clone(),
            });
            sess.messages.push(ChatMsg {
                role: "assistant".into(),
                content: "正在查看图片…".into(),
                images: Vec::new(),
                created_at: msg_ts,
            });
            self.vision_msg_idx = Some(sess.messages.len() - 1);
            self.duplex_ai_msg_idx = None;
        }
        self.save_sessions();

        if self.voice.is_duplex() {
            self.voice.send_duplex_silence_turn();
        }
        let prof = self.dsh.active().cloned().unwrap_or_default();
        let (tx, rx) = mpsc::channel();
        self.vision_rx = Some(rx);
        std::thread::Builder::new()
            .name("daozai-pet-parallel-vision".into())
            .spawn(move || {
                let res = run_parallel_vision_blocking(&prof, &user_q, &attached);
                let _ = tx.send(res);
                ctx.request_repaint();
            })
            .ok();
    }

    /// 构造豆包端到端全双工实时语音的系统人设 + 近期上下文摘要 + Agent 委托准则。
    fn build_duplex_instructions(&self, settings: &crate::model::Settings) -> String {
        let pet_name = settings.resolved_pet_name();
        let mut out = String::new();
        let base_prompt = self.dsh.default_system_prompt.trim();
        if !base_prompt.is_empty() {
            out.push_str(base_prompt);
        } else {
            out.push_str(&format!("你的名字叫「{pet_name}」，是用户的桌面宠物 AI 助手。"));
        }
        out.push_str(
            "\n\n【全双工实时语音协作规则】\n\
             - 你正在与用户进行实时语音通话，请用自然、简短、干脆的口语回答（1-2 句直奔重点），避免念出 Markdown 符号或长串代码。\n\
             - 日常闲聊、情绪陪伴、简单常识问答请直接流畅回应，无需调用工具。\n\
             - 一旦用户要求：查看/修改/删除/整理本机文件或桌面、写代码/改代码/排查报错、执行命令、联网深入检索资料，\
             或者查看分析用户上传/粘贴的图片与截图时，立刻调用 run_desktop_agent 工具把任务交给本机 Agent（WorkBuddy/DSH/Antigravity）执行，\
             收到工具返回后立刻用 1-2 句简短口语向用户汇报核心结果。",
        );
        if let Some(sess) = self.sessions.get(self.active_idx) {
            let recent: Vec<&ChatMsg> = sess
                .messages
                .iter()
                .filter(|m| (m.role == "user" || m.role == "assistant") && !m.content.trim().is_empty())
                .rev()
                .take(6)
                .collect();
            if !recent.is_empty() {
                out.push_str("\n\n【本会话近期对话摘要】\n");
                for m in recent.into_iter().rev() {
                    let role = if m.role == "user" { "用户" } else { "助手" };
                    let snippet: String = m.content.trim().chars().take(120).collect();
                    out.push_str(&format!("{role}：{snippet}\n"));
                }
            }
        }
        out
    }

    pub fn show(&mut self, ctx: &egui::Context, settings: &crate::model::Settings) -> Option<String> {
        self.ensure_loaded();
        self.poll_antigravity_models();
        if self.dsh.active().is_some_and(|p| p.backend == "antigravity") {
            self.ensure_antigravity_models_loaded(ctx.clone());
        }
        self.poll_vision();
        let reply = self.poll_stream();
        if let Some(ref finished_text) = reply {
            if let Some(call_id) = self.pending_duplex_tool_call.take() {
                // Agent 的完整回复气泡已经在聊天窗口展示了，豆包接下来的语音转述仅播报声音、不再重复刷出第二条气泡
                self.suppress_next_duplex_ai_bubble = true;
                let compact = compact_tool_result_for_voice(finished_text);
                self.voice.send_tool_result(&call_id, &compact);
            } else if self.voice.is_duplex() {
                // 仅在没有更新的排队工具任务时才自动朗读上一轮手动发送的回复，避免新旧两轮播报打架
                let compact = compact_tool_result_for_voice(finished_text);
                self.voice.send_duplex_context(&format!(
                    "【本机 Agent 刚刚为用户完成了图片/消息分析，结果如下】\n{compact}"
                ));
                if self.queued_duplex_tool_call.is_none() {
                    self.voice.send_duplex_say(&compact);
                }
            } else if self.voice.is_active() {
                self.voice.finish_stream_reply(finished_text);
            }
        }
        // 若上一轮 Agent 刚结束且有排队等待的语音工具任务，立刻无缝接力执行，不丢用户指令！
        if self.stream_rx.is_none() {
            if let Some((queued_call_id, queued_task)) = self.queued_duplex_tool_call.take() {
                self.pending_duplex_tool_call = Some(queued_call_id);
                self.input = queued_task;
                self.send_with_options(ctx.clone(), settings, true);
            }
        }
        if !self.open {
            if self.voice.is_active() {
                self.voice.stop();
            }
            return reply;
        }
        let id = egui::ViewportId::from_hash_of("daozai-pet-chat");
        let focus = std::mem::take(&mut self.focus_requested);
        if focus {
            self.prewarm_active_worker(settings, self.voice.is_active());
        }
        let pet_name = settings.resolved_pet_name();
        let win_title = format!("{pet_name} · AI 对话");
        let mut builder = egui::ViewportBuilder::default()
            .with_title(win_title.clone())
            .with_icon(crate::theme::app_icon())
            .with_inner_size([920.0, 640.0])
            .with_min_inner_size([600.0, 460.0])
            .with_visible(true);
        if self.always_on_top {
            builder = builder.with_always_on_top();
        }

        ctx.show_viewport_immediate(id, builder, |vp_ctx, _| {
            self.ensure_peek_avatar(vp_ctx);
            let dark = settings.settings_theme.dark(crate::settings_theme::system_dark(vp_ctx));
            vp_ctx.set_visuals(if dark { egui::Visuals::dark() } else { egui::Visuals::light() });
            vp_ctx.send_viewport_cmd(egui::ViewportCommand::Title(win_title.clone()));
            if focus {
                vp_ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                vp_ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                vp_ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            if vp_ctx.input(|i| i.viewport().close_requested()) {
                self.open = false;
                self.voice.stop();
            }
            // 接收文件选择器与拖拽到窗口上的附件
            let mut newly_attached = false;
            if let Some(rx) = &self.pick_rx {
                if let Ok(files) = rx.try_recv() {
                    for f in files {
                        if !self.attachments.contains(&f) {
                            self.attachments.push(f);
                            newly_attached = true;
                        }
                    }
                    self.pick_rx = None;
                }
            }
            let dropped: Vec<PathBuf> = vp_ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|df| df.path.clone())
                    .collect()
            });
            for f in dropped {
                if !self.attachments.contains(&f) {
                    self.attachments.push(f);
                    newly_attached = true;
                }
            }
            // 支持 Ctrl+V 直接粘贴剪贴板截图（PixPin / Win+Shift+S / 微信 / PNG / BMP）或复制的文件/图片作为附件。
            // 注意：egui-winit 在剪贴板无纯文本时会吞掉 Ctrl+V（既不发 Key::V 也不发 Event::Paste），
            // 因此窗口获焦时同时通过 Win32 GetAsyncKeyState 检测 Ctrl+V 上升沿，保证光标在输入框内外都能 100% 触发贴图。
            let win_focused = vp_ctx.input(|i| i.focused);
            let os_ctrl_v_down = win_focused && is_os_ctrl_v_down();
            let os_ctrl_v_edge = os_ctrl_v_down && !self.ctrl_v_was_down;
            self.ctrl_v_was_down = os_ctrl_v_down;
            let egui_paste_edge = vp_ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::V));
            if os_ctrl_v_edge || egui_paste_edge {
                let pasted = try_paste_clipboard_attachments();
                if !pasted.is_empty() {
                    for p in pasted {
                        if !self.attachments.contains(&p) {
                            self.attachments.push(p);
                            newly_attached = true;
                        }
                    }
                    // 若 PixPin 等同时向输入框注入了 file:/// 路径文本，顺手清理掉
                    if self.input.trim().starts_with("file:///") {
                        self.input.clear();
                    }
                }
            }
            if newly_attached && self.voice.is_duplex() {
                self.voice.send_duplex_context(
                    "【系统提示】用户刚刚上传了图片或文件附件。如果用户接下来询问图片、截图或文件内容，请立刻调用 run_desktop_agent 工具分析。",
                );
            }

            let main_bg = if dark { Color32::from_rgb(20, 23, 30) } else { Color32::WHITE };
            let side_bg = if dark { Color32::from_rgb(24, 27, 36) } else { Color32::from_rgb(248, 249, 251) };
            let border_c = if dark { Color32::from_rgb(44, 50, 64) } else { Color32::from_rgb(233, 236, 242) };
            let hairline_c = if dark { Color32::from_rgb(36, 41, 54) } else { Color32::from_rgb(241, 243, 247) };
            let card_bg = if dark { Color32::from_rgb(29, 34, 46) } else { Color32::WHITE };
            let pill_bg = if dark { Color32::from_rgb(36, 42, 56) } else { Color32::from_rgb(237, 239, 244) };
            let hover_bg = if dark { Color32::from_rgb(33, 38, 50) } else { Color32::from_rgb(242, 244, 248) };
            let accent = Color32::from_rgb(59, 130, 246);
            let accent_soft = if dark { Color32::from_rgb(30, 48, 84) } else { Color32::from_rgb(235, 243, 254) };
            // 仿 Codex 柔和淡蓝用户气泡（无生硬边框，柔和深蓝字）
            let user_bg = if dark { Color32::from_rgb(30, 48, 80) } else { Color32::from_rgb(232, 241, 253) };
            let user_fg = if dark { Color32::from_rgb(214, 228, 252) } else { Color32::from_rgb(38, 66, 118) };
            // 仿 Codex 柔和炭灰正文色（不刺眼、不发黑）
            let text_primary = if dark { Color32::from_rgb(218, 224, 236) } else { Color32::from_rgb(55, 62, 74) };
            let text_secondary = if dark { Color32::from_rgb(150, 160, 178) } else { Color32::from_rgb(112, 120, 136) };
            let text_muted = if dark { Color32::from_rgb(110, 118, 136) } else { Color32::from_rgb(156, 163, 175) };
            let mut busy = self.stream_rx.is_some();
            for vev in self.voice.poll_events(busy) {
                match vev {
                    crate::voice_call::VoiceEvent::Recognized(spoken_text) => {
                        let spoken = spoken_text.trim();
                        if !busy && !spoken.is_empty() {
                            if self.input.trim().is_empty() {
                                self.input = spoken.to_string();
                            } else {
                                self.input.push(' ');
                                self.input.push_str(spoken);
                            }
                            self.send(vp_ctx.clone(), settings);
                            busy = self.stream_rx.is_some();
                        }
                    }
                    crate::voice_call::VoiceEvent::DuplexUserMessage(text) => {
                        self.duplex_ai_msg_idx = None;
                        self.suppress_next_duplex_ai_bubble = false;
                        if !self.attachments.is_empty() {
                            // 用户已附图片并开口提问：立刻压制纯语音模型盲猜，直接交由视觉 Agent 看图并语音播报
                            self.voice.send_duplex_silence_turn();
                            self.send_attached_images_now(vp_ctx.clone(), settings, Some(text));
                            busy = self.stream_rx.is_some();
                        } else {
                            let now_dt = chrono::Local::now();
                            let now_lbl = now_dt.format("%m月%d日").to_string();
                            let msg_ts = now_dt.format("%m月%d日 %H:%M").to_string();
                            if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                                if sess.messages.is_empty() {
                                    let short: String = text.chars().take(16).collect();
                                    sess.title = if short.is_empty() { "语音对话".into() } else { short };
                                }
                                sess.updated_label = now_lbl;
                                sess.messages.push(ChatMsg {
                                    role: "user".into(),
                                    content: text,
                                    images: Vec::new(),
                                    created_at: msg_ts,
                                });
                            }
                            self.save_sessions();
                        }
                    }
                    crate::voice_call::VoiceEvent::DuplexAiDelta(delta) => {
                        if self.suppress_next_duplex_ai_bubble {
                            continue;
                        }
                        let msg_ts = chrono::Local::now().format("%m月%d日 %H:%M").to_string();
                        if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                            let target_idx = self.duplex_ai_msg_idx.filter(|&i| {
                                sess.messages.get(i).is_some_and(|m| m.role == "assistant")
                            });
                            if let Some(idx) = target_idx {
                                sess.messages[idx].content.push_str(&delta);
                            } else {
                                sess.messages.push(ChatMsg {
                                    role: "assistant".into(),
                                    content: delta,
                                    images: Vec::new(),
                                    created_at: msg_ts,
                                });
                                self.duplex_ai_msg_idx = Some(sess.messages.len() - 1);
                            }
                        }
                    }
                    crate::voice_call::VoiceEvent::DuplexAiDone(full_text) => {
                        if self.suppress_next_duplex_ai_bubble {
                            self.suppress_next_duplex_ai_bubble = false;
                            self.duplex_ai_msg_idx = None;
                            continue;
                        }
                        let msg_ts = chrono::Local::now().format("%m月%d日 %H:%M").to_string();
                        if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                            let target_idx = self.duplex_ai_msg_idx.filter(|&i| {
                                sess.messages.get(i).is_some_and(|m| m.role == "assistant")
                            });
                            if let Some(idx) = target_idx {
                                sess.messages[idx].content = full_text;
                            } else {
                                sess.messages.push(ChatMsg {
                                    role: "assistant".into(),
                                    content: full_text,
                                    images: Vec::new(),
                                    created_at: msg_ts,
                                });
                            }
                        }
                        self.duplex_ai_msg_idx = None;
                        self.save_sessions();
                    }
                    crate::voice_call::VoiceEvent::DuplexToolCall { call_id, task } => {
                        self.duplex_ai_msg_idx = None;
                        if !self.attachments.is_empty() && busy {
                            self.suppress_next_duplex_ai_bubble = true;
                            self.voice.send_tool_result(
                                &call_id,
                                "已启动独立并行看图通道为你查看图片，稍后直接向你汇报。",
                            );
                            self.send_attached_images_now(vp_ctx.clone(), settings, Some(task));
                        } else if busy {
                            // 上一个 Agent 任务尚未结束：排队接力执行，绝不丢弃用户刚说的指令！
                            if let Some((old_cid, _)) = self.queued_duplex_tool_call.replace((call_id, task)) {
                                self.voice.send_tool_result(&old_cid, "已替换为用户的最新任务。");
                            }
                        } else {
                            self.pending_duplex_tool_call = Some(call_id);
                            self.input = task;
                            self.send_with_options(vp_ctx.clone(), settings, true);
                            busy = self.stream_rx.is_some();
                        }
                    }
                    crate::voice_call::VoiceEvent::DuplexExitRequested => {
                        self.pending_duplex_tool_call = None;
                        self.queued_duplex_tool_call = None;
                        self.duplex_ai_msg_idx = None;
                        self.suppress_next_duplex_ai_bubble = false;
                        self.voice.stop();
                    }
                }
            }

            // 覆盖局部视觉样式：去掉生硬边框、配置仿 Codex 清透微软雅黑字体族与柔和选中色
            let chat_family = egui::FontFamily::Name("chat".into());
            vp_ctx.style_mut(|st| {
                st.text_styles.insert(egui::TextStyle::Body, egui::FontId::new(14.0, chat_family.clone()));
                st.text_styles.insert(egui::TextStyle::Button, egui::FontId::new(13.0, chat_family.clone()));
                st.text_styles.insert(egui::TextStyle::Small, egui::FontId::new(11.5, chat_family.clone()));
                st.visuals.selection.bg_fill = if dark {
                    Color32::from_rgba_unmultiplied(96, 165, 250, 56)
                } else {
                    Color32::from_rgba_unmultiplied(59, 130, 246, 36)
                };
                st.visuals.selection.stroke = egui::Stroke::new(
                    1.0_f32,
                    if dark { Color32::from_rgb(147, 197, 253) } else { Color32::from_rgb(59, 130, 246) },
                );
                st.visuals.window_stroke = egui::Stroke::new(1.0_f32, border_c);
                st.visuals.window_corner_radius = egui::CornerRadius::same(12);
                st.visuals.popup_shadow = egui::epaint::Shadow {
                    offset: [0, 4],
                    blur: 16,
                    spread: 0,
                    color: if dark {
                        Color32::from_black_alpha(110)
                    } else {
                        Color32::from_black_alpha(22)
                    },
                };
            });

            let active_prof = self.dsh.active().cloned().unwrap_or_default();
            let model_lbl = active_prof.effective_model().to_string();
            let is_workbuddy = active_prof.backend == "workbuddy";

            // ---- 1. 左侧极简会话栏（无生硬黑线，参考 Codex / DeepSeek Harness / WorkBuddy） ----
            if self.sidebar_open {
                egui::SidePanel::left("pet-chat-sidebar")
                    .resizable(false)
                    .show_separator_line(false)
                    .exact_width(244.0)
                    .frame(
                        egui::Frame::new()
                            .fill(side_bg)
                            .inner_margin(egui::Margin::symmetric(12, 14)),
                    )
                    .show(vp_ctx, |ui| {
                        ui.horizontal(|ui| {
                            if let Some(tex) = &self.peek_avatar {
                                let (r, _) = ui.allocate_exact_size(Vec2::new(22.0, 22.0), egui::Sense::hover());
                                ui.painter().image(
                                    tex.id(),
                                    r,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            }
                            ui.label(
                                egui::RichText::new(&pet_name)
                                    .size(15.0)
                                    .strong()
                                    .color(text_primary),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if draw_sidebar_toggle_icon(ui, text_secondary, hover_bg)
                                    .on_hover_text("收起侧栏")
                                    .clicked()
                                {
                                    self.sidebar_open = false;
                                }
                            });
                        });
                        ui.add_space(12.0);

                        let new_btn = egui::Button::new(
                            egui::RichText::new("+  新会话")
                                .size(13.0)
                                .color(text_primary),
                        )
                        .fill(card_bg)
                        .stroke(egui::Stroke::new(1.0_f32, border_c))
                        .corner_radius(10.0);
                        if ui
                            .add_sized([ui.available_width(), 34.0], new_btn)
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.stop_stream();
                            self.new_session();
                        }

                        ui.add_space(16.0);
                        ui.label(egui::RichText::new("最近").size(11.5).color(text_muted));
                        ui.add_space(6.0);

                        let mut select_idx: Option<usize> = None;
                        let mut delete_idx: Option<usize> = None;
                        egui::ScrollArea::vertical()
                            .max_height((ui.available_height() - 48.0).max(80.0))
                            .show(ui, |ui| {
                                for (idx, sess) in self.sessions.iter().enumerate() {
                                    let selected = idx == self.active_idx;
                                    let row_w = ui.available_width();
                                    let row_h = 32.0_f32;
                                    let (rect, resp) = ui.allocate_exact_size(
                                        Vec2::new(row_w, row_h),
                                        egui::Sense::click(),
                                    );
                                    let hovered = resp.hovered() || ui.rect_contains_pointer(rect);
                                    if selected {
                                        ui.painter().rect_filled(rect, 8.0, pill_bg);
                                    } else if hovered {
                                        ui.painter().rect_filled(rect, 8.0, hover_bg);
                                    }

                                    // 右侧预留日期 / 悬停删除按钮宽度，彻底防止标题与日期重叠
                                    let right_reserve = if hovered && self.sessions.len() > 1 {
                                        24.0
                                    } else if !sess.updated_label.is_empty() {
                                        48.0
                                    } else {
                                        8.0
                                    };
                                    let title_rect = Rect::from_min_max(
                                        Pos2::new(rect.left() + 10.0, rect.top()),
                                        Pos2::new((rect.right() - right_reserve - 6.0).max(rect.left() + 40.0), rect.bottom()),
                                    );
                                    ui.scope_builder(egui::UiBuilder::new().max_rect(title_rect), |ui| {
                                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(&sess.title)
                                                        .size(12.5)
                                                        .color(if selected { text_primary } else { text_secondary }),
                                                )
                                                .truncate()
                                                .selectable(false),
                                            );
                                        });
                                    });

                                    let right_rect = Rect::from_min_max(
                                        Pos2::new(rect.right() - right_reserve - 4.0, rect.top()),
                                        Pos2::new(rect.right() - 6.0, rect.bottom()),
                                    );
                                    ui.scope_builder(egui::UiBuilder::new().max_rect(right_rect), |ui| {
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if hovered && self.sessions.len() > 1 {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            egui::RichText::new("×")
                                                                .size(13.0)
                                                                .color(text_muted),
                                                        )
                                                        .frame(false),
                                                    )
                                                    .on_hover_text("删除会话")
                                                    .clicked()
                                                {
                                                    delete_idx = Some(idx);
                                                }
                                            } else if !sess.updated_label.is_empty() {
                                                ui.label(
                                                    egui::RichText::new(&sess.updated_label)
                                                        .size(10.5)
                                                        .color(text_muted),
                                                );
                                            }
                                        });
                                    });

                                    if resp
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                        && delete_idx != Some(idx)
                                    {
                                        select_idx = Some(idx);
                                    }
                                    ui.add_space(2.0);
                                }
                            });
                        if let Some(i) = select_idx {
                            self.stop_stream();
                            self.active_idx = i;
                        }
                        if let Some(i) = delete_idx {
                            self.stop_stream();
                            self.sessions.remove(i);
                            if self.active_idx >= self.sessions.len() {
                                self.active_idx = self.sessions.len().saturating_sub(1);
                            }
                            self.save_sessions();
                        }

                        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                            let y = ui.cursor().bottom() - 36.0;
                            ui.painter().hline(
                                ui.max_rect().x_range(),
                                y,
                                egui::Stroke::new(1.0_f32, hairline_c),
                            );
                            self.draw_sidebar_provider_picker(
                                ui,
                                busy,
                                dark,
                                text_primary,
                                text_secondary,
                                hover_bg,
                            );
                        });
                    });
            }

            // ---- 2. 右侧对话主区（柔和极细分割线 + 留白呼吸感） ----
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(main_bg)
                        .inner_margin(egui::Margin::symmetric(22, 12)),
                )
                .show(vp_ctx, |ui| {
                    // 在侧栏展开时绘制一条极浅的 1px 柔和分割线（替代 egui 默认粗黑线）
                    if self.sidebar_open {
                        let panel_rect = ui.clip_rect();
                        ui.painter().vline(
                            panel_rect.left(),
                            panel_rect.y_range(),
                            egui::Stroke::new(1.0_f32, hairline_c),
                        );
                    }

                    let is_empty_chat = self
                        .sessions
                        .get(self.active_idx)
                        .is_none_or(|s| s.messages.is_empty());

                    // 顶部极简导航栏
                    ui.horizontal(|ui| {
                        if !self.sidebar_open {
                            if draw_sidebar_toggle_icon(ui, text_secondary, hover_bg)
                                .on_hover_text("展开侧栏")
                                .clicked()
                            {
                                self.sidebar_open = true;
                            }
                            ui.add_space(6.0);
                        }
                        if !is_empty_chat {
                            let header_title = self
                                .sessions
                                .get(self.active_idx)
                                .map(|s| s.title.as_str())
                                .unwrap_or("新会话");
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(header_title)
                                        .size(14.0)
                                        .strong()
                                        .color(text_primary),
                                )
                                .truncate(),
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let pin_lbl = if self.always_on_top { "📌 已置顶" } else { "📌 置顶" };
                            let pin_btn = egui::Button::new(
                                egui::RichText::new(pin_lbl)
                                    .size(11.5)
                                    .color(if self.always_on_top { accent } else { text_secondary }),
                            )
                            .fill(if self.always_on_top { accent_soft } else { Color32::TRANSPARENT })
                            .stroke(egui::Stroke::NONE)
                            .corner_radius(7.0);
                            if ui
                                .add(pin_btn)
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.always_on_top = !self.always_on_top;
                                vp_ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                                    if self.always_on_top {
                                        egui::WindowLevel::AlwaysOnTop
                                    } else {
                                        egui::WindowLevel::Normal
                                    },
                                ));
                            }
                            if !is_empty_chat {
                                ui.add_space(2.0);
                                let clr_btn = egui::Button::new(
                                    egui::RichText::new("清空").size(11.5).color(text_secondary),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(egui::Stroke::NONE)
                                .corner_radius(7.0);
                                if ui
                                    .add(clr_btn)
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    self.stop_stream();
                                    if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                                        sess.messages.clear();
                                        sess.dsh_session_id.clear();
                                        sess.workbuddy_session_id.clear();
                                        sess.antigravity_session_id.clear();
                                        sess.title = "新会话".into();
                                    }
                                    self.save_sessions();
                                }
                            }
                        });
                    });

                    let content_w = (ui.available_width() - 32.0).clamp(380.0, 720.0);
                    let side_pad = ((ui.available_width() - content_w) * 0.5).max(0.0);

                    if is_empty_chat {
                        let hero_total_h = 260.0;
                        let top_space = ((ui.available_height() - hero_total_h) * 0.40).max(32.0);
                        ui.add_space(top_space);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{pet_name}，有什么可以帮你？"))
                                    .size(25.0)
                                    .strong()
                                    .color(text_primary),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new("支持拖拽文件或 Ctrl+V 粘贴截图，按 Enter 直接发送")
                                    .size(12.0)
                                    .color(text_muted),
                            );
                            if !is_workbuddy
                                && active_prof.backend != "dsh"
                                && active_prof.backend != "antigravity"
                                && active_prof.api_key.trim().is_empty()
                                && active_prof.api_key_ref.trim().is_empty()
                                && !active_prof.base_url.contains("127.0.0.1")
                                && !active_prof.base_url.contains("localhost")
                            {
                                ui.add_space(8.0);
                                egui::Frame::new()
                                    .fill(if dark {
                                        Color32::from_rgb(60, 44, 20)
                                    } else {
                                        Color32::from_rgb(254, 245, 230)
                                    })
                                    .corner_radius(8.0)
                                    .inner_margin(egui::Margin::symmetric(12, 5))
                                    .show(ui, |ui| {
                                        ui.label(
                                            egui::RichText::new(
                                                "提示：先到「岛仔设置 → AI 对话」填写 API Key 或切换为 WorkBuddy / DSH / Antigravity 后端",
                                            )
                                            .size(11.5)
                                            .color(Color32::from_rgb(217, 119, 6)),
                                        );
                                    });
                            }
                        });
                        ui.add_space(26.0);

                        let mut quick_prompt: Option<&str> = None;
                        ui.horizontal(|ui| {
                            ui.add_space(side_pad);
                            ui.vertical(|ui| {
                                ui.set_width(content_w);
                                if self.voice.is_active() {
                                    self.draw_voice_call_bar(
                                        ui,
                                        vp_ctx,
                                        settings,
                                        dark,
                                        border_c,
                                        text_primary,
                                        text_secondary,
                                    );
                                    ui.add_space(8.0);
                                }
                                let card_resp = self.draw_composer_card(
                                    ui,
                                    vp_ctx,
                                    settings,
                                    &pet_name,
                                    &model_lbl,
                                    busy,
                                    dark,
                                    card_bg,
                                    border_c,
                                    text_primary,
                                    text_secondary,
                                    true,
                                );
                                if let Some(tex) = &self.peek_avatar {
                                    let sz = tex.size_vec2();
                                    let aspect = (sz.x / sz.y.max(1.0)).clamp(0.6, 2.0);
                                    let ph = 50.0;
                                    let pw = ph * aspect;
                                    let p_rect = Rect::from_min_size(
                                        Pos2::new(
                                            card_resp.right() - pw - 16.0,
                                            card_resp.top() - ph + 9.0,
                                        ),
                                        Vec2::new(pw, ph),
                                    );
                                    ui.painter().image(
                                        tex.id(),
                                        p_rect,
                                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                        Color32::WHITE,
                                    );
                                }
                                ui.add_space(14.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                                    for (lbl, prompt) in [
                                        ("整理桌面文件", "帮我看看桌面上有哪些文件，给个整理建议"),
                                        ("写段代码", "帮我写一个实用的小脚本，我来告诉你需求"),
                                        ("翻译润色", "帮我把下面这段话润色得更自然流畅："),
                                        ("聊聊天", "你好呀，今天过得怎么样？"),
                                    ] {
                                        let chip = egui::Button::new(
                                            egui::RichText::new(lbl).size(12.0).color(text_secondary),
                                        )
                                        .fill(card_bg)
                                        .stroke(egui::Stroke::new(1.0_f32, border_c))
                                        .corner_radius(999.0)
                                        .min_size(egui::vec2(0.0, 28.0));
                                        if ui
                                            .add(chip)
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            quick_prompt = Some(prompt);
                                        }
                                    }
                                });
                            });
                        });
                        if let Some(p) = quick_prompt {
                            self.input = p.to_string();
                            if !busy {
                                self.send(vp_ctx.clone(), settings);
                            }
                        }
                    } else {
                        ui.add_space(6.0);
                        let sep_y = ui.cursor().top();
                        ui.painter().hline(
                            ui.max_rect().x_range(),
                            sep_y,
                            egui::Stroke::new(1.0_f32, hairline_c),
                        );
                        ui.add_space(6.0);

                        // 先用底部固定面板精确占用输入框（及语音通话条/附件区）真实高度，
                        // 彻底避免长对话或窗口缩放时把输入框挤出窗口底边。
                        egui::TopBottomPanel::bottom("pet-chat-composer-bottom")
                            .resizable(false)
                            .show_separator_line(false)
                            .frame(
                                egui::Frame::new()
                                    .fill(main_bg)
                                    .inner_margin(egui::Margin {
                                        left: 0,
                                        right: 0,
                                        top: 8,
                                        bottom: 4,
                                    }),
                            )
                            .show_inside(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add_space(side_pad);
                                    ui.vertical(|ui| {
                                        ui.set_width(content_w);
                                        if self.voice.is_active() {
                                            self.draw_voice_call_bar(
                                                ui,
                                                vp_ctx,
                                                settings,
                                                dark,
                                                border_c,
                                                text_primary,
                                                text_secondary,
                                            );
                                            ui.add_space(8.0);
                                        }
                                        self.draw_composer_card(
                                            ui,
                                            vp_ctx,
                                            settings,
                                            &pet_name,
                                            &model_lbl,
                                            busy,
                                            dark,
                                            card_bg,
                                            border_c,
                                            text_primary,
                                            text_secondary,
                                            false,
                                        );
                                    });
                                });
                            });

                        egui::CentralPanel::default()
                            .frame(
                                egui::Frame::new()
                                    .fill(main_bg)
                                    .inner_margin(egui::Margin {
                                        left: 0,
                                        right: 0,
                                        top: 4,
                                        bottom: 0,
                                    }),
                            )
                            .show_inside(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .id_salt("pet-chat-messages-scroll")
                                    .auto_shrink([false, false])
                                    .stick_to_bottom(true)
                                    .show(ui, |ui| {
                                        let scroll_w = (ui.available_width() - 8.0).max(240.0);
                                        let msg_content_w = content_w.min(scroll_w);
                                        let msg_side_pad = ((scroll_w - msg_content_w) * 0.5).max(0.0);
                                        ui.horizontal(|ui| {
                                            ui.add_space(msg_side_pad);
                                            ui.vertical(|ui| {
                                                ui.set_width(msg_content_w);
                                                ui.set_max_width(msg_content_w);
                                                let content_w = msg_content_w;
                                        let msgs = self
                                            .sessions
                                            .get(self.active_idx)
                                            .map(|s| s.messages.clone())
                                            .unwrap_or_default();
                                        let total_msgs = msgs.len();
                                        let mut resend_idx: Option<usize> = None;
                                        let mut edit_idx: Option<usize> = None;
                                        let mut regen_idx: Option<usize> = None;
                                        let mut next_hovered: Option<usize> = None;
                                        for (msg_idx, msg) in msgs.iter().enumerate() {
                                            let is_user = msg.role == "user";
                                            let is_err = msg.role == "error";
                                            let is_last = msg_idx + 1 == total_msgs;
                                            let row_left = ui.cursor().left();
                                            let mut bubble_rect: Option<Rect> = None;
                                            if is_user {
                                                // 若附带图片，在用户文字气泡上方右对齐显示圆角缩略图
                                                if !msg.images.is_empty() {
                                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                                                        for img_p in &msg.images {
                                                            if let Some(tex) = self.get_or_load_thumb(vp_ctx, img_p) {
                                                                let sz = tex.size_vec2();
                                                                let max_edge = 148.0_f32;
                                                                let scale = (max_edge / sz.x.max(sz.y).max(1.0)).min(1.0);
                                                                let draw_sz = sz * scale;
                                                                let (r, _) = ui.allocate_exact_size(draw_sz, egui::Sense::hover());
                                                                bubble_rect = Some(bubble_rect.map_or(r, |b| b.union(r)));
                                                                ui.painter().rect_stroke(
                                                                    r,
                                                                    10.0,
                                                                    egui::Stroke::new(1.0_f32, border_c),
                                                                    egui::StrokeKind::Outside,
                                                                );
                                                                ui.painter().image(
                                                                    tex.id(),
                                                                    r,
                                                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                                                    Color32::WHITE,
                                                                );
                                                            }
                                                        }
                                                    });
                                                    ui.add_space(4.0);
                                                }
                                                if !msg.content.trim().is_empty() {
                                                    // 精确测算气泡内容宽度并用左侧留白将气泡紧贴右侧：
                                                    // 短句紧凑贴右，长句在 78% 宽度内自动多行折行且始终右对齐（仿 Codex）。
                                                    let pad_x = 15.0_f32;
                                                    let max_bubble_inner_w = (content_w * 0.78 - pad_x * 2.0).max(160.0);
                                                    let font_id = egui::FontId::new(14.0, chat_family.clone());
                                                    let measured_w = ui.fonts(|f| {
                                                        let mut job = egui::text::LayoutJob::simple(
                                                            msg.content.clone(),
                                                            font_id.clone(),
                                                            user_fg,
                                                            max_bubble_inner_w,
                                                        );
                                                        job.first_row_min_height = 22.0;
                                                        f.layout_job(job).size().x
                                                    });
                                                    let bubble_inner_w = (measured_w + 4.0).clamp(16.0, max_bubble_inner_w);
                                                    let bubble_total_w = bubble_inner_w + pad_x * 2.0;
                                                    let left_gap = (content_w - bubble_total_w).max(0.0);
                                                    let fr = ui
                                                        .horizontal(|ui| {
                                                            ui.spacing_mut().item_spacing.x = 0.0;
                                                            if left_gap > 0.0 {
                                                                ui.add_space(left_gap);
                                                            }
                                                            egui::Frame::new()
                                                                .fill(user_bg)
                                                                .stroke(egui::Stroke::NONE)
                                                                .corner_radius(18.0)
                                                                .inner_margin(egui::Margin::symmetric(pad_x as i8, 9))
                                                                .show(ui, |ui| {
                                                                    ui.allocate_ui_with_layout(
                                                                        Vec2::new(bubble_inner_w, 0.0),
                                                                        egui::Layout::top_down(egui::Align::LEFT),
                                                                        |ui| {
                                                                            ui.set_width(bubble_inner_w);
                                                                            ui.set_max_width(bubble_inner_w);
                                                                            ui.add(
                                                                                egui::Label::new(
                                                                                    egui::RichText::new(&msg.content)
                                                                                        .font(font_id)
                                                                                        .line_height(Some(22.0))
                                                                                        .color(user_fg),
                                                                                )
                                                                                .wrap(),
                                                                            );
                                                                        },
                                                                    );
                                                                })
                                                                .response
                                                                .rect
                                                        })
                                                        .inner;
                                                    bubble_rect = Some(bubble_rect.map_or(fr, |b| b.union(fr)));
                                                }
                                            } else {
                                                let bg = if is_err {
                                                    if dark {
                                                        Color32::from_rgb(58, 30, 30)
                                                    } else {
                                                        Color32::from_rgb(254, 242, 242)
                                                    }
                                                } else {
                                                    Color32::TRANSPARENT
                                                };
                                                let stroke = if is_err {
                                                    egui::Stroke::new(
                                                        1.0_f32,
                                                        if dark {
                                                            Color32::from_rgb(120, 52, 52)
                                                        } else {
                                                            Color32::from_rgb(252, 202, 202)
                                                        },
                                                    )
                                                } else {
                                                    egui::Stroke::NONE
                                                };
                                                let fg = if is_err {
                                                    if dark {
                                                        Color32::from_rgb(255, 180, 172)
                                                    } else {
                                                        Color32::from_rgb(153, 27, 27)
                                                    }
                                                } else {
                                                    text_primary
                                                };
                                                let fr = egui::Frame::new()
                                                    .fill(bg)
                                                    .stroke(stroke)
                                                    .corner_radius(12.0)
                                                    .inner_margin(egui::Margin::symmetric(6, 6))
                                                    .show(ui, |ui| {
                                                        ui.horizontal_top(|ui| {
                                                            if let Some(tex) = &self.peek_avatar {
                                                                let (r, _) = ui.allocate_exact_size(
                                                                    Vec2::new(26.0, 26.0),
                                                                    egui::Sense::hover(),
                                                                );
                                                                ui.painter().image(
                                                                    tex.id(),
                                                                    r,
                                                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                                                    Color32::WHITE,
                                                                );
                                                            } else {
                                                                ui.label(egui::RichText::new("🐳").size(16.0));
                                                            }
                                                            ui.add_space(6.0);
                                                            ui.vertical(|ui| {
                                                                let text_w = (content_w - 50.0).max(180.0);
                                                                ui.set_width(text_w);
                                                                ui.set_max_width(text_w);
                                                                if msg.content.trim().is_empty() {
                                                                    let placeholder = if busy && is_last {
                                                                        ui.ctx().request_repaint_after(Duration::from_millis(200));
                                                                        let step = if self.agent_status.trim().is_empty() {
                                                                            "人家正在思考中…"
                                                                        } else {
                                                                            self.agent_status.as_str()
                                                                        };
                                                                        if let Some(t0) = self.agent_started_at {
                                                                            format!("{step}（{:.1}s）", t0.elapsed().as_secs_f32())
                                                                        } else {
                                                                            step.to_string()
                                                                        }
                                                                    } else {
                                                                        "（无回复内容）".to_string()
                                                                    };
                                                                    ui.label(
                                                                        egui::RichText::new(placeholder)
                                                                            .size(13.0)
                                                                            .color(text_muted),
                                                                    );
                                                                } else {
                                                                    ui.add(
                                                                        egui::Label::new(
                                                                            egui::RichText::new(&msg.content)
                                                                                .font(egui::FontId::new(14.0, chat_family.clone()))
                                                                                .line_height(Some(23.0))
                                                                                .color(fg),
                                                                        )
                                                                        .wrap(),
                                                                    );
                                                                }
                                                            });
                                                        });
                                                    });
                                                bubble_rect = Some(fr.response.rect);
                                            }

                                            // 仅当鼠标悬停在消息气泡本体上时激活工具条；激活后允许平滑移入下方按钮区；
                                            // 工具条区域恒定占位 22px，彻底避免出现/隐藏时对话上下跳动。
                                            let bar_h = 24.0_f32;
                                            let bar_top = ui.cursor().top();
                                            let bar_rect = if let Some(br) = bubble_rect {
                                                if is_user {
                                                    let left = br.left().min(br.right() - 220.0).max(row_left);
                                                    Rect::from_min_max(
                                                        Pos2::new(left, br.bottom()),
                                                        Pos2::new(br.right(), bar_top + bar_h + 2.0),
                                                    )
                                                } else {
                                                    let right = (br.left() + 220.0).max(br.right()).min(row_left + content_w);
                                                    Rect::from_min_max(
                                                        Pos2::new(br.left(), br.bottom()),
                                                        Pos2::new(right, bar_top + bar_h + 2.0),
                                                    )
                                                }
                                            } else {
                                                Rect::NOTHING
                                            };
                                            let over_bubble = bubble_rect.map_or(false, |r| ui.rect_contains_pointer(r));
                                            let over_bar = ui.rect_contains_pointer(bar_rect);
                                            let show_bar = over_bubble
                                                || (self.hovered_msg_idx == Some(msg_idx) && over_bar);
                                            if show_bar {
                                                next_hovered = Some(msg_idx);
                                            }

                                            let bar_layout = if is_user {
                                                egui::Layout::right_to_left(egui::Align::Center)
                                            } else {
                                                egui::Layout::left_to_right(egui::Align::Center)
                                            };
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(content_w, bar_h),
                                                bar_layout,
                                                |ui| {
                                                    ui.set_min_height(bar_h);
                                                    ui.set_max_height(bar_h);
                                                    ui.spacing_mut().item_spacing.x = 3.0;
                                                    if show_bar {
                                                        // 仿 Codex 悬停操作栏：柔和时间戳 + 矢量复制/编辑/重发图标（零缺字）
                                                        let icon_fg = text_muted;
                                                        let icon_fg_hover = text_primary;
                                                        if is_user {
                                                            if !busy
                                                                && draw_vec_icon_btn(
                                                                    ui,
                                                                    VecIcon::Edit,
                                                                    icon_fg,
                                                                    icon_fg_hover,
                                                                    hover_bg,
                                                                    "编辑消息",
                                                                )
                                                            {
                                                                edit_idx = Some(msg_idx);
                                                            }
                                                            if !busy
                                                                && draw_vec_icon_btn(
                                                                    ui,
                                                                    VecIcon::Resend,
                                                                    icon_fg,
                                                                    icon_fg_hover,
                                                                    hover_bg,
                                                                    "撤回并重新发送",
                                                                )
                                                            {
                                                                resend_idx = Some(msg_idx);
                                                            }
                                                            if draw_vec_icon_btn(
                                                                ui,
                                                                VecIcon::Copy,
                                                                icon_fg,
                                                                icon_fg_hover,
                                                                hover_bg,
                                                                "复制内容",
                                                            ) {
                                                                ui.ctx().copy_text(msg.content.clone());
                                                            }
                                                            if !msg.created_at.is_empty() {
                                                                ui.add_space(5.0);
                                                                ui.label(
                                                                    egui::RichText::new(&msg.created_at)
                                                                        .size(11.0)
                                                                        .color(text_muted),
                                                                );
                                                            }
                                                        } else if !is_err {
                                                            ui.add_space(32.0);
                                                            if draw_vec_icon_btn(
                                                                ui,
                                                                VecIcon::Copy,
                                                                icon_fg,
                                                                icon_fg_hover,
                                                                hover_bg,
                                                                "复制内容",
                                                            ) {
                                                                ui.ctx().copy_text(msg.content.clone());
                                                            }
                                                            if !busy
                                                                && draw_vec_icon_btn(
                                                                    ui,
                                                                    VecIcon::Regen,
                                                                    icon_fg,
                                                                    icon_fg_hover,
                                                                    hover_bg,
                                                                    "重新生成",
                                                                )
                                                            {
                                                                regen_idx = Some(msg_idx);
                                                            }
                                                            if !msg.created_at.is_empty() {
                                                                ui.add_space(5.0);
                                                                ui.label(
                                                                    egui::RichText::new(&msg.created_at)
                                                                        .size(11.0)
                                                                        .color(text_muted),
                                                                );
                                                            }
                                                        }
                                                    }
                                                },
                                            );
                                            ui.add_space(4.0);
                                        }
                                        self.hovered_msg_idx = next_hovered;

                                        // 处理悬停工具栏动作：编辑 / 撤回重发 / 重新生成
                                        if let Some(i) = edit_idx {
                                            if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                                                if i < sess.messages.len() {
                                                    self.input = sess.messages[i].content.clone();
                                                    sess.messages.truncate(i);
                                                }
                                            }
                                            self.save_sessions();
                                        } else if let Some(i) = resend_idx {
                                            let mut text_to_send = String::new();
                                            let mut imgs_to_send: Vec<PathBuf> = Vec::new();
                                            if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                                                if i < sess.messages.len() {
                                                    text_to_send = sess.messages[i].content.clone();
                                                    imgs_to_send = sess.messages[i].images.iter().map(PathBuf::from).collect();
                                                    sess.messages.truncate(i);
                                                }
                                            }
                                            if !text_to_send.is_empty() || !imgs_to_send.is_empty() {
                                                self.input = text_to_send;
                                                self.attachments = imgs_to_send;
                                                self.send(vp_ctx.clone(), settings);
                                            }
                                        } else if let Some(i) = regen_idx {
                                            let mut prev_user_idx: Option<usize> = None;
                                            let mut text_to_send = String::new();
                                            let mut imgs_to_send: Vec<PathBuf> = Vec::new();
                                            if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                                                for k in (0..i).rev() {
                                                    if sess.messages[k].role == "user" {
                                                        prev_user_idx = Some(k);
                                                        text_to_send = sess.messages[k].content.clone();
                                                        imgs_to_send = sess.messages[k].images.iter().map(PathBuf::from).collect();
                                                        break;
                                                    }
                                                }
                                                if let Some(k) = prev_user_idx {
                                                    sess.messages.truncate(k);
                                                }
                                            }
                                            if prev_user_idx.is_some() {
                                                self.input = text_to_send;
                                                self.attachments = imgs_to_send;
                                                self.send(vp_ctx.clone(), settings);
                                            }
                                        }
                                            });
                                        });
                                    });
                            });
                    }
                });

            if busy || self.voice.is_active() {
                vp_ctx.request_repaint_after(Duration::from_millis(if busy { 30 } else { 55 }));
            }
        });

        reply
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_composer_card(
        &mut self,
        ui: &mut egui::Ui,
        vp_ctx: &egui::Context,
        settings: &crate::model::Settings,
        pet_name: &str,
        model_lbl: &str,
        busy: bool,
        dark: bool,
        card_bg: Color32,
        border_c: Color32,
        text_primary: Color32,
        text_secondary: Color32,
        tall: bool,
    ) -> Rect {
        let shadow = egui::epaint::Shadow {
            offset: [0, 4],
            blur: 14,
            spread: 0,
            color: if dark {
                Color32::from_black_alpha(90)
            } else {
                Color32::from_black_alpha(18)
            },
        };
        let frame_resp = egui::Frame::new()
            .fill(card_bg)
            .stroke(egui::Stroke::new(1.0_f32, border_c))
            .corner_radius(18.0)
            .shadow(shadow)
            .inner_margin(egui::Margin::symmetric(16, 12))
            .show(ui, |ui| {
                // 已添加的附件胶囊列表（支持点击 × 移除）
                if !self.attachments.is_empty() {
                    let mut remove_idx: Option<usize> = None;
                    ui.horizontal_wrapped(|ui| {
                        for (idx, path) in self.attachments.iter().enumerate() {
                            let fname = path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("附件");
                            let icon = if is_image_path(path) { "🖼" } else { "📎" };
                            let chip_bg = if dark {
                                Color32::from_rgb(42, 49, 64)
                            } else {
                                Color32::from_rgb(240, 243, 248)
                            };
                            egui::Frame::new()
                                .fill(chip_bg)
                                .stroke(egui::Stroke::new(1.0_f32, border_c))
                                .corner_radius(10.0)
                                .inner_margin(egui::Margin::symmetric(8, 3))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(format!("{icon} {fname}"))
                                                .size(11.5)
                                                .color(text_primary),
                                        );
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    egui::RichText::new("×").size(12.0).color(text_secondary),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            remove_idx = Some(idx);
                                        }
                                    });
                                });
                        }
                    });
                    if let Some(i) = remove_idx {
                        self.attachments.remove(i);
                    }
                    ui.add_space(6.0);
                }

                let edit_h = if tall { 56.0 } else { 42.0 };
                let edit_max_h = if tall { 120.0 } else { 108.0 };
                let hint = if tall {
                    format!("今天让{pet_name}帮你做些什么？（可拖拽或点 + 上传附件，Enter 发送）")
                } else {
                    format!("给{pet_name}发消息…（可拖拽或点 + 上传附件，Enter 发送）")
                };
                let edit = egui::ScrollArea::vertical()
                    .id_salt(if tall {
                        "pet-chat-input-scroll-tall"
                    } else {
                        "pet-chat-input-scroll"
                    })
                    .max_height(edit_max_h)
                    .show(ui, |ui| {
                        ui.add_sized(
                            [ui.available_width(), edit_h],
                            egui::TextEdit::multiline(&mut self.input)
                                .frame(false)
                                .hint_text(hint),
                        )
                    })
                    .inner;
                let enter = (edit.has_focus()
                    || (!self.attachments.is_empty() && self.voice.is_active()))
                    && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
                if enter {
                    if self.input.ends_with('\n') {
                        self.input.pop();
                    }
                    if !self.attachments.is_empty() {
                        self.send_attached_images_now(vp_ctx.clone(), settings, None);
                    } else if !busy && !self.input.trim().is_empty() {
                        self.send(vp_ctx.clone(), settings);
                    }
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let plus_hover = if dark {
                        Color32::from_rgb(42, 48, 64)
                    } else {
                        Color32::from_rgb(242, 244, 248)
                    };
                    let plus_btn = egui::Button::new(
                        egui::RichText::new("+").size(16.0).color(text_secondary),
                    )
                    .fill(plus_hover)
                    .stroke(egui::Stroke::NONE)
                    .corner_radius(14.0);
                    if ui
                        .add_sized([28.0, 28.0], plus_btn)
                        .on_hover_text("上传文件 / 图片作为对话附件")
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.open_file_picker(vp_ctx.clone());
                    }

                    ui.add_space(4.0);
                    let paste_btn = egui::Button::new(
                        egui::RichText::new("贴图").size(11.5).color(text_secondary),
                    )
                    .fill(plus_hover)
                    .stroke(egui::Stroke::NONE)
                    .corner_radius(11.0);
                    if ui
                        .add_sized([42.0, 28.0], paste_btn)
                        .on_hover_text("粘贴剪贴板里的截图或图片（同样支持直接 Ctrl+V）")
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        let pasted = try_paste_clipboard_attachments();
                        let mut added = false;
                        for p in pasted {
                            if !self.attachments.contains(&p) {
                                self.attachments.push(p);
                                added = true;
                            }
                        }
                        if added && self.voice.is_duplex() {
                            self.voice.send_duplex_context(
                                "【系统提示】用户刚刚上传了图片或文件附件。如果用户接下来询问图片、截图或文件内容，请立刻调用 run_desktop_agent 工具分析。",
                            );
                        }
                    }

                    // 紧贴 + 右侧的权限模式快捷切换（参考 Codex / DeepSeek Harness / WorkBuddy）
                    ui.add_space(4.0);
                    self.draw_inline_permission_picker(ui, dark, text_primary, text_secondary);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if busy {
                            let stop_btn = egui::Button::new(
                                egui::RichText::new("■").size(11.5).color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(220, 38, 38))
                            .corner_radius(16.0);
                            if ui
                                .add_sized([32.0, 32.0], stop_btn)
                                .on_hover_text("停止生成")
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.stop_stream();
                            }
                        } else {
                            let can_send = !self.input.trim().is_empty() || !self.attachments.is_empty();
                            let send_bg = if can_send {
                                Color32::from_rgb(59, 130, 246)
                            } else if dark {
                                Color32::from_rgb(46, 54, 72)
                            } else {
                                Color32::from_rgb(191, 211, 252)
                            };
                            let send_btn = egui::Button::new(
                                egui::RichText::new("↑").size(15.0).strong().color(Color32::WHITE),
                            )
                            .fill(send_bg)
                            .corner_radius(16.0);
                            let clicked = ui
                                .add_enabled_ui(can_send, |ui| {
                                    ui.add_sized([32.0, 32.0], send_btn)
                                        .on_hover_text("发送 (Enter)")
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                })
                                .inner;
                            if clicked {
                                self.send(vp_ctx.clone(), settings);
                            }
                        }
                        ui.add_space(6.0);
                        // 语音通话圆形声波按钮（仿 Codex 底部右侧声波按钮）
                        let voice_active = self.voice.is_active();
                        let voice_level = self.voice.audio_level();
                        let voice_speaking = matches!(
                            self.voice.phase(),
                            crate::voice_call::VoiceCallPhase::Speaking
                        );
                        let input_empty = self.input.trim().is_empty() && self.attachments.is_empty();
                        if draw_voice_call_btn(
                            ui,
                            voice_active,
                            voice_speaking,
                            voice_level,
                            input_empty && !busy,
                            dark,
                        ) {
                            if voice_active {
                                self.pending_duplex_tool_call = None;
                                self.queued_duplex_tool_call = None;
                                self.duplex_ai_msg_idx = None;
                                self.suppress_next_duplex_ai_bubble = false;
                                self.voice.stop();
                            } else {
                                let instructions = self.build_duplex_instructions(settings);
                                self.voice.start(
                                    vp_ctx.clone(),
                                    &settings.voice_engine,
                                    &settings.doubao_tts_speaker,
                                    &instructions,
                                );
                                self.prewarm_active_worker(settings, true);
                            }
                        }
                        ui.add_space(8.0);
                        // 底部右侧无边框轻量模型选择菜单（参考 DeepSeek Harness / Codex / WorkBuddy）
                        self.draw_inline_model_picker(ui, model_lbl, dark, text_primary, text_secondary);
                    });
                });
            });
        frame_resp.response.rect
    }

    fn get_or_load_thumb(&mut self, ctx: &egui::Context, path: &str) -> Option<TextureHandle> {
        if let Some(tex) = self.thumb_cache.get(path) {
            return Some(tex.clone());
        }
        let bytes = std::fs::read(path).ok()?;
        let img = image::load_from_memory(&bytes).ok()?;
        let thumb = img.thumbnail(320, 320);
        let rgba = thumb.to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
        let tex = ctx.load_texture(
            format!("pet-chat-thumb-{path}"),
            color_img,
            egui::TextureOptions::LINEAR,
        );
        self.thumb_cache.insert(path.to_string(), tex.clone());
        Some(tex)
    }

    /// 左侧栏底部：点击直接切换已保存的 API / Agent 配置。
    fn draw_sidebar_provider_picker(
        &mut self,
        ui: &mut egui::Ui,
        busy: bool,
        dark: bool,
        text_primary: Color32,
        text_secondary: Color32,
        hover_bg: Color32,
    ) {
        let popup_id = ui.make_persistent_id("pet-chat-sidebar-provider-popup");
        let is_open = ui.memory(|m| m.is_popup_open(popup_id));
        let active_id = self.dsh.active_provider_id.clone();
        let active_prof = self.dsh.active().cloned().unwrap_or_default();
        let model_lbl = if active_prof.backend == "dsh" {
            dsh_model_display_label(active_prof.effective_model())
        } else if active_prof.backend == "antigravity" {
            antigravity_model_display_label(
                active_prof.effective_model(),
                &self.dsh.antigravity_models,
            )
        } else {
            active_prof.effective_model().to_string()
        };
        let name_trimmed = active_prof.name.trim();
        let name_lower = name_trimmed.to_ascii_lowercase();
        let backend_mismatch = (active_prof.backend == "workbuddy"
            && (name_lower.contains("dsh") || name_lower.contains("antigravity")))
            || (active_prof.backend == "dsh"
                && (name_lower.contains("workbuddy") || name_lower.contains("antigravity")))
            || (active_prof.backend == "antigravity"
                && (name_lower.contains("workbuddy") || name_lower.contains("dsh")));
        let status_txt = if !name_trimmed.is_empty() && name_trimmed != active_prof.backend_label() {
            if backend_mismatch {
                format!("{} ({}) · {}", name_trimmed, active_prof.backend_label(), model_lbl)
            } else {
                format!("{} · {}", name_trimmed, model_lbl)
            }
        } else {
            format!("{} · {}", active_prof.backend_label(), model_lbl)
        };

        let dot = if busy {
            Color32::from_rgb(245, 158, 11)
        } else {
            Color32::from_rgb(34, 197, 94)
        };
        let avail_w = ui.available_width().max(120.0);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(avail_w, 28.0), egui::Sense::click());
        let resp = resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("点击切换已保存的 API / Agent 配置");
        if resp.hovered() || is_open {
            ui.painter().rect_filled(rect, 7.0, hover_bg);
        }
        let painter = ui.painter();
        painter.circle_filled(Pos2::new(rect.left() + 9.0, rect.center().y), 3.2, dot);
        let text_left = rect.left() + 19.0;
        let chevron_x = rect.right() - 10.0;
        let max_text_w = (chevron_x - text_left - 8.0).max(20.0);
        let mut job = egui::text::LayoutJob::single_section(
            status_txt,
            egui::TextFormat {
                font_id: egui::FontId::proportional(11.5),
                color: if resp.hovered() || is_open {
                    text_primary
                } else {
                    text_secondary
                },
                ..Default::default()
            },
        );
        job.wrap = egui::text::TextWrapping {
            max_width: max_text_w,
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('…'),
        };
        let galley = painter.layout_job(job);
        painter.galley(
            Pos2::new(text_left, rect.center().y - galley.size().y * 0.5),
            galley,
            text_secondary,
        );
        // 右侧小上下箭头指示可切换
        let arrow_col = if resp.hovered() || is_open {
            text_primary
        } else {
            text_secondary
        };
        let cy = rect.center().y;
        painter.line_segment(
            [Pos2::new(chevron_x - 3.0, cy + 1.2), Pos2::new(chevron_x, cy - 1.8)],
            egui::Stroke::new(1.2_f32, arrow_col),
        );
        painter.line_segment(
            [Pos2::new(chevron_x, cy - 1.8), Pos2::new(chevron_x + 3.0, cy + 1.2)],
            egui::Stroke::new(1.2_f32, arrow_col),
        );

        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup_id));
        }

        let providers: Vec<(String, String, String)> = self
            .dsh
            .providers
            .iter()
            .map(|p| {
                let title = if p.name.trim().is_empty() {
                    p.id.clone()
                } else {
                    p.name.trim().to_string()
                };
                let model_disp = if p.backend == "antigravity" {
                    antigravity_model_display_label(
                        p.effective_model(),
                        &self.dsh.antigravity_models,
                    )
                } else if p.backend == "dsh" {
                    dsh_model_display_label(p.effective_model())
                } else {
                    p.effective_model().to_string()
                };
                let subtitle = format!("{} · {}", p.backend_label(), model_disp);
                (p.id.clone(), title, subtitle)
            })
            .collect();

        let mut chosen: Option<String> = None;
        egui::popup_above_or_below_widget(
            ui,
            popup_id,
            &resp,
            egui::AboveOrBelow::Above,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.set_min_width(210.0);
                ui.label(egui::RichText::new("切换已保存的 API").size(11.0).weak());
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    for (pid, title, subtitle) in &providers {
                        let sel = active_id == *pid;
                        let item_bg = if sel {
                            if dark {
                                Color32::from_rgb(36, 46, 68)
                            } else {
                                Color32::from_rgb(238, 244, 255)
                            }
                        } else {
                            Color32::TRANSPARENT
                        };
                        let item_resp = egui::Frame::new()
                            .fill(item_bg)
                            .corner_radius(7.0)
                            .inner_margin(egui::Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(title)
                                                .size(12.0)
                                                .strong()
                                                .color(text_primary),
                                        );
                                        if sel {
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        egui::RichText::new("✓")
                                                            .size(12.0)
                                                            .strong()
                                                            .color(Color32::from_rgb(59, 130, 246)),
                                                    );
                                                },
                                            );
                                        }
                                    });
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(subtitle)
                                                .size(10.5)
                                                .color(text_secondary),
                                        )
                                        .truncate(),
                                    );
                                });
                            })
                            .response
                            .interact(egui::Sense::click())
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if item_resp.clicked() {
                            chosen = Some(pid.clone());
                            ui.memory_mut(|m| m.close_popup());
                        }
                        ui.add_space(2.0);
                    }
                });
            },
        );

        if let Some(pid) = chosen {
            if self.dsh.active_provider_id != pid {
                self.dsh.active_provider_id = pid;
                self.test_status.clear();
                self.test_ok = None;
                let _ = self.dsh.save();
            }
        }
    }

    /// 输入框左下角内联权限切换菜单（参考 Codex / DeepSeek Harness / WorkBuddy）。
    fn draw_inline_permission_picker(
        &mut self,
        ui: &mut egui::Ui,
        dark: bool,
        text_primary: Color32,
        text_secondary: Color32,
    ) {
        let cur_mode = self
            .dsh
            .active()
            .map(|p| p.dsh_permission_mode.as_str())
            .unwrap_or("workspace-write")
            .to_string();

        let (label, fg) = match cur_mode.as_str() {
            "read-only" => ("仅可查看", text_secondary),
            "danger-full-access" => (
                "完全访问",
                if dark {
                    Color32::from_rgb(245, 166, 72)
                } else {
                    Color32::from_rgb(194, 106, 26)
                },
            ),
            _ => ("工作区内修改", text_secondary),
        };

        let popup_id = ui.make_persistent_id("pet-chat-inline-perm-popup");
        let hover_bg = if dark {
            Color32::from_rgb(38, 44, 58)
        } else {
            Color32::from_rgb(242, 244, 248)
        };
        let resp = draw_ghost_dropdown_trigger(ui, label, fg, hover_bg, "切换 Agent 执行权限模式");
        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup_id));
        }

        let mut chosen: Option<&str> = None;
        egui::popup_above_or_below_widget(
            ui,
            popup_id,
            &resp,
            egui::AboveOrBelow::Above,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.set_min_width(210.0);
                ui.label(egui::RichText::new("执行权限").size(11.0).weak());
                ui.add_space(4.0);
                for (pm, title, desc) in [
                    ("read-only", "仅可查看 (plan)", "只读规划与分析，不修改文件"),
                    ("workspace-write", "工作区内修改", "允许读写当前工作区文件与命令"),
                    ("danger-full-access", "完全访问", "允许访问本机任意目录与命令"),
                ] {
                    let sel = cur_mode == pm;
                    let item_bg = if sel {
                        if dark {
                            Color32::from_rgb(36, 46, 68)
                        } else {
                            Color32::from_rgb(238, 244, 255)
                        }
                    } else {
                        Color32::TRANSPARENT
                    };
                    let item_resp = egui::Frame::new()
                        .fill(item_bg)
                        .corner_radius(7.0)
                        .inner_margin(egui::Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    let title_col = if pm == "danger-full-access" {
                                        if dark {
                                            Color32::from_rgb(245, 166, 72)
                                        } else {
                                            Color32::from_rgb(194, 106, 26)
                                        }
                                    } else {
                                        text_primary
                                    };
                                    ui.label(egui::RichText::new(title).size(12.0).strong().color(title_col));
                                    if sel {
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.label(
                                                egui::RichText::new("✓")
                                                    .size(12.0)
                                                    .strong()
                                                    .color(Color32::from_rgb(59, 130, 246)),
                                            );
                                        });
                                    }
                                });
                                ui.label(egui::RichText::new(desc).size(10.5).color(text_secondary));
                            });
                        })
                        .response
                        .interact(egui::Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if item_resp.clicked() {
                        chosen = Some(pm);
                        ui.memory_mut(|m| m.close_popup());
                    }
                    ui.add_space(2.0);
                }
            },
        );

        if let Some(pm) = chosen {
            if let Some(p) = self.dsh.active_mut() {
                p.dsh_permission_mode = pm.to_string();
            }
            let _ = self.dsh.save();
        }
    }

    /// 输入框右下角无边框轻量模型选择菜单（支持滚动、消耗速率与优惠徽章展示）。
    fn draw_inline_model_picker(
        &mut self,
        ui: &mut egui::Ui,
        current_model: &str,
        dark: bool,
        text_primary: Color32,
        text_secondary: Color32,
    ) {
        let active_backend = self
            .dsh
            .active()
            .map(|p| p.backend.as_str())
            .unwrap_or("openai")
            .to_string();
        let is_wb = active_backend == "workbuddy";
        let is_dsh = active_backend == "dsh";
        let is_agy = active_backend == "antigravity";
        let mut chosen_model: Option<String> = None;
        let mut refresh_agy_now = false;

        let popup_id = ui.make_persistent_id("pet-chat-inline-model-popup");
        let hover_bg = if dark {
            Color32::from_rgb(38, 44, 58)
        } else {
            Color32::from_rgb(242, 244, 248)
        };
        let trigger_label = if is_wb {
            if let Some(m) = self.dsh.workbuddy_models.iter().find(|m| m.id == current_model) {
                if m.credits.is_empty() {
                    m.name.clone()
                } else {
                    format!("{} · {}", m.name, m.credits)
                }
            } else {
                current_model.to_string()
            }
        } else if is_dsh {
            dsh_model_display_label(current_model)
        } else if is_agy {
            antigravity_model_display_label(current_model, &self.dsh.antigravity_models)
        } else {
            current_model.to_string()
        };
        let resp =
            draw_ghost_dropdown_trigger(ui, &trigger_label, text_secondary, hover_bg, "切换当前模型");
        if resp.clicked() {
            let opening = !ui.memory(|m| m.is_popup_open(popup_id));
            if is_wb && opening {
                let refreshed = read_cached_workbuddy_models();
                if !refreshed.is_empty() {
                    self.dsh.workbuddy_models = refreshed;
                }
            } else if is_agy && opening && self.dsh.antigravity_models.is_empty() && !self.agy_models_loading {
                refresh_agy_now = true;
            }
            ui.memory_mut(|m| m.toggle_popup(popup_id));
        }

        let wb_models = self.dsh.workbuddy_models.clone();
        let agy_models = self.dsh.antigravity_models.clone();
        let agy_loading = self.agy_models_loading;
        let agy_err = self.agy_models_error.clone();
        let max_popup_h = (ui.ctx().screen_rect().height() * 0.56).clamp(180.0, 340.0);

        egui::popup_above_or_below_widget(
            ui,
            popup_id,
            &resp,
            egui::AboveOrBelow::Above,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                if is_wb {
                    ui.set_min_width(304.0);
                    ui.set_max_width(336.0);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("WorkBuddy 模型").weak().size(11.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(22.0);
                            ui.label(egui::RichText::new("消耗速率").weak().size(11.0));
                        });
                    });
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("pet-chat-inline-model-scroll")
                        .max_height(max_popup_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            if !wb_models.is_empty() {
                                let mut prev_smart = false;
                                for (idx, m) in wb_models.iter().enumerate() {
                                    if idx > 0 && prev_smart && !m.is_smart_tier {
                                        ui.add_space(3.0);
                                        ui.separator();
                                        ui.add_space(3.0);
                                    }
                                    prev_smart = m.is_smart_tier;
                                    let sel = current_model == m.id;
                                    if draw_workbuddy_model_option(
                                        ui,
                                        m,
                                        sel,
                                        dark,
                                        text_primary,
                                        text_secondary,
                                    ) {
                                        chosen_model = Some(m.id.clone());
                                        ui.memory_mut(|mem| mem.close_popup());
                                    }
                                }
                            } else {
                                for &m in WORKBUDDY_MODEL_PRESETS {
                                    if draw_popup_option(
                                        ui,
                                        m,
                                        current_model == m,
                                        dark,
                                        text_primary,
                                    ) {
                                        chosen_model = Some(m.to_string());
                                        ui.memory_mut(|mem| mem.close_popup());
                                    }
                                }
                            }
                        });
                } else if is_dsh {
                    ui.set_min_width(240.0);
                    ui.label(egui::RichText::new("DSH 模型（DeepSeek Harness）").weak().size(11.0));
                    ui.add_space(4.0);
                    let cur_norm = normalize_dsh_sdk_model(current_model);
                    for &(id, label) in DSH_MODEL_PRESETS {
                        if draw_popup_option(ui, label, cur_norm == id, dark, text_primary) {
                            chosen_model = Some(id.to_string());
                            ui.memory_mut(|mem| mem.close_popup());
                        }
                    }
                } else if is_agy {
                    ui.set_min_width(260.0);
                    ui.set_max_width(310.0);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Antigravity 模型").weak().size(11.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let lbl = if agy_loading { "刷新中…" } else { "↻ 刷新" };
                            let btn = egui::Button::new(
                                egui::RichText::new(lbl).size(10.5).color(text_secondary),
                            )
                            .fill(Color32::TRANSPARENT)
                            .stroke(egui::Stroke::NONE);
                            if ui
                                .add_enabled(!agy_loading, btn)
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                refresh_agy_now = true;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("pet-chat-inline-agy-model-scroll")
                        .max_height(max_popup_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            let auto_sel = current_model.trim().is_empty()
                                || current_model.eq_ignore_ascii_case("auto");
                            if draw_popup_option(
                                ui,
                                "跟随 CLI 默认 (auto)",
                                auto_sel,
                                dark,
                                text_primary,
                            ) {
                                chosen_model = Some("auto".into());
                                ui.memory_mut(|mem| mem.close_popup());
                            }
                            if !agy_models.is_empty() {
                                ui.add_space(3.0);
                                ui.separator();
                                ui.add_space(3.0);
                                for m in &agy_models {
                                    if draw_popup_option(
                                        ui,
                                        &m.name,
                                        current_model == m.id,
                                        dark,
                                        text_primary,
                                    ) {
                                        chosen_model = Some(m.id.clone());
                                        ui.memory_mut(|mem| mem.close_popup());
                                    }
                                }
                            } else {
                                ui.add_space(3.0);
                                ui.separator();
                                ui.add_space(3.0);
                                for &(id, label) in ANTIGRAVITY_MODEL_PRESETS.iter().skip(1) {
                                    if draw_popup_option(
                                        ui,
                                        label,
                                        current_model == id,
                                        dark,
                                        text_primary,
                                    ) {
                                        chosen_model = Some(id.to_string());
                                        ui.memory_mut(|mem| mem.close_popup());
                                    }
                                }
                            }
                        });
                    if let Some(ref err) = agy_err {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(truncate_single_line(err, 42))
                                .size(10.5)
                                .color(Color32::from_rgb(217, 119, 6)),
                        );
                    }
                } else {
                    ui.set_min_width(210.0);
                    ui.label(egui::RichText::new("OpenAI 兼容模型").weak().size(11.0));
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("pet-chat-inline-model-scroll")
                        .max_height(max_popup_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for m in [
                                "deepseek-chat",
                                "deepseek-reasoner",
                                "gpt-4o-mini",
                                "claude-sonnet-4-20250514",
                                "gemini-2.5-flash",
                            ] {
                                if draw_popup_option(
                                    ui,
                                    m,
                                    current_model == m,
                                    dark,
                                    text_primary,
                                ) {
                                    chosen_model = Some(m.to_string());
                                    ui.memory_mut(|mem| mem.close_popup());
                                }
                            }
                        });
                }
            },
        );

        if refresh_agy_now {
            self.refresh_antigravity_models(ui.ctx().clone());
        }
        if let Some(m) = chosen_model {
            if let Some(p) = self.dsh.active_mut() {
                if p.backend == "workbuddy" {
                    p.workbuddy_model = m;
                } else if p.backend == "antigravity" {
                    p.antigravity_model = m;
                } else {
                    p.model = m;
                }
            }
            let _ = self.dsh.save();
        }
    }

    /// 语音通话实时状态栏（位于输入框正上方，仅通话期间显示）。
    fn draw_voice_call_bar(
        &mut self,
        ui: &mut egui::Ui,
        vp_ctx: &egui::Context,
        settings: &crate::model::Settings,
        dark: bool,
        border_c: Color32,
        text_primary: Color32,
        text_secondary: Color32,
    ) {
        use crate::voice_call::{VoiceCallPhase, VoiceInputMode};

        let phase = self.voice.phase().clone();
        let audio_level = self.voice.audio_level();
        let live_text = self.voice.live_transcript().to_string();
        let engine_hint = self.voice.status_hint().to_string();
        let elapsed = self.voice.elapsed_label();
        let muted = self.voice.is_muted();
        let input_mode = self.voice.input_mode();
        let ptt_holding = self.voice.is_ptt_holding();

        let (accent_col, bar_bg, bar_stroke, title_text) = match &phase {
            VoiceCallPhase::Listening => (
                Color32::from_rgb(16, 185, 129),
                if dark { Color32::from_rgb(20, 38, 36) } else { Color32::from_rgb(238, 250, 244) },
                if dark { Color32::from_rgb(30, 82, 66) } else { Color32::from_rgb(187, 238, 212) },
                if input_mode == VoiceInputMode::PushToTalk {
                    if ptt_holding { "正在录音，松开立即发送…" } else { "按键模式：按住右侧按钮说话" }
                } else if self.voice.is_duplex() {
                    "全双工实时通话中（随时可插话）"
                } else {
                    "正在聆听，请直接说话…"
                },
            ),
            VoiceCallPhase::Thinking => (
                Color32::from_rgb(245, 158, 11),
                if dark { Color32::from_rgb(42, 34, 22) } else { Color32::from_rgb(254, 249, 235) },
                if dark { Color32::from_rgb(92, 70, 32) } else { Color32::from_rgb(248, 224, 168) },
                if !self.agent_status.trim().is_empty() {
                    self.agent_status.as_str()
                } else {
                    "已识别，AI 思考中…"
                },
            ),
            VoiceCallPhase::Speaking => (
                Color32::from_rgb(59, 130, 246),
                if dark { Color32::from_rgb(22, 34, 54) } else { Color32::from_rgb(236, 244, 254) },
                if dark { Color32::from_rgb(42, 72, 120) } else { Color32::from_rgb(191, 219, 254) },
                "正在语音朗读回复…",
            ),
            VoiceCallPhase::Starting => (
                Color32::from_rgb(59, 130, 246),
                if dark { Color32::from_rgb(26, 32, 46) } else { Color32::from_rgb(243, 246, 252) },
                border_c,
                "正在连接语音引擎…",
            ),
            VoiceCallPhase::Muted => (
                text_secondary,
                if dark { Color32::from_rgb(30, 34, 44) } else { Color32::from_rgb(244, 245, 248) },
                border_c,
                "麦克风已静音",
            ),
            VoiceCallPhase::Error(_) => (
                Color32::from_rgb(239, 68, 68),
                if dark { Color32::from_rgb(48, 24, 28) } else { Color32::from_rgb(254, 242, 242) },
                if dark { Color32::from_rgb(110, 42, 46) } else { Color32::from_rgb(252, 198, 198) },
                "语音通话异常",
            ),
            VoiceCallPhase::Off => return,
        };

        let mut action_hangup = false;
        let mut action_mute = false;
        let mut action_interrupt = false;
        let mut action_retry = false;
        let mut action_toggle_mode = false;
        let mut action_pick_image = false;
        let mut action_send_attached = false;
        let mut ptt_down_now: Option<bool> = None;
        let attached_count = self.attachments.len();
        let vision_busy = self.vision_rx.is_some();

        egui::Frame::new()
            .fill(bar_bg)
            .stroke(egui::Stroke::new(1.0_f32, bar_stroke))
            .corner_radius(14.0)
            .inner_margin(egui::Margin::symmetric(14, 9))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    // 动态 5 柱声波指示器
                    let (wave_rect, _) =
                        ui.allocate_exact_size(Vec2::new(22.0, 18.0), egui::Sense::hover());
                    let t = ui.input(|i| i.time) as f32;
                    let wave_energy = match &phase {
                        VoiceCallPhase::Listening => (0.28 + audio_level * 1.45).clamp(0.28, 1.0),
                        VoiceCallPhase::Speaking => 0.72,
                        VoiceCallPhase::Thinking | VoiceCallPhase::Starting => 0.42,
                        VoiceCallPhase::Muted | VoiceCallPhase::Error(_) | VoiceCallPhase::Off => 0.0,
                    };
                    draw_voice_wave_bars(
                        ui.painter(),
                        wave_rect.center(),
                        16.0,
                        14.0,
                        accent_col,
                        wave_energy,
                        t,
                        !matches!(phase, VoiceCallPhase::Muted | VoiceCallPhase::Error(_)),
                    );

                    ui.add_space(6.0);
                    let info_max_w = (ui.available_width() - 310.0).max(100.0);
                    ui.vertical(|ui| {
                        ui.set_max_width(info_max_w);
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(title_text)
                                    .size(12.5)
                                    .strong()
                                    .color(text_primary),
                            );
                            ui.label(
                                egui::RichText::new(format!("· {elapsed}"))
                                    .size(11.0)
                                    .color(text_secondary),
                            );
                            if !engine_hint.is_empty() && !matches!(phase, VoiceCallPhase::Starting) {
                                ui.label(
                                    egui::RichText::new(format!("· {engine_hint}"))
                                        .size(10.5)
                                        .color(text_secondary),
                                );
                            }
                        });
                        if let VoiceCallPhase::Error(err) = &phase {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(err)
                                        .size(11.0)
                                        .color(Color32::from_rgb(220, 38, 38)),
                                )
                                .truncate(),
                            );
                        } else if !live_text.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("“{live_text}”"))
                                        .size(11.5)
                                        .color(text_secondary),
                                )
                                .truncate(),
                            );
                        } else if attached_count > 0 {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!(
                                        "📎 已附 {attached_count} 个附件，直接说话或点右侧「发图」一并发送"
                                    ))
                                    .size(11.0)
                                    .color(Color32::from_rgb(59, 130, 246)),
                                )
                                .truncate(),
                            );
                        }
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let hangup_btn = egui::Button::new(
                            egui::RichText::new("挂断").size(11.5).strong().color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(239, 68, 68))
                        .stroke(egui::Stroke::NONE)
                        .corner_radius(11.0);
                        if ui
                            .add_sized([52.0, 24.0], hangup_btn)
                            .on_hover_text("结束语音通话")
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            action_hangup = true;
                        }

                        ui.add_space(6.0);
                        let sub_fill = if dark {
                            Color32::from_rgb(44, 52, 68)
                        } else {
                            Color32::WHITE
                        };

                        if matches!(phase, VoiceCallPhase::Error(_)) {
                            let retry_btn = egui::Button::new(
                                egui::RichText::new("重试").size(11.5).color(text_primary),
                            )
                            .fill(sub_fill)
                            .stroke(egui::Stroke::new(1.0_f32, border_c))
                            .corner_radius(11.0);
                            if ui
                                .add_sized([52.0, 24.0], retry_btn)
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                action_retry = true;
                            }
                        } else {
                            // 自由麦 / 按键说 模式切换
                            let mode_lbl = if input_mode == VoiceInputMode::PushToTalk { "按键说" } else { "自由麦" };
                            let mode_tip = if input_mode == VoiceInputMode::PushToTalk {
                                "当前为按住说话（抗噪音/防回声），点击切回自由麦自动拾音"
                            } else {
                                "当前为自由麦自动拾音，点击切换为按住说话（环境嘈杂时更稳）"
                            };
                            let mode_btn = egui::Button::new(
                                egui::RichText::new(mode_lbl).size(11.0).color(text_secondary),
                            )
                            .fill(sub_fill)
                            .stroke(egui::Stroke::new(1.0_f32, border_c))
                            .corner_radius(11.0);
                            if ui
                                .add_sized([54.0, 24.0], mode_btn)
                                .on_hover_text(mode_tip)
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                action_toggle_mode = true;
                            }

                            ui.add_space(5.0);
                            if input_mode == VoiceInputMode::PushToTalk {
                                let ptt_fill = if ptt_holding {
                                    Color32::from_rgb(16, 185, 129)
                                } else {
                                    Color32::from_rgb(37, 99, 235)
                                };
                                let ptt_lbl = if ptt_holding { "松开发送" } else { "按住说话" };
                                let ptt_btn = egui::Button::new(
                                    egui::RichText::new(ptt_lbl).size(11.5).strong().color(Color32::WHITE),
                                )
                                .fill(ptt_fill)
                                .stroke(egui::Stroke::NONE)
                                .corner_radius(11.0)
                                .sense(egui::Sense::click_and_drag());
                                let resp = ui
                                    .add_sized([72.0, 24.0], ptt_btn)
                                    .on_hover_text("按住不放说话，松开立刻识别并发送给 AI")
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                let holding = resp.is_pointer_button_down_on()
                                    || (ptt_holding && ui.input(|i| i.pointer.primary_down()));
                                ptt_down_now = Some(holding);
                            } else {
                                let mute_lbl = if muted { "取消静音" } else { "静音" };
                                let mute_btn = egui::Button::new(
                                    egui::RichText::new(mute_lbl).size(11.5).color(text_primary),
                                )
                                .fill(sub_fill)
                                .stroke(egui::Stroke::new(1.0_f32, border_c))
                                .corner_radius(11.0);
                                if ui
                                    .add_sized([if muted { 66.0 } else { 48.0 }, 24.0], mute_btn)
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    action_mute = true;
                                }
                            }

                            if matches!(phase, VoiceCallPhase::Speaking) {
                                ui.add_space(5.0);
                                let skip_btn = egui::Button::new(
                                    egui::RichText::new("打断").size(11.5).color(accent_col),
                                )
                                .fill(sub_fill)
                                .stroke(egui::Stroke::new(1.0_f32, bar_stroke))
                                .corner_radius(11.0);
                                if ui
                                    .add_sized([46.0, 24.0], skip_btn)
                                    .on_hover_text("停止当前朗读并继续说话")
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    action_interrupt = true;
                                }
                            }

                            // 语音通话中快捷传图 / 立即发送已附图片（即使主 Agent 正在跑后台长任务也能并行发图！）
                            ui.add_space(5.0);
                            if attached_count > 0 {
                                let lbl = if vision_busy {
                                    "看图中…".to_string()
                                } else {
                                    format!("发图({attached_count})")
                                };
                                let send_img_btn = egui::Button::new(
                                    egui::RichText::new(lbl)
                                        .size(11.0)
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(if vision_busy {
                                    Color32::from_rgb(100, 116, 139)
                                } else {
                                    Color32::from_rgb(59, 130, 246)
                                })
                                .stroke(egui::Stroke::NONE)
                                .corner_radius(11.0);
                                if ui
                                    .add_enabled(!vision_busy, egui::Button::from(send_img_btn))
                                    .on_hover_text("立即发送已附图片让 AI 看图分析并语音播报（即使后台任务仍在运行也能秒发）")
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    action_send_attached = true;
                                }
                            } else {
                                let pick_img_btn = egui::Button::new(
                                    egui::RichText::new("传图").size(11.0).color(text_primary),
                                )
                                .fill(sub_fill)
                                .stroke(egui::Stroke::new(1.0_f32, border_c))
                                .corner_radius(11.0);
                                if ui
                                    .add_sized([46.0, 24.0], pick_img_btn)
                                    .on_hover_text("选择图片或文件发送给 AI（也支持直接 Ctrl+V 粘贴截图或拖入窗口）")
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    action_pick_image = true;
                                }
                            }
                        }
                    });
                });
            });

        if action_hangup {
            self.pending_duplex_tool_call = None;
            self.queued_duplex_tool_call = None;
            self.duplex_ai_msg_idx = None;
            self.suppress_next_duplex_ai_bubble = false;
            self.voice.stop();
        } else if action_retry {
            let instructions = self.build_duplex_instructions(settings);
            self.voice.start(
                vp_ctx.clone(),
                &settings.voice_engine,
                &settings.doubao_tts_speaker,
                &instructions,
            );
            self.prewarm_active_worker(settings, true);
        } else if action_toggle_mode {
            self.voice.toggle_input_mode();
        } else if action_interrupt {
            self.voice.interrupt_speech();
        } else if action_mute {
            self.voice.toggle_mute();
        } else if action_pick_image {
            self.open_file_picker(vp_ctx.clone());
        } else if action_send_attached {
            self.send_attached_images_now(vp_ctx.clone(), settings, None);
        } else if let Some(holding) = ptt_down_now {
            self.voice.set_ptt_holding(holding);
        }
    }

    fn open_file_picker(&mut self, ctx: egui::Context) {
        if self.pick_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pick_rx = Some(rx);
        std::thread::Builder::new()
            .name("daozai-pet-file-picker".into())
            .spawn(move || {
                let files = pick_files_native();
                let _ = tx.send(files);
                ctx.request_repaint();
            })
            .ok();
    }

    /// 构造不含分钟级时钟的稳定系统提示词（供常驻 WorkBuddy / DSH Worker 跨轮复用，不因分钟变化而重启子进程）。
    fn build_stable_system_prompt(&self, settings: &crate::model::Settings, voice_active: bool) -> String {
        let pet_name = settings.resolved_pet_name();
        let mut system_prompt = self.dsh.default_system_prompt.trim().to_string();
        if self.dsh.dialogue_mode == "whale_maid" && !system_prompt.contains("鲸鱼") && !system_prompt.contains("主人") {
            if !system_prompt.is_empty() {
                system_prompt.push_str("\n\n");
            }
            system_prompt.push_str(&format!("你的名字叫「{pet_name}」。\n{WHALE_MAID_PERSONA_PROMPT}"));
        } else if !pet_name.is_empty() && !system_prompt.contains(&pet_name) {
            system_prompt = format!("你的名字叫「{pet_name}」。\n{system_prompt}");
        }
        if settings.pet_chat_roleplay_enabled {
            if !system_prompt.is_empty() {
                system_prompt.push_str("\n\n");
            }
            system_prompt.push_str(ROLEPLAY_GUIDE);
            if !settings.pet_chat_roleplay_scene.trim().is_empty() {
                system_prompt.push_str("\n\n【场景卡】\n场景：");
                system_prompt.push_str(settings.pet_chat_roleplay_scene.trim());
            }
        }
        if voice_active {
            if !system_prompt.is_empty() {
                system_prompt.push_str("\n\n");
            }
            system_prompt.push_str(
                "【语音通话模式】用户正在与你进行实时语音通话，你的回复会被直接语音朗读。请尽量使用自然口语、简洁清晰地回答，避免大段表格或冗余 Markdown 符号。",
            );
        }
        system_prompt
    }

    /// 后台预热当前活跃后端的常驻 CLI 进程（打开对话窗或开启语音通话时提前完成 Node/Electron 冷启动）。
    fn prewarm_active_worker(&self, settings: &crate::model::Settings, voice_active: bool) {
        if self.stream_rx.is_some() {
            return;
        }
        let Some(prof) = self.dsh.active().cloned() else {
            return;
        };
        let stable_prompt = self.build_stable_system_prompt(settings, voice_active);
        let wb_sid = self
            .sessions
            .get(self.active_idx)
            .map(|s| s.workbuddy_session_id.trim().to_string())
            .filter(|s| !s.is_empty());
        let agy_sid = self
            .sessions
            .get(self.active_idx)
            .map(|s| s.antigravity_session_id.trim().to_string())
            .filter(|s| !s.is_empty());
        if prof.backend == "workbuddy" {
            let slot = self.wb_worker.clone();
            std::thread::Builder::new()
                .name("daozai-wb-prewarm".into())
                .spawn(move || {
                    prewarm_workbuddy_worker(&slot, &prof, &stable_prompt, wb_sid.as_deref());
                })
                .ok();
        } else if prof.backend == "dsh" {
            let slot = self.dsh_worker.clone();
            std::thread::Builder::new()
                .name("daozai-dsh-prewarm".into())
                .spawn(move || {
                    prewarm_dsh_sdk_worker(&slot, &prof, voice_active);
                })
                .ok();
        } else if prof.backend == "antigravity" {
            let slot = self.agy_worker.clone();
            std::thread::Builder::new()
                .name("daozai-agy-prewarm".into())
                .spawn(move || {
                    prewarm_antigravity_worker(&slot, &prof, agy_sid.as_deref());
                })
                .ok();
        }
    }

    fn send(&mut self, ctx: egui::Context, settings: &crate::model::Settings) {
        self.send_with_options(ctx, settings, false);
    }

    fn send_with_options(
        &mut self,
        ctx: egui::Context,
        settings: &crate::model::Settings,
        reuse_last_user_bubble: bool,
    ) {
        let user_text = self.input.trim().to_string();
        let attached = std::mem::take(&mut self.attachments);
        if (user_text.is_empty() && attached.is_empty()) || self.stream_rx.is_some() {
            self.attachments = attached;
            return;
        }
        self.input.clear();

        let image_paths: Vec<String> = attached
            .iter()
            .filter(|p| is_image_path(p))
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        let non_img_names: Vec<String> = attached
            .iter()
            .filter(|p| !is_image_path(p))
            .map(|p| {
                let n = p.file_name().and_then(|s| s.to_str()).unwrap_or("附件");
                format!("📎 {n}")
            })
            .collect();
        let display_text = if non_img_names.is_empty() {
            if user_text.is_empty() && !image_paths.is_empty() {
                "看看图片".into()
            } else {
                user_text.clone()
            }
        } else if user_text.is_empty() {
            non_img_names.join("  ")
        } else {
            format!("{}\n{}", non_img_names.join("  "), user_text)
        };

        let now_dt = chrono::Local::now();
        let now_lbl = now_dt.format("%m月%d日").to_string();
        let msg_ts = now_dt.format("%m月%d日 %H:%M").to_string();
        if let Some(sess) = self.sessions.get_mut(self.active_idx) {
            if sess.messages.is_empty() {
                let src = if user_text.is_empty() { &display_text } else { &user_text };
                let short: String = src.chars().take(16).collect();
                sess.title = if short.is_empty() { "新对话".into() } else { short };
            }
            sess.updated_label = now_lbl;
            // 端到端语音触发工具委托时，用户刚说出口的语音气泡已经入列，直接复用该气泡，避免出现两条重复蓝色用户消息
            let reused = reuse_last_user_bubble
                && sess.messages.last().is_some_and(|m| m.role == "user");
            if reused {
                if let Some(last_u) = sess.messages.last_mut() {
                    for img in image_paths {
                        if !last_u.images.contains(&img) {
                            last_u.images.push(img);
                        }
                    }
                }
            } else {
                sess.messages.push(ChatMsg {
                    role: "user".into(),
                    content: display_text,
                    images: image_paths,
                    created_at: msg_ts.clone(),
                });
            }
            sess.messages.push(ChatMsg {
                role: "assistant".into(),
                content: String::new(),
                images: Vec::new(),
                created_at: msg_ts,
            });
            self.agent_msg_idx = Some(sess.messages.len() - 1);
            self.duplex_ai_msg_idx = None;
        }
        self.save_sessions();

        let prof = self.dsh.active().cloned().unwrap_or_default();
        let voice_active = self.voice.is_active();
        if voice_active {
            self.voice.begin_ai_stream();
        }
        let stable_system_prompt = self.build_stable_system_prompt(settings, voice_active);
        let mut system_prompt = stable_system_prompt.clone();
        // 1:1 对齐 pet/chat/prompt.py 时间感知注入（OpenAI / 一次性 CLI 使用）
        {
            use chrono::Datelike as _;
            let now = chrono::Local::now();
            let wd = match now.weekday() {
                chrono::Weekday::Mon => "一",
                chrono::Weekday::Tue => "二",
                chrono::Weekday::Wed => "三",
                chrono::Weekday::Thu => "四",
                chrono::Weekday::Fri => "五",
                chrono::Weekday::Sat => "六",
                chrono::Weekday::Sun => "日",
            };
            let time_note = format!(
                "【时间信息】当前时间：{} 周{} {}。回复时自然感知当前时段即可，不要在回复中复述时间标记。",
                now.format("%Y-%m-%d"),
                wd,
                now.format("%H:%M")
            );
            if !system_prompt.is_empty() {
                system_prompt.push_str("\n\n");
            }
            system_prompt.push_str(&time_note);
        }
        let history = self
            .sessions
            .get(self.active_idx)
            .map(|s| s.messages.clone())
            .unwrap_or_default();
        let dsh_session_id = self
            .sessions
            .get(self.active_idx)
            .map(|s| s.dsh_session_id.trim().to_string())
            .filter(|s| !s.is_empty());
        let workbuddy_session_id = self
            .sessions
            .get(self.active_idx)
            .map(|s| s.workbuddy_session_id.trim().to_string())
            .filter(|s| !s.is_empty());
        let antigravity_session_id = self
            .sessions
            .get(self.active_idx)
            .map(|s| s.antigravity_session_id.trim().to_string())
            .filter(|s| !s.is_empty());

        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let child_pid_slot = Arc::new(AtomicU32::new(0));
        self.stream_rx = Some(rx);
        self.cancel_flag = Some(cancel.clone());
        self.active_child_pid = Some(child_pid_slot.clone());
        self.agent_status = "正在响应…".into();
        self.agent_started_at = Some(Instant::now());
        let wb_worker_slot = self.wb_worker.clone();
        let dsh_worker_slot = self.dsh_worker.clone();
        let agy_worker_slot = self.agy_worker.clone();

        std::thread::Builder::new()
            .name("daozai-pet-chat-stream".into())
            .spawn(move || {
                if prof.backend == "workbuddy" {
                    stream_workbuddy(
                        &wb_worker_slot,
                        &prof,
                        &stable_system_prompt,
                        &history,
                        &user_text,
                        &attached,
                        workbuddy_session_id.as_deref(),
                        &cancel,
                        &child_pid_slot,
                        &tx,
                        &ctx,
                    );
                } else if prof.backend == "dsh" {
                    stream_dsh(
                        &dsh_worker_slot,
                        &prof,
                        &stable_system_prompt,
                        &history,
                        &user_text,
                        &attached,
                        dsh_session_id.as_deref(),
                        voice_active,
                        &cancel,
                        &child_pid_slot,
                        &tx,
                        &ctx,
                    );
                } else if prof.backend == "antigravity" {
                    stream_antigravity(
                        &agy_worker_slot,
                        &prof,
                        &stable_system_prompt,
                        &history,
                        &user_text,
                        &attached,
                        antigravity_session_id.as_deref(),
                        &cancel,
                        &child_pid_slot,
                        &tx,
                        &ctx,
                    );
                } else {
                    stream_openai_compatible(&prof, &system_prompt, &history, &attached, &cancel, &tx, &ctx);
                }
                child_pid_slot.store(0, Ordering::Release);
                ctx.request_repaint();
            })
            .ok();
    }
}

// ---- WorkBuddy CLI 探测与流式执行（1:1 对齐 workbuddy_provider.py） ----

fn dsh_config_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join("dsh-pet-standalone").join("config.json"))
}

fn workbuddy_home_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let dir = PathBuf::from(home).join(".dsh-pet").join("workbuddy-home");
    let _ = std::fs::create_dir_all(&dir);
    Some(dir)
}

pub fn read_workbuddy_login_user() -> Option<String> {
    let wb_home = workbuddy_home_dir()?;
    let auth_dir = wb_home
        .join("AppData")
        .join("Local")
        .join("CodeBuddyExtension")
        .join("Data")
        .join("Public")
        .join("auth");
    let info_path = auth_dir.join("workbuddy-desktop.info");
    if let Ok(raw) = std::fs::read_to_string(&info_path) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(acc) = val.get("account").and_then(|v| v.as_object()) {
                for k in ["nickname", "label", "uid"] {
                    if let Some(s) = acc.get(k).and_then(|v| v.as_str()) {
                        if !s.trim().is_empty() {
                            return Some(s.trim().to_string());
                        }
                    }
                }
            }
        }
    }
    let state_path = wb_home.join("pet-login-state.json");
    if let Ok(raw) = std::fs::read_to_string(&state_path) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
            if val.get("logged_in").and_then(|v| v.as_bool()) == Some(true) {
                let u = val
                    .get("user_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("已登录")
                    .trim();
                return Some(if u.is_empty() { "已登录".into() } else { u.to_string() });
            }
        }
    }
    None
}

/// 提取版本目录名中的数字序列用于语义排序（保证 `5.12.3 > 5.9.1`、`22.23.4-6 > 22.9.0`）。
fn version_sort_key(name: &str) -> Vec<u64> {
    let mut nums = Vec::new();
    let mut cur: Option<u64> = None;
    for ch in name.chars() {
        if let Some(d) = ch.to_digit(10) {
            cur = Some(cur.unwrap_or(0).saturating_mul(10).saturating_add(d as u64));
        } else if let Some(n) = cur.take() {
            nums.push(n);
        }
    }
    if let Some(n) = cur {
        nums.push(n);
    }
    nums
}

fn compare_version_names_desc(a: &str, b: &str) -> std::cmp::Ordering {
    version_sort_key(b)
        .cmp(&version_sort_key(a))
        .then_with(|| b.cmp(a))
}

fn looks_like_version_token(s: &str) -> bool {
    let t = s.trim().trim_start_matches(['v', 'V']);
    !t.is_empty()
        && t.contains('.')
        && t.chars().next().is_some_and(|c| c.is_ascii_digit())
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// 从 WorkBuddy 安装根目录的 `activation.record` 解析当前激活版本号（例如 `5.12.3`）。
fn parse_workbuddy_activation_version(raw: &str) -> Option<String> {
    let lines: Vec<&str> = raw.lines().map(str::trim).collect();
    if let Some(&line) = lines.get(3) {
        if looks_like_version_token(line) {
            return Some(line.to_string());
        }
    }
    lines
        .into_iter()
        .find(|line| looks_like_version_token(line))
        .map(str::to_string)
}

fn find_cli_script_in_resources(resources_dir: &Path) -> Option<PathBuf> {
    let dist_dir = resources_dir
        .join("app.asar.unpacked")
        .join("cli")
        .join("dist");
    for name in ["codebuddy-lite-wb.mjs", "codebuddy.mjs", "index.mjs"] {
        let cand = dist_dir.join(name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

/// 在单个 WorkBuddy / CodeBuddy 安装目录内查找 CLI 入口脚本：
/// 1. 优先读取 `activation.record` / `versions/current` 指向的当前激活版本；
/// 2. 其次扫描 `versions/*` 按语义版本号从高到低匹配；
/// 3. 兼容旧版扁平结构 `resources/app.asar.unpacked/cli/dist/...` 以及用户直接填入子目录的场景。
fn find_workbuddy_cli_in_root(root: &Path) -> Option<PathBuf> {
    if !root.is_dir() {
        return None;
    }
    let versions_dir = root.join("versions");
    if versions_dir.is_dir() {
        if let Ok(raw) = std::fs::read_to_string(root.join("activation.record")) {
            if let Some(active_ver) = parse_workbuddy_activation_version(&raw) {
                if let Some(found) =
                    find_cli_script_in_resources(&versions_dir.join(active_ver).join("resources"))
                {
                    return Some(found);
                }
            }
        }
        if let Ok(cur) = std::fs::read_to_string(versions_dir.join("current")) {
            let ver = cur.trim();
            if !ver.is_empty() {
                if let Some(found) =
                    find_cli_script_in_resources(&versions_dir.join(ver).join("resources"))
                {
                    return Some(found);
                }
            }
        }
        if let Ok(rd) = std::fs::read_dir(&versions_dir) {
            let mut dirs: Vec<(String, PathBuf)> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .filter_map(|p| {
                    let name = p.file_name()?.to_string_lossy().to_string();
                    Some((name, p))
                })
                .collect();
            dirs.sort_by(|a, b| compare_version_names_desc(&a.0, &b.0));
            for (_, dir) in dirs {
                if let Some(found) = find_cli_script_in_resources(&dir.join("resources")) {
                    return Some(found);
                }
            }
        }
    }

    if let Some(found) = find_cli_script_in_resources(&root.join("resources")) {
        return Some(found);
    }
    // 兼容用户把 `resources/`、`cli/` 或 `dist/` 目录直接填进 CLI 路径
    if let Some(found) = find_cli_script_in_resources(root) {
        return Some(found);
    }
    for sub in [
        root.join("dist").join("codebuddy-lite-wb.mjs"),
        root.join("codebuddy-lite-wb.mjs"),
        root.join("dist").join("codebuddy.mjs"),
        root.join("codebuddy.mjs"),
    ] {
        if sub.is_file() {
            return Some(sub);
        }
    }
    None
}

fn find_exe_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn resolve_node_exe() -> String {
    if let Some(home) = std::env::var_os("USERPROFILE") {
        let versions = PathBuf::from(&home)
            .join(".workbuddy")
            .join("binaries")
            .join("node")
            .join("versions");
        if let Ok(cur) = std::fs::read_to_string(versions.join("current")) {
            let cand = versions.join(cur.trim()).join("node.exe");
            if cand.is_file() {
                return cand.to_string_lossy().to_string();
            }
        }
        if let Ok(rd) = std::fs::read_dir(&versions) {
            let mut dirs: Vec<(String, PathBuf)> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .filter_map(|p| {
                    let name = p.file_name()?.to_string_lossy().to_string();
                    Some((name, p))
                })
                .collect();
            dirs.sort_by(|a, b| compare_version_names_desc(&a.0, &b.0));
            for (_, d) in dirs {
                let cand = d.join("node.exe");
                if cand.is_file() {
                    return cand.to_string_lossy().to_string();
                }
            }
        }
    }
    for env_key in ["ProgramFiles", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(env_key) {
            let base = PathBuf::from(base);
            for cand in [
                base.join("nodejs").join("node.exe"),
                base.join("Programs").join("nodejs").join("node.exe"),
            ] {
                if cand.is_file() {
                    return cand.to_string_lossy().to_string();
                }
            }
        }
    }
    if let Some(p) = find_exe_in_path(&["node.exe", "node"]) {
        return p.to_string_lossy().to_string();
    }
    "node".into()
}

fn resolve_workbuddy_cmd_with_roots(
    custom_bin: &str,
    install_roots: &[PathBuf],
    extra_cli_bins: &[PathBuf],
) -> Result<(String, Vec<String>), String> {
    let custom = custom_bin.trim().trim_matches('"');
    if !custom.is_empty() {
        let p = Path::new(custom);
        if p.is_dir() {
            if let Some(script) = find_workbuddy_cli_in_root(p) {
                return Ok((resolve_node_exe(), vec![script.to_string_lossy().to_string()]));
            }
            return Err(format!("在指定目录中未找到 WorkBuddy / CodeBuddy CLI：{custom}"));
        }
        if p.is_file() {
            if matches!(
                p.extension().and_then(|e| e.to_str()),
                Some("mjs" | "js" | "cjs")
            ) {
                return Ok((resolve_node_exe(), vec![custom.to_string()]));
            }
            return Ok((custom.to_string(), Vec::new()));
        }
        let looks_like_path =
            custom.contains('\\') || custom.contains('/') || custom.contains(':');
        if looks_like_path {
            return Err(format!("指定的 WorkBuddy CLI 路径不存在：{custom}"));
        }
        let names = [
            format!("{custom}.cmd"),
            format!("{custom}.exe"),
            custom.to_string(),
        ];
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        if let Some(found) = find_exe_in_path(&name_refs) {
            return Ok((found.to_string_lossy().to_string(), Vec::new()));
        }
        return Ok((custom.to_string(), Vec::new()));
    }

    for root in install_roots {
        if let Some(script) = find_workbuddy_cli_in_root(root) {
            return Ok((resolve_node_exe(), vec![script.to_string_lossy().to_string()]));
        }
    }
    for bin in extra_cli_bins {
        if bin.is_file() {
            return Ok((bin.to_string_lossy().to_string(), Vec::new()));
        }
    }
    if let Some(found) = find_exe_in_path(&[
        "workbuddy.cmd",
        "workbuddy.exe",
        "workbuddy",
        "codebuddy.cmd",
        "codebuddy.exe",
        "codebuddy",
    ]) {
        return Ok((found.to_string_lossy().to_string(), Vec::new()));
    }
    Err("未找到本机 WorkBuddy / CodeBuddy CLI，请确认已安装 WorkBuddy 或在「岛仔设置 → AI 对话 → CLI 路径」中指定路径".into())
}

fn resolve_workbuddy_cmd(custom_bin: &str) -> Result<(String, Vec<String>), String> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let l = PathBuf::from(local);
        roots.push(l.join("Programs").join("WorkBuddy"));
        roots.push(l.join("WorkBuddy"));
        roots.push(l.join("Programs").join("CodeBuddy CN"));
        roots.push(l.join("Programs").join("CodeBuddy"));
    }
    for env_key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(pf) = std::env::var(env_key) {
            let p = PathBuf::from(pf);
            roots.push(p.join("WorkBuddy"));
            roots.push(p.join("CodeBuddy CN"));
            roots.push(p.join("CodeBuddy"));
        }
    }
    let mut extra_bins: Vec<PathBuf> = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        let npm = PathBuf::from(appdata).join("npm");
        for name in ["workbuddy.cmd", "codebuddy.cmd"] {
            extra_bins.push(npm.join(name));
        }
    }
    resolve_workbuddy_cmd_with_roots(custom_bin, &roots, &extra_bins)
}

fn map_wb_permission(mode: &str) -> &'static str {
    match mode.trim().to_ascii_lowercase().as_str() {
        "read-only" => "plan",
        "danger-full-access" => "bypassPermissions",
        _ => "acceptEdits",
    }
}

fn test_workbuddy_blocking(prof: &DshProviderProfile) -> Result<String, String> {
    let (exe, mut args) = resolve_workbuddy_cmd(&prof.workbuddy_bin)?;
    args.push("--version".into());
    let mut cmd = Command::new(&exe);
    cmd.args(&args).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(wb_home) = workbuddy_home_dir() {
        let s = wb_home.to_string_lossy().to_string();
        cmd.env("USERPROFILE", &s)
            .env("HOME", &s)
            .env("WORKBUDDY_CONFIG_DIR", &s)
            .env("CODEBUDDY_CONFIG_DIR", &s);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().map_err(|e| format!("启动 WorkBuddy CLI 失败：{e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        let snippet: String = detail.chars().take(180).collect();
        return Err(if snippet.is_empty() {
            format!("WorkBuddy CLI 自检失败（退出码 {:?}）", out.status.code())
        } else {
            format!("WorkBuddy CLI 自检失败：{snippet}")
        });
    }
    let ver = stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string();
    let user = read_workbuddy_login_user();
    match user {
        Some(u) => Ok(format!("WorkBuddy 就绪（{ver} · 账号：{u}）")),
        None => Ok(format!("WorkBuddy CLI 已检测到（{ver}），若未登录请先在原版完成一次登录")),
    }
}

const CLI_FALLBACK_HISTORY_MESSAGES: usize = 80;
const CLI_FALLBACK_HISTORY_CHARS: usize = 80_000;
const OPENAI_HISTORY_MESSAGES: usize = 80;
const OPENAI_HISTORY_CHARS: usize = 80_000;

/// 构造当前会话中「本轮之前」的历史对话摘要块：
/// 用于 CLI 后端（WorkBuddy / DSH）在新建会话、切后端或续聊失效重连时无缝接续上下文。
fn build_prior_context_block(
    history: &[ChatMsg],
    max_msgs: usize,
    max_chars: usize,
) -> Option<String> {
    let mut end = history.len();
    // 跳过 send() 刚刚追加的空 assistant 占位与本轮 user 消息，避免重复
    if end > 0 && history[end - 1].role == "assistant" && history[end - 1].content.trim().is_empty()
    {
        end -= 1;
    }
    if end > 0 && history[end - 1].role == "user" {
        end -= 1;
    }
    if end == 0 {
        return None;
    }

    let mut picked: Vec<&ChatMsg> = Vec::new();
    let mut total_chars = 0usize;
    for msg in history[..end].iter().rev() {
        if msg.role != "user" && msg.role != "assistant" {
            continue;
        }
        let body = msg.content.trim();
        if body.is_empty() {
            continue;
        }
        let c = body.chars().count();
        if !picked.is_empty() && (picked.len() >= max_msgs || total_chars + c > max_chars) {
            break;
        }
        picked.push(msg);
        total_chars += c;
    }
    if picked.is_empty() {
        return None;
    }
    picked.reverse();

    let mut out = String::from("【以下是本会话之前的对话上下文，请在此基础上自然连贯地回复】\n");
    for msg in picked {
        let role_lbl = if msg.role == "user" { "用户" } else { "助手" };
        let body = msg.content.trim();
        // 单条超长历史做温和截断，防止单条粘贴日志挤占全部上下文
        if body.chars().count() > 6000 {
            let head: String = body.chars().take(6000).collect();
            out.push_str(&format!("{role_lbl}：{head}…（前文已截断）\n"));
        } else {
            out.push_str(&format!("{role_lbl}：{body}\n"));
        }
    }
    out.push_str("【以下是用户的最新消息】\n");
    Some(out)
}

/// 裁剪 OpenAI 兼容接口历史消息：从最新消息往前保留，确保始终包含最新一轮 user 消息。
fn trim_openai_history<'a>(
    history: &'a [ChatMsg],
    max_msgs: usize,
    max_chars: usize,
) -> Vec<&'a ChatMsg> {
    let valid: Vec<&ChatMsg> = history
        .iter()
        .filter(|m| (m.role == "user" || m.role == "assistant") && !m.content.is_empty())
        .collect();
    if valid.is_empty() {
        return Vec::new();
    }
    let mut kept: Vec<&ChatMsg> = Vec::new();
    let mut total_chars = 0usize;
    for msg in valid.into_iter().rev() {
        let c = msg.content.chars().count();
        if !kept.is_empty() && (kept.len() >= max_msgs || total_chars + c > max_chars) {
            break;
        }
        kept.push(msg);
        total_chars += c;
    }
    kept.reverse();
    kept
}

fn extract_workbuddy_session_id(val: &serde_json::Value) -> Option<String> {
    val.get("session_id")
        .or_else(|| val.get("sessionId"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn truncate_single_line(s: &str, max_chars: usize) -> String {
    let cleaned: String = s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut out: String = cleaned.chars().take(max_chars).collect();
    if cleaned.chars().count() > max_chars {
        out.push('…');
    }
    out
}

/// 将 WorkBuddy / DSH 工具调用转成简洁直观的中文实时进度文案。
fn describe_tool_status(tool_name: &str, input: Option<&serde_json::Value>) -> String {
    let lower = tool_name.trim().to_ascii_lowercase();
    let get_str = |keys: &[&str]| -> Option<String> {
        let obj = input?.as_object()?;
        for k in keys {
            if let Some(s) = obj.get(*k).and_then(|v| v.as_str()) {
                let t = s.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
        None
    };
    if lower.contains("bash")
        || lower.contains("pwsh")
        || lower.contains("powershell")
        || lower.contains("shell")
        || lower.contains("exec")
        || lower.contains("command")
        || lower.contains("terminal")
    {
        if let Some(cmd) = get_str(&["command", "CommandLine", "cmd", "script", "input"]) {
            return format!("正在执行命令：{}", truncate_single_line(&cmd, 34));
        }
        return "正在执行命令…".into();
    }
    if lower.contains("read") || lower.contains("view") || lower == "cat" {
        if let Some(p) = get_str(&["file_path", "path", "Path", "AbsolutePath", "TargetFile", "target_file", "file"]) {
            let base = Path::new(&p)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&p);
            return format!("正在查看文件：{}", truncate_single_line(base, 28));
        }
        return "正在查看文件…".into();
    }
    if lower.contains("edit")
        || lower.contains("write")
        || lower.contains("replace")
        || lower.contains("patch")
        || lower.contains("create")
        || lower == "sed_file"
    {
        if let Some(p) = get_str(&["file_path", "path", "Path", "AbsolutePath", "TargetFile", "target_file", "file"]) {
            let base = Path::new(&p)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&p);
            return format!("正在修改文件：{}", truncate_single_line(base, 28));
        }
        return "正在修改文件…".into();
    }
    if lower.contains("grep")
        || lower.contains("glob")
        || lower.contains("find")
        || lower.contains("list")
        || lower == "ls"
        || lower.contains("search")
    {
        if lower.contains("web") || lower.contains("internet") {
            return "正在联网检索资料…".into();
        }
        return "正在检索文件与代码…".into();
    }
    if lower.contains("web") || lower.contains("fetch") || lower.contains("browser") || lower.contains("url") {
        return "正在联网获取资料…".into();
    }
    if lower.contains("subagent") {
        return "正在调度子任务…".into();
    }
    if lower.contains("image") {
        return "正在处理图像…".into();
    }
    if lower.is_empty() {
        "正在执行操作…".into()
    } else {
        format!("正在调用 {}…", truncate_single_line(tool_name, 20))
    }
}

/// 精简桌面 Agent 返回结果后再交给豆包全双工语音播报，降低二次生成延迟并避免念出大段代码块。
fn compact_tool_result_for_voice(text: &str) -> String {
    let mut out = String::new();
    let mut in_code_block = false;
    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block || trimmed.is_empty() {
            continue;
        }
        // 跳过纯 Markdown 表格分隔行
        if trimmed.starts_with('|') && trimmed.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) {
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches('#')
            .trim_start_matches('-')
            .trim_start_matches('*')
            .trim()
            .replace("**", "")
            .replace('`', "");
        if cleaned.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&cleaned);
        if out.chars().count() >= 480 {
            break;
        }
    }
    let final_txt = if out.trim().is_empty() {
        text.trim().to_string()
    } else {
        out
    };
    let chars: Vec<char> = final_txt.chars().collect();
    if chars.len() > 480 {
        let mut s: String = chars.into_iter().take(480).collect();
        s.push('…');
        s
    } else {
        final_txt
    }
}

fn stable_string_hash(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn resolve_workbuddy_workspace(prof: &DshProviderProfile) -> Option<PathBuf> {
    let ws = prof.workbuddy_workspace.trim();
    if !ws.is_empty() && Path::new(ws).is_dir() {
        return Some(PathBuf::from(ws));
    }
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WorkBuddyWorkerKey {
    exe: String,
    base_args: Vec<String>,
    workspace: String,
    permission_mode: String,
    model: String,
    system_prompt: String,
    extra_dirs: Vec<String>,
}

struct WorkBuddyWorker {
    key: WorkBuddyWorkerKey,
    session_id: Option<String>,
    child: Child,
    child_pid: u32,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    stderr_buf: Arc<Mutex<String>>,
}

impl Drop for WorkBuddyWorker {
    fn drop(&mut self) {
        self.stdin.take();
        kill_process_tree(self.child_pid);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl WorkBuddyWorker {
    fn is_alive(&mut self) -> bool {
        self.child.try_wait().ok().flatten().is_none()
    }

    fn spawn(
        key: WorkBuddyWorkerKey,
        resume_session_id: Option<&str>,
    ) -> Result<Self, String> {
        let mut args = key.base_args.clone();
        args.extend([
            "-p".into(),
            "--input-format".into(),
            "stream-json".into(),
            "--output-format".into(),
            "stream-json".into(),
            "--include-partial-messages".into(),
            "--verbose".into(),
            "--permission-mode".into(),
            key.permission_mode.clone(),
        ]);
        let resumed = resume_session_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Some(ref sid) = resumed {
            args.push("--resume".into());
            args.push(sid.clone());
        }
        if !key.model.is_empty() && !key.model.eq_ignore_ascii_case("auto") {
            args.push("--model".into());
            args.push(key.model.clone());
        }
        if !key.system_prompt.is_empty() {
            args.push("--append-system-prompt".into());
            args.push(key.system_prompt.clone());
        }
        for dir in &key.extra_dirs {
            args.push("--add-dir".into());
            args.push(dir.clone());
        }

        let mut cmd = Command::new(&key.exe);
        cmd.args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if !key.workspace.is_empty() && Path::new(&key.workspace).is_dir() {
            cmd.current_dir(&key.workspace);
        }
        if let Some(wb_home) = workbuddy_home_dir() {
            let s = wb_home.to_string_lossy().to_string();
            cmd.env("USERPROFILE", &s)
                .env("HOME", &s)
                .env("WORKBUDDY_CONFIG_DIR", &s)
                .env("CODEBUDDY_CONFIG_DIR", &s);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 WorkBuddy 常驻 CLI 失败：{e}"))?;
        let child_pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "WorkBuddy 常驻 CLI 缺少 stdin 管道".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "WorkBuddy 常驻 CLI 缺少 stdout 管道".to_string())?;
        let stderr_buf = Arc::new(Mutex::new(String::new()));
        if let Some(stderr) = child.stderr.take() {
            let buf_ref = stderr_buf.clone();
            std::thread::Builder::new()
                .name("daozai-wb-stderr".into())
                .spawn(move || {
                    let mut r = BufReader::new(stderr);
                    let mut line = String::new();
                    while r.read_line(&mut line).unwrap_or(0) > 0 {
                        if let Ok(mut guard) = buf_ref.lock() {
                            if guard.len() > 3072 {
                                let keep = guard.len().saturating_sub(1536);
                                let drain_at = guard
                                    .char_indices()
                                    .find(|(idx, _)| *idx >= keep)
                                    .map(|(idx, _)| idx)
                                    .unwrap_or(guard.len());
                                guard.drain(..drain_at);
                            }
                            guard.push_str(&line);
                        }
                        line.clear();
                    }
                })
                .ok();
        }
        Ok(Self {
            key,
            session_id: resumed,
            child,
            child_pid,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
            stderr_buf,
        })
    }
}

fn build_workbuddy_worker_key(
    exe: &str,
    base_args: &[String],
    prof: &DshProviderProfile,
    stable_system_prompt: &str,
    attached: &[PathBuf],
) -> WorkBuddyWorkerKey {
    let mut dirs: Vec<String> = Vec::new();
    // 始终授权系统临时目录（剪贴板贴图默认存放在此），避免发图时被迫重启常驻进程
    let tmp = std::env::temp_dir().to_string_lossy().to_string();
    if !tmp.is_empty() {
        dirs.push(tmp);
    }
    for f in attached {
        if let Some(parent) = f.parent() {
            let s = parent.to_string_lossy().to_string();
            if !s.is_empty() && !dirs.contains(&s) {
                dirs.push(s);
            }
        }
    }
    dirs.sort();
    WorkBuddyWorkerKey {
        exe: exe.to_string(),
        base_args: base_args.to_vec(),
        workspace: resolve_workbuddy_workspace(prof)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        permission_mode: map_wb_permission(&prof.dsh_permission_mode).to_string(),
        model: prof.workbuddy_model.trim().to_string(),
        system_prompt: stable_system_prompt.to_string(),
        extra_dirs: dirs,
    }
}

fn prewarm_workbuddy_worker(
    slot: &Arc<Mutex<Option<WorkBuddyWorker>>>,
    prof: &DshProviderProfile,
    stable_system_prompt: &str,
    session_id: Option<&str>,
) {
    let Ok((exe, base_args)) = resolve_workbuddy_cmd(&prof.workbuddy_bin) else {
        return;
    };
    let key = build_workbuddy_worker_key(&exe, &base_args, prof, stable_system_prompt, &[]);
    let Ok(mut guard) = slot.try_lock() else {
        return;
    };
    let want_sid = session_id.map(str::trim).filter(|s| !s.is_empty());
    let reusable = guard.as_mut().is_some_and(|w| {
        w.is_alive() && w.key == key && w.session_id.as_deref() == want_sid
    });
    if reusable {
        return;
    }
    *guard = None;
    if let Ok(worker) = WorkBuddyWorker::spawn(key, want_sid) {
        *guard = Some(worker);
    }
}

fn workbuddy_status_from_value(val: &serde_json::Value) -> Option<String> {
    match val.get("type").and_then(|v| v.as_str()).unwrap_or("") {
        "system" => match val.get("subtype").and_then(|v| v.as_str()).unwrap_or("") {
            "init" => Some("正在分析指令…".into()),
            _ => None,
        },
        "stream_event" => {
            let ev = val.get("event")?;
            if ev.get("type").and_then(|v| v.as_str()) == Some("content_block_start") {
                let cb = ev.get("content_block")?;
                match cb.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                    "thinking" => return Some("正在思考方案…".into()),
                    "tool_use" => {
                        let name = cb.get("name").and_then(|v| v.as_str()).unwrap_or("");
                        return Some(describe_tool_status(name, cb.get("input")));
                    }
                    _ => {}
                }
            }
            None
        }
        "assistant" => {
            let arr = val.pointer("/message/content").and_then(|v| v.as_array())?;
            for item in arr.iter().rev() {
                if item.get("type").and_then(|v| v.as_str()) == Some("tool_use") {
                    let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    return Some(describe_tool_status(name, item.get("input")));
                }
            }
            None
        }
        "user" => {
            let arr = val.pointer("/message/content").and_then(|v| v.as_array())?;
            if arr
                .iter()
                .any(|item| item.get("type").and_then(|v| v.as_str()) == Some("tool_result"))
            {
                return Some("执行完成，正在整理回复…".into());
            }
            None
        }
        _ => None,
    }
}

fn build_workbuddy_prompt_text(
    history: &[ChatMsg],
    user_text: &str,
    attached: &[PathBuf],
    include_prior_context: bool,
) -> String {
    let mut prompt_text = String::new();
    if include_prior_context {
        if let Some(ctx_block) =
            build_prior_context_block(history, CLI_FALLBACK_HISTORY_MESSAGES, CLI_FALLBACK_HISTORY_CHARS)
        {
            prompt_text.push_str(&ctx_block);
            prompt_text.push('\n');
        }
    }
    if !attached.is_empty() {
        prompt_text.push_str("【已上传附件文件，请直接读取并分析以下路径】\n");
        for f in attached {
            prompt_text.push_str(&format!("- {}\n", f.display()));
        }
        prompt_text.push('\n');
    }
    if user_text.is_empty() {
        prompt_text.push_str("请查看并分析上面附加的文件。");
    } else {
        prompt_text.push_str(user_text);
    }
    prompt_text
}

/// 在常驻 WorkBuddy (`--input-format stream-json`) 进程上执行一轮对话：
/// - 命中常驻热进程时 0ms 冷启动（实测 init 从 ~2520ms 降至 ~25-60ms）；
/// - 实时推送工具/思考进度与增量文本，收到 `result` 即刻返回并保持进程温热待命。
#[allow(clippy::too_many_arguments)]
fn run_workbuddy_persistent_turn(
    slot: &Arc<Mutex<Option<WorkBuddyWorker>>>,
    exe: &str,
    base_args: &[String],
    prof: &DshProviderProfile,
    stable_system_prompt: &str,
    history: &[ChatMsg],
    user_text: &str,
    attached: &[PathBuf],
    session_id: Option<&str>,
    cancel: &AtomicBool,
    child_pid_slot: &AtomicU32,
    tx: &mpsc::Sender<StreamEvent>,
    ctx: &egui::Context,
) -> (bool, String, bool) {
    let key = build_workbuddy_worker_key(exe, base_args, prof, stable_system_prompt, attached);
    let want_sid = session_id.map(str::trim).filter(|s| !s.is_empty());

    let Ok(mut guard) = slot.lock() else {
        return (false, "WorkBuddy 常驻锁异常".into(), false);
    };

    // 检查是否可复用现有常驻热进程（支持 extra_dirs 超集匹配，避免临时无附件轮次误杀已有目录授权的热进程）
    let mut reused_existing = false;
    let can_reuse = guard.as_mut().is_some_and(|w| {
        if !w.is_alive() {
            return false;
        }
        let dirs_covered = key.extra_dirs.iter().all(|d| w.key.extra_dirs.contains(d));
        let same_base = w.key.exe == key.exe
            && w.key.base_args == key.base_args
            && w.key.workspace == key.workspace
            && w.key.permission_mode == key.permission_mode
            && w.key.model == key.model
            && w.key.system_prompt == key.system_prompt
            && dirs_covered;
        if !same_base {
            return false;
        }
        match want_sid {
            Some(sid) => w.session_id.as_deref() == Some(sid),
            None => w.session_id.is_none(),
        }
    });
    if can_reuse {
        reused_existing = true;
    } else {
        *guard = None;
        let _ = tx.send(StreamEvent::Status("正在启动 WorkBuddy 引擎…".into()));
        ctx.request_repaint();
        match WorkBuddyWorker::spawn(key, want_sid) {
            Ok(w) => *guard = Some(w),
            Err(e) => return (false, e, false),
        }
    }

    let Some(worker) = guard.as_mut() else {
        return (false, "WorkBuddy 常驻进程未就绪".into(), reused_existing);
    };
    if let Ok(mut eb) = worker.stderr_buf.lock() {
        eb.clear();
    }
    child_pid_slot.store(worker.child_pid, Ordering::Release);
    if cancel.load(Ordering::Relaxed) {
        *guard = None;
        child_pid_slot.store(0, Ordering::Release);
        return (false, String::new(), reused_existing);
    }

    let prompt_text = build_workbuddy_prompt_text(history, user_text, attached, want_sid.is_none());
    let payload = serde_json::json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": prompt_text,
        }
    });
    let write_ok = if let Some(stdin) = worker.stdin.as_mut() {
        writeln!(stdin, "{payload}").and_then(|_| stdin.flush()).is_ok()
    } else {
        false
    };
    if !write_ok {
        *guard = None;
        child_pid_slot.store(0, Ordering::Release);
        return (false, "向 WorkBuddy 常驻进程发送消息失败".into(), reused_existing);
    }

    let mut emitted = false;
    let mut err_msg = String::new();
    let mut sid_sent = false;
    let mut got_result = false;
    let mut line = String::new();

    loop {
        line.clear();
        if cancel.load(Ordering::Relaxed) {
            *guard = None;
            child_pid_slot.store(0, Ordering::Release);
            return (emitted, String::new(), reused_existing);
        }
        match worker.stdout.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let t = line.trim();
        if !t.starts_with('{') {
            continue;
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(t) else {
            continue;
        };
        if let Some(sid) = extract_workbuddy_session_id(&val) {
            worker.session_id = Some(sid.clone());
            if !sid_sent {
                sid_sent = true;
                let _ = tx.send(StreamEvent::WorkBuddySessionId(sid));
            }
        }
        if !emitted {
            if let Some(st) = workbuddy_status_from_value(&val) {
                let _ = tx.send(StreamEvent::Status(st));
                ctx.request_repaint();
            }
        }
        match val.get("type").and_then(|v| v.as_str()).unwrap_or("") {
            "stream_event" => {
                if let Some(txt) = val.pointer("/event/delta/text").and_then(|v| v.as_str()) {
                    if !txt.is_empty() {
                        emitted = true;
                        let _ = tx.send(StreamEvent::Delta(txt.to_string()));
                        ctx.request_repaint();
                    }
                }
            }
            "assistant" => {
                if !emitted {
                    if let Some(arr) = val.pointer("/message/content").and_then(|v| v.as_array()) {
                        let mut buf = String::new();
                        for item in arr {
                            if item.get("type").and_then(|v| v.as_str()) == Some("text") {
                                if let Some(s) = item.get("text").and_then(|v| v.as_str()) {
                                    buf.push_str(s);
                                }
                            }
                        }
                        if !buf.trim().is_empty() {
                            emitted = true;
                            let _ = tx.send(StreamEvent::Delta(buf));
                            ctx.request_repaint();
                        }
                    }
                }
            }
            "result" => {
                got_result = true;
                if val.get("is_error").and_then(|v| v.as_bool()) == Some(true) {
                    err_msg = val
                        .get("result")
                        .and_then(|v| v.as_str())
                        .unwrap_or("WorkBuddy 执行失败")
                        .to_string();
                } else if !emitted {
                    if let Some(res) = val.get("result").and_then(|v| v.as_str()) {
                        if !res.is_empty() {
                            emitted = true;
                            let _ = tx.send(StreamEvent::Delta(res.to_string()));
                            ctx.request_repaint();
                        }
                    }
                }
                break;
            }
            _ => {}
        }
    }

    child_pid_slot.store(0, Ordering::Release);
    if !got_result {
        let stderr_tail = worker
            .stderr_buf
            .lock()
            .ok()
            .map(|g| g.trim().to_string())
            .unwrap_or_default();
        *guard = None;
        if err_msg.is_empty() && !emitted && !cancel.load(Ordering::Relaxed) {
            if !stderr_tail.is_empty() {
                err_msg = format!(
                    "WorkBuddy 常驻连接中断：{}",
                    stderr_tail.chars().take(240).collect::<String>()
                );
            } else {
                err_msg = "WorkBuddy 常驻连接中断".into();
            }
        }
    }
    (emitted, err_msg, reused_existing)
}

#[allow(clippy::too_many_arguments)]
fn run_workbuddy_once(
    exe: &str,
    base_args: &[String],
    prof: &DshProviderProfile,
    system_prompt: &str,
    history: &[ChatMsg],
    user_text: &str,
    attached: &[PathBuf],
    session_id: Option<&str>,
    cancel: &AtomicBool,
    child_pid_slot: &AtomicU32,
    tx: &mpsc::Sender<StreamEvent>,
    ctx: &egui::Context,
) -> (bool, String) {
    let mut args = base_args.to_vec();
    let resumed = session_id.map(str::trim).filter(|s| !s.is_empty());
    args.extend([
        "-p".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--include-partial-messages".into(),
        "--verbose".into(),
        "--permission-mode".into(),
        map_wb_permission(&prof.dsh_permission_mode).into(),
    ]);
    if let Some(sid) = resumed {
        args.push("--resume".into());
        args.push(sid.to_string());
    }
    let wb_model = prof.workbuddy_model.trim();
    if !wb_model.is_empty() && !wb_model.eq_ignore_ascii_case("auto") {
        args.push("--model".into());
        args.push(wb_model.to_string());
    }
    if !system_prompt.is_empty() {
        args.push("--append-system-prompt".into());
        args.push(system_prompt.to_string());
    }
    // 授权 WorkBuddy 读取每个附件所在目录
    let mut added_dirs: Vec<PathBuf> = Vec::new();
    for f in attached {
        if let Some(parent) = f.parent() {
            let pbuf = parent.to_path_buf();
            if !added_dirs.contains(&pbuf) {
                added_dirs.push(pbuf.clone());
                args.push("--add-dir".into());
                args.push(pbuf.to_string_lossy().to_string());
            }
        }
    }

    let mut prompt_text = String::new();
    if resumed.is_none() {
        if let Some(ctx_block) =
            build_prior_context_block(history, CLI_FALLBACK_HISTORY_MESSAGES, CLI_FALLBACK_HISTORY_CHARS)
        {
            prompt_text.push_str(&ctx_block);
            prompt_text.push('\n');
        }
    }
    if !attached.is_empty() {
        prompt_text.push_str("【已上传附件文件，请直接读取并分析以下路径】\n");
        for f in attached {
            prompt_text.push_str(&format!("- {}\n", f.display()));
        }
        prompt_text.push('\n');
    }
    if user_text.is_empty() {
        prompt_text.push_str("请查看并分析上面附加的文件。");
    } else {
        prompt_text.push_str(user_text);
    }

    let mut cmd = Command::new(exe);
    cmd.args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let ws = prof.workbuddy_workspace.trim();
    if !ws.is_empty() && Path::new(ws).is_dir() {
        cmd.current_dir(ws);
    } else if let Some(home) = std::env::var_os("USERPROFILE") {
        cmd.current_dir(home);
    }
    if let Some(wb_home) = workbuddy_home_dir() {
        let s = wb_home.to_string_lossy().to_string();
        cmd.env("USERPROFILE", &s)
            .env("HOME", &s)
            .env("WORKBUDDY_CONFIG_DIR", &s)
            .env("CODEBUDDY_CONFIG_DIR", &s);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return (false, format!("启动 WorkBuddy CLI 失败：{e}"));
        }
    };
    let child_pid = child.id();
    child_pid_slot.store(child_pid, Ordering::Release);
    if cancel.load(Ordering::Relaxed) {
        kill_process_tree(child_pid);
        let _ = child.kill();
        let _ = child.wait();
        child_pid_slot.store(0, Ordering::Release);
        return (false, String::new());
    }
    // 独立线程排空 stderr，防止子进程输出超过 4KB 管道缓冲导致死锁
    let stderr_handle = child.stderr.take().map(|stderr| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let mut r = BufReader::new(stderr);
            let mut line = String::new();
            while r.read_line(&mut line).unwrap_or(0) > 0 {
                if buf.len() < 4096 {
                    buf.push_str(&line);
                }
                line.clear();
            }
            buf
        })
    });
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt_text.as_bytes());
        let _ = stdin.write_all(b"\n");
    }

    let mut emitted = false;
    let mut err_msg = String::new();
    let mut sid_sent = false;
    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line_res in reader.lines() {
            if cancel.load(Ordering::Relaxed) {
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    let _ = Command::new("taskkill")
                        .args(["/PID", &child_pid.to_string(), "/T", "/F"])
                        .creation_flags(0x0800_0000)
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
                let _ = child.kill();
                break;
            }
            let Ok(line) = line_res else { break };
            let t = line.trim();
            if !t.starts_with('{') {
                continue;
            }
            let Ok(val) = serde_json::from_str::<serde_json::Value>(t) else {
                continue;
            };
            if !sid_sent {
                if let Some(sid) = extract_workbuddy_session_id(&val) {
                    sid_sent = true;
                    let _ = tx.send(StreamEvent::WorkBuddySessionId(sid));
                }
            }
            if !emitted {
                if let Some(st) = workbuddy_status_from_value(&val) {
                    let _ = tx.send(StreamEvent::Status(st));
                    ctx.request_repaint();
                }
            }
            match val.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                "stream_event" => {
                    if let Some(txt) = val
                        .pointer("/event/delta/text")
                        .and_then(|v| v.as_str())
                    {
                        if !txt.is_empty() {
                            emitted = true;
                            let _ = tx.send(StreamEvent::Delta(txt.to_string()));
                            ctx.request_repaint();
                        }
                    }
                }
                "assistant" => {
                    // 部分模型（如 deepseek-v4.1-flash 在工具看图后）可能把正文直接放在 assistant.message.content 块里
                    if !emitted {
                        if let Some(arr) = val
                            .pointer("/message/content")
                            .and_then(|v| v.as_array())
                        {
                            let mut buf = String::new();
                            for item in arr {
                                if item.get("type").and_then(|v| v.as_str()) == Some("text") {
                                    if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                                        buf.push_str(t);
                                    }
                                }
                            }
                            if !buf.trim().is_empty() {
                                emitted = true;
                                let _ = tx.send(StreamEvent::Delta(buf));
                                ctx.request_repaint();
                            }
                        }
                    }
                }
                "result" => {
                    if val.get("is_error").and_then(|v| v.as_bool()) == Some(true) {
                        err_msg = val
                            .get("result")
                            .and_then(|v| v.as_str())
                            .unwrap_or("WorkBuddy 执行失败")
                            .to_string();
                    } else if !emitted {
                        if let Some(res) = val.get("result").and_then(|v| v.as_str()) {
                            if !res.is_empty() {
                                emitted = true;
                                let _ = tx.send(StreamEvent::Delta(res.to_string()));
                                ctx.request_repaint();
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let status = child.wait().ok();
    child_pid_slot.store(0, Ordering::Release);
    let stderr_text = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if err_msg.is_empty()
        && !emitted
        && !cancel.load(Ordering::Relaxed)
        && status.is_some_and(|s| !s.success())
    {
        let trimmed = stderr_text.trim();
        if !trimmed.is_empty() {
            err_msg = format!("WorkBuddy CLI 退出异常：{}", trimmed.chars().take(240).collect::<String>());
        }
    }
    (emitted, err_msg)
}

#[allow(clippy::too_many_arguments)]
fn stream_workbuddy(
    worker_slot: &Arc<Mutex<Option<WorkBuddyWorker>>>,
    prof: &DshProviderProfile,
    system_prompt: &str,
    history: &[ChatMsg],
    user_text: &str,
    attached: &[PathBuf],
    session_id: Option<&str>,
    cancel: &AtomicBool,
    child_pid_slot: &AtomicU32,
    tx: &mpsc::Sender<StreamEvent>,
    ctx: &egui::Context,
) {
    let (exe, base_args) = match resolve_workbuddy_cmd(&prof.workbuddy_bin) {
        Ok(v) => v,
        Err(e) => {
            let _ = tx.send(StreamEvent::Error(e));
            return;
        }
    };
    let (mut emitted, mut err_msg, reused_warm) = run_workbuddy_persistent_turn(
        worker_slot,
        &exe,
        &base_args,
        prof,
        system_prompt,
        history,
        user_text,
        attached,
        session_id,
        cancel,
        child_pid_slot,
        tx,
        ctx,
    );
    // 若复用的热进程因超时/管道断开而未产出文本，自动以新常驻进程重试一次
    if reused_warm && !emitted && !err_msg.is_empty() && !cancel.load(Ordering::Relaxed) {
        let (retry_emitted, retry_err, _) = run_workbuddy_persistent_turn(
            worker_slot,
            &exe,
            &base_args,
            prof,
            system_prompt,
            history,
            user_text,
            attached,
            session_id,
            cancel,
            child_pid_slot,
            tx,
            ctx,
        );
        emitted = retry_emitted;
        err_msg = retry_err;
    }
    // 若复用的 WorkBuddy session 失效或不存在，自动新建会话并注入历史上下文无缝重试一次
    if session_id.is_some_and(|s| !s.trim().is_empty())
        && !emitted
        && !err_msg.is_empty()
        && !cancel.load(Ordering::Relaxed)
    {
        let _ = tx.send(StreamEvent::WorkBuddySessionId(String::new()));
        let (retry_emitted, retry_err, _) = run_workbuddy_persistent_turn(
            worker_slot,
            &exe,
            &base_args,
            prof,
            system_prompt,
            history,
            user_text,
            attached,
            None,
            cancel,
            child_pid_slot,
            tx,
            ctx,
        );
        emitted = retry_emitted;
        err_msg = retry_err;
    }
    // 终极兜底：若当前 CLI 版本不支持 `--input-format stream-json`，自动回退一次性 `-p` 模式
    if !emitted && !err_msg.is_empty() && !cancel.load(Ordering::Relaxed) {
        let lower = err_msg.to_ascii_lowercase();
        if lower.contains("input-format") || lower.contains("unknown option") {
            let (fb_emitted, fb_err) = run_workbuddy_once(
                &exe,
                &base_args,
                prof,
                system_prompt,
                history,
                user_text,
                attached,
                session_id,
                cancel,
                child_pid_slot,
                tx,
                ctx,
            );
            emitted = fb_emitted;
            err_msg = fb_err;
        }
    }
    let _ = emitted;
    if !err_msg.is_empty() {
        let _ = tx.send(StreamEvent::Error(err_msg));
    } else {
        let _ = tx.send(StreamEvent::Done);
    }
}

/// 独立并行看图通道（不占用主 WorkBuddy `--resume` 会话锁，即使后台正在跑长任务也能立刻看图并语音汇报）。
fn run_parallel_vision_blocking(
    prof: &DshProviderProfile,
    question: &str,
    attached: &[PathBuf],
) -> Result<String, String> {
    if prof.backend == "workbuddy" {
        let (exe, mut args) = resolve_workbuddy_cmd(&prof.workbuddy_bin)?;
        args.extend([
            "-p".into(),
            "--output-format".into(),
            "stream-json".into(),
            "--verbose".into(),
            "--no-session-persistence".into(),
            "--permission-mode".into(),
            map_wb_permission(&prof.dsh_permission_mode).into(),
        ]);
        let wb_model = prof.workbuddy_model.trim();
        if !wb_model.is_empty() && !wb_model.eq_ignore_ascii_case("auto") {
            args.push("--model".into());
            args.push(wb_model.to_string());
        }
        let mut added_dirs: Vec<PathBuf> = Vec::new();
        for f in attached {
            if let Some(parent) = f.parent() {
                let pbuf = parent.to_path_buf();
                if !added_dirs.contains(&pbuf) {
                    added_dirs.push(pbuf.clone());
                    args.push("--add-dir".into());
                    args.push(pbuf.to_string_lossy().to_string());
                }
            }
        }
        let mut prompt = String::from("【已上传附件图片，请直接读取并简洁清晰地回答用户问题，适合直接口语播报】\n");
        for f in attached {
            prompt.push_str(&format!("- {}\n", f.display()));
        }
        prompt.push('\n');
        prompt.push_str(question);

        let mut cmd = Command::new(&exe);
        cmd.args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(wb_home) = workbuddy_home_dir() {
            let s = wb_home.to_string_lossy().to_string();
            cmd.env("USERPROFILE", &s)
                .env("HOME", &s)
                .env("WORKBUDDY_CONFIG_DIR", &s)
                .env("CODEBUDDY_CONFIG_DIR", &s);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd.spawn().map_err(|e| format!("启动并行看图失败：{e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(prompt.as_bytes());
            let _ = stdin.write_all(b"\n");
        }
        let out = child.wait_with_output().map_err(|e| format!("等待看图结果失败：{e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut final_text = String::new();
        let mut assistant_text = String::new();
        for line in stdout.lines() {
            let t = line.trim();
            if !t.starts_with('{') {
                continue;
            }
            let Ok(val) = serde_json::from_str::<serde_json::Value>(t) else {
                continue;
            };
            match val.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                "assistant" => {
                    if let Some(arr) = val.pointer("/message/content").and_then(|v| v.as_array()) {
                        for item in arr {
                            if item.get("type").and_then(|v| v.as_str()) == Some("text") {
                                if let Some(s) = item.get("text").and_then(|v| v.as_str()) {
                                    if !s.trim().is_empty() {
                                        assistant_text = s.trim().to_string();
                                    }
                                }
                            }
                        }
                    }
                }
                "result" => {
                    if val.get("is_error").and_then(|v| v.as_bool()) == Some(true) {
                        let e = val
                            .get("result")
                            .and_then(|v| v.as_str())
                            .unwrap_or("看图执行失败");
                        return Err(e.to_string());
                    }
                    if let Some(res) = val.get("result").and_then(|v| v.as_str()) {
                        if !res.trim().is_empty() {
                            final_text = res.trim().to_string();
                        }
                    }
                }
                _ => {}
            }
        }
        if !final_text.is_empty() {
            return Ok(final_text);
        }
        if !assistant_text.is_empty() {
            return Ok(assistant_text);
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "未能读取到图片分析结果，请重试".into()
        } else {
            format!("看图失败：{}", stderr.chars().take(160).collect::<String>())
        });
    } else if prof.backend == "antigravity" {
        let exe = resolve_antigravity_cmd(&prof.antigravity_bin)?;
        let mut args: Vec<String> = vec![
            "--input-format".into(),
            "stream-json".into(),
            "--output-format".into(),
            "stream-json".into(),
        ];
        args.extend(map_antigravity_permission_args(&prof.dsh_permission_mode));
        let agy_model = prof.antigravity_model.trim();
        if !agy_model.is_empty() && !agy_model.eq_ignore_ascii_case("auto") {
            args.push("--model".into());
            args.push(agy_model.to_string());
        }
        let mut added_dirs: Vec<PathBuf> = Vec::new();
        for f in attached {
            if let Some(parent) = f.parent() {
                let pbuf = parent.to_path_buf();
                if !added_dirs.contains(&pbuf) {
                    added_dirs.push(pbuf.clone());
                    args.push("--add-dir".into());
                    args.push(pbuf.to_string_lossy().to_string());
                }
            }
        }
        let mut prompt = String::from(
            "【已上传附件图片，请直接读取并简洁清晰地回答用户问题，适合直接口语播报】\n",
        );
        for f in attached {
            prompt.push_str(&format!("- {}\n", f.display()));
        }
        prompt.push('\n');
        prompt.push_str(question);

        let mut cmd = Command::new(&exe);
        cmd.args(&args)
            .env(AGY_DISABLE_AUTO_UPDATE_KEY, "true")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(ws) = resolve_antigravity_workspace(prof) {
            cmd.current_dir(ws);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 Antigravity 并行看图失败：{e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let payload = serde_json::json!({
                "event": "user",
                "message": { "content": prompt }
            });
            let _ = writeln!(stdin, "{payload}");
            let _ = stdin.flush();
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("等待 Antigravity 看图结果失败：{e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut delta_buf = String::new();
        let mut final_text = String::new();
        for line in stdout.lines() {
            match parse_antigravity_stream_line(line) {
                AntigravityStreamEvent::Delta { text, .. } => delta_buf.push_str(&text),
                AntigravityStreamEvent::Result {
                    status,
                    response,
                    error,
                    ..
                } => {
                    if !status.eq_ignore_ascii_case("SUCCESS") {
                        let raw = if !error.trim().is_empty() {
                            error
                        } else {
                            format!("Antigravity 看图失败（状态：{status}）")
                        };
                        return Err(classify_antigravity_error(&raw));
                    }
                    if !response.trim().is_empty() {
                        final_text = response.trim().to_string();
                    }
                }
                _ => {}
            }
        }
        if !final_text.is_empty() {
            return Ok(final_text);
        }
        if !delta_buf.trim().is_empty() {
            return Ok(delta_buf.trim().to_string());
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "未能读取到 Antigravity 图片分析结果，请重试".into()
        } else {
            format!("看图失败：{}", classify_antigravity_error(&stderr))
        });
    }

    // OpenAI 兼容或 DSH 回退多模态直连
    let endpoint = normalize_chat_endpoint(&prof.base_url);
    let model = prof.effective_model();
    let content = build_multimodal_user_content(question, attached);
    let body = serde_json::json!({
        "model": model,
        "messages": [
            { "role": "system", "content": "请简洁清晰地描述并分析用户发来的图片内容，适合口语播报。" },
            { "role": "user", "content": content }
        ],
        "stream": false,
        "max_tokens": 800
    });
    let mut req = ureq::post(&endpoint)
        .timeout(Duration::from_secs(45))
        .set("Content-Type", "application/json");
    if !prof.api_key.trim().is_empty() {
        req = req.set("Authorization", &format!("Bearer {}", prof.api_key.trim()));
    }
    let resp = req
        .send_string(&body.to_string())
        .map_err(|e| format!("并行看图请求失败：{e}"))?;
    let raw = resp
        .into_string()
        .map_err(|e| format!("读取看图响应失败：{e}"))?;
    let val: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|e| format!("解析看图响应失败：{e}"))?;
    val.pointer("/choices/0/message/content")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "模型未返回图片分析内容".into())
}

// ---- Antigravity CLI (agy) 探测与双向 stream-json 流式执行 ----

const AGY_DISABLE_AUTO_UPDATE_KEY: &str = "AGY_CLI_DISABLE_AUTO_UPDATE";

fn resolve_antigravity_cmd_with_candidates(
    custom_bin: &str,
    candidates: &[PathBuf],
    search_path: bool,
) -> Result<PathBuf, String> {
    let raw = custom_bin.trim().trim_matches('"').trim_matches('\'').trim();
    if !raw.is_empty() {
        let p = PathBuf::from(raw);
        if p.is_file() {
            return Ok(p);
        }
        if p.is_dir() {
            #[cfg(windows)]
            let names = ["agy.exe", "agy.cmd", "agy"];
            #[cfg(not(windows))]
            let names = ["agy"];
            for name in names {
                let direct = p.join(name);
                if direct.is_file() {
                    return Ok(direct);
                }
                let nested = p.join("bin").join(name);
                if nested.is_file() {
                    return Ok(nested);
                }
            }
        }
        return Err(format!("未找到指定的 Antigravity CLI：{raw}"));
    }

    for cand in candidates {
        if cand.is_file() {
            return Ok(cand.clone());
        }
    }

    if search_path {
        #[cfg(windows)]
        let names = ["agy.exe", "agy.cmd", "agy"];
        #[cfg(not(windows))]
        let names = ["agy"];
        if let Some(found) = find_exe_in_path(&names) {
            return Ok(found);
        }
    }

    Err("未检测到本机 Antigravity CLI（agy），请先安装或在设置中手动指定 CLI 路径".into())
}

fn resolve_antigravity_cmd(custom_bin: &str) -> Result<PathBuf, String> {
    let mut candidates = Vec::new();
    #[cfg(windows)]
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        candidates.push(local.join("agy").join("bin").join("agy.exe"));
        candidates.push(
            local
                .join("Microsoft")
                .join("WinGet")
                .join("Links")
                .join("agy.exe"),
        );
    }
    #[cfg(not(windows))]
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        candidates.push(home.join(".local").join("bin").join("agy"));
    }
    resolve_antigravity_cmd_with_candidates(custom_bin, &candidates, true)
}

fn resolve_antigravity_workspace(prof: &DshProviderProfile) -> Option<PathBuf> {
    let ws = prof.antigravity_workspace.trim();
    if !ws.is_empty() && Path::new(ws).is_dir() {
        return Some(PathBuf::from(ws));
    }
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

fn map_antigravity_permission_args(mode: &str) -> Vec<String> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "read-only" => vec!["--mode".into(), "plan".into()],
        "danger-full-access" => vec!["--dangerously-skip-permissions".into()],
        _ => vec!["--mode".into(), "accept-edits".into()],
    }
}

fn is_valid_antigravity_model_slug(slug: &str) -> bool {
    !slug.is_empty()
        && !slug.ends_with(':')
        && !slug.ends_with('.')
        && slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':'))
        && slug.chars().any(|c| c.is_ascii_alphanumeric())
}

fn parse_antigravity_models_output(raw: &str) -> Vec<AntigravityModel> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("fetching ")
            || lower.starts_with("available ")
            || lower.starts_with("warning:")
            || lower.starts_with("error:")
            || lower.starts_with("usage:")
        {
            continue;
        }
        let (slug, label) = if let Some((left, right)) = trimmed.split_once('\t') {
            (left.trim(), right.trim())
        } else if let Some(idx) = trimmed.find("  ") {
            (trimmed[..idx].trim(), trimmed[idx..].trim())
        } else {
            continue;
        };
        if !is_valid_antigravity_model_slug(slug) {
            continue;
        }
        if !seen.insert(slug.to_string()) {
            continue;
        }
        let name = if label.is_empty() {
            slug.to_string()
        } else {
            label.to_string()
        };
        out.push(AntigravityModel {
            id: slug.to_string(),
            name,
        });
    }
    out
}

fn classify_antigravity_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if [
        "authentication required",
        "not logged in",
        "not signed in",
        "login required",
        "unauthenticated",
        "please sign in",
        "please authenticate",
    ]
    .iter()
    .any(|k| lower.contains(k))
    {
        return "Antigravity CLI 尚未登录，请先在终端运行 agy 完成 Google 账号登录".into();
    }
    if lower.contains("invalid model selection") || lower.contains("not recognized as a known model")
    {
        return "所选 Antigravity 模型不可用，请切换其他模型或设为 auto（跟随 CLI 默认）".into();
    }
    if lower.contains("resource_exhausted")
        || lower.contains("too many requests")
        || lower.contains("status code 429")
    {
        return "Antigravity 当前请求频率或配额受限，请稍后重试或切换其他模型".into();
    }
    let cleaned = raw.trim();
    if cleaned.is_empty() {
        "Antigravity 执行失败".into()
    } else {
        cleaned.chars().take(240).collect()
    }
}

fn fetch_antigravity_models_blocking(
    custom_bin: &str,
) -> Result<(PathBuf, Vec<AntigravityModel>), String> {
    let exe = resolve_antigravity_cmd(custom_bin)?;
    let mut cmd = Command::new(&exe);
    cmd.arg("models")
        .env(AGY_DISABLE_AUTO_UPDATE_KEY, "true")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("执行 agy models 失败：{e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let models = parse_antigravity_models_output(&stdout);
    if !models.is_empty() {
        return Ok((exe, models));
    }
    if !out.status.success() {
        let diag = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        return Err(classify_antigravity_error(diag));
    }
    Ok((exe, models))
}

fn test_antigravity_blocking(prof: &DshProviderProfile) -> Result<String, String> {
    let exe = resolve_antigravity_cmd(&prof.antigravity_bin)?;
    let mut ver_cmd = Command::new(&exe);
    ver_cmd
        .arg("--version")
        .env(AGY_DISABLE_AUTO_UPDATE_KEY, "true")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        ver_cmd.creation_flags(0x0800_0000);
    }
    let ver_out = ver_cmd
        .output()
        .map_err(|e| format!("启动 Antigravity CLI 失败：{e}"))?;
    let ver_stdout = String::from_utf8_lossy(&ver_out.stdout);
    let ver_stderr = String::from_utf8_lossy(&ver_out.stderr);
    if !ver_out.status.success() {
        let diag = if !ver_stderr.trim().is_empty() {
            ver_stderr.trim()
        } else {
            ver_stdout.trim()
        };
        return Err(format!(
            "Antigravity CLI 自检失败：{}",
            classify_antigravity_error(diag)
        ));
    }
    let ver = ver_stdout
        .lines()
        .chain(ver_stderr.lines())
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("unknown")
        .to_string();

    match fetch_antigravity_models_blocking(&prof.antigravity_bin) {
        Ok((_, models)) if !models.is_empty() => Ok(format!(
            "Antigravity 就绪（{ver} · 可用 {} 个模型）",
            models.len()
        )),
        Ok(_) => Ok(format!("Antigravity CLI 已检测到（{ver}）")),
        Err(err) => Err(format!("CLI 已检测到（{ver}），{err}")),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum AntigravityStreamEvent {
    Init {
        conversation_id: Option<String>,
    },
    Delta {
        conversation_id: Option<String>,
        text: String,
    },
    Status {
        conversation_id: Option<String>,
        text: String,
    },
    Result {
        conversation_id: Option<String>,
        status: String,
        response: String,
        error: String,
    },
    Ignore {
        conversation_id: Option<String>,
    },
}

fn extract_agy_conversation_id(
    primary: Option<&serde_json::Value>,
    fallback: &serde_json::Value,
) -> Option<String> {
    primary
        .and_then(|v| v.get("conversation_id"))
        .or_else(|| fallback.get("conversation_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_antigravity_stream_line(line: &str) -> AntigravityStreamEvent {
    let t = line.trim();
    if !t.starts_with('{') {
        return AntigravityStreamEvent::Ignore {
            conversation_id: None,
        };
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(t) else {
        return AntigravityStreamEvent::Ignore {
            conversation_id: None,
        };
    };
    let ev = val
        .get("event")
        .or_else(|| val.get("type"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    match ev {
        "init" => AntigravityStreamEvent::Init {
            conversation_id: extract_agy_conversation_id(val.get("init"), &val),
        },
        "step_update" => {
            let su = val.get("step_update").unwrap_or(&val);
            let cid = extract_agy_conversation_id(Some(su), &val);
            let step_type = su
                .get("step_type")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let state = su.get("state").and_then(|v| v.as_str()).unwrap_or("");
            if step_type == "agent_response" {
                if let Some(delta) = su.get("text_delta").and_then(|v| v.as_str()) {
                    if !delta.is_empty() {
                        return AntigravityStreamEvent::Delta {
                            conversation_id: cid,
                            text: delta.to_string(),
                        };
                    }
                }
                return AntigravityStreamEvent::Ignore {
                    conversation_id: cid,
                };
            }
            if step_type == "tool" {
                if state.eq_ignore_ascii_case("DONE") {
                    return AntigravityStreamEvent::Status {
                        conversation_id: cid,
                        text: "执行完成，正在整理回复…".into(),
                    };
                }
                let tool_name = su
                    .get("tool_name")
                    .or_else(|| su.pointer("/tool_info/name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let params = su.pointer("/tool_info/parameters");
                return AntigravityStreamEvent::Status {
                    conversation_id: cid,
                    text: describe_tool_status(tool_name, params),
                };
            }
            if step_type == "subagent" || su.get("subagent_info").is_some() {
                return AntigravityStreamEvent::Status {
                    conversation_id: cid,
                    text: "正在调度子任务…".into(),
                };
            }
            let st_lower = step_type.to_ascii_lowercase();
            if st_lower.contains("think")
                || st_lower.contains("thought")
                || st_lower.contains("plan")
            {
                return AntigravityStreamEvent::Status {
                    conversation_id: cid,
                    text: "正在思考方案…".into(),
                };
            }
            AntigravityStreamEvent::Ignore {
                conversation_id: cid,
            }
        }
        "result" => {
            let res = val.get("result").unwrap_or(&val);
            let cid = extract_agy_conversation_id(Some(res), &val);
            let status = res
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let response = res
                .get("response")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let error = res
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            AntigravityStreamEvent::Result {
                conversation_id: cid,
                status,
                response,
                error,
            }
        }
        _ => AntigravityStreamEvent::Ignore {
            conversation_id: extract_agy_conversation_id(None, &val),
        },
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AntigravityWorkerKey {
    exe: PathBuf,
    workspace: String,
    permission_mode: String,
    model: String,
    extra_dirs: Vec<String>,
}

struct AntigravityWorker {
    key: AntigravityWorkerKey,
    session_id: Option<String>,
    sent_turns: u32,
    last_system_prompt_hash: u64,
    child: Child,
    child_pid: u32,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    stderr_buf: Arc<Mutex<String>>,
}

impl Drop for AntigravityWorker {
    fn drop(&mut self) {
        self.stdin.take();
        kill_process_tree(self.child_pid);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl AntigravityWorker {
    fn is_alive(&mut self) -> bool {
        self.child.try_wait().ok().flatten().is_none()
    }

    fn spawn(
        key: AntigravityWorkerKey,
        resume_session_id: Option<&str>,
    ) -> Result<Self, String> {
        let mut args: Vec<String> = vec![
            "--input-format".into(),
            "stream-json".into(),
            "--output-format".into(),
            "stream-json".into(),
        ];
        args.extend(map_antigravity_permission_args(&key.permission_mode));
        let resumed = resume_session_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Some(ref sid) = resumed {
            args.push("--conversation".into());
            args.push(sid.clone());
        }
        if !key.model.is_empty() && !key.model.eq_ignore_ascii_case("auto") {
            args.push("--model".into());
            args.push(key.model.clone());
        }
        for dir in &key.extra_dirs {
            args.push("--add-dir".into());
            args.push(dir.clone());
        }

        let mut cmd = Command::new(&key.exe);
        cmd.args(&args)
            .env(AGY_DISABLE_AUTO_UPDATE_KEY, "true")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if !key.workspace.is_empty() && Path::new(&key.workspace).is_dir() {
            cmd.current_dir(&key.workspace);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 Antigravity 常驻 CLI 失败：{e}"))?;
        let child_pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Antigravity 常驻 CLI 缺少 stdin 管道".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Antigravity 常驻 CLI 缺少 stdout 管道".to_string())?;
        let stderr_buf = Arc::new(Mutex::new(String::new()));
        if let Some(stderr) = child.stderr.take() {
            let buf_ref = stderr_buf.clone();
            std::thread::Builder::new()
                .name("daozai-agy-stderr".into())
                .spawn(move || {
                    let mut r = BufReader::new(stderr);
                    let mut line = String::new();
                    while r.read_line(&mut line).unwrap_or(0) > 0 {
                        if let Ok(mut guard) = buf_ref.lock() {
                            if guard.len() > 3072 {
                                let keep = guard.len().saturating_sub(1536);
                                let drain_at = guard
                                    .char_indices()
                                    .find(|(idx, _)| *idx >= keep)
                                    .map(|(idx, _)| idx)
                                    .unwrap_or(guard.len());
                                guard.drain(..drain_at);
                            }
                            guard.push_str(&line);
                        }
                        line.clear();
                    }
                })
                .ok();
        }
        Ok(Self {
            key,
            session_id: resumed,
            sent_turns: 0,
            last_system_prompt_hash: 0,
            child,
            child_pid,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
            stderr_buf,
        })
    }
}

fn build_antigravity_worker_key(
    exe: &Path,
    prof: &DshProviderProfile,
    attached: &[PathBuf],
) -> AntigravityWorkerKey {
    let mut dirs: Vec<String> = Vec::new();
    // 始终放行系统临时目录，避免发剪贴板截图时重启常驻进程
    let tmp = std::env::temp_dir().to_string_lossy().to_string();
    if !tmp.is_empty() {
        dirs.push(tmp);
    }
    for f in attached {
        if let Some(parent) = f.parent() {
            let s = parent.to_string_lossy().to_string();
            if !s.is_empty() && !dirs.contains(&s) {
                dirs.push(s);
            }
        }
    }
    dirs.sort();
    AntigravityWorkerKey {
        exe: exe.to_path_buf(),
        workspace: resolve_antigravity_workspace(prof)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        permission_mode: normalize_dsh_permission_mode(&prof.dsh_permission_mode).to_string(),
        model: prof.antigravity_model.trim().to_string(),
        extra_dirs: dirs,
    }
}

fn prewarm_antigravity_worker(
    slot: &Arc<Mutex<Option<AntigravityWorker>>>,
    prof: &DshProviderProfile,
    session_id: Option<&str>,
) {
    let Ok(exe) = resolve_antigravity_cmd(&prof.antigravity_bin) else {
        return;
    };
    let key = build_antigravity_worker_key(&exe, prof, &[]);
    let Ok(mut guard) = slot.try_lock() else {
        return;
    };
    let want_sid = session_id.map(str::trim).filter(|s| !s.is_empty());
    let reusable = guard.as_mut().is_some_and(|w| {
        w.is_alive() && w.key == key && w.session_id.as_deref() == want_sid
    });
    if reusable {
        return;
    }
    *guard = None;
    if let Ok(worker) = AntigravityWorker::spawn(key, want_sid) {
        *guard = Some(worker);
    }
}

fn build_antigravity_prompt_text(
    system_prompt: &str,
    inject_system_prompt: bool,
    is_mode_update: bool,
    history: &[ChatMsg],
    user_text: &str,
    attached: &[PathBuf],
    include_prior_context: bool,
) -> String {
    let mut prompt_text = String::new();
    if inject_system_prompt && !system_prompt.trim().is_empty() {
        let heading = if is_mode_update {
            "【对话模式更新，请按以下要求继续回复】\n"
        } else {
            "【角色与对话要求】\n"
        };
        prompt_text.push_str(heading);
        prompt_text.push_str(system_prompt.trim());
        prompt_text.push_str("\n\n");
    }
    if include_prior_context {
        if let Some(ctx_block) =
            build_prior_context_block(history, CLI_FALLBACK_HISTORY_MESSAGES, CLI_FALLBACK_HISTORY_CHARS)
        {
            prompt_text.push_str(&ctx_block);
            prompt_text.push('\n');
        }
    }
    if !attached.is_empty() {
        prompt_text.push_str("【已上传附件文件，请直接读取并分析以下路径】\n");
        for f in attached {
            prompt_text.push_str(&format!("- {}\n", f.display()));
        }
        prompt_text.push('\n');
    }
    if user_text.trim().is_empty() {
        prompt_text.push_str("请查看并分析上面附加的文件。");
    } else {
        prompt_text.push_str(user_text);
    }
    prompt_text
}

/// 在常驻 Antigravity (`--input-format stream-json --output-format stream-json`) 进程上执行一轮对话：
/// - 命中常驻热进程时跳过冷启动并直接复用 `conversation_id` 上下文；
/// - 实时转发 `text_delta` 增量文本与 `tool` / `thinking` 执行状态。
#[allow(clippy::too_many_arguments)]
fn run_antigravity_persistent_turn(
    slot: &Arc<Mutex<Option<AntigravityWorker>>>,
    exe: &Path,
    prof: &DshProviderProfile,
    stable_system_prompt: &str,
    history: &[ChatMsg],
    user_text: &str,
    attached: &[PathBuf],
    session_id: Option<&str>,
    cancel: &AtomicBool,
    child_pid_slot: &AtomicU32,
    tx: &mpsc::Sender<StreamEvent>,
    ctx: &egui::Context,
) -> (bool, String, bool) {
    let key = build_antigravity_worker_key(exe, prof, attached);
    let want_sid = session_id.map(str::trim).filter(|s| !s.is_empty());

    let Ok(mut guard) = slot.lock() else {
        return (false, "Antigravity 常驻锁异常".into(), false);
    };

    let mut reused_existing = false;
    let can_reuse = guard.as_mut().is_some_and(|w| {
        if !w.is_alive() {
            return false;
        }
        let dirs_covered = key.extra_dirs.iter().all(|d| w.key.extra_dirs.contains(d));
        let same_base = w.key.exe == key.exe
            && w.key.workspace == key.workspace
            && w.key.permission_mode == key.permission_mode
            && w.key.model == key.model
            && dirs_covered;
        if !same_base {
            return false;
        }
        match want_sid {
            Some(sid) => w.session_id.as_deref() == Some(sid),
            None => w.session_id.is_none(),
        }
    });
    if can_reuse {
        reused_existing = true;
    } else {
        *guard = None;
        let _ = tx.send(StreamEvent::Status("正在启动 Antigravity 引擎…".into()));
        ctx.request_repaint();
        match AntigravityWorker::spawn(key, want_sid) {
            Ok(w) => *guard = Some(w),
            Err(e) => return (false, e, false),
        }
    }

    let Some(worker) = guard.as_mut() else {
        return (false, "Antigravity 常驻进程未就绪".into(), reused_existing);
    };
    if let Ok(mut eb) = worker.stderr_buf.lock() {
        eb.clear();
    }
    child_pid_slot.store(worker.child_pid, Ordering::Release);
    if cancel.load(Ordering::Relaxed) {
        *guard = None;
        child_pid_slot.store(0, Ordering::Release);
        return (false, String::new(), reused_existing);
    }

    let prompt_hash = stable_string_hash(stable_system_prompt);
    let is_fresh_session = want_sid.is_none() && worker.sent_turns == 0;
    let mode_changed_mid_session = !is_fresh_session
        && worker.last_system_prompt_hash != 0
        && worker.last_system_prompt_hash != prompt_hash;
    let prompt_text = build_antigravity_prompt_text(
        stable_system_prompt,
        is_fresh_session || mode_changed_mid_session,
        mode_changed_mid_session,
        history,
        user_text,
        attached,
        want_sid.is_none(),
    );
    let payload = serde_json::json!({
        "event": "user",
        "message": {
            "content": prompt_text,
        }
    });
    let write_ok = if let Some(stdin) = worker.stdin.as_mut() {
        writeln!(stdin, "{payload}").and_then(|_| stdin.flush()).is_ok()
    } else {
        false
    };
    if !write_ok {
        *guard = None;
        child_pid_slot.store(0, Ordering::Release);
        return (
            false,
            "向 Antigravity 常驻进程发送消息失败".into(),
            reused_existing,
        );
    }

    let mut emitted = false;
    let mut err_msg = String::new();
    let mut sid_sent = false;
    let mut got_result = false;
    let mut turn_succeeded = false;
    let mut line = String::new();

    loop {
        line.clear();
        if cancel.load(Ordering::Relaxed) {
            *guard = None;
            child_pid_slot.store(0, Ordering::Release);
            return (emitted, String::new(), reused_existing);
        }
        match worker.stdout.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let parsed = parse_antigravity_stream_line(&line);
        let maybe_cid = match &parsed {
            AntigravityStreamEvent::Init { conversation_id }
            | AntigravityStreamEvent::Delta { conversation_id, .. }
            | AntigravityStreamEvent::Status { conversation_id, .. }
            | AntigravityStreamEvent::Result { conversation_id, .. }
            | AntigravityStreamEvent::Ignore { conversation_id } => conversation_id.as_deref(),
        };
        if let Some(cid) = maybe_cid {
            worker.session_id = Some(cid.to_string());
            if !sid_sent {
                sid_sent = true;
                let _ = tx.send(StreamEvent::AntigravitySessionId(cid.to_string()));
            }
        }
        match parsed {
            AntigravityStreamEvent::Init { .. } => {
                if !emitted {
                    let _ = tx.send(StreamEvent::Status("正在分析指令…".into()));
                    ctx.request_repaint();
                }
            }
            AntigravityStreamEvent::Status { text, .. } => {
                if !text.trim().is_empty() {
                    let _ = tx.send(StreamEvent::Status(text));
                    ctx.request_repaint();
                }
            }
            AntigravityStreamEvent::Delta { text, .. } => {
                if !text.is_empty() {
                    emitted = true;
                    let _ = tx.send(StreamEvent::Delta(text));
                    ctx.request_repaint();
                }
            }
            AntigravityStreamEvent::Result {
                status,
                response,
                error,
                ..
            } => {
                got_result = true;
                if status.eq_ignore_ascii_case("SUCCESS") {
                    turn_succeeded = true;
                    if !emitted && !response.is_empty() {
                        emitted = true;
                        let _ = tx.send(StreamEvent::Delta(response));
                        ctx.request_repaint();
                    }
                } else {
                    let raw_err = if !error.trim().is_empty() {
                        error
                    } else {
                        format!("Antigravity 执行失败（状态：{status}）")
                    };
                    err_msg = classify_antigravity_error(&raw_err);
                }
                break;
            }
            AntigravityStreamEvent::Ignore { .. } => {}
        }
    }

    child_pid_slot.store(0, Ordering::Release);
    if got_result && turn_succeeded {
        worker.sent_turns = worker.sent_turns.saturating_add(1);
        worker.last_system_prompt_hash = prompt_hash;
    } else {
        let stderr_tail = worker
            .stderr_buf
            .lock()
            .ok()
            .map(|g| g.trim().to_string())
            .unwrap_or_default();
        *guard = None;
        if err_msg.is_empty() && !emitted && !cancel.load(Ordering::Relaxed) {
            if !stderr_tail.is_empty() {
                err_msg = classify_antigravity_error(&stderr_tail);
            } else {
                err_msg = "Antigravity 常驻连接中断".into();
            }
        }
    }
    (emitted, err_msg, reused_existing)
}

#[allow(clippy::too_many_arguments)]
fn run_antigravity_once(
    exe: &Path,
    prof: &DshProviderProfile,
    system_prompt: &str,
    history: &[ChatMsg],
    user_text: &str,
    attached: &[PathBuf],
    session_id: Option<&str>,
    cancel: &AtomicBool,
    child_pid_slot: &AtomicU32,
    tx: &mpsc::Sender<StreamEvent>,
    ctx: &egui::Context,
) -> (bool, String) {
    let resumed = session_id.map(str::trim).filter(|s| !s.is_empty());
    let prompt_text = build_antigravity_prompt_text(
        system_prompt,
        resumed.is_none(),
        false,
        history,
        user_text,
        attached,
        resumed.is_none(),
    );
    let mut args: Vec<String> = vec![
        "-p".into(),
        prompt_text,
        "--output-format".into(),
        "stream-json".into(),
    ];
    args.extend(map_antigravity_permission_args(&prof.dsh_permission_mode));
    if let Some(sid) = resumed {
        args.push("--conversation".into());
        args.push(sid.to_string());
    }
    let agy_model = prof.antigravity_model.trim();
    if !agy_model.is_empty() && !agy_model.eq_ignore_ascii_case("auto") {
        args.push("--model".into());
        args.push(agy_model.to_string());
    }
    let mut added_dirs: Vec<PathBuf> = Vec::new();
    for f in attached {
        if let Some(parent) = f.parent() {
            let pbuf = parent.to_path_buf();
            if !added_dirs.contains(&pbuf) {
                added_dirs.push(pbuf.clone());
                args.push("--add-dir".into());
                args.push(pbuf.to_string_lossy().to_string());
            }
        }
    }

    let mut cmd = Command::new(exe);
    cmd.args(&args)
        .env(AGY_DISABLE_AUTO_UPDATE_KEY, "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(ws) = resolve_antigravity_workspace(prof) {
        cmd.current_dir(ws);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (false, format!("启动 Antigravity CLI 失败：{e}")),
    };
    let child_pid = child.id();
    child_pid_slot.store(child_pid, Ordering::Release);
    if cancel.load(Ordering::Relaxed) {
        kill_process_tree(child_pid);
        let _ = child.kill();
        let _ = child.wait();
        child_pid_slot.store(0, Ordering::Release);
        return (false, String::new());
    }
    let stderr_handle = child.stderr.take().map(|stderr| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let mut r = BufReader::new(stderr);
            let mut line = String::new();
            while r.read_line(&mut line).unwrap_or(0) > 0 {
                if buf.len() < 4096 {
                    buf.push_str(&line);
                }
                line.clear();
            }
            buf
        })
    });

    let mut emitted = false;
    let mut err_msg = String::new();
    let mut sid_sent = false;
    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line_res in reader.lines() {
            if cancel.load(Ordering::Relaxed) {
                kill_process_tree(child_pid);
                let _ = child.kill();
                break;
            }
            let Ok(line) = line_res else { break };
            let parsed = parse_antigravity_stream_line(&line);
            let maybe_cid = match &parsed {
                AntigravityStreamEvent::Init { conversation_id }
                | AntigravityStreamEvent::Delta { conversation_id, .. }
                | AntigravityStreamEvent::Status { conversation_id, .. }
                | AntigravityStreamEvent::Result { conversation_id, .. }
                | AntigravityStreamEvent::Ignore { conversation_id } => conversation_id.as_deref(),
            };
            if !sid_sent {
                if let Some(cid) = maybe_cid {
                    sid_sent = true;
                    let _ = tx.send(StreamEvent::AntigravitySessionId(cid.to_string()));
                }
            }
            match parsed {
                AntigravityStreamEvent::Status { text, .. } => {
                    if !text.trim().is_empty() {
                        let _ = tx.send(StreamEvent::Status(text));
                        ctx.request_repaint();
                    }
                }
                AntigravityStreamEvent::Delta { text, .. } => {
                    if !text.is_empty() {
                        emitted = true;
                        let _ = tx.send(StreamEvent::Delta(text));
                        ctx.request_repaint();
                    }
                }
                AntigravityStreamEvent::Result {
                    status,
                    response,
                    error,
                    ..
                } => {
                    if status.eq_ignore_ascii_case("SUCCESS") {
                        if !emitted && !response.is_empty() {
                            emitted = true;
                            let _ = tx.send(StreamEvent::Delta(response));
                            ctx.request_repaint();
                        }
                    } else {
                        let raw_err = if !error.trim().is_empty() {
                            error
                        } else {
                            format!("Antigravity 执行失败（状态：{status}）")
                        };
                        err_msg = classify_antigravity_error(&raw_err);
                    }
                }
                _ => {}
            }
        }
    }
    let status = child.wait().ok();
    child_pid_slot.store(0, Ordering::Release);
    let stderr_text = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if err_msg.is_empty()
        && !emitted
        && !cancel.load(Ordering::Relaxed)
        && status.is_some_and(|s| !s.success())
    {
        let trimmed = stderr_text.trim();
        if !trimmed.is_empty() {
            err_msg = classify_antigravity_error(trimmed);
        }
    }
    (emitted, err_msg)
}

#[allow(clippy::too_many_arguments)]
fn stream_antigravity(
    worker_slot: &Arc<Mutex<Option<AntigravityWorker>>>,
    prof: &DshProviderProfile,
    system_prompt: &str,
    history: &[ChatMsg],
    user_text: &str,
    attached: &[PathBuf],
    session_id: Option<&str>,
    cancel: &AtomicBool,
    child_pid_slot: &AtomicU32,
    tx: &mpsc::Sender<StreamEvent>,
    ctx: &egui::Context,
) {
    let exe = match resolve_antigravity_cmd(&prof.antigravity_bin) {
        Ok(p) => p,
        Err(e) => {
            let _ = tx.send(StreamEvent::Error(e));
            return;
        }
    };
    let (mut emitted, mut err_msg, reused_warm) = run_antigravity_persistent_turn(
        worker_slot,
        &exe,
        prof,
        system_prompt,
        history,
        user_text,
        attached,
        session_id,
        cancel,
        child_pid_slot,
        tx,
        ctx,
    );
    // 若复用的热进程因超时/管道断开而未产出文本，自动以新常驻进程重试一次
    if reused_warm && !emitted && !err_msg.is_empty() && !cancel.load(Ordering::Relaxed) {
        let (retry_emitted, retry_err, _) = run_antigravity_persistent_turn(
            worker_slot,
            &exe,
            prof,
            system_prompt,
            history,
            user_text,
            attached,
            session_id,
            cancel,
            child_pid_slot,
            tx,
            ctx,
        );
        emitted = retry_emitted;
        err_msg = retry_err;
    }
    // 若复用的 Antigravity conversation 失效或不存在，自动新建会话并注入历史上下文无缝重试一次
    if session_id.is_some_and(|s| !s.trim().is_empty())
        && !emitted
        && !err_msg.is_empty()
        && !cancel.load(Ordering::Relaxed)
        && !err_msg.contains("尚未登录")
        && !err_msg.contains("模型不可用")
    {
        let _ = tx.send(StreamEvent::AntigravitySessionId(String::new()));
        let (retry_emitted, retry_err, _) = run_antigravity_persistent_turn(
            worker_slot,
            &exe,
            prof,
            system_prompt,
            history,
            user_text,
            attached,
            None,
            cancel,
            child_pid_slot,
            tx,
            ctx,
        );
        emitted = retry_emitted;
        err_msg = retry_err;
    }
    // 兜底：若旧版 CLI 不支持 `--input-format stream-json`，自动回退一次性 `-p` 模式
    if !emitted && !err_msg.is_empty() && !cancel.load(Ordering::Relaxed) {
        let lower = err_msg.to_ascii_lowercase();
        if lower.contains("input-format")
            || lower.contains("unknown flag")
            || lower.contains("flag provided but not defined")
        {
            let (fb_emitted, fb_err) = run_antigravity_once(
                &exe,
                prof,
                system_prompt,
                history,
                user_text,
                attached,
                session_id,
                cancel,
                child_pid_slot,
                tx,
                ctx,
            );
            emitted = fb_emitted;
            err_msg = fb_err;
        }
    }
    let _ = emitted;
    if !err_msg.is_empty() {
        let _ = tx.send(StreamEvent::Error(err_msg));
    } else {
        let _ = tx.send(StreamEvent::Done);
    }
}

// ---- DeepSeek Harness (dsh) CLI 探测与流式执行 ----

#[derive(Debug, PartialEq, Eq)]
enum DshLineEvent {
    SessionId(String),
    Status(String),
    Text(String),
    Final(String),
    Error(String),
    Ignore,
}

fn parse_dsh_json_line(line: &str) -> DshLineEvent {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') {
        return DshLineEvent::Ignore;
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return DshLineEvent::Ignore;
    };
    match val.get("type").and_then(|v| v.as_str()).unwrap_or("") {
        "session" => {
            if let Some(sid) = val.get("sessionId").and_then(|v| v.as_str()) {
                let s = sid.trim();
                if !s.is_empty() {
                    return DshLineEvent::SessionId(s.to_string());
                }
            }
            DshLineEvent::Ignore
        }
        "thinking" => DshLineEvent::Status("正在思考方案…".into()),
        "tool_call" => {
            let name = val.get("tool").and_then(|v| v.as_str()).unwrap_or("");
            DshLineEvent::Status(describe_tool_status(name, val.get("input")))
        }
        "tool_result" => DshLineEvent::Status("执行完成，正在整理回复…".into()),
        "text" => {
            if let Some(txt) = val.get("text").and_then(|v| v.as_str()) {
                if !txt.is_empty() {
                    return DshLineEvent::Text(txt.to_string());
                }
            }
            DshLineEvent::Ignore
        }
        "final" => {
            if let Some(txt) = val.get("text").and_then(|v| v.as_str()) {
                if !txt.is_empty() {
                    return DshLineEvent::Final(txt.to_string());
                }
            }
            DshLineEvent::Ignore
        }
        "status" => {
            let phase = val.get("phase").and_then(|v| v.as_str()).unwrap_or("");
            if phase == "turn_end"
                && val.pointer("/reason/kind").and_then(|v| v.as_str()) == Some("error")
            {
                let msg = val
                    .pointer("/reason/error/message")
                    .and_then(|v| v.as_str())
                    .or_else(|| val.pointer("/reason/message").and_then(|v| v.as_str()))
                    .unwrap_or("DeepSeek Harness 执行失败");
                return DshLineEvent::Error(msg.to_string());
            }
            if phase == "step_start" {
                let step = val.get("step").and_then(|v| v.as_u64()).unwrap_or(1);
                if step <= 1 {
                    return DshLineEvent::Status("正在分析指令…".into());
                }
                return DshLineEvent::Status(format!("正在执行第 {step} 步…"));
            }
            DshLineEvent::Ignore
        }
        "error" => {
            let msg = val
                .get("message")
                .and_then(|v| v.as_str())
                .or_else(|| val.pointer("/error/message").and_then(|v| v.as_str()))
                .unwrap_or("DeepSeek Harness 执行失败");
            DshLineEvent::Error(msg.to_string())
        }
        _ => DshLineEvent::Ignore,
    }
}

fn kill_process_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(0x0800_0000)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn is_dsh_session_lock_or_invalid_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("already owned by an active write handle")
        || lower.contains("active write handle")
        || lower.contains("unknown session")
        || lower.contains("session not found")
}

/// 若指向 DeepSeek Harness 安装目录下的 `dsh.cmd`，则直接解析为 `DeepSeek Harness.exe --expose-internals <cli.js>`
/// 以免去 `cmd.exe` 中转和空格路径转义问题。
fn unwrap_dsh_electron_cmd(dsh_cmd: &Path) -> Option<(PathBuf, Vec<String>)> {
    let fname = dsh_cmd.file_name()?.to_string_lossy().to_ascii_lowercase();
    if fname != "dsh.cmd" {
        return None;
    }
    let bin_dir = dsh_cmd.parent()?; // ...\resources\runtime\cli\bin
    let cli_dir = bin_dir.parent()?; // ...\resources\runtime\cli
    let runtime_dir = cli_dir.parent()?; // ...\resources\runtime
    let resources_dir = runtime_dir.parent()?; // ...\resources
    let app_dir = resources_dir.parent()?; // ...\DeepSeek Harness
    let electron_exe = app_dir.join("DeepSeek Harness.exe");
    let cli_js = resources_dir
        .join("app.asar")
        .join("dsh")
        .join("node_modules")
        .join("@deepseek-ai")
        .join("dsh-desktop-host")
        .join("lib")
        .join("cli.js");
    if electron_exe.is_file() {
        return Some((
            electron_exe,
            vec!["--expose-internals".into(), cli_js.to_string_lossy().to_string()],
        ));
    }
    None
}

fn resolve_dsh_cmd(custom: &str) -> Result<(PathBuf, Vec<String>, bool), String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    let trimmed = custom.trim().trim_matches('"');
    if !trimmed.is_empty() {
        candidates.push(PathBuf::from(trimmed));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local)
                .join("Programs")
                .join("DeepSeek Harness")
                .join("resources")
                .join("runtime")
                .join("cli")
                .join("bin")
                .join("dsh.cmd"),
        );
    }
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        candidates.push(
            PathBuf::from(pf)
                .join("DeepSeek Harness")
                .join("resources")
                .join("runtime")
                .join("cli")
                .join("bin")
                .join("dsh.cmd"),
        );
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in ["dsh.cmd", "dsh.exe", "dsh"] {
                candidates.push(dir.join(name));
            }
        }
    }
    for cand in candidates {
        if cand.is_file() {
            if let Some((exe, base_args)) = unwrap_dsh_electron_cmd(&cand) {
                return Ok((exe, base_args, true));
            }
            return Ok((cand, Vec::new(), false));
        }
    }
    Err("未找到本机 DeepSeek Harness CLI（dsh.cmd），请确认已安装 DeepSeek Harness 或在配置中填写 dsh_bin 路径".into())
}

fn apply_profile_api_key_fields(
    m: &mut serde_json::Map<String, serde_json::Value>,
    api_key: &str,
    api_key_ref: &str,
) {
    let key = api_key.trim();
    if !key.is_empty() {
        m.insert("api_key".into(), key.to_string().into());
    } else {
        m.remove("api_key");
    }
    let key_ref = api_key_ref.trim();
    if key_ref.is_empty() {
        m.remove("api_key_ref");
    } else {
        m.insert("api_key_ref".into(), key_ref.to_string().into());
    }
}

fn dsh_credentials_file_present() -> bool {
    for env_key in ["USERPROFILE", "HOME"] {
        if let Some(home) = std::env::var_os(env_key) {
            let cred = PathBuf::from(home).join(".dsh").join(".credentials.yaml");
            if cred.is_file() {
                return true;
            }
        }
    }
    false
}

fn dsh_local_credentials_present() -> bool {
    if std::env::var("DEEPSEEK_API_KEY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
    {
        return true;
    }
    dsh_credentials_file_present()
}

fn is_dsh_auth_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("authentication fails")
        || lower.contains("missing_credential")
        || lower.contains("invalid_api_key")
        || lower.contains("unauthorized")
        || (lower.contains("api key") && lower.contains("invalid"))
        || lower.contains("http 401")
        || lower.contains("http 403")
}

fn normalize_models_endpoint(api_url: &str) -> String {
    let base = api_url.trim().trim_end_matches('/');
    let base = base.strip_suffix("/chat/completions").unwrap_or(base);
    if base.is_empty() {
        "https://api.deepseek.com/v1/models".to_string()
    } else if base.ends_with("/models") {
        base.to_string()
    } else if base.ends_with("/v1") || base.ends_with("/v4") {
        format!("{base}/models")
    } else {
        format!("{base}/v1/models")
    }
}

fn verify_dsh_api_key(api_url: &str, api_key: &str, timeout_secs: u64) -> Result<(), String> {
    let endpoint = normalize_models_endpoint(api_url);
    let req = ureq::get(&endpoint)
        .timeout(Duration::from_secs(timeout_secs.clamp(5, 15)))
        .set("Authorization", &format!("Bearer {}", api_key.trim()));
    match req.call() {
        Ok(_) => Ok(()),
        Err(ureq::Error::Status(code, resp)) if code == 401 || code == 403 => {
            let detail = resp.into_string().unwrap_or_default();
            let short: String = detail.chars().take(120).collect();
            let prefix_hint = if !api_key.trim().starts_with("sk-") {
                "（缺少 sk- 前缀？）"
            } else {
                ""
            };
            Err(format!(
                "所填 API Key 鉴权失败（HTTP {code}）{prefix_hint}：请填有效 Key 或清空以使用 Harness 本机凭据。{short}"
            ))
        }
        Err(ureq::Error::Status(code, resp)) => {
            let detail = resp.into_string().unwrap_or_default();
            let short: String = detail.chars().take(120).collect();
            Err(format!("API Key 校验异常（HTTP {code}）：{short}"))
        }
        Err(e) => Err(format!("校验 API Key 时网络连接失败：{e}")),
    }
}

fn test_dsh_blocking(prof: &DshProviderProfile) -> Result<String, String> {
    let (exe, mut args, electron_node) = resolve_dsh_cmd(&prof.dsh_bin)?;
    args.push("--version".into());
    let mut cmd = Command::new(&exe);
    cmd.args(&args).stdout(Stdio::piped()).stderr(Stdio::piped());
    if electron_node {
        cmd.env("ELECTRON_RUN_AS_NODE", "1");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("无法启动 DeepSeek Harness CLI：{e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("DeepSeek Harness CLI 返回异常：{stderr}"));
    }
    let ver = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let key = prof.api_key.trim();
    if key.is_empty() {
        if dsh_local_credentials_present() {
            Ok(format!("已连接本机 DeepSeek Harness（{ver}），将使用 Harness 本机凭据"))
        } else {
            Err(format!(
                "已检测到本机 DeepSeek Harness（{ver}），但未找到本机凭据；请填写有效 API Key 或先运行 dsh 登录"
            ))
        }
    } else {
        match verify_dsh_api_key(&prof.base_url, key, prof.timeout.min(15) as u64) {
            Ok(()) => Ok(format!("已连接本机 DeepSeek Harness（{ver}），API Key 验证通过")),
            Err(e) => Err(format!("本机 DeepSeek Harness（{ver}）可用，但{e}")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DshSdkWorkerKey {
    exe: PathBuf,
    base_args: Vec<String>,
    electron_node: bool,
    cwd: String,
    permission_mode: String,
    provider: String,
    model: String,
    reasoning_effort: String,
    api_key_hash: u64,
}

struct DshSdkWorker {
    key: DshSdkWorkerKey,
    child: Child,
    child_pid: u32,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    loaded_sessions: HashSet<String>,
    req_seq: u64,
}

impl Drop for DshSdkWorker {
    fn drop(&mut self) {
        self.stdin.take();
        kill_process_tree(self.child_pid);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl DshSdkWorker {
    fn is_alive(&mut self) -> bool {
        self.child.try_wait().ok().flatten().is_none()
    }

    fn next_req_id(&mut self, prefix: &str) -> String {
        self.req_seq += 1;
        format!("{prefix}-{}", self.req_seq)
    }

    fn send_rpc(&mut self, id: &str, method: &str, params: serde_json::Value) -> Result<(), String> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err("DSH SDK stdin 已关闭".into());
        };
        let frame = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        writeln!(stdin, "{frame}")
            .and_then(|_| stdin.flush())
            .map_err(|e| format!("写入 DSH SDK RPC 失败：{e}"))
    }

    fn read_until_response<F>(
        &mut self,
        req_id: &str,
        cancel: Option<&AtomicBool>,
        mut on_notif: F,
    ) -> Result<serde_json::Value, String>
    where
        F: FnMut(&serde_json::Value),
    {
        let mut line = String::new();
        loop {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err("__CANCELLED__".into());
            }
            line.clear();
            match self.stdout.read_line(&mut line) {
                Ok(0) => return Err("DSH SDK 进程已退出".into()),
                Err(e) => return Err(format!("读取 DSH SDK 输出失败：{e}")),
                Ok(_) => {}
            }
            let t = line.trim();
            if !t.starts_with('{') {
                continue;
            }
            let Ok(val) = serde_json::from_str::<serde_json::Value>(t) else {
                continue;
            };
            if val.get("id").and_then(|v| v.as_str()) == Some(req_id) {
                if let Some(err) = val.get("error") {
                    let msg = err
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("DSH SDK RPC 错误");
                    return Err(msg.to_string());
                }
                return Ok(val.get("result").cloned().unwrap_or(serde_json::Value::Null));
            }
            on_notif(&val);
        }
    }

    fn spawn_and_init(key: DshSdkWorkerKey, api_key: &str) -> Result<Self, String> {
        let mut args = key.base_args.clone();
        args.extend(["--profile".into(), "sdk".into()]);
        let mut cmd = Command::new(&key.exe);
        cmd.args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if !key.cwd.is_empty() && Path::new(&key.cwd).is_dir() {
            cmd.current_dir(&key.cwd);
        }
        cmd.env("DSH_PERMISSION_MODE", &key.permission_mode);
        if key.electron_node {
            cmd.env("ELECTRON_RUN_AS_NODE", "1");
        }
        if key.provider == "deepseek-official" && !api_key.trim().is_empty() {
            cmd.env("DEEPSEEK_API_KEY", api_key.trim());
        } else if key.provider == "deepseek-account" {
            cmd.env_remove("DEEPSEEK_API_KEY");
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 DSH SDK 常驻进程失败：{e}"))?;
        let child_pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "DSH SDK 缺少 stdin".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "DSH SDK 缺少 stdout".to_string())?;
        if let Some(stderr) = child.stderr.take() {
            std::thread::Builder::new()
                .name("daozai-dsh-sdk-stderr".into())
                .spawn(move || {
                    let mut r = BufReader::new(stderr);
                    let mut sink = String::new();
                    while r.read_line(&mut sink).unwrap_or(0) > 0 {
                        sink.clear();
                    }
                })
                .ok();
        }
        let mut worker = Self {
            key: key.clone(),
            child,
            child_pid,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
            loaded_sessions: HashSet::new(),
            req_seq: 0,
        };
        let init_id = worker.next_req_id("init");
        let cwd_str = if key.cwd.is_empty() {
            std::env::current_dir()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| ".".into())
        } else {
            key.cwd.clone()
        };
        let mut init_params = serde_json::json!({
            "cwd": cwd_str,
            "provider": key.provider,
            "model": key.model,
        });
        if !key.reasoning_effort.is_empty() {
            init_params["reasoningEffort"] = serde_json::Value::String(key.reasoning_effort.clone());
        }
        worker.send_rpc(&init_id, "initialize", init_params)?;
        worker.read_until_response(&init_id, None, |_| {})?;
        Ok(worker)
    }
}

fn normalize_dsh_sdk_model(model: &str) -> String {
    let m = model.trim();
    if m.is_empty()
        || m.eq_ignore_ascii_case("auto")
        || m.eq_ignore_ascii_case("deepseek-v4-flash")
        || m.eq_ignore_ascii_case("deepseek-v4.1-flash")
    {
        "deepseek-flash".into()
    } else {
        m.to_string()
    }
}

fn build_dsh_sdk_worker_key(
    exe: &Path,
    base_args: &[String],
    electron_node: bool,
    prof: &DshProviderProfile,
    provider: &str,
    voice_active: bool,
) -> DshSdkWorkerKey {
    let cwd = resolve_dsh_workspace(&prof.dsh_workspace)
        .or_else(|| std::env::current_dir().ok())
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let api_key_hash = if provider == "deepseek-official" {
        stable_string_hash(prof.api_key.trim())
    } else {
        0
    };
    DshSdkWorkerKey {
        exe: exe.to_path_buf(),
        base_args: base_args.to_vec(),
        electron_node,
        cwd,
        permission_mode: normalize_dsh_permission_mode(&prof.dsh_permission_mode).to_string(),
        provider: provider.to_string(),
        model: normalize_dsh_sdk_model(&prof.model),
        reasoning_effort: if voice_active { "low".into() } else { "medium".into() },
        api_key_hash,
    }
}

fn dsh_desktop_prefers_account() -> bool {
    for env_key in ["USERPROFILE", "HOME"] {
        if let Some(home) = std::env::var_os(env_key) {
            let patch = PathBuf::from(home)
                .join(".dsh")
                .join("profiles")
                .join("desktop")
                .join("cordis.patch.yml");
            if let Ok(raw) = std::fs::read_to_string(patch) {
                if raw.contains("provider: deepseek-account") {
                    return true;
                }
            }
        }
    }
    false
}

fn dsh_primary_sdk_provider(prof: &DshProviderProfile) -> &'static str {
    if prof.api_key.trim().is_empty() || dsh_desktop_prefers_account() {
        "deepseek-account"
    } else {
        "deepseek-official"
    }
}

fn prewarm_dsh_sdk_worker(
    slot: &Arc<Mutex<Option<DshSdkWorker>>>,
    prof: &DshProviderProfile,
    voice_active: bool,
) {
    let Ok((exe, base_args, electron_node)) = resolve_dsh_cmd(&prof.dsh_bin) else {
        return;
    };
    let provider = dsh_primary_sdk_provider(prof);
    let key = build_dsh_sdk_worker_key(&exe, &base_args, electron_node, prof, provider, voice_active);
    let Ok(mut guard) = slot.try_lock() else {
        return;
    };
    if guard.as_mut().is_some_and(|w| w.is_alive() && w.key == key) {
        return;
    }
    *guard = None;
    if let Ok(worker) = DshSdkWorker::spawn_and_init(key, prof.api_key.trim()) {
        *guard = Some(worker);
    }
}

fn is_dsh_quota_or_auth_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    is_dsh_auth_error(msg)
        || lower.contains("insufficient balance")
        || lower.contains("quota")
        || lower.contains("402")
}

/// 在常驻 `dsh --profile sdk` JSON-RPC 进程上执行一轮对话（热进程 0ms 冷启动，实时推送工具进度与回复）。
#[allow(clippy::too_many_arguments)]
fn run_dsh_sdk_turn(
    slot: &Arc<Mutex<Option<DshSdkWorker>>>,
    exe: &Path,
    base_args: &[String],
    electron_node: bool,
    prof: &DshProviderProfile,
    provider: &str,
    voice_active: bool,
    system_prompt: &str,
    history: &[ChatMsg],
    user_text: &str,
    attached: &[PathBuf],
    session_id: Option<&str>,
    cancel: &AtomicBool,
    child_pid_slot: &AtomicU32,
    tx: &mpsc::Sender<StreamEvent>,
    ctx: &egui::Context,
) -> Result<(bool, String), String> {
    let key = build_dsh_sdk_worker_key(exe, base_args, electron_node, prof, provider, voice_active);
    let Ok(mut guard) = slot.lock() else {
        return Err("DSH SDK 常驻锁异常".into());
    };
    let reusable = guard.as_mut().is_some_and(|w| w.is_alive() && w.key == key);
    if !reusable {
        *guard = None;
        let _ = tx.send(StreamEvent::Status("正在启动 DeepSeek Harness 引擎…".into()));
        ctx.request_repaint();
        let worker = DshSdkWorker::spawn_and_init(key, prof.api_key.trim())?;
        *guard = Some(worker);
    }
    let Some(worker) = guard.as_mut() else {
        return Err("DSH SDK 常驻进程未就绪".into());
    };
    child_pid_slot.store(worker.child_pid, Ordering::Release);
    if cancel.load(Ordering::Relaxed) {
        *guard = None;
        child_pid_slot.store(0, Ordering::Release);
        return Ok((false, String::new()));
    }

    let mut resumed_ok = false;
    let sid = if let Some(existing) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
        if worker.loaded_sessions.contains(existing) {
            resumed_ok = true;
            existing.to_string()
        } else {
            let rid = worker.next_req_id("resume");
            if worker
                .send_rpc(&rid, "session/resume", serde_json::json!({ "sessionId": existing }))
                .is_ok()
                && worker.read_until_response(&rid, Some(cancel), |_| {}).is_ok()
            {
                worker.loaded_sessions.insert(existing.to_string());
                resumed_ok = true;
                existing.to_string()
            } else {
                format!("session-daozai-{}", chrono::Utc::now().timestamp_millis())
            }
        }
    } else {
        format!("session-daozai-{}", chrono::Utc::now().timestamp_millis())
    };
    let _ = tx.send(StreamEvent::SessionId(sid.clone()));

    let mut prompt_text = String::new();
    if !resumed_ok {
        if !system_prompt.trim().is_empty() {
            prompt_text.push_str("【角色与对话要求】\n");
            prompt_text.push_str(system_prompt.trim());
            prompt_text.push_str("\n\n");
        }
        if let Some(ctx_block) =
            build_prior_context_block(history, CLI_FALLBACK_HISTORY_MESSAGES, CLI_FALLBACK_HISTORY_CHARS)
        {
            prompt_text.push_str(&ctx_block);
            prompt_text.push('\n');
        }
    }
    if !attached.is_empty() {
        prompt_text.push_str("【已上传附件文件，请直接读取并分析以下路径】\n");
        for f in attached {
            prompt_text.push_str(&format!("- {}\n", f.display()));
        }
        prompt_text.push('\n');
    }
    if user_text.trim().is_empty() {
        prompt_text.push_str("请查看并分析上面附加的文件。");
    } else {
        prompt_text.push_str(user_text);
    }

    let pid = worker.next_req_id("prompt");
    if let Err(e) = worker.send_rpc(
        &pid,
        "session/prompt",
        serde_json::json!({
            "sessionId": sid,
            "contentBlocks": [{ "type": "text", "text": prompt_text }],
        }),
    ) {
        *guard = None;
        child_pid_slot.store(0, Ordering::Release);
        return Err(e);
    }
    if let Err(e) = worker.read_until_response(&pid, Some(cancel), |_| {}) {
        *guard = None;
        child_pid_slot.store(0, Ordering::Release);
        if e == "__CANCELLED__" {
            return Ok((false, String::new()));
        }
        return Err(e);
    }
    worker.loaded_sessions.insert(sid.clone());

    let wid = worker.next_req_id("wait");
    if let Err(e) = worker.send_rpc(&wid, "session/wait", serde_json::json!({ "sessionId": sid })) {
        *guard = None;
        child_pid_slot.store(0, Ordering::Release);
        return Err(e);
    }

    let mut emitted = false;
    let mut err_msg = String::new();
    let wait_res = worker.read_until_response(&wid, Some(cancel), |notif| {
        if notif.get("method").and_then(|v| v.as_str()) != Some("session.event") {
            return;
        }
        let Some(ev) = notif.pointer("/params/event") else {
            return;
        };
        match ev.get("type").and_then(|v| v.as_str()).unwrap_or("") {
            "step/start" => {
                if !emitted {
                    let step = ev.pointer("/data/step").and_then(|v| v.as_u64()).unwrap_or(1);
                    let msg = if step <= 1 {
                        "正在分析指令…".to_string()
                    } else {
                        format!("正在执行第 {step} 步…")
                    };
                    let _ = tx.send(StreamEvent::Status(msg));
                    ctx.request_repaint();
                }
            }
            "tool/call" => {
                if !emitted {
                    let name = ev.pointer("/data/name").and_then(|v| v.as_str()).unwrap_or("");
                    let raw_args = ev.pointer("/data/arguments").and_then(|v| v.as_str()).unwrap_or("");
                    let parsed = serde_json::from_str::<serde_json::Value>(raw_args).ok();
                    let _ = tx.send(StreamEvent::Status(describe_tool_status(name, parsed.as_ref())));
                    ctx.request_repaint();
                }
            }
            "tool/result" => {
                if !emitted {
                    let _ = tx.send(StreamEvent::Status("执行完成，正在整理回复…".into()));
                    ctx.request_repaint();
                }
            }
            "assistant/message" => {
                if let Some(arr) = ev.pointer("/data/message/content").and_then(|v| v.as_array()) {
                    for block in arr {
                        if block.get("type").and_then(|v| v.as_str()) == Some("text") {
                            if let Some(t) = block.get("text").and_then(|v| v.as_str()) {
                                if !t.is_empty() {
                                    emitted = true;
                                    let _ = tx.send(StreamEvent::Delta(t.to_string()));
                                    ctx.request_repaint();
                                }
                            }
                        }
                    }
                }
            }
            "turn/end" => {
                if ev.pointer("/data/reason/kind").and_then(|v| v.as_str()) == Some("error") {
                    let msg = ev
                        .pointer("/data/reason/error/message")
                        .and_then(|v| v.as_str())
                        .or_else(|| ev.pointer("/data/reason/message").and_then(|v| v.as_str()))
                        .unwrap_or("DeepSeek Harness 执行失败");
                    err_msg = msg.to_string();
                }
            }
            _ => {}
        }
    });
    child_pid_slot.store(0, Ordering::Release);
    if let Err(e) = wait_res {
        *guard = None;
        if e == "__CANCELLED__" {
            return Ok((emitted, String::new()));
        }
        if err_msg.is_empty() {
            err_msg = e;
        }
    }
    Ok((emitted, err_msg))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DshAuthMode {
    UseProfileKey,
    InheritEnv,
    ForceLocalCredentials,
}

#[allow(clippy::too_many_arguments)]
fn run_dsh_once(
    exe: &Path,
    base_args: &[String],
    electron_node: bool,
    prof: &DshProviderProfile,
    auth_mode: DshAuthMode,
    system_prompt: &str,
    history: &[ChatMsg],
    user_text: &str,
    attached: &[PathBuf],
    session_id: Option<&str>,
    cancel: &AtomicBool,
    child_pid_slot: &AtomicU32,
    tx: &mpsc::Sender<StreamEvent>,
    ctx: &egui::Context,
) -> (bool, String) {
    let mut args = base_args.to_vec();
    args.extend(["--profile".into(), "headless".into(), "--json".into()]);
    let resumed = session_id.map(str::trim).filter(|s| !s.is_empty());
    if let Some(sid) = resumed {
        args.push("--session-id".into());
        args.push(sid.to_string());
    }
    args.push("-".into());

    let mut prompt_text = String::new();
    // 仅在新建会话时带入角色/系统提示词以及历史上下文兜底，避免续聊时重复拼接
    if resumed.is_none() {
        if !system_prompt.trim().is_empty() {
            prompt_text.push_str("【角色与对话要求】\n");
            prompt_text.push_str(system_prompt.trim());
            prompt_text.push_str("\n\n");
        }
        if let Some(ctx_block) =
            build_prior_context_block(history, CLI_FALLBACK_HISTORY_MESSAGES, CLI_FALLBACK_HISTORY_CHARS)
        {
            prompt_text.push_str(&ctx_block);
            prompt_text.push('\n');
        }
    }
    if !attached.is_empty() {
        prompt_text.push_str("【已上传附件文件，请直接读取并分析以下路径】\n");
        for f in attached {
            prompt_text.push_str(&format!("- {}\n", f.display()));
        }
        prompt_text.push('\n');
    }
    if user_text.trim().is_empty() {
        prompt_text.push_str("请查看并分析上面附加的文件。");
    } else {
        prompt_text.push_str(user_text);
    }

    let mut cmd = Command::new(exe);
    cmd.args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(ws_dir) = resolve_dsh_workspace(&prof.dsh_workspace) {
        cmd.current_dir(ws_dir);
    }
    cmd.env(
        "DSH_PERMISSION_MODE",
        normalize_dsh_permission_mode(&prof.dsh_permission_mode),
    );
    if electron_node {
        cmd.env("ELECTRON_RUN_AS_NODE", "1");
    }
    match auth_mode {
        DshAuthMode::UseProfileKey if !prof.api_key.trim().is_empty() => {
            cmd.env("DEEPSEEK_API_KEY", prof.api_key.trim());
        }
        DshAuthMode::ForceLocalCredentials => {
            // 鉴权失败回退本机凭据文件时清除环境变量覆盖，让 DSH 使用 ~/.dsh/.credentials.yaml
            cmd.env_remove("DEEPSEEK_API_KEY");
        }
        _ => {}
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return (false, format!("启动 DeepSeek Harness CLI 失败：{e}"));
        }
    };
    let child_pid = child.id();
    child_pid_slot.store(child_pid, Ordering::Release);
    if cancel.load(Ordering::Relaxed) {
        kill_process_tree(child_pid);
        let _ = child.kill();
        let _ = child.wait();
        child_pid_slot.store(0, Ordering::Release);
        return (false, String::new());
    }
    let stderr_handle = child.stderr.take().map(|stderr| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let mut r = BufReader::new(stderr);
            let mut line = String::new();
            while r.read_line(&mut line).unwrap_or(0) > 0 {
                if buf.len() < 4096 {
                    buf.push_str(&line);
                }
                line.clear();
            }
            buf
        })
    });
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt_text.as_bytes());
        let _ = stdin.write_all(b"\n");
    }

    let mut emitted = false;
    let mut err_msg = String::new();
    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line_res in reader.lines() {
            if cancel.load(Ordering::Relaxed) {
                kill_process_tree(child_pid);
                let _ = child.kill();
                break;
            }
            let Ok(line) = line_res else { break };
            match parse_dsh_json_line(&line) {
                DshLineEvent::SessionId(sid) => {
                    let _ = tx.send(StreamEvent::SessionId(sid));
                }
                DshLineEvent::Status(st) => {
                    if !emitted {
                        let _ = tx.send(StreamEvent::Status(st));
                        ctx.request_repaint();
                    }
                }
                DshLineEvent::Text(txt) => {
                    emitted = true;
                    let _ = tx.send(StreamEvent::Delta(txt));
                    ctx.request_repaint();
                }
                DshLineEvent::Final(txt) => {
                    if !emitted {
                        emitted = true;
                        let _ = tx.send(StreamEvent::Delta(txt));
                        ctx.request_repaint();
                    }
                }
                DshLineEvent::Error(msg) => {
                    err_msg = msg;
                }
                DshLineEvent::Ignore => {}
            }
        }
    }
    let status = child.wait().ok();
    child_pid_slot.store(0, Ordering::Release);
    let stderr_text = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if err_msg.is_empty()
        && !emitted
        && !cancel.load(Ordering::Relaxed)
        && status.is_some_and(|s| !s.success())
    {
        let trimmed = stderr_text.trim();
        if !trimmed.is_empty() {
            err_msg = format!(
                "DeepSeek Harness 执行失败：{}",
                trimmed.chars().take(240).collect::<String>()
            );
        }
    }
    (emitted, err_msg)
}

#[allow(clippy::too_many_arguments)]
fn stream_dsh(
    worker_slot: &Arc<Mutex<Option<DshSdkWorker>>>,
    prof: &DshProviderProfile,
    system_prompt: &str,
    history: &[ChatMsg],
    user_text: &str,
    attached: &[PathBuf],
    session_id: Option<&str>,
    voice_active: bool,
    cancel: &AtomicBool,
    child_pid_slot: &AtomicU32,
    tx: &mpsc::Sender<StreamEvent>,
    ctx: &egui::Context,
) {
    let (exe, base_args, electron_node) = match resolve_dsh_cmd(&prof.dsh_bin) {
        Ok(v) => v,
        Err(e) => {
            let _ = tx.send(StreamEvent::Error(e));
            return;
        }
    };

    // 1) 优先走常驻 `dsh --profile sdk` JSON-RPC 引擎（0ms 冷启动 + 实时工具进度 + 语音模式低思考延迟）
    let primary_provider = dsh_primary_sdk_provider(prof);
    if let Ok((mut sdk_emitted, mut sdk_err)) = run_dsh_sdk_turn(
        worker_slot,
        &exe,
        &base_args,
        electron_node,
        prof,
        primary_provider,
        voice_active,
        system_prompt,
        history,
        user_text,
        attached,
        session_id,
        cancel,
        child_pid_slot,
        tx,
        ctx,
    ) {
        if !sdk_emitted
            && !sdk_err.is_empty()
            && !cancel.load(Ordering::Relaxed)
            && is_dsh_quota_or_auth_error(&sdk_err)
        {
            let alt_provider = if primary_provider == "deepseek-official" {
                "deepseek-account"
            } else {
                "deepseek-official"
            };
            if let Ok((alt_emitted, alt_err)) = run_dsh_sdk_turn(
                worker_slot,
                &exe,
                &base_args,
                electron_node,
                prof,
                alt_provider,
                voice_active,
                system_prompt,
                history,
                user_text,
                attached,
                session_id,
                cancel,
                child_pid_slot,
                tx,
                ctx,
            ) {
                sdk_emitted = alt_emitted;
                sdk_err = alt_err;
            }
        }
        if sdk_emitted || cancel.load(Ordering::Relaxed) {
            let _ = tx.send(StreamEvent::Done);
            return;
        }
        if !sdk_err.is_empty() && is_dsh_quota_or_auth_error(&sdk_err) {
            let _ = tx.send(StreamEvent::Error(sdk_err));
            return;
        }
        // 其他 SDK 异常则无缝回退一次性 headless 模式
    }

    let mut auth_mode = if !prof.api_key.trim().is_empty() {
        DshAuthMode::UseProfileKey
    } else {
        DshAuthMode::InheritEnv
    };
    let (mut emitted, mut err_msg) = run_dsh_once(
        &exe,
        &base_args,
        electron_node,
        prof,
        auth_mode,
        system_prompt,
        history,
        user_text,
        attached,
        session_id,
        cancel,
        child_pid_slot,
        tx,
        ctx,
    );
    // 若手动填写的 API Key 鉴权失败，且本机存在 DeepSeek Harness 凭据文件，自动回退本机凭据无缝重试一次
    if auth_mode == DshAuthMode::UseProfileKey
        && !emitted
        && !cancel.load(Ordering::Relaxed)
        && is_dsh_auth_error(&err_msg)
        && dsh_credentials_file_present()
    {
        auth_mode = DshAuthMode::ForceLocalCredentials;
        let (retry_emitted, retry_err) = run_dsh_once(
            &exe,
            &base_args,
            electron_node,
            prof,
            auth_mode,
            system_prompt,
            history,
            user_text,
            attached,
            session_id,
            cancel,
            child_pid_slot,
            tx,
            ctx,
        );
        emitted = retry_emitted;
        err_msg = retry_err;
    }
    // 若复用的 session 正被其他写句柄占用或失效，自动新建一个 DSH session 无缝重试一次（并注入前文上下文）
    if session_id.is_some_and(|s| !s.trim().is_empty())
        && !emitted
        && !cancel.load(Ordering::Relaxed)
        && is_dsh_session_lock_or_invalid_error(&err_msg)
    {
        let (retry_emitted, retry_err) = run_dsh_once(
            &exe,
            &base_args,
            electron_node,
            prof,
            auth_mode,
            system_prompt,
            history,
            user_text,
            attached,
            None,
            cancel,
            child_pid_slot,
            tx,
            ctx,
        );
        emitted = retry_emitted;
        err_msg = retry_err;
    }
    let _ = emitted;
    if !err_msg.is_empty() {
        if is_dsh_auth_error(&err_msg) {
            err_msg = format!(
                "{err_msg}\n提示：请到「岛仔设置 → AI 对话」清空 API Key 以使用 DeepSeek Harness 本机凭据，或填写有效的 sk-... 密钥。"
            );
        }
        let _ = tx.send(StreamEvent::Error(err_msg));
    } else {
        let _ = tx.send(StreamEvent::Done);
    }
}

// ---- OpenAI 兼容 / DSH HTTP SSE ----

fn normalize_chat_endpoint(api_url: &str) -> String {
    let base = api_url.trim().trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_string()
    } else if base.is_empty() {
        "https://api.deepseek.com/v1/chat/completions".to_string()
    } else if base.ends_with("/v1") || base.ends_with("/v4") {
        format!("{base}/chat/completions")
    } else {
        format!("{base}/v1/chat/completions")
    }
}

fn test_connection_blocking(
    api_url: &str,
    model: &str,
    api_key: &str,
    timeout_secs: u64,
) -> Result<String, String> {
    let endpoint = normalize_chat_endpoint(api_url);
    let model = if model.is_empty() { "deepseek-chat" } else { model };
    let body = serde_json::json!({
        "model": model,
        "messages": [{ "role": "user", "content": "ping" }],
        "max_tokens": 1,
        "stream": false
    });
    let mut req = ureq::post(&endpoint)
        .timeout(Duration::from_secs(timeout_secs))
        .set("Content-Type", "application/json");
    if !api_key.is_empty() {
        req = req.set("Authorization", &format!("Bearer {api_key}"));
    }
    match req.send_string(&body.to_string()) {
        Ok(resp) => Ok(format!("连接成功（HTTP {}）", resp.status())),
        Err(ureq::Error::Status(code, resp)) => {
            let detail = resp.into_string().unwrap_or_default();
            let short: String = detail.chars().take(120).collect();
            if code == 401 || code == 403 {
                Err(format!("认证失败（HTTP {code}）：{short}"))
            } else {
                Err(format!("请求失败（HTTP {code}）：{short}"))
            }
        }
        Err(e) => Err(format!("网络连接失败：{e}")),
    }
}

fn stream_openai_compatible(
    prof: &DshProviderProfile,
    system_prompt: &str,
    history: &[ChatMsg],
    attached: &[PathBuf],
    cancel: &AtomicBool,
    tx: &mpsc::Sender<StreamEvent>,
    ctx: &egui::Context,
) {
    let endpoint = normalize_chat_endpoint(&prof.base_url);
    let is_local = endpoint.starts_with("http://127.0.0.1") || endpoint.starts_with("http://localhost");
    if prof.api_key.trim().is_empty() && !is_local {
        let _ = tx.send(StreamEvent::Error(
            "请先在「岛仔设置 → AI 对话」填写 API Key，或切换为 WorkBuddy 后端".into(),
        ));
        return;
    }
    let model = prof.effective_model();

    let mut msgs = Vec::new();
    if !system_prompt.is_empty() {
        msgs.push(serde_json::json!({ "role": "system", "content": system_prompt }));
    }
    let filtered = trim_openai_history(history, OPENAI_HISTORY_MESSAGES, OPENAI_HISTORY_CHARS);
    let last_idx = filtered.len().saturating_sub(1);
    for (i, m) in filtered.iter().enumerate() {
        if i == last_idx && m.role == "user" && !attached.is_empty() {
            msgs.push(serde_json::json!({
                "role": "user",
                "content": build_multimodal_user_content(&m.content, attached),
            }));
        } else {
            msgs.push(serde_json::json!({ "role": m.role, "content": m.content }));
        }
    }

    let mut payload = serde_json::json!({
        "model": model,
        "messages": msgs,
        "stream": true,
        "temperature": prof.temperature,
        "max_tokens": prof.max_tokens,
    });
    if prof.thinking == "enabled" {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert(
                "reasoning_effort".into(),
                serde_json::Value::String(prof.reasoning_effort.clone()),
            );
        }
    }

    let mut req = ureq::post(&endpoint)
        .timeout(Duration::from_secs(prof.timeout.max(10) as u64))
        .set("Content-Type", "application/json");
    if !prof.api_key.trim().is_empty() {
        req = req.set("Authorization", &format!("Bearer {}", prof.api_key.trim()));
    }
    let resp = match req.send_string(&payload.to_string()) {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(StreamEvent::Error(format!("请求失败：{e}")));
            return;
        }
    };

    let reader = BufReader::new(resp.into_reader());
    for line_res in reader.lines() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(line) = line_res else { break };
        let trimmed = line.trim();
        if !trimmed.starts_with("data:") {
            continue;
        }
        let payload = trimmed.trim_start_matches("data:").trim();
        if payload == "[DONE]" {
            break;
        }
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(payload) {
            if let Some(delta) = val.pointer("/choices/0/delta/content").and_then(|v| v.as_str()) {
                if !delta.is_empty() {
                    let _ = tx.send(StreamEvent::Delta(delta.to_string()));
                    ctx.request_repaint();
                }
            }
        }
    }
    let _ = tx.send(StreamEvent::Done);
}

/// 兼容旧导入函数签名。
pub fn import_from_dsh_codex() -> Option<(String, String, String)> {
    let mut store = DshChatStore::default();
    store.reload();
    let p = store.active()?;
    Some((p.base_url.clone(), p.effective_model().to_string(), p.api_key.clone()))
}

fn is_image_path(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp")
    )
}

fn image_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        _ => "image/png",
    }
}

fn build_multimodal_user_content(text: &str, attached: &[PathBuf]) -> serde_json::Value {
    use base64::Engine as _;
    let mut text_parts = String::from(text);
    let mut image_parts: Vec<serde_json::Value> = Vec::new();
    for path in attached {
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
        if is_image_path(path) {
            if let Ok(bytes) = std::fs::read(path) {
                if bytes.len() <= 10 * 1024 * 1024 {
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                    let mime = image_mime(path);
                    image_parts.push(serde_json::json!({
                        "type": "image_url",
                        "image_url": { "url": format!("data:{mime};base64,{b64}") }
                    }));
                }
            }
        } else if let Ok(raw) = std::fs::read(path) {
            let content = String::from_utf8_lossy(&raw);
            let snippet: String = content.chars().take(24_000).collect();
            text_parts.push_str(&format!("\n\n<attachment name=\"{name}\">\n{snippet}\n</attachment>"));
        }
    }
    if image_parts.is_empty() {
        serde_json::Value::String(text_parts)
    } else {
        let mut arr = vec![serde_json::json!({ "type": "text", "text": text_parts })];
        arr.extend(image_parts);
        serde_json::Value::Array(arr)
    }
}

#[cfg(windows)]
fn read_dsh_keyring_secret(key_ref: &str) -> Option<String> {
    keyring::Entry::new("dsh-pet-standalone", key_ref)
        .ok()?
        .get_password()
        .ok()
        .filter(|s| !s.trim().is_empty())
}

#[cfg(not(windows))]
fn read_dsh_keyring_secret(_key_ref: &str) -> Option<String> {
    None
}

#[cfg(windows)]
fn pick_files_native() -> Vec<PathBuf> {
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
        SIGDN_FILESYSPATH,
    };
    let mut out = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if let Ok(dialog) = CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_ALL) {
            if let Ok(opts) = dialog.GetOptions() {
                let _ = dialog.SetOptions(opts | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST);
            }
            if dialog.Show(None).is_ok() {
                if let Ok(results) = dialog.GetResults() {
                    if let Ok(count) = results.GetCount() {
                        for i in 0..count {
                            if let Ok(item) = results.GetItemAt(i) {
                                if let Ok(pwstr) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                                    if let Ok(s) = pwstr.to_string() {
                                        if !s.is_empty() {
                                            out.push(PathBuf::from(s));
                                        }
                                    }
                                    CoTaskMemFree(Some(pwstr.0 as *const _));
                                }
                            }
                        }
                    }
                }
            }
        }
        CoUninitialize();
    }
    out
}

#[cfg(not(windows))]
fn pick_files_native() -> Vec<PathBuf> {
    Vec::new()
}

/// 将 WorkBuddy 缓存里的 `credits`（如 `"x0.15"` / `"0x"` / `"0.50x"`）统一格式化为 `"0.15x"` 样式。
fn format_workbuddy_credits(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let num_str = s
        .strip_prefix(['x', 'X'])
        .or_else(|| s.strip_suffix(['x', 'X']))
        .unwrap_or(s)
        .trim();
    if let Ok(v) = num_str.parse::<f64>() {
        if v.is_finite() && v >= 0.0 {
            return Some(format!("{v:.2}x"));
        }
    }
    Some(s.to_string())
}

fn parse_wb_badge_color(hex: &str) -> Option<Color32> {
    let s = hex.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    // 对纯红/深绿略微提亮，确保在深色和浅色主题下都清晰易读
    if r >= 230 && g <= 30 && b <= 30 {
        return Some(Color32::from_rgb(239, 68, 68));
    }
    if r <= 30 && g >= 120 && b >= 90 && g <= 165 {
        return Some(Color32::from_rgb(16, 185, 129));
    }
    Some(Color32::from_rgb(r, g, b))
}

fn parse_hhmm_minutes(s: &str) -> Option<u32> {
    let mut parts = s.trim().split(':');
    let h: u32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    if h > 23 || m > 59 {
        return None;
    }
    Some(h * 60 + m)
}

fn promotion_schedule_active(
    schedule: Option<&serde_json::Value>,
    now_utc: chrono::DateTime<chrono::Utc>,
) -> bool {
    let Some(sched) = schedule.and_then(|v| v.as_object()) else {
        return true;
    };
    if let Some(vf) = sched.get("validFrom").and_then(|v| v.as_str()) {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(vf) {
            if now_utc < dt.with_timezone(&chrono::Utc) {
                return false;
            }
        }
    }
    if let Some(vu) = sched.get("validUntil").and_then(|v| v.as_str()) {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(vu) {
            if now_utc >= dt.with_timezone(&chrono::Utc) {
                return false;
            }
        }
    }
    if let Some(daily) = sched.get("daily").and_then(|v| v.as_array()) {
        if !daily.is_empty() {
            use chrono::Timelike;
            let now_mins = if let Some(tz_name) = sched.get("timezone").and_then(|v| v.as_str()) {
                if let Ok(tz) = tz_name.parse::<chrono_tz::Tz>() {
                    let t = now_utc.with_timezone(&tz);
                    t.hour() * 60 + t.minute()
                } else {
                    let t = now_utc.with_timezone(&chrono::Local);
                    t.hour() * 60 + t.minute()
                }
            } else {
                let t = now_utc.with_timezone(&chrono::Local);
                t.hour() * 60 + t.minute()
            };
            let mut matched_window = false;
            for win in daily {
                let Some(start) = win.get("start").and_then(|v| v.as_str()).and_then(parse_hhmm_minutes) else {
                    continue;
                };
                let Some(end) = win.get("end").and_then(|v| v.as_str()).and_then(parse_hhmm_minutes) else {
                    continue;
                };
                let in_win = if start <= end {
                    if end == 23 * 60 + 59 {
                        now_mins >= start && now_mins <= end
                    } else {
                        now_mins >= start && now_mins < end
                    }
                } else {
                    now_mins >= start || now_mins < end
                };
                if in_win {
                    matched_window = true;
                    break;
                }
            }
            if !matched_window {
                return false;
            }
        }
    }
    true
}

fn is_internal_or_non_chat_wb_model(id: &str, m: &serde_json::Value) -> bool {
    let low = id.to_ascii_lowercase();
    if low.starts_with("completion-")
        || low.starts_with("codewise-")
        || low.starts_with("hy4dev")
        || low.starts_with("hy4ctrl")
        || low.starts_with("hy4-preview-")
        || low.starts_with("default-")
        || matches!(low.as_str(), "wb-lite" | "quick-answer")
        || low.contains("completion")
    {
        return true;
    }
    if let Some(tags) = m.get("tags").and_then(|v| v.as_array()) {
        for tag in tags.iter().filter_map(|t| t.as_str()) {
            if matches!(
                tag,
                "text-to-image" | "image-to-image" | "text-to-video" | "image-to-video"
            ) {
                return true;
            }
        }
    }
    false
}

/// 解析单个 WorkBuddy `local_storage` 载荷：提取官方对话模型清单、消耗速率、活动/会员徽章及说明。
fn parse_workbuddy_models_payload(
    payload: &serde_json::Value,
    now_utc: chrono::DateTime<chrono::Utc>,
) -> Vec<WorkBuddyModel> {
    let Some(arr) = payload.get("models").and_then(|m| m.as_array()) else {
        return Vec::new();
    };
    let mut by_id: std::collections::HashMap<String, &serde_json::Value> =
        std::collections::HashMap::new();
    for m in arr {
        if let Some(id) = m.get("id").and_then(|v| v.as_str()) {
            let id_s = id.trim();
            if !id_s.is_empty() {
                by_id.entry(id_s.to_string()).or_insert(m);
            }
        }
    }

    // 1. 解析生效中的促销活动（限时免费 / 夜间折扣 / 限时折扣等）
    struct BadgeMeta {
        priority: i64,
        label: String,
        color: Color32,
        note: String,
        override_credits: Option<String>,
    }
    let mut promo_map: std::collections::HashMap<String, BadgeMeta> =
        std::collections::HashMap::new();
    if let Some(promos) = payload.get("modelPromotions").and_then(|v| v.as_array()) {
        for p in promos {
            if p.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
                continue;
            }
            if !promotion_schedule_active(p.get("schedule"), now_utc) {
                continue;
            }
            let priority = p.get("priority").and_then(|v| v.as_i64()).unwrap_or(0);
            let label = p
                .pointer("/badge/label")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let color = p
                .pointer("/badge/color")
                .and_then(|v| v.as_str())
                .and_then(parse_wb_badge_color)
                .unwrap_or(Color32::from_rgb(16, 185, 129));
            let note = p
                .pointer("/hover/textZh")
                .or_else(|| p.pointer("/hover/textEn"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let override_credits = p
                .pointer("/discount/discountedCredits")
                .and_then(|v| v.as_str())
                .and_then(format_workbuddy_credits);
            if let Some(ids) = p.get("modelIds").and_then(|v| v.as_array()) {
                for mid in ids.iter().filter_map(|v| v.as_str()) {
                    let replace = promo_map
                        .get(mid)
                        .is_none_or(|cur| priority > cur.priority);
                    if replace {
                        promo_map.insert(
                            mid.to_string(),
                            BadgeMeta {
                                priority,
                                label: label.clone(),
                                color,
                                note: note.clone(),
                                override_credits: override_credits.clone(),
                            },
                        );
                    }
                }
            }
        }
    }

    // 2. 解析模型调度等级徽章（如 订阅优先）
    let mut tier_map: std::collections::HashMap<String, BadgeMeta> =
        std::collections::HashMap::new();
    if let Some(tiers) = payload.get("modelTiers").and_then(|v| v.as_array()) {
        for t in tiers {
            if t.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
                continue;
            }
            let priority = t.get("priority").and_then(|v| v.as_i64()).unwrap_or(0);
            let label = t
                .pointer("/badge/label")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let note = t
                .pointer("/hover/textZh")
                .or_else(|| t.pointer("/hover/textEn"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if label.is_empty() {
                continue;
            }
            if let Some(ids) = t.get("modelIds").and_then(|v| v.as_array()) {
                for mid in ids.iter().filter_map(|v| v.as_str()) {
                    let replace = tier_map
                        .get(mid)
                        .is_none_or(|cur| priority > cur.priority);
                    if replace {
                        tier_map.insert(
                            mid.to_string(),
                            BadgeMeta {
                                priority,
                                label: label.clone(),
                                color: Color32::from_rgb(217, 155, 58),
                                note: note.clone(),
                                override_credits: None,
                            },
                        );
                    }
                }
            }
        }
    }

    // 3. 构造有序候选模型 ID：
    //    先放智能档位（快速 / 均衡 / 极致），再按官方 cli agent 的 models 顺序排具体对话模型，
    //    过滤补全、生图、生视频、内部实验模型。
    let smart_ids = ["fast-model", "balanced-model", "deep-model"];
    let mut ordered_ids: Vec<(String, bool)> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    for sid in smart_ids {
        if by_id.contains_key(sid) && seen.insert(sid.to_string()) {
            ordered_ids.push((sid.to_string(), true));
        }
    }

    let agent_model_ids: Option<Vec<String>> = payload
        .get("agents")
        .and_then(|v| v.as_array())
        .and_then(|agents| {
            agents
                .iter()
                .find(|a| a.get("name").and_then(|n| n.as_str()) == Some("cli"))
                .or_else(|| agents.first())
                .and_then(|a| a.get("models"))
                .and_then(|m| m.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                })
        })
        .filter(|v| !v.is_empty());

    let mut include_auto_at_end = false;
    if let Some(agent_ids) = agent_model_ids {
        for mid in agent_ids {
            if mid == "auto" {
                include_auto_at_end = true;
                continue;
            }
            if by_id.contains_key(&mid) && seen.insert(mid.clone()) {
                ordered_ids.push((mid, false));
            }
        }
    } else {
        for m in arr {
            let Some(id) = m.get("id").and_then(|v| v.as_str()).map(str::trim) else {
                continue;
            };
            if id.is_empty() || id == "auto" || is_internal_or_non_chat_wb_model(id, m) {
                if id == "auto" {
                    include_auto_at_end = true;
                }
                continue;
            }
            let has_credits = m
                .get("credits")
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.trim().is_empty());
            if has_credits && seen.insert(id.to_string()) {
                ordered_ids.push((id.to_string(), false));
            }
        }
    }
    if include_auto_at_end && seen.insert("auto".to_string()) {
        ordered_ids.push(("auto".to_string(), false));
    }

    let mut out = Vec::new();
    for (id_s, is_smart_tier) in ordered_ids {
        let Some(&m) = by_id.get(&id_s) else {
            if id_s == "auto" {
                out.push(WorkBuddyModel {
                    id: "auto".into(),
                    name: "自动选择".into(),
                    credits: String::new(),
                    badge_label: None,
                    badge_color: None,
                    is_smart_tier: false,
                    tooltip: "auto · 由 WorkBuddy 自动选择合适的模型".into(),
                });
            }
            continue;
        };
        let raw_name = m
            .get("name")
            .or_else(|| m.get("displayName"))
            .and_then(|v| v.as_str())
            .unwrap_or(&id_s)
            .trim();
        let name_s = if id_s == "auto" && raw_name.eq_ignore_ascii_case("auto") {
            "自动选择".to_string()
        } else if raw_name.is_empty() {
            id_s.clone()
        } else {
            raw_name.to_string()
        };

        let base_credits = m
            .get("credits")
            .and_then(|v| v.as_str())
            .and_then(format_workbuddy_credits);
        let promo = promo_map.get(&id_s);
        let tier = tier_map.get(&id_s);

        let credits = promo
            .and_then(|p| p.override_credits.clone())
            .or_else(|| base_credits.clone())
            .unwrap_or_default();

        let (badge_label, badge_color) = if let Some(p) = promo.filter(|p| !p.label.is_empty()) {
            (Some(p.label.clone()), Some(p.color))
        } else if let Some(t) = tier.filter(|t| !t.label.is_empty()) {
            (Some(t.label.clone()), Some(t.color))
        } else {
            (None, None)
        };

        let mut tip_lines: Vec<String> = Vec::new();
        if credits.is_empty() {
            tip_lines.push(format!("{name_s} ({id_s})"));
        } else {
            tip_lines.push(format!("{name_s} ({id_s}) · 消耗速率 {credits}"));
        }
        if let (Some(base), Some(p)) = (&base_credits, promo) {
            if let Some(disc) = &p.override_credits {
                if disc != base {
                    tip_lines.push(format!("原消耗速率 {base} → 当前优惠 {disc}"));
                }
            }
        }
        if let Some(desc) = m
            .get("descriptionZh")
            .or_else(|| m.get("descriptionEn"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            tip_lines.push(desc.to_string());
        }
        if let Some(p) = promo.filter(|p| !p.note.is_empty()) {
            tip_lines.push(format!("{}：{}", p.label, p.note));
        }
        if let Some(t) = tier.filter(|t| !t.note.is_empty()) {
            tip_lines.push(format!("{}：{}", t.label, t.note));
        }

        out.push(WorkBuddyModel {
            id: id_s,
            name: name_s,
            credits,
            badge_label,
            badge_color,
            is_smart_tier,
            tooltip: tip_lines.join("\n"),
        });
    }
    out
}

/// 读取本机 WorkBuddy / 桌宠隔离目录 `local_storage/*.info` 缓存的真实可用模型列表（含消耗速率与优惠徽章）。
fn read_cached_workbuddy_models() -> Vec<WorkBuddyModel> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(wb) = workbuddy_home_dir() {
        roots.push(wb);
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        roots.push(PathBuf::from(home).join(".workbuddy"));
    }
    let now_utc = chrono::Utc::now();
    let mut best_ts: f64 = -1.0;
    let mut best_models: Vec<WorkBuddyModel> = Vec::new();
    for root in roots {
        let ls = root.join("local_storage");
        let Ok(rd) = std::fs::read_dir(&ls) else { continue };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.extension().and_then(|e| e.to_str()) != Some("info") {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&p) else { continue };
            if meta.len() > 2_000_000 {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&p) else { continue };
            if !raw.contains("\"models\"") {
                continue;
            }
            let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
                continue;
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);

            let mut cands: Vec<(f64, &serde_json::Value)> = Vec::new();
            if let Some(arr) = val.as_array() {
                for item in arr {
                    if let Some(data) = item.get("data") {
                        if data.get("models").and_then(|m| m.as_array()).is_some() {
                            let ts = item.get("ts").and_then(|x| x.as_f64()).unwrap_or(mtime);
                            cands.push((ts, data));
                        }
                    }
                }
            } else if val.get("models").and_then(|m| m.as_array()).is_some() {
                let ts = val.get("ts").and_then(|x| x.as_f64()).unwrap_or(mtime);
                cands.push((ts, &val));
            }

            for (ts, payload) in cands {
                if ts > best_ts {
                    let parsed = parse_workbuddy_models_payload(payload, now_utc);
                    if !parsed.is_empty() {
                        best_ts = ts;
                        best_models = parsed;
                    }
                }
            }
        }
    }
    best_models
}

#[cfg(windows)]
fn is_os_ctrl_v_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe {
        let ctrl = (GetAsyncKeyState(0x11) as u16) & 0x8000 != 0; // VK_CONTROL
        let v = (GetAsyncKeyState(0x56) as u16) & 0x8000 != 0; // 'V'
        ctrl && v
    }
}

#[cfg(not(windows))]
fn is_os_ctrl_v_down() -> bool {
    false
}

/// 尝试从 Windows 剪贴板读取复制的文件列表（资源管理器 Ctrl+C）、原生 PNG 截图（含 PixPin / Qt / Win+Shift+S）或 BMP/DIB 截图，
/// 存为临时图片路径供 Ctrl+V 粘贴发图（打字与语音通话模式均可用）。
#[cfg(windows)]
fn try_paste_clipboard_attachments() -> Vec<PathBuf> {
    // 1. 优先识别在资源管理器 / 桌面 Ctrl+C 复制的文件（图片或文档）以及 PixPin 的 CF_HDROP
    if let Ok(files) = clipboard_win::get_clipboard::<Vec<String>, _>(clipboard_win::formats::FileList)
    {
        let valid: Vec<PathBuf> = files
            .into_iter()
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .collect();
        if !valid.is_empty() {
            return valid;
        }
    }

    let Some(home) = std::env::var_os("USERPROFILE") else {
        return Vec::new();
    };
    let dir = PathBuf::from(home).join(".dsh-pet").join("workbuddy-images");
    let _ = std::fs::create_dir_all(&dir);
    let ts = chrono::Utc::now().timestamp_millis();

    // 2. 原生 PNG 剪贴板格式（Win+Shift+S、Snipaste、PixPin Qt MIME、微信/QQ、浏览器复制图片）
    for fmt_name in [
        "PNG",
        "application/x-qt-windows-mime;value=\"PNG\"",
        "image/png",
    ] {
        if let Some(png_fmt) = clipboard_win::register_format(fmt_name) {
            if let Ok(_clip) = clipboard_win::Clipboard::new_attempts(5) {
                let mut png_bytes = Vec::new();
                if clipboard_win::raw::get_vec(png_fmt.get(), &mut png_bytes).is_ok()
                    && png_bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                {
                    let out = dir.join(format!("clip-{ts}.png"));
                    if std::fs::write(&out, &png_bytes).is_ok() {
                        return vec![out];
                    }
                }
            }
        }
    }

    // 3. 回退标准 Windows Bitmap/DIB 剪贴板格式（支持 24/32 位 BI_RGB 与 BI_BITFIELDS）
    if let Ok(bytes) = clipboard_win::get_clipboard::<Vec<u8>, _>(clipboard_win::formats::Bitmap) {
        if let Some(rgba) = decode_bmp_to_rgba(&bytes) {
            let out = dir.join(format!("clip-{ts}.png"));
            if rgba.save(&out).is_ok() {
                return vec![out];
            }
        }
    }

    Vec::new()
}

#[cfg(windows)]
fn decode_bmp_to_rgba(bytes: &[u8]) -> Option<image::RgbaImage> {
    // clipboard_win::formats::Bitmap 返回完整 BMP（14 字节 BITMAPFILEHEADER + DIB）
    if bytes.len() < 54 || &bytes[0..2] != b"BM" {
        return None;
    }
    let pixel_offset = u32::from_le_bytes(bytes[10..14].try_into().ok()?) as usize;
    let dib_header_size = u32::from_le_bytes(bytes[14..18].try_into().ok()?) as usize;
    let width = i32::from_le_bytes(bytes[18..22].try_into().ok()?);
    let height_raw = i32::from_le_bytes(bytes[22..26].try_into().ok()?);
    let bpp = u16::from_le_bytes(bytes[28..30].try_into().ok()?);
    let compression = u32::from_le_bytes(bytes[30..34].try_into().ok()?);
    if width <= 0 || height_raw == 0 || (bpp != 24 && bpp != 32) {
        return None;
    }
    // 0 = BI_RGB, 3 = BI_BITFIELDS
    if compression != 0 && compression != 3 {
        return None;
    }
    let w = width as u32;
    let h = height_raw.unsigned_abs();
    let top_down = height_raw < 0;
    let bpp_bytes = (bpp / 8) as usize;
    let row_stride = ((w as usize * bpp_bytes) + 3) & !3;
    if pixel_offset + row_stride * (h as usize) > bytes.len() {
        return None;
    }

    // BI_BITFIELDS 32 位按位掩码提取 RGB（兼容 Win11 截图工具与部分浏览器）
    let bitfields = if compression == 3 && bpp == 32 && bytes.len() >= 14 + dib_header_size.min(52) && bytes.len() >= 66 {
        let mask_off = if dib_header_size >= 52 { 14 + 40 } else { 14 + dib_header_size };
        if mask_off + 12 <= bytes.len() {
            let r_m = u32::from_le_bytes(bytes[mask_off..mask_off + 4].try_into().ok()?);
            let g_m = u32::from_le_bytes(bytes[mask_off + 4..mask_off + 8].try_into().ok()?);
            let b_m = u32::from_le_bytes(bytes[mask_off + 8..mask_off + 12].try_into().ok()?);
            if r_m != 0 && g_m != 0 && b_m != 0 {
                Some((r_m, g_m, b_m))
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let extract_channel = |px: u32, mask: u32| -> u8 {
        let shift = mask.trailing_zeros();
        let max_v = mask >> shift;
        if max_v == 0 {
            return 0;
        }
        let raw = (px & mask) >> shift;
        ((raw * 255 + max_v / 2) / max_v).min(255) as u8
    };

    let mut out = image::RgbaImage::new(w, h);
    for y in 0..h {
        let src_y = if top_down { y } else { h - 1 - y } as usize;
        let row = &bytes[pixel_offset + src_y * row_stride..];
        for x in 0..w {
            let off = (x as usize) * bpp_bytes;
            let (r, g, b) = if let Some((r_m, g_m, b_m)) = bitfields {
                let px = u32::from_le_bytes([row[off], row[off + 1], row[off + 2], row[off + 3]]);
                (
                    extract_channel(px, r_m),
                    extract_channel(px, g_m),
                    extract_channel(px, b_m),
                )
            } else {
                (row[off + 2], row[off + 1], row[off])
            };
            out.put_pixel(x, y, image::Rgba([r, g, b, 255]));
        }
    }
    Some(out)
}

#[cfg(not(windows))]
fn try_paste_clipboard_attachments() -> Vec<PathBuf> {
    Vec::new()
}

/// 自绘侧栏折叠图标（避免 Windows 字体缺失 `◧` 渲染成空白方块 `□`）。
fn draw_sidebar_toggle_icon(ui: &mut egui::Ui, fg: Color32, hover_bg: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(24.0, 24.0), egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, hover_bg);
    }
    let icon = Rect::from_center_size(rect.center(), Vec2::new(14.0, 12.0));
    let stroke = egui::Stroke::new(1.3_f32, fg);
    ui.painter()
        .rect_stroke(icon, 2.5, stroke, egui::StrokeKind::Inside);
    let split_x = icon.left() + 4.8;
    ui.painter().vline(split_x, icon.y_range(), stroke);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 无边框下拉触发器（文本 + 矢量下拉箭头 `v`，避免 Windows 缺失 `▾` 显示成方块 `□`）。
fn draw_ghost_dropdown_trigger(
    ui: &mut egui::Ui,
    label: &str,
    fg: Color32,
    hover_bg: Color32,
    tooltip: &str,
) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        egui::FontId::new(12.5, egui::FontFamily::Name("chat".into())),
        fg,
    );
    let pad_x = 7.0_f32;
    let chevron_space = 13.0_f32;
    let total_w = galley.size().x + pad_x * 2.0 + chevron_space;
    let total_h = 24.0_f32;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(total_w, total_h), egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 7.0, hover_bg);
    }
    let text_pos = Pos2::new(
        rect.left() + pad_x,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, fg);
    // 矢量向下小箭头 (v)
    let cx = rect.right() - pad_x - 3.5;
    let cy = rect.center().y + 0.5;
    let stroke = egui::Stroke::new(1.3_f32, fg);
    ui.painter().add(egui::Shape::line(
        vec![
            Pos2::new(cx - 3.2, cy - 1.6),
            Pos2::new(cx, cy + 1.8),
            Pos2::new(cx + 3.2, cy - 1.6),
        ],
        stroke,
    ));
    resp.on_hover_text(tooltip)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[derive(Clone, Copy)]
enum VecIcon {
    Copy,
    Edit,
    Resend,
    Regen,
}

/// 仿 Codex 悬停操作栏 13px 矢量图标按钮（复制 / 编辑 / 撤回重发 / 重新生成）。
fn draw_vec_icon_btn(
    ui: &mut egui::Ui,
    kind: VecIcon,
    fg: Color32,
    fg_hover: Color32,
    hover_bg: Color32,
    tooltip: &str,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(22.0, 22.0), egui::Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.painter().rect_filled(rect, 6.0, hover_bg);
    }
    let col = if hovered { fg_hover } else { fg };
    let st = egui::Stroke::new(1.25_f32, col);
    let c = rect.center();
    let p = ui.painter();

    match kind {
        VecIcon::Copy => {
            // 双重叠圆角方框（Codex 复制图标）
            let front = Rect::from_min_size(Pos2::new(c.x - 4.8, c.y - 2.6), Vec2::new(7.2, 8.0));
            p.rect_stroke(front, 1.8, st, egui::StrokeKind::Inside);
            p.add(egui::Shape::line(
                vec![
                    Pos2::new(c.x - 2.2, c.y - 2.8),
                    Pos2::new(c.x - 2.2, c.y - 5.0),
                    Pos2::new(c.x + 4.8, c.y - 5.0),
                    Pos2::new(c.x + 4.8, c.y + 2.8),
                    Pos2::new(c.x + 2.6, c.y + 2.8),
                ],
                st,
            ));
        }
        VecIcon::Edit => {
            // 斜向铅笔（Codex 编辑图标）
            let tip = Pos2::new(c.x - 4.6, c.y + 4.6);
            let p1 = Pos2::new(c.x - 4.2, c.y + 1.8);
            let p2 = Pos2::new(c.x + 2.2, c.y - 4.6);
            let p3 = Pos2::new(c.x + 4.6, c.y - 2.2);
            let p4 = Pos2::new(c.x - 1.8, c.y + 4.2);
            p.add(egui::Shape::closed_line(vec![tip, p1, p2, p3, p4], st));
            p.line_segment(
                [Pos2::new(c.x + 0.6, c.y - 3.0), Pos2::new(c.x + 3.0, c.y - 0.6)],
                st,
            );
        }
        VecIcon::Resend => {
            // 撤回重发回弯箭头
            p.add(egui::Shape::line(
                vec![
                    Pos2::new(c.x - 4.5, c.y - 1.2),
                    Pos2::new(c.x + 1.8, c.y - 1.2),
                    Pos2::new(c.x + 4.0, c.y + 0.6),
                    Pos2::new(c.x + 4.0, c.y + 3.2),
                    Pos2::new(c.x + 1.6, c.y + 4.5),
                    Pos2::new(c.x - 2.0, c.y + 4.5),
                ],
                st,
            ));
            p.add(egui::Shape::line(
                vec![
                    Pos2::new(c.x - 1.8, c.y - 3.8),
                    Pos2::new(c.x - 4.6, c.y - 1.2),
                    Pos2::new(c.x - 1.8, c.y + 1.4),
                ],
                st,
            ));
        }
        VecIcon::Regen => {
            // 环形刷新箭头
            let r = 4.6_f32;
            let mut pts = Vec::with_capacity(14);
            for i in 0..=12 {
                let ang = -0.35_f32 + (i as f32 / 12.0) * 5.0_f32;
                pts.push(Pos2::new(c.x + r * ang.cos(), c.y + r * ang.sin()));
            }
            p.add(egui::Shape::line(pts, st));
            let tip = Pos2::new(c.x + r * (-0.35_f32).cos(), c.y + r * (-0.35_f32).sin());
            p.add(egui::Shape::line(
                vec![
                    Pos2::new(tip.x - 3.0, tip.y - 1.4),
                    tip,
                    Pos2::new(tip.x + 0.8, tip.y - 3.2),
                ],
                st,
            ));
        }
    }

    resp.on_hover_text(tooltip)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// 无边框下拉弹出菜单中的统一选项行。
fn draw_popup_option(
    ui: &mut egui::Ui,
    label: &str,
    selected: bool,
    dark: bool,
    text_primary: Color32,
) -> bool {
    let width = ui.available_width().max(120.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 28.0), egui::Sense::click());
    let bg = if selected {
        if dark {
            Color32::from_rgb(36, 46, 68)
        } else {
            Color32::from_rgb(238, 244, 255)
        }
    } else if resp.hovered() {
        if dark {
            Color32::from_rgb(38, 43, 54)
        } else {
            Color32::from_rgb(243, 245, 250)
        }
    } else {
        Color32::TRANSPARENT
    };
    let p = ui.painter();
    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, 7.0, bg);
    }
    let text_g = p.layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(12.0),
        text_primary,
    );
    let cy = rect.center().y;
    p.galley(
        Pos2::new(rect.left() + 8.0, cy - text_g.size().y * 0.5),
        text_g,
        text_primary,
    );
    if selected {
        let chk_col = Color32::from_rgb(59, 130, 246);
        let chk = p.layout_no_wrap("✓".to_string(), egui::FontId::proportional(12.0), chk_col);
        p.galley(
            Pos2::new(rect.right() - 8.0 - chk.size().x, cy - chk.size().y * 0.5),
            chk,
            chk_col,
        );
    }
    ui.add_space(2.0);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// WorkBuddy 模型下拉选项行：左侧名称 + 优惠/等级徽章，右侧固定对齐消耗速率（如 `0.11x`）与选中勾选。
fn draw_workbuddy_model_option(
    ui: &mut egui::Ui,
    model: &WorkBuddyModel,
    selected: bool,
    dark: bool,
    text_primary: Color32,
    text_secondary: Color32,
) -> bool {
    let width = ui.available_width().max(240.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 30.0), egui::Sense::click());
    let hovered = resp.hovered();
    let bg = if selected {
        if dark {
            Color32::from_rgb(44, 49, 60)
        } else {
            Color32::from_rgb(236, 242, 255)
        }
    } else if hovered {
        if dark {
            Color32::from_rgb(38, 42, 52)
        } else {
            Color32::from_rgb(243, 245, 250)
        }
    } else {
        Color32::TRANSPARENT
    };
    let p = ui.painter();
    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, 7.5, bg);
    }

    let cy = rect.center().y;

    // 右侧固定对齐列：最右 18px 留给勾选符号 ✓，紧邻左侧为消耗速率（如 0.15x / 0.00x / 0.69x）
    let check_right = rect.right() - 8.0;
    let rate_right = rect.right() - 26.0;
    if selected {
        let chk_col = Color32::from_rgb(16, 185, 129);
        let chk = p.layout_no_wrap("✓".to_string(), egui::FontId::proportional(12.5), chk_col);
        p.galley(
            Pos2::new(check_right - chk.size().x, cy - chk.size().y * 0.5),
            chk,
            chk_col,
        );
    }

    let mut left_max_x = rate_right - 8.0;
    if !model.credits.is_empty() {
        let is_free = model.credits == "0.00x";
        let rate_col = if is_free {
            Color32::from_rgb(16, 185, 129)
        } else if selected {
            text_primary
        } else {
            text_secondary
        };
        let rate_g = p.layout_no_wrap(
            model.credits.clone(),
            egui::FontId::monospace(11.5),
            rate_col,
        );
        let rate_x = rate_right - rate_g.size().x;
        p.galley(
            Pos2::new(rate_x, cy - rate_g.size().y * 0.5),
            rate_g,
            rate_col,
        );
        left_max_x = (rate_x - 8.0).max(rect.left() + 60.0);
    }

    // 左侧：模型名称 + 可选徽章胶囊（限时免费 / 夜间折扣 / 订阅优先）
    let mut cursor_x = rect.left() + 9.0;
    let badge_reserve = if let Some(lbl) = &model.badge_label {
        let g = p.layout_no_wrap(lbl.clone(), egui::FontId::proportional(10.0), Color32::WHITE);
        g.size().x + 18.0
    } else {
        0.0
    };
    let name_max_w = (left_max_x - cursor_x - badge_reserve).max(48.0);
    let name_g = p.layout_no_wrap(
        model.name.clone(),
        egui::FontId::proportional(12.5),
        text_primary,
    );
    let name_w = name_g.size().x;
    let name_h = name_g.size().y;
    let name_clip = Rect::from_min_max(
        Pos2::new(cursor_x, rect.top()),
        Pos2::new((cursor_x + name_max_w).min(left_max_x), rect.bottom()),
    );
    p.with_clip_rect(name_clip).galley(
        Pos2::new(cursor_x, cy - name_h * 0.5),
        name_g,
        text_primary,
    );
    cursor_x += name_w.min(name_max_w) + 6.0;

    if let Some(lbl) = &model.badge_label {
        let accent = model
            .badge_color
            .unwrap_or(Color32::from_rgb(16, 185, 129));
        let badge_g = p.layout_no_wrap(lbl.clone(), egui::FontId::proportional(10.0), accent);
        let bw = badge_g.size().x + 10.0;
        let bh = 17.0;
        if cursor_x + bw <= left_max_x + 2.0 {
            let b_rect = Rect::from_min_size(Pos2::new(cursor_x, cy - bh * 0.5), Vec2::new(bw, bh));
            let fill = Color32::from_rgba_unmultiplied(
                accent.r(),
                accent.g(),
                accent.b(),
                if dark { 34 } else { 26 },
            );
            let stroke = Color32::from_rgba_unmultiplied(
                accent.r(),
                accent.g(),
                accent.b(),
                if dark { 125 } else { 140 },
            );
            p.rect_filled(b_rect, 8.5, fill);
            p.rect_stroke(
                b_rect,
                8.5,
                egui::Stroke::new(0.9_f32, stroke),
                egui::StrokeKind::Inside,
            );
            p.galley(
                Pos2::new(
                    b_rect.center().x - badge_g.size().x * 0.5,
                    b_rect.center().y - badge_g.size().y * 0.5,
                ),
                badge_g,
                accent,
            );
        }
    }

    ui.add_space(2.0);
    let resp = if model.tooltip.is_empty() {
        resp
    } else {
        resp.on_hover_text(&model.tooltip)
    };
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// 仿 Codex 输入框右下角圆形声波语音通话按钮（全矢量绘制，无缺字方块风险）。
fn draw_voice_call_btn(
    ui: &mut egui::Ui,
    active: bool,
    speaking: bool,
    audio_level: f32,
    prominent: bool,
    dark: bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(32.0, 32.0), egui::Sense::click());
    let hovered = resp.hovered();
    let t = ui.input(|i| i.time) as f32;

    let (bg, fg) = if active {
        if speaking {
            (
                if hovered { Color32::from_rgb(37, 99, 235) } else { Color32::from_rgb(59, 130, 246) },
                Color32::WHITE,
            )
        } else {
            (
                if hovered { Color32::from_rgb(5, 150, 105) } else { Color32::from_rgb(16, 185, 129) },
                Color32::WHITE,
            )
        }
    } else if prominent {
        (
            if hovered { Color32::from_rgb(29, 78, 216) } else { Color32::from_rgb(37, 99, 235) },
            Color32::WHITE,
        )
    } else if dark {
        (
            if hovered { Color32::from_rgb(50, 62, 86) } else { Color32::from_rgb(38, 46, 64) },
            Color32::from_rgb(147, 197, 253),
        )
    } else {
        (
            if hovered { Color32::from_rgb(219, 234, 254) } else { Color32::from_rgb(235, 243, 254) },
            Color32::from_rgb(37, 99, 235),
        )
    };

    let center = rect.center();
    let radius = rect.width() * 0.5;
    if active {
        // 通话中柔和外圈呼吸光晕
        let pulse = 0.5 + 0.5 * (t * 4.2).sin();
        let ring_alpha = (38.0 + 36.0 * pulse) as u8;
        ui.painter().circle_filled(
            center,
            radius + 2.5 + 1.5 * pulse,
            Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), ring_alpha),
        );
    }
    ui.painter().circle_filled(center, radius, bg);

    let energy = if active {
        if speaking {
            0.78
        } else {
            (0.32 + audio_level * 1.4).clamp(0.32, 1.0)
        }
    } else {
        0.0
    };
    draw_voice_wave_bars(ui.painter(), center, 15.0, 13.0, fg, energy, t, active);

    let tip = if active {
        "语音通话中（点击挂断）"
    } else {
        "开启语音通话（直接说话提问，AI 语音朗读回复）"
    };
    resp.on_hover_text(tip)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// 5 柱圆角矢量声波图标（静态呈现对称音浪，通话中按实时音频能量脉动）。
#[allow(clippy::too_many_arguments)]
fn draw_voice_wave_bars(
    painter: &egui::Painter,
    center: Pos2,
    width: f32,
    max_height: f32,
    color: Color32,
    energy: f32,
    time_secs: f32,
    animate: bool,
) {
    const BASE: [f32; 5] = [0.34, 0.68, 1.0, 0.68, 0.34];
    const PHASE: [f32; 5] = [0.0, 1.3, 2.5, 3.8, 5.0];
    let bar_w = 2.0_f32;
    let step = (width - bar_w) / 4.0;
    let start_x = center.x - width * 0.5 + bar_w * 0.5;

    for i in 0..5 {
        let ratio = if animate {
            let wave = 0.5 + 0.5 * (time_secs * 7.2 + PHASE[i]).sin();
            (BASE[i] * 0.38 + (0.22 + 0.78 * wave) * energy * (0.65 + 0.35 * BASE[i])).clamp(0.22, 1.0)
        } else {
            BASE[i]
        };
        let h = (max_height * ratio).max(2.6);
        let x = start_x + i as f32 * step;
        let rect = Rect::from_center_size(Pos2::new(x, center.y), Vec2::new(bar_w, h));
        painter.rect_filled(rect, bar_w * 0.5, color);
    }
}

fn normalize_dsh_permission_mode(raw: &str) -> &'static str {
    match raw.trim() {
        "read-only" => "read-only",
        "danger-full-access" => "danger-full-access",
        _ => "workspace-write",
    }
}

fn path_contains_temp_dir(dir: &Path, temp_dir: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase();
        s
    };
    let d = norm(dir);
    let t = norm(temp_dir);
    if d.is_empty() || t.is_empty() {
        return false;
    }
    t == d || t.starts_with(&format!("{d}\\"))
}

fn resolve_dsh_workspace(configured: &str) -> Option<PathBuf> {
    let temp_dir = std::env::temp_dir();
    let is_safe_dir = |p: &Path| p.is_dir() && !path_contains_temp_dir(p, &temp_dir);

    let ws = configured.trim();
    if !ws.is_empty() {
        let p = PathBuf::from(ws);
        if is_safe_dir(&p) {
            return Some(p);
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE") {
        let home_p = PathBuf::from(home);
        for sub in ["Desktop", "Documents"] {
            let cand = home_p.join(sub);
            if is_safe_dir(&cand) {
                return Some(cand);
            }
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let ws_dir = PathBuf::from(appdata).join("dsh-pet-standalone").join("workspace");
        let _ = std::fs::create_dir_all(&ws_dir);
        if is_safe_dir(&ws_dir) {
            return Some(ws_dir);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if is_safe_dir(&cwd) {
            return Some(cwd);
        }
    }
    None
}

#[cfg(test)]
mod dsh_tests {
    use super::*;

    #[test]
    fn parse_dsh_json_events() {
        assert_eq!(
            parse_dsh_json_line(r#"{"type":"session","sessionId":"session-abc","cwd":"D:\\code"}"#),
            DshLineEvent::SessionId("session-abc".into())
        );
        assert_eq!(
            parse_dsh_json_line(r#"{"type":"text","text":"你好"}"#),
            DshLineEvent::Text("你好".into())
        );
        assert_eq!(
            parse_dsh_json_line(r#"{"type":"final","text":"完成"}"#),
            DshLineEvent::Final("完成".into())
        );
        assert_eq!(
            parse_dsh_json_line(
                r#"{"type":"status","phase":"turn_end","turn":1,"reason":{"kind":"error","error":{"message":"missing key","code":"MISSING_CREDENTIAL"}}}"#
            ),
            DshLineEvent::Error("missing key".into())
        );
        assert_eq!(
            parse_dsh_json_line(r#"{"type":"thinking","text":""}"#),
            DshLineEvent::Status("正在思考方案…".into())
        );
        assert_eq!(
            parse_dsh_json_line(
                r#"{"type":"tool_call","callId":"c1","tool":"pwsh","input":{"description":"Get CPU info","command":"Get-CimInstance"}}"#
            ),
            DshLineEvent::Status("正在执行命令：Get-CimInstance".into())
        );
        assert!(is_dsh_session_lock_or_invalid_error(
            r#"session "session-6c1732ed-1b6f-4eb6-9349-3fd98ec6148b" is already owned by an active write handle"#
        ));
    }

    #[test]
    fn dsh_permission_and_workspace_avoid_temp_parent() {
        assert_eq!(normalize_dsh_permission_mode("danger-full-access"), "danger-full-access");
        assert_eq!(normalize_dsh_permission_mode("read-only"), "read-only");
        assert_eq!(normalize_dsh_permission_mode(""), "workspace-write");

        let temp = Path::new(r"C:\Users\13275\AppData\Local\Temp");
        assert!(path_contains_temp_dir(Path::new(r"C:\Users\13275"), temp));
        assert!(!path_contains_temp_dir(Path::new(r"C:\Users\13275\Desktop"), temp));

        if let Some(ws) = resolve_dsh_workspace("") {
            assert!(!path_contains_temp_dir(&ws, &std::env::temp_dir()));
        }
    }

    #[test]
    fn workbuddy_version_sorting_and_activation_record_parsing() {
        assert_eq!(
            parse_workbuddy_activation_version("WB-ACTIVATION-1\n1\nhealthy\n5.12.3\n-\n0\n"),
            Some("5.12.3".to_string())
        );
        assert_eq!(parse_workbuddy_activation_version("no-version-here"), None);

        let mut vers = vec!["5.9.1", "5.12.3", "5.10.0", "10.0.1"];
        vers.sort_by(|a, b| compare_version_names_desc(a, b));
        assert_eq!(vers, vec!["10.0.1", "5.12.3", "5.10.0", "5.9.1"]);

        let mut node_vers = vec!["22.9.0-1", "22.23.4-6", "20.18.0"];
        node_vers.sort_by(|a, b| compare_version_names_desc(a, b));
        assert_eq!(node_vers, vec!["22.23.4-6", "22.9.0-1", "20.18.0"]);
    }

    #[test]
    fn resolve_workbuddy_cli_supports_versioned_and_legacy_layouts() {
        struct TempDirGuard(PathBuf);
        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let unique = format!(
            "daozai-wb-resolve-test-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        );
        let base = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&base).unwrap();
        let _guard = TempDirGuard(base.clone());

        let write_cli = |root: &Path| {
            let p = root
                .join("resources")
                .join("app.asar.unpacked")
                .join("cli")
                .join("dist")
                .join("codebuddy-lite-wb.mjs");
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "// mock cli").unwrap();
            p
        };

        // 1. 旧版扁平布局
        let legacy_root = base.join("legacy-wb");
        let legacy_cli = write_cli(&legacy_root);
        assert_eq!(find_workbuddy_cli_in_root(&legacy_root), Some(legacy_cli.clone()));

        // 2. 新版 versions/<ver>/ 布局：按语义版本号选最高版本（5.12.3 > 5.9.1）
        let versioned_root = base.join("versioned-wb");
        let v_old = write_cli(&versioned_root.join("versions").join("5.9.1"));
        let v_new = write_cli(&versioned_root.join("versions").join("5.12.3"));
        assert_eq!(find_workbuddy_cli_in_root(&versioned_root), Some(v_new.clone()));

        // 3. activation.record 指定活跃版本时优先命中活跃版本
        std::fs::write(
            versioned_root.join("activation.record"),
            "WB-ACTIVATION-1\n1\nhealthy\n5.9.1\n-\n0\n",
        )
        .unwrap();
        assert_eq!(find_workbuddy_cli_in_root(&versioned_root), Some(v_old.clone()));

        // 4. 自动探测传 roots、自定义引号路径、目录路径与无效路径报错
        let (_, args) =
            resolve_workbuddy_cmd_with_roots("", &[versioned_root.clone()], &[]).unwrap();
        assert_eq!(args, vec![v_old.to_string_lossy().to_string()]);

        let quoted_dir = format!("\"{}\"", legacy_root.display());
        let (_, args2) = resolve_workbuddy_cmd_with_roots(&quoted_dir, &[], &[]).unwrap();
        assert_eq!(args2, vec![legacy_cli.to_string_lossy().to_string()]);

        let missing = base.join("non-existent").join("codebuddy-lite-wb.mjs");
        assert!(resolve_workbuddy_cmd_with_roots(&missing.to_string_lossy(), &[], &[]).is_err());
    }

    #[test]
    fn installed_workbuddy_cli_auto_detects_and_passes_self_test() {
        let Ok((_, args)) = resolve_workbuddy_cmd("") else {
            return;
        };
        if let Some(script) = args.first() {
            assert!(Path::new(script).is_file(), "resolved script should exist: {script}");
        }
        let prof = DshProviderProfile::default();
        let msg = test_workbuddy_blocking(&prof).expect("installed WorkBuddy CLI self-test should succeed");
        assert!(msg.contains("WorkBuddy"), "unexpected self-test output: {msg}");
    }

    #[test]
    fn workbuddy_credits_formatting_and_model_payload_parsing() {
        assert_eq!(format_workbuddy_credits("x0.15"), Some("0.15x".into()));
        assert_eq!(format_workbuddy_credits("x0.00"), Some("0.00x".into()));
        assert_eq!(format_workbuddy_credits("0x"), Some("0.00x".into()));
        assert_eq!(format_workbuddy_credits("0.50x"), Some("0.50x".into()));
        assert_eq!(format_workbuddy_credits("x1.62"), Some("1.62x".into()));
        assert_eq!(format_workbuddy_credits(""), None);

        let payload = serde_json::json!({
            "agents": [{
                "name": "cli",
                "models": ["auto", "hy4std", "hy4flash-free", "deepseek-v4.1-flash", "glm-5.4"]
            }],
            "models": [
                { "id": "auto", "name": "Auto" },
                { "id": "hy4std", "name": "Hy4", "credits": "x0.29", "descriptionZh": "最新旗舰" },
                { "id": "hy4flash-free", "name": "Hy4 flash", "credits": "x0.00" },
                { "id": "deepseek-v4.1-flash", "name": "DeepSeek-V4.1-Flash", "credits": "x0.11" },
                { "id": "glm-5.4", "name": "GLM-5.4", "credits": "x0.69" },
                { "id": "fast-model", "name": "快速", "credits": "x0.15" },
                { "id": "balanced-model", "name": "均衡", "credits": "x0.50" },
                { "id": "deep-model", "name": "极致", "credits": "x1.00" },
                { "id": "completion-gf", "name": "completion-gf" },
                { "id": "kling-video-v3", "name": "Kling-Video-V3", "tags": ["text-to-video"] }
            ],
            "modelPromotions": [
                {
                    "id": "expired-free",
                    "enabled": true,
                    "priority": 200,
                    "modelIds": ["hy4flash-free"],
                    "badge": { "label": "已过期", "color": "#009273" },
                    "schedule": { "validFrom": "2026-11-01T00:00:00+08:00", "validUntil": "2026-12-01T00:00:00+08:00" }
                },
                {
                    "id": "active-free",
                    "enabled": true,
                    "priority": 200,
                    "modelIds": ["hy4flash-free"],
                    "badge": { "label": "限时免费", "color": "#FF0000" },
                    "discount": { "discountedCredits": "0x", "displayMode": "replace" },
                    "schedule": { "validFrom": "2026-12-01T00:00:00+08:00", "validUntil": "2027-01-01T00:00:00+08:00" }
                },
                {
                    "id": "ds-night",
                    "enabled": true,
                    "priority": 50,
                    "modelIds": ["deepseek-v4.1-flash"],
                    "badge": { "label": "夜间折扣", "color": "#009273" },
                    "schedule": { "timezone": "Asia/Shanghai", "daily": [{ "start": "0:00", "end": "23:59" }] }
                }
            ],
            "modelTiers": [
                {
                    "id": "tier-standard",
                    "enabled": true,
                    "priority": 20,
                    "modelIds": ["glm-5.4"],
                    "badge": { "label": "订阅优先" }
                }
            ]
        });

        let now = chrono::DateTime::parse_from_rfc3339("2026-12-10T17:30:00+08:00")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let parsed = parse_workbuddy_models_payload(&payload, now);

        let ids: Vec<&str> = parsed.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "fast-model",
                "balanced-model",
                "deep-model",
                "hy4std",
                "hy4flash-free",
                "deepseek-v4.1-flash",
                "glm-5.4",
                "auto"
            ]
        );
        // 内部补全与视频模型必须被过滤
        assert!(!ids.contains(&"completion-gf"));
        assert!(!ids.contains(&"kling-video-v3"));

        assert!(parsed[0].is_smart_tier);
        assert_eq!(parsed[0].credits, "0.15x");
        assert_eq!(parsed[2].credits, "1.00x");

        let hy4_free = parsed.iter().find(|m| m.id == "hy4flash-free").unwrap();
        assert_eq!(hy4_free.credits, "0.00x");
        assert_eq!(hy4_free.badge_label.as_deref(), Some("限时免费"));

        let ds = parsed.iter().find(|m| m.id == "deepseek-v4.1-flash").unwrap();
        assert_eq!(ds.credits, "0.11x");
        assert_eq!(ds.badge_label.as_deref(), Some("夜间折扣"));

        let glm = parsed.iter().find(|m| m.id == "glm-5.4").unwrap();
        assert_eq!(glm.credits, "0.69x");
        assert_eq!(glm.badge_label.as_deref(), Some("订阅优先"));
    }

    #[test]
    fn cached_workbuddy_models_include_rates_and_filter_non_chat_entries() {
        let models = read_cached_workbuddy_models();
        if models.is_empty() {
            return;
        }
        assert!(
            !models.iter().any(|m| m.id == "completion-gf" || m.id == "kling-video-v3"),
            "非对话模型不应出现在下拉列表中"
        );
        let rated_count = models.iter().filter(|m| m.credits.ends_with('x')).count();
        assert!(rated_count >= 5, "应提取出真实消耗速率，实际仅 {rated_count} 项");
    }

    #[test]
    fn dsh_auth_detection_models_endpoint_and_key_clearing() {
        assert!(is_dsh_auth_error(
            "Authentication Fails, Your api key: ****ee25 is invalid (request id: d98fa887-98b0-4484-a64e-ab808f529495)"
        ));
        assert!(is_dsh_auth_error("MISSING_CREDENTIAL"));
        assert!(!is_dsh_auth_error("network timeout"));

        assert_eq!(
            normalize_models_endpoint("https://api.deepseek.com"),
            "https://api.deepseek.com/v1/models"
        );
        assert_eq!(
            normalize_models_endpoint("https://api.deepseek.com/v1/"),
            "https://api.deepseek.com/v1/models"
        );
        assert_eq!(
            normalize_models_endpoint("https://api.deepseek.com/v1/chat/completions"),
            "https://api.deepseek.com/v1/models"
        );

        let mut map = serde_json::Map::new();
        map.insert("api_key".into(), "old-bad-key".into());
        map.insert("api_key_ref".into(), "old-ref".into());
        apply_profile_api_key_fields(&mut map, "", "");
        assert!(!map.contains_key("api_key"));
        assert!(!map.contains_key("api_key_ref"));

        apply_profile_api_key_fields(&mut map, " sk-valid ", "");
        assert_eq!(map.get("api_key").and_then(|v| v.as_str()), Some("sk-valid"));
        assert!(!map.contains_key("api_key_ref"));
    }

    #[test]
    fn context_continuity_helpers_preserve_prior_turns_and_workbuddy_session_id() {
        let mk = |role: &str, content: &str| ChatMsg {
            role: role.into(),
            content: content.into(),
            images: Vec::new(),
            created_at: String::new(),
        };
        let history = vec![
            mk("user", "记住暗号蓝鲸9527"),
            mk("assistant", "收到，已记住蓝鲸9527。"),
            mk("error", "旧错误不应进入上下文"),
            mk("user", "我刚才说的暗号是什么？"),
            mk("assistant", ""),
        ];

        // 仅应包含本轮之前的 user/assistant 历史，排除错误消息、本轮 user 与空 assistant 占位
        let block = build_prior_context_block(&history, 10, 1000).expect("should include prior turns");
        assert!(block.contains("用户：记住暗号蓝鲸9527"));
        assert!(block.contains("助手：收到，已记住蓝鲸9527。"));
        assert!(!block.contains("旧错误不应进入上下文"));
        assert!(!block.contains("我刚才说的暗号是什么？"));

        // 首轮对话没有前文上下文
        let first_turn = vec![mk("user", "你好"), mk("assistant", "")];
        assert!(build_prior_context_block(&first_turn, 10, 1000).is_none());

        // OpenAI 裁剪应保留最新消息并在超限时丢弃最早消息
        let trimmed = trim_openai_history(&history, 2, 1000);
        assert_eq!(trimmed.len(), 2);
        assert_eq!(trimmed[0].content, "收到，已记住蓝鲸9527。");
        assert_eq!(trimmed[1].content, "我刚才说的暗号是什么？");

        // WorkBuddy stream-json session_id 解析
        let ev = serde_json::json!({"type": "system", "session_id": "01a26afa-44db-708b-a63d-d48958769f6b"});
        assert_eq!(
            extract_workbuddy_session_id(&ev).as_deref(),
            Some("01a26afa-44db-708b-a63d-d48958769f6b")
        );
    }

    #[test]
    fn live_tool_progress_and_voice_compaction_work() {
        let bash_input = serde_json::json!({"command": "wsl -d Ubuntu-22.04 -- rm -rf /home/wxy/code/crosspet"});
        let st = describe_tool_status("Bash", Some(&bash_input));
        assert!(st.starts_with("正在执行命令：wsl -d Ubuntu-22.04"));

        let read_input = serde_json::json!({"file_path": "/home/wxy/code/AutoDing/README.md"});
        assert_eq!(
            describe_tool_status("Read", Some(&read_input)),
            "正在查看文件：README.md"
        );

        let wb_thinking = serde_json::json!({
            "type": "stream_event",
            "event": {"type": "content_block_start", "content_block": {"type": "thinking"}}
        });
        assert_eq!(
            workbuddy_status_from_value(&wb_thinking).as_deref(),
            Some("正在思考方案…")
        );

        let wb_tool = serde_json::json!({
            "type": "assistant",
            "message": {"content": [{"type": "tool_use", "name": "Bash", "input": {"command": "ls -la"}}]}
        });
        assert_eq!(
            workbuddy_status_from_value(&wb_tool).as_deref(),
            Some("正在执行命令：ls -la")
        );

        let dsh_tool = r#"{"type":"tool_call","tool":"pwsh","input":{"command":"git pull"}}"#;
        assert_eq!(
            parse_dsh_json_line(dsh_tool),
            DshLineEvent::Status("正在执行命令：git pull".into())
        );
        assert_eq!(
            parse_dsh_json_line(r#"{"type":"tool_result","status":"completed"}"#),
            DshLineEvent::Status("执行完成，正在整理回复…".into())
        );

        let raw = "已经删掉啦！\n```bash\nrm -rf /home/wxy/code/crosspet\n```\n**目录已清空**，可以继续下一步。";
        let compact = compact_tool_result_for_voice(raw);
        assert!(compact.contains("已经删掉啦！"));
        assert!(compact.contains("目录已清空"));
        assert!(!compact.contains("```"));
        assert!(!compact.contains("rm -rf"));
    }

    #[test]
    fn antigravity_stream_json_event_parsing() {
        assert_eq!(
            parse_antigravity_stream_line(
                r#"{"event":"init","conversation_id":"cid-123","init":{"model":"gemini-4-hydrogen-low","cwd":"D:\\code"}}"#
            ),
            AntigravityStreamEvent::Init {
                conversation_id: Some("cid-123".into()),
            }
        );
        assert_eq!(
            parse_antigravity_stream_line(
                r#"{"event":"step_update","step_update":{"conversation_id":"cid-123","step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"你好主人"}}"#
            ),
            AntigravityStreamEvent::Delta {
                conversation_id: Some("cid-123".into()),
                text: "你好主人".into(),
            }
        );
        assert_eq!(
            parse_antigravity_stream_line(
                r#"{"event":"step_update","step_update":{"conversation_id":"cid-123","step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"cargo test"}}}}"#
            ),
            AntigravityStreamEvent::Status {
                conversation_id: Some("cid-123".into()),
                text: "正在执行命令：cargo test".into(),
            }
        );
        assert_eq!(
            parse_antigravity_stream_line(
                r#"{"event":"step_update","step_update":{"conversation_id":"cid-123","step_index":3,"state":"ACTIVE","step_type":"tool","tool_name":"view_file","tool_info":{"name":"view_file","parameters":{"AbsolutePath":"D:\\code\\pet_chat.rs"}}}}"#
            ),
            AntigravityStreamEvent::Status {
                conversation_id: Some("cid-123".into()),
                text: "正在查看文件：pet_chat.rs".into(),
            }
        );
        assert_eq!(
            parse_antigravity_stream_line(
                r#"{"event":"step_update","step_update":{"conversation_id":"cid-123","step_index":3,"state":"DONE","step_type":"tool","tool_name":"view_file"}}"#
            ),
            AntigravityStreamEvent::Status {
                conversation_id: Some("cid-123".into()),
                text: "执行完成，正在整理回复…".into(),
            }
        );
        assert_eq!(
            parse_antigravity_stream_line(
                r#"{"event":"step_update","step_update":{"conversation_id":"cid-123","step_index":4,"state":"ACTIVE","step_type":"thinking"}}"#
            ),
            AntigravityStreamEvent::Status {
                conversation_id: Some("cid-123".into()),
                text: "正在思考方案…".into(),
            }
        );
        assert_eq!(
            parse_antigravity_stream_line(
                r#"{"event":"result","result":{"conversation_id":"cid-123","status":"SUCCESS","response":"完成\n","num_turns":1}}"#
            ),
            AntigravityStreamEvent::Result {
                conversation_id: Some("cid-123".into()),
                status: "SUCCESS".into(),
                response: "完成\n".into(),
                error: String::new(),
            }
        );
        assert_eq!(
            parse_antigravity_stream_line(
                r#"{"event":"result","result":{"conversation_id":"","status":"ERROR","response":"","error":"authentication required"}}"#
            ),
            AntigravityStreamEvent::Result {
                conversation_id: None,
                status: "ERROR".into(),
                response: String::new(),
                error: "authentication required".into(),
            }
        );
        assert_eq!(
            parse_antigravity_stream_line("warning: some stderr or stdout notice"),
            AntigravityStreamEvent::Ignore {
                conversation_id: None,
            }
        );
    }

    #[test]
    fn antigravity_models_output_parsing_and_display_labels() {
        let raw = "\
Fetching available models...\n\
gemini-4-neon-high\tGemini Neon (High)\n\
gemini-4-hydrogen-low\tGemini Hydrogen (Low)\n\
gemini-4-neon-high\tGemini Neon (High)\n\
claude-sonnet-5-5-high   Claude Sonnet 5.5 (High)\n\
warning: ignored line\n";
        let models = parse_antigravity_models_output(raw);
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].id, "gemini-4-neon-high");
        assert_eq!(models[0].name, "Gemini Neon (High)");
        assert_eq!(models[1].id, "gemini-4-hydrogen-low");
        assert_eq!(models[2].id, "claude-sonnet-5-5-high");
        assert_eq!(models[2].name, "Claude Sonnet 5.5 (High)");

        assert_eq!(antigravity_model_display_label("", &models), "CLI 默认");
        assert_eq!(antigravity_model_display_label("auto", &models), "CLI 默认");
        assert_eq!(
            antigravity_model_display_label("gemini-4-hydrogen-low", &models),
            "Gemini Hydrogen (Low)"
        );
        assert_eq!(
            antigravity_model_display_label("gemini-4-carbon-high", &[]),
            "Gemini Carbon (High)"
        );
        assert_eq!(
            antigravity_model_display_label("custom-experimental-model", &models),
            "custom-experimental-model"
        );
    }

    #[test]
    fn antigravity_cli_resolution_permissions_prompt_and_errors() {
        assert_eq!(
            map_antigravity_permission_args("read-only"),
            vec!["--mode".to_string(), "plan".to_string()]
        );
        assert_eq!(
            map_antigravity_permission_args("workspace-write"),
            vec!["--mode".to_string(), "accept-edits".to_string()]
        );
        assert_eq!(
            map_antigravity_permission_args("danger-full-access"),
            vec!["--dangerously-skip-permissions".to_string()]
        );

        assert!(classify_antigravity_error("authentication required").contains("尚未登录"));
        assert!(classify_antigravity_error("invalid model selection").contains("模型不可用"));
        assert!(classify_antigravity_error("HTTP status code 429").contains("配额受限"));

        struct TempDirGuard(PathBuf);
        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let unique = format!(
            "daozai-agy-resolve-test-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        );
        let base = std::env::temp_dir().join(unique);
        let bin_dir = base.join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let _guard = TempDirGuard(base.clone());

        #[cfg(windows)]
        let exe_name = "agy.exe";
        #[cfg(not(windows))]
        let exe_name = "agy";
        let fake_exe = bin_dir.join(exe_name);
        std::fs::write(&fake_exe, "mock").unwrap();

        assert_eq!(
            resolve_antigravity_cmd_with_candidates("", &[fake_exe.clone()], false).unwrap(),
            fake_exe
        );
        let quoted_root = format!("\"{}\"", base.display());
        assert_eq!(
            resolve_antigravity_cmd_with_candidates(&quoted_root, &[], false).unwrap(),
            fake_exe
        );
        assert!(
            resolve_antigravity_cmd_with_candidates(
                &base.join("missing.exe").to_string_lossy(),
                &[],
                false
            )
            .is_err()
        );

        let history = vec![
            ChatMsg {
                role: "user".into(),
                content: "上一轮消息".into(),
                images: Vec::new(),
                created_at: String::new(),
            },
            ChatMsg {
                role: "assistant".into(),
                content: "上一轮回复".into(),
                images: Vec::new(),
                created_at: String::new(),
            },
            ChatMsg {
                role: "user".into(),
                content: "当前问题".into(),
                images: Vec::new(),
                created_at: String::new(),
            },
            ChatMsg {
                role: "assistant".into(),
                content: String::new(),
                images: Vec::new(),
                created_at: String::new(),
            },
        ];
        let fresh = build_antigravity_prompt_text(
            "你是小蓝鲸女仆",
            true,
            false,
            &history,
            "当前问题",
            &[PathBuf::from("C:\\tmp\\shot.png")],
            true,
        );
        assert!(fresh.contains("【角色与对话要求】"));
        assert!(fresh.contains("你是小蓝鲸女仆"));
        assert!(fresh.contains("用户：上一轮消息"));
        assert!(fresh.contains("C:\\tmp\\shot.png"));
        assert!(fresh.ends_with("当前问题"));

        let resumed = build_antigravity_prompt_text(
            "你是小蓝鲸女仆",
            false,
            false,
            &history,
            "第二轮",
            &[],
            false,
        );
        assert_eq!(resumed, "第二轮");

        let mode_update = build_antigravity_prompt_text(
            "【语音通话模式】简洁口语",
            true,
            true,
            &history,
            "你好",
            &[],
            false,
        );
        assert!(mode_update.contains("【对话模式更新"));
        assert!(mode_update.contains("【语音通话模式】"));
    }

    #[test]
    fn installed_antigravity_cli_auto_detects_and_passes_self_test() {
        let Ok(exe) = resolve_antigravity_cmd("") else {
            return;
        };
        assert!(exe.is_file(), "resolved agy executable should exist: {}", exe.display());
        let mut prof = DshProviderProfile::default();
        prof.backend = "antigravity".into();
        let msg = test_antigravity_blocking(&prof)
            .expect("installed Antigravity CLI self-test should succeed");
        assert!(
            msg.contains("Antigravity"),
            "unexpected Antigravity self-test output: {msg}"
        );
    }
}
