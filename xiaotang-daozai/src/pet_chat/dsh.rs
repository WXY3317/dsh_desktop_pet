use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use eframe::egui;

use super::config::DshProviderProfile;
use super::context::{
    CLI_FALLBACK_HISTORY_MESSAGES, CLI_FALLBACK_HISTORY_CHARS, build_prior_context_block,
};
use super::dsh_worker::{DshSdkWorker, dsh_primary_sdk_provider, run_dsh_sdk_turn};
use super::StreamEvent;
use super::process::kill_process_tree;
use super::sessions::ChatMsg;
use super::tool_status::describe_tool_status;

// ---- DeepSeek Harness (dsh) CLI 探测与流式执行 ----

#[derive(Debug, PartialEq, Eq)]
pub(super) enum DshLineEvent {
    SessionId(String),
    Status(String),
    Text(String),
    Final(String),
    Error(String),
    Ignore,
}

pub(super) fn parse_dsh_json_line(line: &str) -> DshLineEvent {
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

pub(super) fn is_dsh_session_lock_or_invalid_error(err: &str) -> bool {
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

pub(super) fn resolve_dsh_cmd(custom: &str) -> Result<(PathBuf, Vec<String>, bool), String> {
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

pub(super) fn apply_profile_api_key_fields(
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

pub(super) fn is_dsh_auth_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("authentication fails")
        || lower.contains("missing_credential")
        || lower.contains("invalid_api_key")
        || lower.contains("unauthorized")
        || (lower.contains("api key") && lower.contains("invalid"))
        || lower.contains("http 401")
        || lower.contains("http 403")
}

pub(super) fn normalize_models_endpoint(api_url: &str) -> String {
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

pub(super) fn test_dsh_blocking(prof: &DshProviderProfile) -> Result<String, String> {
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

fn is_dsh_quota_or_auth_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    is_dsh_auth_error(msg)
        || lower.contains("insufficient balance")
        || lower.contains("quota")
        || lower.contains("402")
}

/// 在常驻 `dsh --profile sdk` JSON-RPC 进程上执行一轮对话（热进程 0ms 冷启动，实时推送工具进度与回复）。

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
pub(super) fn stream_dsh(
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

pub(super) fn normalize_dsh_permission_mode(raw: &str) -> &'static str {
    match raw.trim() {
        "read-only" => "read-only",
        "danger-full-access" => "danger-full-access",
        _ => "workspace-write",
    }
}

pub(super) fn path_contains_temp_dir(dir: &Path, temp_dir: &Path) -> bool {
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

pub(super) fn resolve_dsh_workspace(configured: &str) -> Option<PathBuf> {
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
