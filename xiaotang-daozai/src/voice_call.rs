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

enum WorkerEvent {
    Ready(String),
    Hypothesized(String),
    Recognized(String),
    AudioLevel(f32),
    SpeakDone,
    Error(String),
    Exited,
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

    pub fn elapsed_label(&self) -> String {
        let secs = self
            .started_at
            .map(|t| t.elapsed().as_secs())
            .unwrap_or(0);
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }

    /// 开启语音通话。
    pub fn start(&mut self, ctx: egui::Context) {
        self.stop();
        self.ctx = Some(ctx.clone());
        self.phase = VoiceCallPhase::Starting;
        self.started_at = Some(Instant::now());
        self.muted = false;
        self.waiting_ai = false;
        self.audio_level = 0.0;
        self.live_transcript.clear();
        self.status_hint = "正在初始化麦克风与中文语音引擎…".into();

        #[cfg(not(windows))]
        {
            self.phase = VoiceCallPhase::Error("当前平台暂不支持内置语音通话".into());
            return;
        }

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut cmd = if let Some((py_exe, script, model_dir)) = resolve_neural_voice_bridge() {
                self.status_hint = "正在加载 SenseVoice 高精度语音模型…".into();
                let mut c = Command::new(py_exe);
                c.arg("-u")
                    .arg(script)
                    .arg(model_dir)
                    .env("PYTHONUTF8", "1")
                    .env("PYTHONIOENCODING", "utf-8");
                c
            } else {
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
            };
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .creation_flags(0x0800_0000); // CREATE_NO_WINDOW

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

    /// 通知 AI 开始思考（暂停麦克风拾音，避免误触发）。
    pub fn notify_ai_thinking(&mut self) {
        if !self.is_active() {
            return;
        }
        self.waiting_ai = true;
        self.audio_level = 0.0;
        self.live_transcript.clear();
        if !matches!(self.phase, VoiceCallPhase::Starting | VoiceCallPhase::Error(_)) {
            self.phase = VoiceCallPhase::Thinking;
            self.send_cmd("PAUSE");
        }
    }

    /// 朗读 AI 回复文本（自动清洗 Markdown 符号与冗长代码块）。
    pub fn speak_reply(&mut self, raw_reply: &str) {
        if !self.is_active() {
            return;
        }
        self.waiting_ai = false;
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
        self.send_cmd("STOP_SPEAK");
        self.resume_listening_if_unmuted();
    }

    /// 每帧轮询语音事件；若识别到完整用户语句则返回 `Some(text)` 供对话窗口自动发送。
    pub fn poll(&mut self, ai_busy: bool) -> Option<String> {
        if !self.is_active() {
            return None;
        }

        // 若 AI 曾处于思考状态，但已结束且没有触发 speak_reply（例如出错或手动停止）
        if self.waiting_ai && !ai_busy && matches!(self.phase, VoiceCallPhase::Thinking) {
            self.waiting_ai = false;
            self.resume_listening_if_unmuted();
        }

        let mut recognized_to_send: Option<String> = None;
        let mut events = Vec::new();
        if let Some(rx) = &self.rx {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }

        for ev in events {
            match ev {
                WorkerEvent::Ready(info) => {
                    self.status_hint = info;
                    if self.muted {
                        self.phase = VoiceCallPhase::Muted;
                    } else if ai_busy {
                        self.waiting_ai = true;
                        self.phase = VoiceCallPhase::Thinking;
                    } else {
                        self.phase = VoiceCallPhase::Listening;
                        self.send_cmd("RESUME");
                    }
                }
                WorkerEvent::Hypothesized(text) => {
                    if matches!(self.phase, VoiceCallPhase::Listening) {
                        self.live_transcript = text;
                    }
                }
                WorkerEvent::Recognized(text) => {
                    self.live_transcript.clear();
                    if matches!(self.phase, VoiceCallPhase::Listening) && !ai_busy && !self.muted {
                        self.waiting_ai = true;
                        self.phase = VoiceCallPhase::Thinking;
                        self.audio_level = 0.0;
                        self.send_cmd("PAUSE");
                        recognized_to_send = Some(text);
                    }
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

        recognized_to_send
    }

    fn resume_listening_if_unmuted(&mut self) {
        if matches!(self.phase, VoiceCallPhase::Off | VoiceCallPhase::Error(_)) {
            return;
        }
        if self.muted {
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

#[cfg(windows)]
fn resolve_neural_voice_bridge() -> Option<(PathBuf, PathBuf, PathBuf)> {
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
    base_dirs.push(PathBuf::from(r"G:\dsh_codex\xiaotang-daozai"));
    base_dirs.push(PathBuf::from(r"G:\dsh_codex"));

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
    let model_dir = model_dir_found?;

    let mut py_cands: Vec<PathBuf> = Vec::new();
    for d in &base_dirs {
        py_cands.push(d.join(".venv").join("Scripts").join("python.exe"));
        py_cands.push(d.join("dsh_codex").join(".venv").join("Scripts").join("python.exe"));
    }
    py_cands.push(PathBuf::from(r"G:\dsh_codex\dsh_codex\.venv\Scripts\python.exe"));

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
