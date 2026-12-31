//! WorkBuddy 风格极简 AI 对话窗口 + 1:1 直连原版 `dsh_codex` AI 配置（`%APPDATA%\dsh-pet-standalone\config.json`）：
//! - 直接读写原版 `chat.providers` / `chat.active_provider` / `chat.default_system_prompt` / `chat.web_search`；
//! - 原生支持 4 种后端：`WorkBuddy`（直调本机 WorkBuddy / CodeBuddy CLI 流式输出）、`DSH Agent`、`Antigravity`（直调本机 `agy` CLI 双向 `stream-json`）、`OpenAI 兼容 API`；
//! - 极简居中欢迎态（`{角色名}, 我帮你` + 右上角探头桌宠 + 悬浮圆角大输入框）+ 实时 SSE / CLI stream-json 流式对话。

mod config;
mod sessions;
mod ui;
mod composer;
mod pickers;
mod voice_bar;
mod widgets;
mod attachments;
mod workbuddy;
mod workbuddy_worker;
mod workbuddy_models;
mod context;
mod tool_status;
mod process;
mod vision;
mod antigravity;
mod antigravity_worker;
mod dsh;
mod dsh_worker;
mod openai;
#[cfg(test)]
mod dsh_tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use eframe::egui::{self, TextureHandle};

use antigravity::{
    fetch_antigravity_models_blocking, test_antigravity_blocking, stream_antigravity,
};
use antigravity_worker::{AntigravityWorker, prewarm_antigravity_worker};
use attachments::is_image_path;
pub use config::{
    AI_PROVIDER_PRESETS, WORKBUDDY_MODEL_PRESETS, DSH_MODEL_PRESETS, ANTIGRAVITY_MODEL_PRESETS,
    AntigravityModel, antigravity_model_display_label, WHALE_MAID_PERSONA_PROMPT,
    DshProviderProfile, WorkBuddyModel, DshChatStore, import_from_dsh_codex,
};
use config::ROLEPLAY_GUIDE;
use dsh::{is_dsh_session_lock_or_invalid_error, test_dsh_blocking, stream_dsh};
use dsh_worker::{DshSdkWorker, prewarm_dsh_sdk_worker};
use openai::{test_connection_blocking, stream_openai_compatible};
use process::kill_process_tree;
pub use sessions::{ChatMsg, ChatSession};
use vision::run_parallel_vision_blocking;
pub use workbuddy::read_workbuddy_login_user;
use workbuddy::{test_workbuddy_blocking, stream_workbuddy};
use workbuddy_worker::{WorkBuddyWorker, prewarm_workbuddy_worker};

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
