use std::path::PathBuf;
use eframe::egui::Color32;

use super::antigravity::resolve_antigravity_cmd;
use super::dsh::apply_profile_api_key_fields;
use super::dsh_worker::normalize_dsh_sdk_model;
use super::workbuddy::read_workbuddy_login_user;
use super::workbuddy_models::read_cached_workbuddy_models;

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

pub(super) fn dsh_model_display_label(model_id: &str) -> String {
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
pub(super) const ROLEPLAY_GUIDE: &str = "\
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

fn dsh_config_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join("dsh-pet-standalone").join("config.json"))
}

/// 兼容旧导入函数签名。
pub fn import_from_dsh_codex() -> Option<(String, String, String)> {
    let mut store = DshChatStore::default();
    store.reload();
    let p = store.active()?;
    Some((p.base_url.clone(), p.effective_model().to_string(), p.api_key.clone()))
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
