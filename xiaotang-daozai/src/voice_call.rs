//! AI 对话语音通话模块（Windows 本地 `System.Speech` 实时语音识别 + 语音合成）。
//!
//! - 仅在开启语音通话时拉起单个无窗口后台辅助进程，通话结束或窗口关闭立即退出；
//! - 支持实时麦克风音量波形、说话过程实时字幕（Hypothesized）、静音、打断朗读与防回声暂停；
//! - 父进程退出时 stdin 自动 EOF，辅助进程随之安全退出，不留僵尸进程。

use eframe::egui;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum VoiceInputMode {
    /// 自由麦：Silero VAD 自动检测说话起止并发送。
    #[default]
    Vad,
    /// 按键说话：按住说话按钮录音，松开立即识别并发送（抗噪音/防回声）。
    PushToTalk,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum VoiceCallPhase {
    Off,
    Starting,
    Listening,
    Thinking,
    Speaking,
    Muted,
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceEvent {
    /// 级联模式（ASR -> Agent -> TTS）：识别到用户一句话，交给对话窗口发送给 Agent。
    Recognized(String),
    /// 端到端全双工模式：用户说出的完整话语（仅同步到聊天记录，不重复触发 Agent）。
    DuplexUserMessage(String),
    /// 端到端全双工模式：豆包实时语音模型回复的增量文本。
    DuplexAiDelta(String),
    /// 端到端全双工模式：豆包实时语音模型回复的最终完整文本。
    DuplexAiDone(String),
    /// 端到端全双工模式：模型触发 Function Calling 委托本机 WorkBuddy / DSH Agent 执行任务。
    DuplexToolCall { call_id: String, task: String },
    /// 端到端全双工模式：用户明确口头表达挂断/结束通话，自动挂断。
    DuplexExitRequested,
}

enum WorkerEvent {
    Ready(String),
    Status(String),
    Hypothesized(String),
    Recognized(String),
    DuplexUser(String),
    DuplexAiDelta(String),
    DuplexAiDone(String),
    DuplexSpeakStart,
    DuplexSpeakEnd,
    DuplexToolCall(String, String),
    DuplexExit,
    AudioLevel(f32),
    SpeakDone,
    Error(String),
    Exited,
}

const MAX_STREAM_SPOKEN_CHARS: usize = 480;

pub const DEFAULT_DOUBAO_SPEAKER: &str = "zh_female_vv_uranus_bigtts";

pub const DOUBAO_SPEAKERS: &[(&str, &str)] = &[
    ("zh_female_vv_uranus_bigtts", "Vivi 2.0 · 活泼亲切"),
    ("zh_female_xiaohe_uranus_bigtts", "小何 2.0 · 温柔知性"),
    ("zh_male_m191_uranus_bigtts", "云舟 2.0 · 沉稳自然"),
    ("zh_male_taocheng_uranus_bigtts", "小天 2.0 · 阳光清朗"),
];

const DOUBAO_KEYRING_SERVICE: &str = "Daozai.DoubaoVoice";
const DOUBAO_KEYRING_USER: &str = "api-key";

/// 从系统凭据管理器读取豆包语音 API Key（无凭据时回退环境变量 `DAOZAI_DOUBAO_API_KEY`）。
pub fn load_doubao_api_key() -> Option<String> {
    #[cfg(target_os = "linux")]
    if let Some(secret) = crate::linux_secrets::get(DOUBAO_KEYRING_SERVICE, DOUBAO_KEYRING_USER) {
        let trimmed = secret.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    #[cfg(windows)]
    if let Ok(entry) = keyring::Entry::new(DOUBAO_KEYRING_SERVICE, DOUBAO_KEYRING_USER) {
        if let Ok(secret) = entry.get_password() {
            let trimmed = secret.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    std::env::var("DAOZAI_DOUBAO_API_KEY")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 将豆包语音 API Key 安全存入系统凭据管理器（传空字符串表示清除）。
pub fn save_doubao_api_key(key: &str) -> Result<(), String> {
    let trimmed = key.trim();
    #[cfg(target_os = "linux")]
    {
        return if trimmed.is_empty() {
            crate::linux_secrets::delete(DOUBAO_KEYRING_SERVICE, DOUBAO_KEYRING_USER)
                .map_err(|e| format!("清除豆包 API Key 失败：{e}"))
        } else {
            crate::linux_secrets::set(DOUBAO_KEYRING_SERVICE, DOUBAO_KEYRING_USER, trimmed)
                .map_err(|e| format!("保存豆包 API Key 失败：{e}"))
        };
    }
    #[cfg(windows)]
    {
        let entry = keyring::Entry::new(DOUBAO_KEYRING_SERVICE, DOUBAO_KEYRING_USER)
            .map_err(|e| format!("无法打开 Windows 凭据管理器：{e}"))?;
        if trimmed.is_empty() {
            match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(e) => Err(format!("清除豆包 API Key 失败：{e}")),
            }
        } else {
            entry
                .set_password(trimmed)
                .map_err(|e| format!("保存豆包 API Key 失败：{e}"))
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = trimmed;
        Err("当前系统暂不支持安全保存 API Key".into())
    }
}

pub struct VoiceCallManager {
    phase: VoiceCallPhase,
    rx: Option<Receiver<WorkerEvent>>,
    stdin: Option<Arc<Mutex<ChildStdin>>>,
    child: Option<Arc<Mutex<Child>>>,
    ctx: Option<egui::Context>,
    /// 当前麦克风实时电平（0.0..=1.0），用于驱动声波动画。
    audio_level: f32,
    /// 说话过程中的实时识别预览文本。
    live_transcript: String,
    /// 最近一次识别或状态提示。
    status_hint: String,
    /// 通话开始时间（用于通话计时显示）。
    started_at: Option<Instant>,
    /// 用户是否手动静音。
    muted: bool,
    /// 当前是否等待 AI 完成回复。
    waiting_ai: bool,
    /// 拾音模式（自由麦 VAD / 按住说话 PTT）。
    input_mode: VoiceInputMode,
    /// 按住说话按钮当前是否处于按下状态。
    ptt_holding: bool,
    /// 流式按句播报缓冲与状态。
    stream_buf: String,
    stream_in_code: bool,
    stream_mentioned_code: bool,
    stream_spoken_chars: usize,
    stream_started: bool,
    stream_capped: bool,
    /// 当前后端是否支持流式按句协议（Python bridge 支持，旧 PS 兜底兼容单段）。
    neural_bridge: bool,
    /// 当前是否运行在豆包端到端全双工实时语音模式。
    duplex_mode: bool,
}

impl Default for VoiceCallManager {
    fn default() -> Self {
        Self {
            phase: VoiceCallPhase::Off,
            rx: None,
            stdin: None,
            child: None,
            ctx: None,
            audio_level: 0.0,
            live_transcript: String::new(),
            status_hint: String::new(),
            started_at: None,
            muted: false,
            waiting_ai: false,
            input_mode: VoiceInputMode::Vad,
            ptt_holding: false,
            stream_buf: String::new(),
            stream_in_code: false,
            stream_mentioned_code: false,
            stream_spoken_chars: 0,
            stream_started: false,
            stream_capped: false,
            neural_bridge: false,
            duplex_mode: false,
        }
    }
}

impl Drop for VoiceCallManager {
    fn drop(&mut self) {
        self.stop();
    }
}

impl VoiceCallManager {
    pub fn is_active(&self) -> bool {
        !matches!(self.phase, VoiceCallPhase::Off)
    }

    pub fn is_duplex(&self) -> bool {
        self.is_active() && self.duplex_mode
    }

    pub fn phase(&self) -> &VoiceCallPhase {
        &self.phase
    }

    pub fn audio_level(&self) -> f32 {
        self.audio_level
    }

    pub fn live_transcript(&self) -> &str {
        &self.live_transcript
    }

    pub fn status_hint(&self) -> &str {
        &self.status_hint
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    pub fn input_mode(&self) -> VoiceInputMode {
        self.input_mode
    }

    pub fn is_ptt_holding(&self) -> bool {
        self.ptt_holding
    }

    pub fn toggle_input_mode(&mut self) {
        if !self.is_active() {
            return;
        }
        self.ptt_holding = false;
        self.live_transcript.clear();
        self.audio_level = 0.0;
        self.input_mode = match self.input_mode {
            VoiceInputMode::Vad => VoiceInputMode::PushToTalk,
            VoiceInputMode::PushToTalk => VoiceInputMode::Vad,
        };
        match self.input_mode {
            VoiceInputMode::PushToTalk => {
                self.send_cmd("MODE:PTT");
                if matches!(self.phase, VoiceCallPhase::Muted) {
                    self.muted = false;
                    self.phase = VoiceCallPhase::Listening;
                }
            }
            VoiceInputMode::Vad => {
                self.send_cmd("MODE:VAD");
                if matches!(self.phase, VoiceCallPhase::Listening) && !self.muted {
                    self.send_cmd("RESUME");
                }
            }
        }
    }

    /// 按住说话（Push-to-Talk）按钮边沿触发：按下立刻打断播报并开始录音，松开立刻识别发送。
    pub fn set_ptt_holding(&mut self, holding: bool) {
        if !self.is_active() || self.input_mode != VoiceInputMode::PushToTalk {
            self.ptt_holding = false;
            return;
        }
        if holding == self.ptt_holding {
            return;
        }
        self.ptt_holding = holding;
        if holding {
            self.reset_stream_state();
            self.waiting_ai = false;
            self.muted = false;
            self.phase = VoiceCallPhase::Listening;
            self.live_transcript.clear();
            self.send_cmd("PTT_START");
        } else {
            self.audio_level = 0.0;
            self.send_cmd("PTT_END");
        }
    }

    fn reset_stream_state(&mut self) {
        self.stream_buf.clear();
        self.stream_in_code = false;
        self.stream_mentioned_code = false;
        self.stream_spoken_chars = 0;
        self.stream_started = false;
        self.stream_capped = false;
    }

    pub fn elapsed_label(&self) -> String {
        let secs = self
            .started_at
            .map(|t| t.elapsed().as_secs())
            .unwrap_or(0);
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }

    /// 开启语音通话。
    pub fn start(&mut self, ctx: egui::Context, engine: &str, speaker: &str, instructions: &str) {
        self.stop();
        self.ctx = Some(ctx.clone());
        self.phase = VoiceCallPhase::Starting;
        self.started_at = Some(Instant::now());
        self.muted = false;
        self.waiting_ai = false;
        self.audio_level = 0.0;
        self.live_transcript.clear();
        self.status_hint = "正在初始化麦克风与中文语音引擎…".into();

        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = (engine, speaker, instructions);
            self.phase = VoiceCallPhase::Error("当前平台暂不支持内置语音通话".into());
            return;
        }

        #[cfg(any(windows, target_os = "linux"))]
        {
            #[cfg(windows)]
            use std::os::windows::process::CommandExt;
            let doubao_key = if engine != "local" {
                load_doubao_api_key()
            } else {
                None
            };
            let use_doubao = engine != "local" && doubao_key.is_some();
            let use_duplex = use_doubao && engine == "doubao_duplex";
            let chosen_speaker = if speaker.trim().is_empty() {
                DEFAULT_DOUBAO_SPEAKER
            } else {
                speaker.trim()
            };

            let mut cmd = if let Some((py_exe, script, model_dir)) =
                resolve_neural_voice_bridge(use_doubao)
            {
                self.neural_bridge = true;
                self.duplex_mode = use_duplex;
                self.status_hint = if use_duplex {
                    "正在连接豆包端到端实时语音…".into()
                } else if use_doubao {
                    "正在连接豆包流式语音 2.0…".into()
                } else {
                    "正在加载 SenseVoice 流式语音引擎…".into()
                };
                let engine_env = if use_duplex {
                    "doubao_duplex"
                } else if use_doubao {
                    "doubao"
                } else {
                    "local"
                };
                let mut c = Command::new(py_exe);
                c.arg("-u")
                    .arg(script)
                    .arg(model_dir)
                    .env("PYTHONUTF8", "1")
                    .env("PYTHONIOENCODING", "utf-8")
                    .env("DAOZAI_VOICE_ENGINE", engine_env)
                    .env("DAOZAI_DOUBAO_SPEAKER", chosen_speaker);
                if let Some(key) = doubao_key {
                    c.env("DAOZAI_DOUBAO_API_KEY", key);
                } else {
                    c.env_remove("DAOZAI_DOUBAO_API_KEY");
                }
                if use_duplex && !instructions.trim().is_empty() {
                    let trimmed: String = instructions.trim().chars().take(1800).collect();
                    c.env("DAOZAI_DUPLEX_INSTRUCTIONS", trimmed);
                } else {
                    c.env_remove("DAOZAI_DUPLEX_INSTRUCTIONS");
                }
                c
            } else {
                #[cfg(windows)]
                {
                    self.neural_bridge = false;
                    self.duplex_mode = false;
                    let encoded = encode_powershell_utf16le(PS_VOICE_HELPER);
                    let mut c = Command::new("powershell.exe");
                    c.args([
                        "-NoProfile",
                        "-NonInteractive",
                        "-STA",
                        "-EncodedCommand",
                        &encoded,
                    ]);
                    c
                }
                #[cfg(not(windows))]
                {
                    self.phase = VoiceCallPhase::Error(
                        "未找到语音桥脚本或 Python 环境（请运行 scripts/install-ubuntu24-deps.sh --voice 或配置豆包 API Key）".into(),
                    );
                    return;
                }
            };
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            #[cfg(windows)]
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

            match cmd.spawn() {
                Ok(mut child) => {
                    let stdin = child.stdin.take();
                    let stdout = child.stdout.take();
                    let stderr = child.stderr.take();
                    let child_arc = Arc::new(Mutex::new(child));
                    self.child = Some(child_arc);
                    self.stdin = stdin.map(|s| Arc::new(Mutex::new(s)));

                    let (tx, rx) = mpsc::channel();
                    self.rx = Some(rx);

                    // 后台吸收 stderr，避免缓冲区写满阻塞；忽略 PowerShell 进度 CLIXML 噪音
                    if let Some(err_stream) = stderr {
                        let tx_err = tx.clone();
                        let ctx_err = ctx.clone();
                        std::thread::Builder::new()
                            .name("daozai-voice-stderr".into())
                            .spawn(move || {
                                let reader = BufReader::new(err_stream);
                                let mut lines = Vec::new();
                                for line in reader.lines().map_while(Result::ok) {
                                    let t = line.trim();
                                    if t.is_empty()
                                        || t.starts_with("#< CLIXML")
                                        || t.starts_with("<Objs ")
                                    {
                                        continue;
                                    }
                                    if lines.len() < 3 {
                                        lines.push(t.to_string());
                                    }
                                }
                                if !lines.is_empty() {
                                    let _ = tx_err.send(WorkerEvent::Error(lines.join(" ")));
                                    ctx_err.request_repaint();
                                }
                            })
                            .ok();
                    }

                    if let Some(out_stream) = stdout {
                        std::thread::Builder::new()
                            .name("daozai-voice-stdout".into())
                            .spawn(move || {
                                let reader = BufReader::new(out_stream);
                                for line in reader.lines().map_while(Result::ok) {
                                    let line = line.trim_end_matches(&['\r', '\n'][..]);
                                    if let Some(info) = line.strip_prefix("READY:") {
                                        let _ = tx.send(WorkerEvent::Ready(info.to_string()));
                                    } else if let Some(b64) = line.strip_prefix("STATUS:") {
                                        if let Some(msg) = decode_base64_utf8(b64) {
                                            let _ = tx.send(WorkerEvent::Status(msg));
                                        }
                                    } else if let Some(b64) = line.strip_prefix("HYP:") {
                                        if let Some(text) = decode_base64_utf8(b64) {
                                            let _ = tx.send(WorkerEvent::Hypothesized(text));
                                        }
                                    } else if let Some(b64) = line.strip_prefix("TEXT:") {
                                        if let Some(text) = decode_base64_utf8(b64) {
                                            let clean = text.trim().to_string();
                                            if !clean.is_empty() {
                                                let _ = tx.send(WorkerEvent::Recognized(clean));
                                            }
                                        }
                                    } else if let Some(b64) = line.strip_prefix("DUPLEX_USER:") {
                                        if let Some(text) = decode_base64_utf8(b64) {
                                            let clean = text.trim().to_string();
                                            if !clean.is_empty() {
                                                let _ = tx.send(WorkerEvent::DuplexUser(clean));
                                            }
                                        }
                                    } else if let Some(b64) = line.strip_prefix("DUPLEX_AI_DELTA:") {
                                        if let Some(text) = decode_base64_utf8(b64) {
                                            if !text.is_empty() {
                                                let _ = tx.send(WorkerEvent::DuplexAiDelta(text));
                                            }
                                        }
                                    } else if let Some(b64) = line.strip_prefix("DUPLEX_AI_DONE:") {
                                        if let Some(text) = decode_base64_utf8(b64) {
                                            let clean = text.trim().to_string();
                                            if !clean.is_empty() {
                                                let _ = tx.send(WorkerEvent::DuplexAiDone(clean));
                                            }
                                        }
                                    } else if line == "DUPLEX_SPEAK_START" {
                                        let _ = tx.send(WorkerEvent::DuplexSpeakStart);
                                    } else if line == "DUPLEX_SPEAK_END" {
                                        let _ = tx.send(WorkerEvent::DuplexSpeakEnd);
                                    } else if line == "DUPLEX_EXIT" {
                                        let _ = tx.send(WorkerEvent::DuplexExit);
                                    } else if let Some(rest) = line.strip_prefix("TOOL_CALL:") {
                                        if let Some((call_id, b64)) = rest.split_once(':') {
                                            if let Some(task) = decode_base64_utf8(b64) {
                                                let clean = task.trim().to_string();
                                                if !clean.is_empty() {
                                                    let _ = tx.send(WorkerEvent::DuplexToolCall(
                                                        call_id.to_string(),
                                                        clean,
                                                    ));
                                                }
                                            }
                                        }
                                    } else if let Some(lv) = line.strip_prefix("LVL:") {
                                        if let Ok(v) = lv.trim().parse::<f32>() {
                                            let _ = tx.send(WorkerEvent::AudioLevel((v / 100.0).clamp(0.0, 1.0)));
                                        }
                                    } else if line == "SPEAK_DONE" {
                                        let _ = tx.send(WorkerEvent::SpeakDone);
                                    } else if let Some(b64) = line.strip_prefix("ERR_B64:") {
                                        let msg = decode_base64_utf8(b64)
                                            .unwrap_or_else(|| "语音引擎异常".into());
                                        let _ = tx.send(WorkerEvent::Error(msg));
                                    } else if let Some(msg) = line.strip_prefix("ERR:") {
                                        let _ = tx.send(WorkerEvent::Error(msg.to_string()));
                                    }
                                    ctx.request_repaint();
                                }
                                let _ = tx.send(WorkerEvent::Exited);
                                ctx.request_repaint();
                            })
                            .ok();
                    }
                }
                Err(e) => {
                    self.phase = VoiceCallPhase::Error(format!("启动语音服务失败：{e}"));
                }
            }
        }
    }

    /// 结束语音通话并立即释放麦克风与朗读进程。
    pub fn stop(&mut self) {
        self.send_cmd("QUIT");
        self.stdin = None;
        self.rx = None;
        if let Some(child_arc) = self.child.take() {
            if let Ok(mut child) = child_arc.lock() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        self.phase = VoiceCallPhase::Off;
        self.audio_level = 0.0;
        self.live_transcript.clear();
        self.status_hint.clear();
        self.started_at = None;
        self.muted = false;
        self.waiting_ai = false;
        self.ptt_holding = false;
        self.neural_bridge = false;
        self.duplex_mode = false;
        self.reset_stream_state();
    }

    /// 切换静音。
    pub fn toggle_mute(&mut self) {
        if !self.is_active() {
            return;
        }
        self.muted = !self.muted;
        if self.muted {
            self.send_cmd("PAUSE");
            self.audio_level = 0.0;
            self.live_transcript.clear();
            if matches!(self.phase, VoiceCallPhase::Listening) {
                self.phase = VoiceCallPhase::Muted;
            }
        } else if matches!(self.phase, VoiceCallPhase::Muted) {
            self.phase = VoiceCallPhase::Listening;
            self.send_cmd("RESUME");
        }
    }

    /// 通知 AI 开始思考并准备接收流式文本（按句即时播报，首句延迟 ~1 秒）。
    pub fn begin_ai_stream(&mut self) {
        let was_speaking = self.stream_started || matches!(self.phase, VoiceCallPhase::Speaking);
        self.reset_stream_state();
        if was_speaking {
            self.send_cmd("STOP_SPEAK");
        }
        if self.duplex_mode {
            if !matches!(self.phase, VoiceCallPhase::Starting | VoiceCallPhase::Error(_)) {
                self.waiting_ai = true;
                self.phase = VoiceCallPhase::Thinking;
            }
            return;
        }
        self.notify_ai_thinking();
    }

    /// 端到端全双工模式：把本机 Agent（WorkBuddy / DSH）的执行结果返回给豆包实时语音模型，让它自然口语播报。
    pub fn send_tool_result(&mut self, call_id: &str, result: &str) {
        if !self.is_duplex() {
            return;
        }
        self.waiting_ai = false;
        let clean = sanitize_tool_result_for_duplex(result);
        let b64 = encode_base64(clean.as_bytes());
        self.send_cmd(&format!("TOOL_RESULT:{call_id}:{b64}"));
        if matches!(self.phase, VoiceCallPhase::Thinking) {
            self.phase = if self.muted && self.input_mode == VoiceInputMode::Vad {
                VoiceCallPhase::Muted
            } else {
                VoiceCallPhase::Listening
            };
        }
    }

    /// 端到端全双工模式：静默注入上下文提示（例如用户刚粘贴了图片，或手动发了文字消息）。
    pub fn send_duplex_context(&mut self, text: &str) {
        if !self.is_duplex() || text.trim().is_empty() {
            return;
        }
        let clipped: String = text.trim().chars().take(1800).collect();
        let b64 = encode_base64(clipped.as_bytes());
        self.send_cmd(&format!("DUPLEX_CONTEXT:{b64}"));
    }

    /// 端到端全双工模式：静默压制本轮纯语音模型盲猜回复（例如用户刚附了图片并问看图，改由本机视觉 Agent 回答）。
    pub fn send_duplex_silence_turn(&mut self) {
        if !self.is_duplex() {
            return;
        }
        self.waiting_ai = true;
        if !matches!(self.phase, VoiceCallPhase::Starting | VoiceCallPhase::Error(_)) {
            self.phase = VoiceCallPhase::Thinking;
        }
        self.send_cmd("DUPLEX_SILENCE_TURN");
    }

    /// 端到端全双工模式：让豆包实时语音用同一音色自然播报一段结果（例如刚分析完图片）。
    pub fn send_duplex_say(&mut self, raw_reply: &str) {
        if !self.is_duplex() {
            return;
        }
        self.waiting_ai = false;
        let spoken = sanitize_for_speech(raw_reply);
        if spoken.is_empty() {
            if matches!(self.phase, VoiceCallPhase::Thinking) {
                self.phase = VoiceCallPhase::Listening;
            }
            return;
        }
        let b64 = encode_base64(spoken.as_bytes());
        self.send_cmd(&format!("DUPLEX_SAY:{b64}"));
    }

    /// 通知 AI 开始思考（暂停麦克风拾音，避免误触发）。
    pub fn notify_ai_thinking(&mut self) {
        if !self.is_active() {
            return;
        }
        self.waiting_ai = true;
        self.ptt_holding = false;
        self.audio_level = 0.0;
        self.live_transcript.clear();
        if !matches!(self.phase, VoiceCallPhase::Starting | VoiceCallPhase::Error(_)) {
            self.phase = VoiceCallPhase::Thinking;
            self.send_cmd("PAUSE");
        }
    }

    /// 喂入 AI 流式输出增量：一旦出现完整句子立刻入队朗读，无需等全文结束。
    pub fn push_stream_delta(&mut self, delta: &str) {
        if !self.is_active()
            || self.duplex_mode
            || !self.neural_bridge
            || self.stream_capped
            || delta.is_empty()
        {
            return;
        }
        self.stream_buf.push_str(delta);
        while let Some(sentence) = self.pop_next_stream_sentence(false) {
            self.emit_stream_sentence(&sentence);
            if self.stream_capped {
                break;
            }
        }
    }

    /// AI 流式输出结束：冲刷剩余尾句并发出 `SPEAK_END`；若此前未触发过流式播报则退回整段播报。
    pub fn finish_stream_reply(&mut self, full_reply: &str) {
        if !self.is_active() || self.duplex_mode {
            return;
        }
        self.waiting_ai = false;
        if !self.neural_bridge {
            self.speak_reply(full_reply);
            return;
        }
        if !self.stream_capped {
            while let Some(sentence) = self.pop_next_stream_sentence(true) {
                self.emit_stream_sentence(&sentence);
                if self.stream_capped {
                    break;
                }
            }
        }
        let started = self.stream_started;
        self.reset_stream_state();
        if started {
            self.send_cmd("SPEAK_END");
        } else {
            self.speak_reply(full_reply);
        }
    }

    /// 取消或出错时重置流式播报状态并恢复聆听。
    pub fn cancel_ai_stream(&mut self) {
        if !self.is_active() {
            return;
        }
        self.waiting_ai = false;
        let had_speech = self.stream_started || matches!(self.phase, VoiceCallPhase::Speaking);
        self.reset_stream_state();
        if had_speech {
            self.send_cmd("STOP_SPEAK");
        }
        self.resume_listening_if_unmuted();
    }

    fn emit_stream_sentence(&mut self, sentence: &str) {
        let mut to_say = sentence.trim().to_string();
        if to_say.is_empty() {
            return;
        }
        let n = to_say.chars().count();
        if self.stream_spoken_chars + n > MAX_STREAM_SPOKEN_CHARS {
            self.stream_capped = true;
            if self.stream_spoken_chars == 0 {
                let truncated: String = to_say.chars().take(MAX_STREAM_SPOKEN_CHARS).collect();
                to_say = format!("{truncated}…其余内容请查看屏幕。");
            } else {
                to_say = "其余内容请查看屏幕。".into();
            }
        }
        self.stream_spoken_chars += to_say.chars().count();
        if !self.stream_started {
            self.stream_started = true;
            self.waiting_ai = false;
            self.phase = VoiceCallPhase::Speaking;
            self.audio_level = 0.0;
            self.live_transcript.clear();
            self.send_cmd("STOP_SPEAK");
        }
        let b64 = encode_base64(to_say.as_bytes());
        self.send_cmd(&format!("SPEAK_CHUNK:{b64}"));
    }

    fn pop_next_stream_sentence(&mut self, flush_all: bool) -> Option<String> {
        loop {
            if self.stream_buf.is_empty() {
                return None;
            }
            if self.stream_in_code {
                if let Some(end_idx) = self.stream_buf.find("```") {
                    let after = end_idx + 3;
                    self.stream_buf.drain(..after);
                    self.stream_in_code = false;
                    continue;
                }
                if flush_all {
                    self.stream_buf.clear();
                } else if self.stream_buf.len() > 3 {
                    let keep = self.stream_buf.len() - 3;
                    let cut = self.stream_buf.floor_char_boundary(keep);
                    self.stream_buf.drain(..cut);
                }
                return None;
            }

            let code_limit = self.stream_buf.find("```");
            if code_limit == Some(0) {
                self.stream_buf.drain(..3);
                // 跳过代码语言标识行
                if let Some(nl) = self.stream_buf.find('\n') {
                    self.stream_buf.drain(..=nl);
                }
                self.stream_in_code = true;
                if !self.stream_mentioned_code {
                    self.stream_mentioned_code = true;
                    return Some("代码内容请看屏幕。".into());
                }
                continue;
            }

            let scan_slice = match code_limit {
                Some(limit) => &self.stream_buf[..limit],
                None => self.stream_buf.as_str(),
            };

            // 查找硬句末标点（累计至少 4 个有效字符才切句，避免把「1.」切碎）
            let mut split_at: Option<usize> = None;
            let mut valid_chars = 0usize;
            for (idx, ch) in scan_slice.char_indices() {
                if !ch.is_whitespace() && !matches!(ch, '*' | '#' | '`' | '>' | '-') {
                    valid_chars += 1;
                }
                let is_hard = matches!(ch, '。' | '！' | '？' | '!' | '?' | '；' | ';' | '\n');
                if is_hard && valid_chars >= 4 {
                    split_at = Some(idx + ch.len_utf8());
                    break;
                }
                let is_soft = matches!(ch, '，' | ',' | '：' | ':');
                if is_soft && valid_chars >= 28 {
                    split_at = Some(idx + ch.len_utf8());
                    break;
                }
            }

            if split_at.is_none() {
                if let Some(limit) = code_limit {
                    split_at = Some(limit);
                } else if !flush_all && scan_slice.chars().count() >= 64 {
                    // 没有标点的超长文本也按 64 字符强制切句，避免首句卡住
                    if let Some((idx, ch)) = scan_slice.char_indices().nth(63) {
                        split_at = Some(idx + ch.len_utf8());
                    }
                }
            }

            let cut = match split_at {
                Some(i) => i,
                None if flush_all => self.stream_buf.len(),
                None => return None,
            };
            let raw: String = self.stream_buf.drain(..cut).collect();
            let clean = sanitize_stream_piece(&raw);
            if !clean.is_empty() {
                return Some(clean);
            }
        }
    }

    /// 朗读 AI 回复文本（自动清洗 Markdown 符号与冗长代码块）。
    pub fn speak_reply(&mut self, raw_reply: &str) {
        if !self.is_active() {
            return;
        }
        self.waiting_ai = false;
        self.reset_stream_state();
        let spoken = sanitize_for_speech(raw_reply);
        if spoken.is_empty() {
            self.resume_listening_if_unmuted();
            return;
        }
        self.phase = VoiceCallPhase::Speaking;
        self.audio_level = 0.0;
        self.live_transcript.clear();
        let b64 = encode_base64(spoken.as_bytes());
        self.send_cmd(&format!("SPEAK:{b64}"));
    }

    /// 立即打断当前朗读并恢复聆听。
    pub fn interrupt_speech(&mut self) {
        if !self.is_active() {
            return;
        }
        self.reset_stream_state();
        self.send_cmd("STOP_SPEAK");
        self.resume_listening_if_unmuted();
    }

    /// 每帧轮询语音事件（同时支持级联流式与端到端全双工 + Function Calling 委托）。
    pub fn poll_events(&mut self, ai_busy: bool) -> Vec<VoiceEvent> {
        if !self.is_active() {
            return Vec::new();
        }

        // 若 AI 曾处于思考状态，但已结束且没有触发 speak_reply（例如出错或手动停止）
        if self.waiting_ai && !ai_busy && matches!(self.phase, VoiceCallPhase::Thinking) {
            self.waiting_ai = false;
            if self.duplex_mode {
                self.phase = if self.muted && self.input_mode == VoiceInputMode::Vad {
                    VoiceCallPhase::Muted
                } else {
                    VoiceCallPhase::Listening
                };
            } else {
                self.resume_listening_if_unmuted();
            }
        }

        let mut out_events: Vec<VoiceEvent> = Vec::new();
        let mut events = Vec::new();
        if let Some(rx) = &self.rx {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }

        for ev in events {
            match ev {
                WorkerEvent::Ready(info) => {
                    if !info.contains("端到端") {
                        self.duplex_mode = false;
                    }
                    self.status_hint = info;
                    match self.input_mode {
                        VoiceInputMode::PushToTalk => self.send_cmd("MODE:PTT"),
                        VoiceInputMode::Vad => self.send_cmd("MODE:VAD"),
                    }
                    if self.muted && self.input_mode == VoiceInputMode::Vad {
                        self.phase = VoiceCallPhase::Muted;
                        self.send_cmd("PAUSE");
                    } else if ai_busy {
                        self.waiting_ai = true;
                        if !matches!(self.phase, VoiceCallPhase::Speaking) {
                            self.phase = VoiceCallPhase::Thinking;
                        }
                    } else {
                        self.phase = VoiceCallPhase::Listening;
                        if self.input_mode == VoiceInputMode::Vad {
                            self.send_cmd("RESUME");
                        }
                    }
                }
                WorkerEvent::Status(msg) => {
                    self.status_hint = msg;
                }
                WorkerEvent::Hypothesized(text) => {
                    if matches!(self.phase, VoiceCallPhase::Listening | VoiceCallPhase::Speaking) {
                        self.live_transcript = text;
                    }
                }
                WorkerEvent::Recognized(text) => {
                    self.live_transcript.clear();
                    self.ptt_holding = false;
                    let allow = match self.input_mode {
                        VoiceInputMode::Vad => matches!(self.phase, VoiceCallPhase::Listening) && !ai_busy && !self.muted,
                        VoiceInputMode::PushToTalk => !ai_busy && !matches!(self.phase, VoiceCallPhase::Off | VoiceCallPhase::Error(_)),
                    };
                    if allow {
                        self.waiting_ai = true;
                        self.phase = VoiceCallPhase::Thinking;
                        self.audio_level = 0.0;
                        self.send_cmd("PAUSE");
                        out_events.push(VoiceEvent::Recognized(text));
                    }
                }
                WorkerEvent::DuplexUser(text) => {
                    self.live_transcript.clear();
                    self.ptt_holding = false;
                    out_events.push(VoiceEvent::DuplexUserMessage(text));
                }
                WorkerEvent::DuplexAiDelta(delta) => {
                    out_events.push(VoiceEvent::DuplexAiDelta(delta));
                }
                WorkerEvent::DuplexAiDone(text) => {
                    out_events.push(VoiceEvent::DuplexAiDone(text));
                }
                WorkerEvent::DuplexSpeakStart => {
                    if !matches!(self.phase, VoiceCallPhase::Off | VoiceCallPhase::Error(_)) {
                        self.phase = VoiceCallPhase::Speaking;
                    }
                }
                WorkerEvent::DuplexSpeakEnd => {
                    if matches!(self.phase, VoiceCallPhase::Speaking) {
                        self.phase = if self.muted && self.input_mode == VoiceInputMode::Vad {
                            VoiceCallPhase::Muted
                        } else if self.waiting_ai {
                            VoiceCallPhase::Thinking
                        } else {
                            VoiceCallPhase::Listening
                        };
                    }
                }
                WorkerEvent::DuplexToolCall(call_id, task) => {
                    self.waiting_ai = true;
                    self.phase = VoiceCallPhase::Thinking;
                    out_events.push(VoiceEvent::DuplexToolCall { call_id, task });
                }
                WorkerEvent::DuplexExit => {
                    out_events.push(VoiceEvent::DuplexExitRequested);
                }
                WorkerEvent::AudioLevel(lv) => {
                    // 平滑包络，避免动画抖动
                    self.audio_level = self.audio_level * 0.45 + lv * 0.55;
                }
                WorkerEvent::SpeakDone => {
                    if matches!(self.phase, VoiceCallPhase::Speaking) {
                        self.resume_listening_if_unmuted();
                    }
                }
                WorkerEvent::Error(err) => {
                    if !matches!(self.phase, VoiceCallPhase::Off) {
                        self.phase = VoiceCallPhase::Error(err);
                    }
                }
                WorkerEvent::Exited => {
                    if !matches!(self.phase, VoiceCallPhase::Off | VoiceCallPhase::Error(_)) {
                        self.phase = VoiceCallPhase::Error("语音服务已退出，请重新开启".into());
                    }
                    self.rx = None;
                    self.stdin = None;
                }
            }
        }

        out_events
    }

    fn resume_listening_if_unmuted(&mut self) {
        if matches!(self.phase, VoiceCallPhase::Off | VoiceCallPhase::Error(_)) {
            return;
        }
        if self.input_mode == VoiceInputMode::PushToTalk {
            self.phase = VoiceCallPhase::Listening;
            self.send_cmd("PAUSE");
        } else if self.muted {
            self.phase = VoiceCallPhase::Muted;
            self.send_cmd("PAUSE");
        } else {
            self.phase = VoiceCallPhase::Listening;
            self.send_cmd("RESUME");
        }
    }

    fn send_cmd(&mut self, line: &str) {
        if let Some(stdin_arc) = &self.stdin {
            if let Ok(mut guard) = stdin_arc.lock() {
                let _ = writeln!(guard, "{line}");
                let _ = guard.flush();
            }
        }
    }
}

fn sanitize_tool_result_for_duplex(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "任务已执行完成，但未返回文本内容。".into();
    }
    let count = trimmed.chars().count();
    if count <= 1800 {
        format!("【以下为本机 Agent 的真实执行结果，请忠实、简洁地用口语向用户转述核心内容，不要编造结果】\n{trimmed}")
    } else {
        let head: String = trimmed.chars().take(1800).collect();
        format!(
            "【以下为本机 Agent 的真实执行结果（已截断，完整内容已在聊天窗口展示），请忠实、简洁地用口语总结核心结果】\n{head}…"
        )
    }
}

fn sanitize_stream_piece(raw: &str) -> String {
    let mut parts = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('|') && trimmed.chars().all(|c| "| -:".contains(c)) {
            continue;
        }
        let cleaned = strip_inline_markdown(trimmed);
        let cleaned = cleaned.trim();
        if !cleaned.is_empty() {
            parts.push(cleaned.to_string());
        }
    }
    parts.join("，")
}

/// 清洗 Markdown 语法与冗长代码块，让语音朗读自然流畅。
pub fn sanitize_for_speech(input: &str) -> String {
    let mut out = String::with_capacity(input.len().min(600));
    let mut in_code_block = false;
    let mut mentioned_code = false;

    for line in input.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_code_block = !in_code_block;
            if in_code_block && !mentioned_code {
                if !out.is_empty() && !out.ends_with('。') {
                    out.push('，');
                }
                out.push_str("代码内容请看屏幕。");
                mentioned_code = true;
            }
            continue;
        }
        if in_code_block {
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        // 跳过 Markdown 表格分隔行
        if trimmed.starts_with('|') && trimmed.chars().all(|c| "| -:".contains(c)) {
            continue;
        }

        let cleaned = strip_inline_markdown(trimmed);
        let cleaned = cleaned.trim();
        if cleaned.is_empty() {
            continue;
        }
        if !out.is_empty() {
            let last = out.chars().last().unwrap_or(' ');
            if !"。！？!?；;…".contains(last) {
                out.push('，');
            }
        }
        out.push_str(cleaned);
        if out.chars().count() >= 360 {
            out.push_str("…其余内容请查看屏幕。");
            break;
        }
    }

    out.trim().to_string()
}

fn strip_inline_markdown(s: &str) -> String {
    // 去掉标题井号、列表符号与引用符
    let mut text = s
        .trim_start_matches(|c: char| "#>-*• ".contains(c))
        .to_string();
    // [链接文字](url) -> 链接文字
    while let Some(open_b) = text.find('[') {
        let Some(close_b) = text[open_b..].find("](").map(|i| open_b + i) else {
            break;
        };
        let Some(close_p) = text[close_b + 2..].find(')').map(|i| close_b + 2 + i) else {
            break;
        };
        let label = text[open_b + 1..close_b].to_string();
        text.replace_range(open_b..=close_p, &label);
    }
    // 去掉常见 Markdown 符号
    let mut res = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '*' | '`' | '~' | '|' | '_') {
            continue;
        }
        res.push(ch);
    }
    res
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn decode_base64_utf8(input: &str) -> Option<String> {
    let mut buf = Vec::with_capacity(input.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' => continue,
            _ => return None,
        };
        acc = (acc << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            buf.push(((acc >> bits) & 0xff) as u8);
        }
    }
    String::from_utf8(buf).ok()
}

#[cfg(any(windows, target_os = "linux"))]
fn resolve_neural_voice_bridge(allow_without_local_models: bool) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let mut base_dirs: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            base_dirs.push(dir.to_path_buf());
            if let Some(p1) = dir.parent() {
                base_dirs.push(p1.to_path_buf());
                if let Some(p2) = p1.parent() {
                    base_dirs.push(p2.to_path_buf());
                    if let Some(p3) = p2.parent() {
                        base_dirs.push(p3.to_path_buf());
                    }
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        base_dirs.push(cwd.clone());
        if let Some(p) = cwd.parent() {
            base_dirs.push(p.to_path_buf());
        }
    }
    #[cfg(windows)]
    {
        base_dirs.push(PathBuf::from(r"G:\dsh_codex\xiaotang-daozai"));
        base_dirs.push(PathBuf::from(r"G:\dsh_codex"));
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home);
            base_dirs.push(h.join(".local/share/daozai"));
            base_dirs.push(h.join(".config/daozai"));
        }
    }

    let mut script_found: Option<PathBuf> = None;
    let mut model_dir_found: Option<PathBuf> = None;
    for d in &base_dirs {
        if script_found.is_none() {
            for cand in [
                d.join("assets").join("voice_bridge.py"),
                d.join("voice_bridge.py"),
            ] {
                if cand.is_file() {
                    script_found = Some(cand);
                    break;
                }
            }
        }
        if model_dir_found.is_none() {
            for cand in [
                d.join("assets").join("voice-models"),
                d.join("voice-models"),
            ] {
                let sv_int8 = cand.join("sense-voice").join("model.int8.onnx");
                let sv_fp32 = cand.join("sense-voice").join("model.onnx");
                let vad = cand.join("silero_vad.onnx");
                if (sv_int8.is_file() || sv_fp32.is_file()) && vad.is_file() {
                    model_dir_found = Some(cand);
                    break;
                }
            }
        }
    }

    let script = script_found?;
    let model_dir = match model_dir_found {
        Some(dir) => dir,
        None if allow_without_local_models => script
            .parent()
            .map(|p| p.join("voice-models"))
            .unwrap_or_else(|| PathBuf::from(".")),
        None => return None,
    };

    let mut py_cands: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        for d in &base_dirs {
            py_cands.push(d.join(".venv").join("Scripts").join("python.exe"));
            py_cands.push(d.join("dsh_codex").join(".venv").join("Scripts").join("python.exe"));
        }
        py_cands.push(PathBuf::from(r"G:\dsh_codex\dsh_codex\.venv\Scripts\python.exe"));
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(custom) = std::env::var("DAOZAI_VOICE_PYTHON") {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                py_cands.push(PathBuf::from(trimmed));
            }
        }
        for d in &base_dirs {
            py_cands.push(d.join(".venv").join("bin").join("python3"));
            py_cands.push(d.join(".venv").join("bin").join("python"));
        }
        if let Ok(path_env) = std::env::var("PATH") {
            for dir in std::env::split_paths(&path_env) {
                py_cands.push(dir.join("python3"));
            }
        }
    }

    let py_exe = py_cands.into_iter().find(|p| p.is_file())?;
    Some((py_exe, script, model_dir))
}

#[cfg(windows)]
fn encode_powershell_utf16le(script: &str) -> String {
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    encode_base64(&bytes)
}

/// 单进程 Windows 语音通话辅助脚本：内嵌 C# 类驱动 `System.Speech` 异步 STT + TTS。
#[cfg(windows)]
const PS_VOICE_HELPER: &str = r#"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::InputEncoding = [System.Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$OutputEncoding = [System.Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName System.Speech

$src = @"
using System;
using System.Globalization;
using System.Linq;
using System.Speech.Recognition;
using System.Speech.Synthesis;
using System.Text;

public static class DaozaiVoiceBridge {
    private static readonly object OutLock = new object();
    private static SpeechRecognitionEngine _rec;
    private static SpeechSynthesizer _tts;
    private static volatile bool _listening = false;
    private static volatile bool _pendingResume = false;
    private static long _lastLvlTick = 0;

    private static void Emit(string line) {
        lock (OutLock) {
            Console.WriteLine(line);
            Console.Out.Flush();
        }
    }

    private static string ToB64(string text) {
        return Convert.ToBase64String(Encoding.UTF8.GetBytes(text ?? ""));
    }

    public static void Run() {
        try {
            var installed = SpeechRecognitionEngine.InstalledRecognizers();
            RecognizerInfo chosen = null;
            foreach (var ri in installed) {
                if (ri.Culture.Name.StartsWith("zh", StringComparison.OrdinalIgnoreCase)) {
                    chosen = ri;
                    break;
                }
            }
            if (chosen == null && installed.Count > 0) {
                chosen = installed[0];
            }
            if (chosen == null) {
                Emit("ERR_B64:" + ToB64("系统未安装 Windows 语音识别引擎（请在系统设置中添加中文语音包）"));
                return;
            }

            _rec = new SpeechRecognitionEngine(chosen);
            _rec.LoadGrammar(new DictationGrammar());
            _rec.InitialSilenceTimeout = TimeSpan.FromSeconds(0);
            _rec.BabbleTimeout = TimeSpan.FromSeconds(0);
            _rec.EndSilenceTimeout = TimeSpan.FromMilliseconds(750);
            _rec.EndSilenceTimeoutAmbiguous = TimeSpan.FromMilliseconds(1050);

            try {
                _rec.SetInputToDefaultAudioDevice();
            } catch (Exception ex) {
                Emit("ERR_B64:" + ToB64("无法访问默认麦克风，请检查麦克风连接与系统隐私权限：" + ex.Message));
                return;
            }

            _rec.SpeechHypothesized += (s, e) => {
                if (!_listening || e.Result == null) return;
                var txt = (e.Result.Text ?? "").Trim();
                if (txt.Length > 0) Emit("HYP:" + ToB64(txt));
            };
            _rec.SpeechRecognized += (s, e) => {
                if (!_listening || e.Result == null) return;
                var txt = (e.Result.Text ?? "").Trim();
                if (txt.Length > 0) Emit("TEXT:" + ToB64(txt));
            };
            _rec.AudioLevelUpdated += (s, e) => {
                if (!_listening) return;
                long now = Environment.TickCount;
                if (now - _lastLvlTick >= 65) {
                    _lastLvlTick = now;
                    Emit("LVL:" + e.AudioLevel.ToString());
                }
            };
            _rec.RecognizeCompleted += (s, e) => {
                if (_pendingResume && _listening) {
                    _pendingResume = false;
                    try { _rec.RecognizeAsync(RecognizeMode.Multiple); } catch { }
                }
            };

            _tts = new SpeechSynthesizer();
            try {
                _tts.SetOutputToDefaultAudioDevice();
                var zhVoice = _tts.GetInstalledVoices()
                    .FirstOrDefault(v => v.Enabled && v.VoiceInfo.Culture.Name.StartsWith("zh", StringComparison.OrdinalIgnoreCase));
                if (zhVoice != null) {
                    _tts.SelectVoice(zhVoice.VoiceInfo.Name);
                }
                _tts.Rate = 1;
            } catch { }
            _tts.SpeakCompleted += (s, e) => {
                if (!e.Cancelled) {
                    Emit("SPEAK_DONE");
                }
            };

            Emit("READY:" + chosen.Culture.Name);

            string cmd;
            while ((cmd = Console.ReadLine()) != null) {
                cmd = cmd.Trim();
                if (cmd == "QUIT") {
                    break;
                } else if (cmd == "RESUME") {
                    if (!_listening) {
                        _listening = true;
                        _pendingResume = false;
                        try {
                            _rec.RecognizeAsync(RecognizeMode.Multiple);
                        } catch (InvalidOperationException) {
                            _pendingResume = true;
                        } catch { }
                    }
                } else if (cmd == "PAUSE") {
                    _pendingResume = false;
                    if (_listening) {
                        _listening = false;
                        try { _rec.RecognizeAsyncCancel(); } catch { }
                    }
                } else if (cmd.StartsWith("SPEAK:")) {
                    _pendingResume = false;
                    if (_listening) {
                        _listening = false;
                        try { _rec.RecognizeAsyncCancel(); } catch { }
                    }
                    try {
                        var bytes = Convert.FromBase64String(cmd.Substring(6));
                        var txt = Encoding.UTF8.GetString(bytes);
                        _tts.SpeakAsyncCancelAll();
                        _tts.SpeakAsync(txt);
                    } catch {
                        Emit("SPEAK_DONE");
                    }
                } else if (cmd == "STOP_SPEAK") {
                    try { _tts.SpeakAsyncCancelAll(); } catch { }
                }
            }
        } catch (Exception ex) {
            Emit("ERR_B64:" + ToB64("语音通话异常：" + ex.Message));
        } finally {
            try { if (_tts != null) { _tts.SpeakAsyncCancelAll(); _tts.Dispose(); } } catch { }
            try { if (_rec != null) { _rec.RecognizeAsyncCancel(); _rec.Dispose(); } } catch { }
        }
    }
}
"@

Add-Type -TypeDefinition $src -ReferencedAssemblies System.Speech, System.Core
[DaozaiVoiceBridge]::Run()
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_chunker_emits_sentences_incrementally_and_skips_code_blocks() {
        let mut mgr = VoiceCallManager::default();
        mgr.phase = VoiceCallPhase::Thinking;
        mgr.neural_bridge = true;

        mgr.stream_buf.push_str("你好，这是第一句。接下来看一段代码：\n```rust\nfn main() { println!(\"hi\"); }\n```\n总结一下！");
        let mut out = Vec::new();
        while let Some(s) = mgr.pop_next_stream_sentence(false) {
            out.push(s);
        }
        while let Some(s) = mgr.pop_next_stream_sentence(true) {
            out.push(s);
        }
        assert_eq!(
            out,
            vec![
                "你好，这是第一句。".to_string(),
                "接下来看一段代码：".to_string(),
                "代码内容请看屏幕。".to_string(),
                "总结一下！".to_string(),
            ]
        );
    }

    #[test]
    fn stream_chunker_handles_split_code_fence_across_deltas() {
        let mut mgr = VoiceCallManager::default();
        mgr.phase = VoiceCallPhase::Thinking;
        mgr.neural_bridge = true;

        let mut out = Vec::new();
        for piece in ["先说结论！\n``", "`python\nprint(1)\n``", "`\n收尾完成。"] {
            mgr.stream_buf.push_str(piece);
            while let Some(s) = mgr.pop_next_stream_sentence(false) {
                out.push(s);
            }
        }
        while let Some(s) = mgr.pop_next_stream_sentence(true) {
            out.push(s);
        }
        assert!(out.contains(&"先说结论！".to_string()));
        assert!(out.contains(&"代码内容请看屏幕。".to_string()));
        assert!(out.contains(&"收尾完成。".to_string()));
        assert!(!out.iter().any(|s| s.contains("print(1)")), "代码块内容不应被朗读：{out:?}");
    }
}
