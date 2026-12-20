//! Linux Antigravity CLI (`agy`) 发现与只读额度/积分查询。

#![cfg(target_os = "linux")]

use std::env;
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{Failure, Mode, CLI_MISSING, CLI_OLD, SLASH_DISABLED};

const MAX_REPORT: u64 = 1024 * 1024;
const MAX_DIAGNOSTICS: u64 = 64 * 1024;
const UPDATE_KEY: &str = "AGY_CLI_DISABLE_AUTO_UPDATE";
const START_ERROR: &str = "无法在后台启动 Antigravity CLI，请检查安装";
const TIMEOUT: &str = "Antigravity 额度查询超时";
const SETTINGS_ERROR: &str = "无法核对 Antigravity CLI 的斜杠命令设置，请检查 CLI 设置";

pub(super) fn discover() -> Option<PathBuf> {
    let mut cands = Vec::new();
    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        cands.push(home.join(".local/bin/agy"));
        cands.push(home.join(".antigravity/bin/agy"));
    }
    cands.push(PathBuf::from("/usr/local/bin/agy"));
    cands.push(PathBuf::from("/usr/bin/agy"));
    if let Some(path) = env::var_os("PATH") {
        for dir in env::split_paths(&path) {
            cands.push(dir.join("agy"));
        }
    }
    cands.into_iter().find(|exe| {
        exe.is_absolute()
            && exe.is_file()
            && std::fs::metadata(exe).is_ok_and(|m| (m.permissions().mode() & 0o111) != 0)
    })
}

pub(super) fn report(exe: &Path, credits: bool) -> Result<Value, Failure> {
    if !exe.is_absolute()
        || !exe.file_name().is_some_and(|n| n == "agy")
        || !exe.is_file()
    {
        return Err(Failure::Message(CLI_MISSING.into()));
    }
    let work_dir = env::temp_dir();
    let version = run(exe, &["--version"], &work_dir, Duration::from_secs(5))?;
    if version.code != 0 || !supports_read_only_report(&version.stdout) {
        return Err(Failure::Message(CLI_OLD.into()));
    }
    check_settings()?;

    let command = if credits { "credits" } else { "usage" };
    let args = if credits {
        &["--disable-slash-commands=false", "-p", "/credits", "--output-format", "json"][..]
    } else {
        &["--disable-slash-commands=false", "-p", "/usage", "--output-format", "json"][..]
    };
    let result = run(exe, args, &work_dir, Duration::from_secs(20))?;
    let json = serde_json::from_slice::<Value>(without_bom(&result.stdout)).unwrap_or(Value::Null);
    if result.code == 0
        && json["status"].as_str() == Some("SUCCESS")
        && json["num_turns"].as_u64() == Some(0)
        && json["command"]["name"].as_str() == Some(command)
        && json["command"]["data"].is_object()
    {
        return Ok(json);
    }
    Err(classify_failure(&result, &json))
}

struct Output {
    code: i32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn run(exe: &Path, args: &[&str], work_dir: &Path, limit: Duration) -> Result<Output, Failure> {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .current_dir(work_dir)
        .env(UPDATE_KEY, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = cmd.spawn().map_err(|_| Failure::Message(START_ERROR.into()))?;
    let pid = child.id() as libc::pid_t;
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut r) = out_pipe {
            let _ = r.take(MAX_REPORT).read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut r) = err_pipe {
            let _ = r.take(MAX_DIAGNOSTICS).read_to_end(&mut buf);
        }
        buf
    });

    let start = Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code().unwrap_or(1),
            Ok(None) => {
                if start.elapsed() >= limit {
                    unsafe {
                        libc::kill(-pid, libc::SIGKILL);
                    }
                    let _ = child.wait();
                    return Err(Failure::Temporary(TIMEOUT.into()));
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            Err(_) => return Err(Failure::Temporary(START_ERROR.into())),
        }
    };
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    Ok(Output { code, stdout, stderr })
}

fn without_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)
}

fn supports_read_only_report(stdout: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(without_bom(stdout)) else {
        return false;
    };
    let line = text.trim().lines().next().unwrap_or_default();
    let version = [
        "Antigravity CLI version ",
        "Antigravity CLI ",
        "agy version ",
        "agy ",
    ]
    .iter()
    .find_map(|prefix| line.strip_prefix(prefix))
    .unwrap_or(line)
    .trim();
    let version = version.strip_prefix('v').unwrap_or(version);
    let version = version.split_once('+').map_or(version, |(v, _)| v);
    let numbers = version
        .split('.')
        .map(str::parse::<u32>)
        .collect::<Result<Vec<_>, _>>();
    matches!(numbers.as_deref(), Ok([major, minor, patch]) if (*major, *minor, *patch) >= (1, 1, 11))
}

fn check_settings() -> Result<(), Failure> {
    let home = env::var_os("HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| Failure::Message(SETTINGS_ERROR.into()))?;
    check_settings_file(&home.join(".gemini/antigravity-cli/settings.json"))?;
    if let Some(root) = env::var_os("ANTIGRAVITY_HOME").filter(|v| !v.is_empty()) {
        let root = PathBuf::from(root);
        if !root.is_absolute() {
            return Err(Failure::Message(SETTINGS_ERROR.into()));
        }
        check_settings_file(&root.join("settings.json"))?;
        check_settings_file(&root.join("antigravity-cli/settings.json"))?;
    }
    Ok(())
}

fn check_settings_file(path: &Path) -> Result<(), Failure> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(Failure::Message(SETTINGS_ERROR.into())),
    };
    let bad = || Failure::Message(SETTINGS_ERROR.into());
    let mut bytes = Vec::new();
    file.take(MAX_REPORT).read_to_end(&mut bytes).map_err(|_| bad())?;
    let value = serde_json::from_slice::<Value>(without_bom(&bytes)).map_err(|_| bad())?;
    let settings = value.as_object().ok_or_else(bad)?;
    match settings.get("disableSlashCommands") {
        Some(Value::Bool(true)) => Err(Failure::Message(SLASH_DISABLED.into())),
        Some(Value::Bool(false)) | None => Ok(()),
        _ => Err(bad()),
    }
}

fn classify_failure(result: &Output, json: &Value) -> Failure {
    let msg = json["error"]["message"]
        .as_str()
        .or_else(|| json["message"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| String::from_utf8_lossy(&result.stderr).trim().to_string());
    let lower = msg.to_ascii_lowercase();
    if lower.contains("not logged in") || lower.contains("login") || lower.contains("auth") {
        return Failure::Login;
    }
    if lower.contains("api key") {
        return Failure::UnsupportedMode(Mode::ApiKey);
    }
    if lower.contains("enterprise") {
        return Failure::UnsupportedMode(Mode::Enterprise);
    }
    if lower.contains("workspace") {
        return Failure::UnsupportedMode(Mode::Workspace);
    }
    if lower.contains("cloud") {
        return Failure::UnsupportedMode(Mode::Cloud);
    }
    if msg.is_empty() {
        Failure::Temporary("Antigravity CLI 未返回有效额度数据".into())
    } else {
        Failure::Temporary(msg)
    }
}
