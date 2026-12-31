use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use eframe::egui;

use super::antigravity::{
    AGY_DISABLE_AUTO_UPDATE_KEY, resolve_antigravity_cmd, resolve_antigravity_workspace,
    map_antigravity_permission_args, classify_antigravity_error, AntigravityStreamEvent,
    parse_antigravity_stream_line, build_antigravity_prompt_text,
};
use super::config::DshProviderProfile;
use super::dsh::normalize_dsh_permission_mode;
use super::StreamEvent;
use super::process::{stable_string_hash, kill_process_tree};
use super::sessions::ChatMsg;

#[derive(Clone, Debug, PartialEq, Eq)]
struct AntigravityWorkerKey {
    exe: PathBuf,
    workspace: String,
    permission_mode: String,
    model: String,
    extra_dirs: Vec<String>,
}

pub(super) struct AntigravityWorker {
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

pub(super) fn prewarm_antigravity_worker(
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

#[allow(clippy::too_many_arguments)]
pub(super) fn run_antigravity_persistent_turn(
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
