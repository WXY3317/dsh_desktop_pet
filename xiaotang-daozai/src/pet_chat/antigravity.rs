use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use eframe::egui;

use super::antigravity_worker::{AntigravityWorker, run_antigravity_persistent_turn};
use super::config::{AntigravityModel, DshProviderProfile};
use super::context::{
    CLI_FALLBACK_HISTORY_MESSAGES, CLI_FALLBACK_HISTORY_CHARS, build_prior_context_block,
};
use super::StreamEvent;
use super::process::{find_exe_in_path, kill_process_tree};
use super::sessions::ChatMsg;
use super::tool_status::describe_tool_status;

// ---- Antigravity CLI (agy) 探测与双向 stream-json 流式执行 ----

pub(super) const AGY_DISABLE_AUTO_UPDATE_KEY: &str = "AGY_CLI_DISABLE_AUTO_UPDATE";

pub(super) fn resolve_antigravity_cmd_with_candidates(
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

pub(super) fn resolve_antigravity_cmd(custom_bin: &str) -> Result<PathBuf, String> {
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

pub(super) fn resolve_antigravity_workspace(prof: &DshProviderProfile) -> Option<PathBuf> {
    let ws = prof.antigravity_workspace.trim();
    if !ws.is_empty() && Path::new(ws).is_dir() {
        return Some(PathBuf::from(ws));
    }
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

pub(super) fn map_antigravity_permission_args(mode: &str) -> Vec<String> {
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

pub(super) fn parse_antigravity_models_output(raw: &str) -> Vec<AntigravityModel> {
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

pub(super) fn classify_antigravity_error(raw: &str) -> String {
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

pub(super) fn fetch_antigravity_models_blocking(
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

pub(super) fn test_antigravity_blocking(prof: &DshProviderProfile) -> Result<String, String> {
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
pub(super) enum AntigravityStreamEvent {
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

pub(super) fn parse_antigravity_stream_line(line: &str) -> AntigravityStreamEvent {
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

pub(super) fn build_antigravity_prompt_text(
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
pub(super) fn stream_antigravity(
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
