//! WorkBuddy 风格极简 AI 对话窗口 + 1:1 直连原版 `dsh_codex` AI 配置（`%APPDATA%\dsh-pet-standalone\config.json`）：
//! - 直接读写原版 `chat.providers` / `chat.active_provider` / `chat.default_system_prompt` / `chat.web_search`；
//! - 原生支持 3 种后端：`WorkBuddy`（直调本机 WorkBuddy / CodeBuddy CLI 流式输出）、`DSH Agent`、`OpenAI 兼容 API`；
//! - 极简居中欢迎态（`{角色名}, 我帮你` + 右上角探头桌宠 + 悬浮圆角大输入框）+ 实时 SSE / CLI stream-json 流式对话。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::Duration;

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
    pub backend: String, // "dsh" | "workbuddy" | "openai"
    pub base_url: String,
    pub model: String,
    pub workbuddy_model: String,
    pub dsh_workspace: String,
    pub workbuddy_workspace: String,
    pub dsh_permission_mode: String, // "read-only" | "workspace-write" | "danger-full-access"
    pub dsh_bin: String,
    pub workbuddy_bin: String,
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
            dsh_workspace: String::new(),
            workbuddy_workspace: String::new(),
            dsh_permission_mode: "workspace-write".into(),
            dsh_bin: String::new(),
            workbuddy_bin: String::new(),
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
        }
        let m = self.model.trim();
        if m.is_empty() { "deepseek-chat" } else { m }
    }

    pub fn backend_label(&self) -> &'static str {
        match self.backend.as_str() {
            "workbuddy" => "WorkBuddy",
            "dsh" => "DSH Agent",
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
                    dsh_workspace: s("dsh_workspace", ""),
                    workbuddy_workspace: s("workbuddy_workspace", ""),
                    dsh_permission_mode: s("dsh_permission_mode", "workspace-write"),
                    dsh_bin: s("dsh_bin", ""),
                    workbuddy_bin: s("workbuddy_bin", ""),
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
            m.insert("dsh_workspace".into(), p.dsh_workspace.clone().into());
            m.insert("workbuddy_workspace".into(), p.workbuddy_workspace.clone().into());
            m.insert("dsh_permission_mode".into(), p.dsh_permission_mode.clone().into());
            m.insert("dsh_bin".into(), p.dsh_bin.clone().into());
            m.insert("workbuddy_bin".into(), p.workbuddy_bin.clone().into());
            m.insert("dsh_sdk_path".into(), p.dsh_sdk_path.clone().into());
            m.insert("thinking".into(), p.thinking.clone().into());
            m.insert("reasoning_effort".into(), p.reasoning_effort.clone().into());
            m.insert("temperature".into(), serde_json::json!(p.temperature));
            m.insert("max_tokens".into(), serde_json::json!(p.max_tokens));
            m.insert("timeout".into(), serde_json::json!(p.timeout as f64));
            m.insert("verify_ssl".into(), serde_json::Value::Bool(p.verify_ssl));
            if !p.api_key.trim().is_empty() {
                m.insert("api_key".into(), p.api_key.trim().to_string().into());
            }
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
}

enum StreamEvent {
    SessionId(String),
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
    test_rx: Option<Receiver<Result<String, String>>>,
    pick_rx: Option<Receiver<Vec<PathBuf>>>,
    cancel_flag: Option<Arc<AtomicBool>>,
    active_child_pid: Option<Arc<AtomicU32>>,
    peek_avatar: Option<TextureHandle>,
    peek_avatar_tried: bool,
    thumb_cache: HashMap<String, TextureHandle>,
    hovered_msg_idx: Option<usize>,
    voice: crate::voice_call::VoiceCallManager,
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
            }],
            active_idx: 0,
            input: String::new(),
            attachments: Vec::new(),
            stream_rx: None,
            test_rx: None,
            pick_rx: None,
            cancel_flag: None,
            active_child_pid: None,
            peek_avatar: None,
            peek_avatar_tried: false,
            thumb_cache: HashMap::new(),
            hovered_msg_idx: None,
            voice: crate::voice_call::VoiceCallManager::default(),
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
            .map(|p| p.effective_model().to_string())
            .unwrap_or_else(|| "deepseek-chat".into())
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
            },
        );
        self.active_idx = 0;
        self.hovered_msg_idx = None;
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
    }

    pub fn poll_stream(&mut self) -> Option<String> {
        let mut finished_reply = None;
        let mut ended = false;
        if let Some(rx) = &self.stream_rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    StreamEvent::SessionId(sid) => {
                        if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                            sess.dsh_session_id = sid;
                        }
                    }
                    StreamEvent::Delta(chunk) => {
                        if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                            if let Some(last) = sess.messages.last_mut().filter(|m| m.role == "assistant") {
                                last.content.push_str(&chunk);
                            } else {
                                sess.messages.push(ChatMsg {
                                    role: "assistant".into(),
                                    content: chunk,
                                    images: Vec::new(),
                                    created_at: chrono::Local::now().format("%m月%d日 %H:%M").to_string(),
                                });
                            }
                        }
                    }
                    StreamEvent::Done => {
                        ended = true;
                        if let Some(sess) = self.sessions.get(self.active_idx) {
                            if let Some(last) = sess.messages.last().filter(|m| m.role == "assistant") {
                                finished_reply = Some(last.content.clone());
                            }
                        }
                    }
                    StreamEvent::Error(err) => {
                        ended = true;
                        if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                            if is_dsh_session_lock_or_invalid_error(&err) {
                                sess.dsh_session_id.clear();
                            }
                            if sess.messages.last().is_some_and(|m| m.role == "assistant" && m.content.is_empty()) {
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
        if ended {
            self.stream_rx = None;
            self.cancel_flag = None;
            self.active_child_pid = None;
            self.save_sessions();
        }
        finished_reply
    }

    pub fn show(&mut self, ctx: &egui::Context, settings: &crate::model::Settings) -> Option<String> {
        self.ensure_loaded();
        let reply = self.poll_stream();
        if let Some(ref finished_text) = reply {
            if self.voice.is_active() {
                self.voice.speak_reply(finished_text);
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
            if let Some(rx) = &self.pick_rx {
                if let Ok(files) = rx.try_recv() {
                    for f in files {
                        if !self.attachments.contains(&f) {
                            self.attachments.push(f);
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
                }
            }
            // 支持 Ctrl+V 直接粘贴剪贴板截图作为图片附件
            let paste_key = vp_ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::V));
            if paste_key {
                if let Some(img_path) = try_paste_clipboard_image() {
                    if !self.attachments.contains(&img_path) {
                        self.attachments.push(img_path);
                    }
                }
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
            if let Some(spoken_text) = self.voice.poll(busy) {
                if !busy && !spoken_text.trim().is_empty() {
                    self.input = spoken_text;
                    self.send(vp_ctx.clone(), settings);
                    busy = self.stream_rx.is_some();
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
                                                "提示：先到「岛仔设置 → AI 对话」填写 API Key 或切换为 WorkBuddy 后端",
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
                                                                        "人家正在思考中…"
                                                                    } else {
                                                                        "（无回复内容）"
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
                let enter = edit.has_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
                if enter {
                    if self.input.ends_with('\n') {
                        self.input.pop();
                    }
                    if !busy && (!self.input.trim().is_empty() || !self.attachments.is_empty()) {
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
                                self.voice.stop();
                            } else {
                                self.voice.start(vp_ctx.clone());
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
        let model_lbl = active_prof.effective_model().to_string();
        let status_txt = if !active_prof.name.trim().is_empty()
            && active_prof.name.trim() != active_prof.backend_label()
        {
            format!("{} · {}", active_prof.name.trim(), model_lbl)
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
                let subtitle = format!("{} · {}", p.backend_label(), p.effective_model());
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
        let is_wb = self
            .dsh
            .active()
            .is_some_and(|p| p.backend == "workbuddy");
        let mut chosen_model: Option<String> = None;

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
            }
            ui.memory_mut(|m| m.toggle_popup(popup_id));
        }

        let wb_models = self.dsh.workbuddy_models.clone();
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
                } else {
                    ui.set_min_width(210.0);
                    ui.label(egui::RichText::new("切换模型").weak().size(11.0));
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("pet-chat-inline-model-scroll")
                        .max_height(max_popup_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for m in [
                                "deepseek-chat",
                                "deepseek-reasoner",
                                "deepseek-v4-flash",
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

        if let Some(m) = chosen_model {
            if let Some(p) = self.dsh.active_mut() {
                if p.backend == "workbuddy" {
                    p.workbuddy_model = m;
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
        dark: bool,
        border_c: Color32,
        text_primary: Color32,
        text_secondary: Color32,
    ) {
        use crate::voice_call::VoiceCallPhase;

        let phase = self.voice.phase().clone();
        let audio_level = self.voice.audio_level();
        let live_text = self.voice.live_transcript().to_string();
        let engine_hint = self.voice.status_hint().to_string();
        let elapsed = self.voice.elapsed_label();
        let muted = self.voice.is_muted();

        let (accent_col, bar_bg, bar_stroke, title_text) = match &phase {
            VoiceCallPhase::Listening => (
                Color32::from_rgb(16, 185, 129),
                if dark { Color32::from_rgb(20, 38, 36) } else { Color32::from_rgb(238, 250, 244) },
                if dark { Color32::from_rgb(30, 82, 66) } else { Color32::from_rgb(187, 238, 212) },
                "正在聆听，请直接说话…",
            ),
            VoiceCallPhase::Thinking => (
                Color32::from_rgb(245, 158, 11),
                if dark { Color32::from_rgb(42, 34, 22) } else { Color32::from_rgb(254, 249, 235) },
                if dark { Color32::from_rgb(92, 70, 32) } else { Color32::from_rgb(248, 224, 168) },
                "已识别，AI 思考中…",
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
                    let info_max_w = (ui.available_width() - 185.0).max(120.0);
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

                            if matches!(phase, VoiceCallPhase::Speaking) {
                                ui.add_space(6.0);
                                let skip_btn = egui::Button::new(
                                    egui::RichText::new("打断").size(11.5).color(accent_col),
                                )
                                .fill(sub_fill)
                                .stroke(egui::Stroke::new(1.0_f32, bar_stroke))
                                .corner_radius(11.0);
                                if ui
                                    .add_sized([48.0, 24.0], skip_btn)
                                    .on_hover_text("停止当前朗读并继续说话")
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    action_interrupt = true;
                                }
                            }
                        }
                    });
                });
            });

        if action_hangup {
            self.voice.stop();
        } else if action_retry {
            self.voice.start(vp_ctx.clone());
        } else if action_interrupt {
            self.voice.interrupt_speech();
        } else if action_mute {
            self.voice.toggle_mute();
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

    fn send(&mut self, ctx: egui::Context, settings: &crate::model::Settings) {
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
            sess.messages.push(ChatMsg {
                role: "user".into(),
                content: display_text,
                images: image_paths,
                created_at: msg_ts.clone(),
            });
            sess.messages.push(ChatMsg {
                role: "assistant".into(),
                content: String::new(),
                images: Vec::new(),
                created_at: msg_ts,
            });
        }
        self.save_sessions();

        let prof = self.dsh.active().cloned().unwrap_or_default();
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
        // 1:1 对齐 pet/chat/prompt.py 时间感知注入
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
        if self.voice.is_active() {
            self.voice.notify_ai_thinking();
            if !system_prompt.is_empty() {
                system_prompt.push_str("\n\n");
            }
            system_prompt.push_str(
                "【语音通话模式】用户正在与你进行实时语音通话，你的回复会被直接语音朗读。请尽量使用自然口语、简洁清晰地回答，避免大段表格或冗余 Markdown 符号。",
            );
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

        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let child_pid_slot = Arc::new(AtomicU32::new(0));
        self.stream_rx = Some(rx);
        self.cancel_flag = Some(cancel.clone());
        self.active_child_pid = Some(child_pid_slot.clone());

        std::thread::Builder::new()
            .name("daozai-pet-chat-stream".into())
            .spawn(move || {
                if prof.backend == "workbuddy" {
                    stream_workbuddy(
                        &prof,
                        &system_prompt,
                        &user_text,
                        &attached,
                        &cancel,
                        &child_pid_slot,
                        &tx,
                        &ctx,
                    );
                } else if prof.backend == "dsh" {
                    stream_dsh(
                        &prof,
                        &system_prompt,
                        &user_text,
                        &attached,
                        dsh_session_id.as_deref(),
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

#[allow(clippy::too_many_arguments)]
fn stream_workbuddy(
    prof: &DshProviderProfile,
    system_prompt: &str,
    user_text: &str,
    attached: &[PathBuf],
    cancel: &AtomicBool,
    child_pid_slot: &AtomicU32,
    tx: &mpsc::Sender<StreamEvent>,
    ctx: &egui::Context,
) {
    let (exe, mut args) = match resolve_workbuddy_cmd(&prof.workbuddy_bin) {
        Ok(v) => v,
        Err(e) => {
            let _ = tx.send(StreamEvent::Error(e));
            return;
        }
    };
    args.extend([
        "-p".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--include-partial-messages".into(),
        "--verbose".into(),
        "--permission-mode".into(),
        map_wb_permission(&prof.dsh_permission_mode).into(),
    ]);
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

    let mut cmd = Command::new(&exe);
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
            let _ = tx.send(StreamEvent::Error(format!("启动 WorkBuddy CLI 失败：{e}")));
            return;
        }
    };
    let child_pid = child.id();
    child_pid_slot.store(child_pid, Ordering::Release);
    if cancel.load(Ordering::Relaxed) {
        kill_process_tree(child_pid);
        let _ = child.kill();
        let _ = child.wait();
        child_pid_slot.store(0, Ordering::Release);
        return;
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
            if val.get("phase").and_then(|v| v.as_str()) == Some("turn_end")
                && val.pointer("/reason/kind").and_then(|v| v.as_str()) == Some("error")
            {
                let msg = val
                    .pointer("/reason/error/message")
                    .and_then(|v| v.as_str())
                    .or_else(|| val.pointer("/reason/message").and_then(|v| v.as_str()))
                    .unwrap_or("DeepSeek Harness 执行失败");
                return DshLineEvent::Error(msg.to_string());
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
    if prof.api_key.trim().is_empty() {
        Ok(format!("已检测到本机 DeepSeek Harness（{ver}），将使用 Harness 本机凭据"))
    } else {
        Ok(format!("已连接本机 DeepSeek Harness（{ver}）"))
    }
}

#[allow(clippy::too_many_arguments)]
fn run_dsh_once(
    exe: &Path,
    base_args: &[String],
    electron_node: bool,
    prof: &DshProviderProfile,
    system_prompt: &str,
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
    // 仅在新建会话时带入角色/系统提示词，避免续聊时重复拼接
    if resumed.is_none() && !system_prompt.trim().is_empty() {
        prompt_text.push_str("【角色与对话要求】\n");
        prompt_text.push_str(system_prompt.trim());
        prompt_text.push_str("\n\n");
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
    if !prof.api_key.trim().is_empty() {
        cmd.env("DEEPSEEK_API_KEY", prof.api_key.trim());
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
    prof: &DshProviderProfile,
    system_prompt: &str,
    user_text: &str,
    attached: &[PathBuf],
    session_id: Option<&str>,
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
    let (mut emitted, mut err_msg) = run_dsh_once(
        &exe,
        &base_args,
        electron_node,
        prof,
        system_prompt,
        user_text,
        attached,
        session_id,
        cancel,
        child_pid_slot,
        tx,
        ctx,
    );
    // 若复用的 session 正被其他写句柄占用或失效，自动新建一个 DSH session 无缝重试一次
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
            system_prompt,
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
    let filtered: Vec<&ChatMsg> = history
        .iter()
        .filter(|m| (m.role == "user" || m.role == "assistant") && !m.content.is_empty())
        .collect();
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

/// 尝试从 Windows 剪贴板读取截图（BMP/DIB）并存为临时 PNG，供 Ctrl+V 粘贴发图。
#[cfg(windows)]
fn try_paste_clipboard_image() -> Option<PathBuf> {
    let bytes: Vec<u8> = clipboard_win::get_clipboard(clipboard_win::formats::Bitmap).ok()?;
    let rgba = decode_bmp_to_rgba(&bytes)?;
    let home = std::env::var_os("USERPROFILE")?;
    let dir = PathBuf::from(home).join(".dsh-pet").join("workbuddy-images");
    let _ = std::fs::create_dir_all(&dir);
    let ts = chrono::Utc::now().timestamp_millis();
    let out = dir.join(format!("clip-{ts}.png"));
    rgba.save(&out).ok()?;
    Some(out)
}

#[cfg(windows)]
fn decode_bmp_to_rgba(bytes: &[u8]) -> Option<image::RgbaImage> {
    // clipboard_win::formats::Bitmap 返回完整 BMP（14 字节 BITMAPFILEHEADER + DIB）
    if bytes.len() < 54 || &bytes[0..2] != b"BM" {
        return None;
    }
    let pixel_offset = u32::from_le_bytes(bytes[10..14].try_into().ok()?) as usize;
    let width = i32::from_le_bytes(bytes[18..22].try_into().ok()?);
    let height_raw = i32::from_le_bytes(bytes[22..26].try_into().ok()?);
    let bpp = u16::from_le_bytes(bytes[28..30].try_into().ok()?);
    if width <= 0 || height_raw == 0 || (bpp != 24 && bpp != 32) {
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
    let mut out = image::RgbaImage::new(w, h);
    for y in 0..h {
        let src_y = if top_down { y } else { h - 1 - y } as usize;
        let row = &bytes[pixel_offset + src_y * row_stride..];
        for x in 0..w {
            let off = (x as usize) * bpp_bytes;
            let b = row[off];
            let g = row[off + 1];
            let r = row[off + 2];
            out.put_pixel(x, y, image::Rgba([r, g, b, 255]));
        }
    }
    Some(out)
}

#[cfg(not(windows))]
fn try_paste_clipboard_image() -> Option<PathBuf> {
    None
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
            DshLineEvent::Ignore
        );
        assert_eq!(
            parse_dsh_json_line(
                r#"{"type":"tool_call","callId":"c1","tool":"pwsh","input":{"description":"Get CPU info","command":"Get-CimInstance"}}"#
            ),
            DshLineEvent::Ignore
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
}
