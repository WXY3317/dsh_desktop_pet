use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use eframe::egui;

use super::config::DshProviderProfile;
use super::StreamEvent;
use super::process::kill_process_tree;
use super::sessions::ChatMsg;
use super::workbuddy::{
    workbuddy_home_dir, resolve_workbuddy_cmd, map_wb_permission, extract_workbuddy_session_id,
    resolve_workbuddy_workspace, workbuddy_status_from_value, build_workbuddy_prompt_text,
};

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

pub(super) struct WorkBuddyWorker {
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

pub(super) fn prewarm_workbuddy_worker(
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

#[allow(clippy::too_many_arguments)]
pub(super) fn run_workbuddy_persistent_turn(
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
