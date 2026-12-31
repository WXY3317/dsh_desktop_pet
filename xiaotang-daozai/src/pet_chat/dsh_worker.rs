use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use eframe::egui;

use super::config::DshProviderProfile;
use super::context::{
    CLI_FALLBACK_HISTORY_MESSAGES, CLI_FALLBACK_HISTORY_CHARS, build_prior_context_block,
};
use super::dsh::{resolve_dsh_cmd, normalize_dsh_permission_mode, resolve_dsh_workspace};
use super::StreamEvent;
use super::process::{stable_string_hash, kill_process_tree};
use super::sessions::ChatMsg;
use super::tool_status::describe_tool_status;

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

pub(super) struct DshSdkWorker {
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

pub(super) fn normalize_dsh_sdk_model(model: &str) -> String {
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

pub(super) fn dsh_primary_sdk_provider(prof: &DshProviderProfile) -> &'static str {
    if prof.api_key.trim().is_empty() || dsh_desktop_prefers_account() {
        "deepseek-account"
    } else {
        "deepseek-official"
    }
}

pub(super) fn prewarm_dsh_sdk_worker(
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

#[allow(clippy::too_many_arguments)]
pub(super) fn run_dsh_sdk_turn(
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
