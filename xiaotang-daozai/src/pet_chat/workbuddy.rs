use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use eframe::egui;

use super::config::DshProviderProfile;
use super::context::{
    CLI_FALLBACK_HISTORY_MESSAGES, CLI_FALLBACK_HISTORY_CHARS, build_prior_context_block,
};
use super::StreamEvent;
use super::process::{find_exe_in_path, kill_process_tree};
use super::sessions::ChatMsg;
use super::tool_status::describe_tool_status;
use super::workbuddy_worker::{WorkBuddyWorker, run_workbuddy_persistent_turn};

// ---- WorkBuddy CLI 探测与流式执行（1:1 对齐 workbuddy_provider.py） ----

pub(super) fn workbuddy_home_dir() -> Option<PathBuf> {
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

pub(super) fn compare_version_names_desc(a: &str, b: &str) -> std::cmp::Ordering {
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
pub(super) fn parse_workbuddy_activation_version(raw: &str) -> Option<String> {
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
pub(super) fn find_workbuddy_cli_in_root(root: &Path) -> Option<PathBuf> {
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

pub(super) fn resolve_workbuddy_cmd_with_roots(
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

pub(super) fn resolve_workbuddy_cmd(custom_bin: &str) -> Result<(String, Vec<String>), String> {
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

pub(super) fn map_wb_permission(mode: &str) -> &'static str {
    match mode.trim().to_ascii_lowercase().as_str() {
        "read-only" => "plan",
        "danger-full-access" => "bypassPermissions",
        _ => "acceptEdits",
    }
}

pub(super) fn test_workbuddy_blocking(prof: &DshProviderProfile) -> Result<String, String> {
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

pub(super) fn extract_workbuddy_session_id(val: &serde_json::Value) -> Option<String> {
    val.get("session_id")
        .or_else(|| val.get("sessionId"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(super) fn resolve_workbuddy_workspace(prof: &DshProviderProfile) -> Option<PathBuf> {
    let ws = prof.workbuddy_workspace.trim();
    if !ws.is_empty() && Path::new(ws).is_dir() {
        return Some(PathBuf::from(ws));
    }
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

pub(super) fn workbuddy_status_from_value(val: &serde_json::Value) -> Option<String> {
    match val.get("type").and_then(|v| v.as_str()).unwrap_or("") {
        "system" => match val.get("subtype").and_then(|v| v.as_str()).unwrap_or("") {
            "init" => Some("正在分析指令…".into()),
            _ => None,
        },
        "stream_event" => {
            let ev = val.get("event")?;
            if ev.get("type").and_then(|v| v.as_str()) == Some("content_block_start") {
                let cb = ev.get("content_block")?;
                match cb.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                    "thinking" => return Some("正在思考方案…".into()),
                    "tool_use" => {
                        let name = cb.get("name").and_then(|v| v.as_str()).unwrap_or("");
                        return Some(describe_tool_status(name, cb.get("input")));
                    }
                    _ => {}
                }
            }
            None
        }
        "assistant" => {
            let arr = val.pointer("/message/content").and_then(|v| v.as_array())?;
            for item in arr.iter().rev() {
                if item.get("type").and_then(|v| v.as_str()) == Some("tool_use") {
                    let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    return Some(describe_tool_status(name, item.get("input")));
                }
            }
            None
        }
        "user" => {
            let arr = val.pointer("/message/content").and_then(|v| v.as_array())?;
            if arr
                .iter()
                .any(|item| item.get("type").and_then(|v| v.as_str()) == Some("tool_result"))
            {
                return Some("执行完成，正在整理回复…".into());
            }
            None
        }
        _ => None,
    }
}

pub(super) fn build_workbuddy_prompt_text(
    history: &[ChatMsg],
    user_text: &str,
    attached: &[PathBuf],
    include_prior_context: bool,
) -> String {
    let mut prompt_text = String::new();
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
    if user_text.is_empty() {
        prompt_text.push_str("请查看并分析上面附加的文件。");
    } else {
        prompt_text.push_str(user_text);
    }
    prompt_text
}

/// 在常驻 WorkBuddy (`--input-format stream-json`) 进程上执行一轮对话：
/// - 命中常驻热进程时 0ms 冷启动（实测 init 从 ~2520ms 降至 ~25-60ms）；
/// - 实时推送工具/思考进度与增量文本，收到 `result` 即刻返回并保持进程温热待命。

#[allow(clippy::too_many_arguments)]
fn run_workbuddy_once(
    exe: &str,
    base_args: &[String],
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
    let mut args = base_args.to_vec();
    let resumed = session_id.map(str::trim).filter(|s| !s.is_empty());
    args.extend([
        "-p".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--include-partial-messages".into(),
        "--verbose".into(),
        "--permission-mode".into(),
        map_wb_permission(&prof.dsh_permission_mode).into(),
    ]);
    if let Some(sid) = resumed {
        args.push("--resume".into());
        args.push(sid.to_string());
    }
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
    if resumed.is_none() {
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
    if user_text.is_empty() {
        prompt_text.push_str("请查看并分析上面附加的文件。");
    } else {
        prompt_text.push_str(user_text);
    }

    let mut cmd = Command::new(exe);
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
            return (false, format!("启动 WorkBuddy CLI 失败：{e}"));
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
    let mut sid_sent = false;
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
            if !sid_sent {
                if let Some(sid) = extract_workbuddy_session_id(&val) {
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
                "assistant" => {
                    // 部分模型（如 deepseek-v4.1-flash 在工具看图后）可能把正文直接放在 assistant.message.content 块里
                    if !emitted {
                        if let Some(arr) = val
                            .pointer("/message/content")
                            .and_then(|v| v.as_array())
                        {
                            let mut buf = String::new();
                            for item in arr {
                                if item.get("type").and_then(|v| v.as_str()) == Some("text") {
                                    if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                                        buf.push_str(t);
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
            err_msg = format!("WorkBuddy CLI 退出异常：{}", trimmed.chars().take(240).collect::<String>());
        }
    }
    (emitted, err_msg)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn stream_workbuddy(
    worker_slot: &Arc<Mutex<Option<WorkBuddyWorker>>>,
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
    let (exe, base_args) = match resolve_workbuddy_cmd(&prof.workbuddy_bin) {
        Ok(v) => v,
        Err(e) => {
            let _ = tx.send(StreamEvent::Error(e));
            return;
        }
    };
    let (mut emitted, mut err_msg, reused_warm) = run_workbuddy_persistent_turn(
        worker_slot,
        &exe,
        &base_args,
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
        let (retry_emitted, retry_err, _) = run_workbuddy_persistent_turn(
            worker_slot,
            &exe,
            &base_args,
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
    // 若复用的 WorkBuddy session 失效或不存在，自动新建会话并注入历史上下文无缝重试一次
    if session_id.is_some_and(|s| !s.trim().is_empty())
        && !emitted
        && !err_msg.is_empty()
        && !cancel.load(Ordering::Relaxed)
    {
        let _ = tx.send(StreamEvent::WorkBuddySessionId(String::new()));
        let (retry_emitted, retry_err, _) = run_workbuddy_persistent_turn(
            worker_slot,
            &exe,
            &base_args,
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
    // 终极兜底：若当前 CLI 版本不支持 `--input-format stream-json`，自动回退一次性 `-p` 模式
    if !emitted && !err_msg.is_empty() && !cancel.load(Ordering::Relaxed) {
        let lower = err_msg.to_ascii_lowercase();
        if lower.contains("input-format") || lower.contains("unknown option") {
            let (fb_emitted, fb_err) = run_workbuddy_once(
                &exe,
                &base_args,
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
