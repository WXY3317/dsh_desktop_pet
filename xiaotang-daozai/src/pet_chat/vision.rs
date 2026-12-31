use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use super::antigravity::{
    AGY_DISABLE_AUTO_UPDATE_KEY, resolve_antigravity_cmd, resolve_antigravity_workspace,
    map_antigravity_permission_args, classify_antigravity_error, AntigravityStreamEvent,
    parse_antigravity_stream_line,
};
use super::attachments::build_multimodal_user_content;
use super::config::DshProviderProfile;
use super::openai::normalize_chat_endpoint;
use super::workbuddy::{workbuddy_home_dir, resolve_workbuddy_cmd, map_wb_permission};

/// 独立并行看图通道（不占用主 WorkBuddy `--resume` 会话锁，即使后台正在跑长任务也能立刻看图并语音汇报）。
pub(super) fn run_parallel_vision_blocking(
    prof: &DshProviderProfile,
    question: &str,
    attached: &[PathBuf],
) -> Result<String, String> {
    if prof.backend == "workbuddy" {
        let (exe, mut args) = resolve_workbuddy_cmd(&prof.workbuddy_bin)?;
        args.extend([
            "-p".into(),
            "--output-format".into(),
            "stream-json".into(),
            "--verbose".into(),
            "--no-session-persistence".into(),
            "--permission-mode".into(),
            map_wb_permission(&prof.dsh_permission_mode).into(),
        ]);
        let wb_model = prof.workbuddy_model.trim();
        if !wb_model.is_empty() && !wb_model.eq_ignore_ascii_case("auto") {
            args.push("--model".into());
            args.push(wb_model.to_string());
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
        let mut prompt = String::from("【已上传附件图片，请直接读取并简洁清晰地回答用户问题，适合直接口语播报】\n");
        for f in attached {
            prompt.push_str(&format!("- {}\n", f.display()));
        }
        prompt.push('\n');
        prompt.push_str(question);

        let mut cmd = Command::new(&exe);
        cmd.args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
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
        let mut child = cmd.spawn().map_err(|e| format!("启动并行看图失败：{e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(prompt.as_bytes());
            let _ = stdin.write_all(b"\n");
        }
        let out = child.wait_with_output().map_err(|e| format!("等待看图结果失败：{e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut final_text = String::new();
        let mut assistant_text = String::new();
        for line in stdout.lines() {
            let t = line.trim();
            if !t.starts_with('{') {
                continue;
            }
            let Ok(val) = serde_json::from_str::<serde_json::Value>(t) else {
                continue;
            };
            match val.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                "assistant" => {
                    if let Some(arr) = val.pointer("/message/content").and_then(|v| v.as_array()) {
                        for item in arr {
                            if item.get("type").and_then(|v| v.as_str()) == Some("text") {
                                if let Some(s) = item.get("text").and_then(|v| v.as_str()) {
                                    if !s.trim().is_empty() {
                                        assistant_text = s.trim().to_string();
                                    }
                                }
                            }
                        }
                    }
                }
                "result" => {
                    if val.get("is_error").and_then(|v| v.as_bool()) == Some(true) {
                        let e = val
                            .get("result")
                            .and_then(|v| v.as_str())
                            .unwrap_or("看图执行失败");
                        return Err(e.to_string());
                    }
                    if let Some(res) = val.get("result").and_then(|v| v.as_str()) {
                        if !res.trim().is_empty() {
                            final_text = res.trim().to_string();
                        }
                    }
                }
                _ => {}
            }
        }
        if !final_text.is_empty() {
            return Ok(final_text);
        }
        if !assistant_text.is_empty() {
            return Ok(assistant_text);
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "未能读取到图片分析结果，请重试".into()
        } else {
            format!("看图失败：{}", stderr.chars().take(160).collect::<String>())
        });
    } else if prof.backend == "antigravity" {
        let exe = resolve_antigravity_cmd(&prof.antigravity_bin)?;
        let mut args: Vec<String> = vec![
            "--input-format".into(),
            "stream-json".into(),
            "--output-format".into(),
            "stream-json".into(),
        ];
        args.extend(map_antigravity_permission_args(&prof.dsh_permission_mode));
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
        let mut prompt = String::from(
            "【已上传附件图片，请直接读取并简洁清晰地回答用户问题，适合直接口语播报】\n",
        );
        for f in attached {
            prompt.push_str(&format!("- {}\n", f.display()));
        }
        prompt.push('\n');
        prompt.push_str(question);

        let mut cmd = Command::new(&exe);
        cmd.args(&args)
            .env(AGY_DISABLE_AUTO_UPDATE_KEY, "true")
            .stdin(Stdio::piped())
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
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 Antigravity 并行看图失败：{e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let payload = serde_json::json!({
                "event": "user",
                "message": { "content": prompt }
            });
            let _ = writeln!(stdin, "{payload}");
            let _ = stdin.flush();
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("等待 Antigravity 看图结果失败：{e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut delta_buf = String::new();
        let mut final_text = String::new();
        for line in stdout.lines() {
            match parse_antigravity_stream_line(line) {
                AntigravityStreamEvent::Delta { text, .. } => delta_buf.push_str(&text),
                AntigravityStreamEvent::Result {
                    status,
                    response,
                    error,
                    ..
                } => {
                    if !status.eq_ignore_ascii_case("SUCCESS") {
                        let raw = if !error.trim().is_empty() {
                            error
                        } else {
                            format!("Antigravity 看图失败（状态：{status}）")
                        };
                        return Err(classify_antigravity_error(&raw));
                    }
                    if !response.trim().is_empty() {
                        final_text = response.trim().to_string();
                    }
                }
                _ => {}
            }
        }
        if !final_text.is_empty() {
            return Ok(final_text);
        }
        if !delta_buf.trim().is_empty() {
            return Ok(delta_buf.trim().to_string());
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "未能读取到 Antigravity 图片分析结果，请重试".into()
        } else {
            format!("看图失败：{}", classify_antigravity_error(&stderr))
        });
    }

    // OpenAI 兼容或 DSH 回退多模态直连
    let endpoint = normalize_chat_endpoint(&prof.base_url);
    let model = prof.effective_model();
    let content = build_multimodal_user_content(question, attached);
    let body = serde_json::json!({
        "model": model,
        "messages": [
            { "role": "system", "content": "请简洁清晰地描述并分析用户发来的图片内容，适合口语播报。" },
            { "role": "user", "content": content }
        ],
        "stream": false,
        "max_tokens": 800
    });
    let mut req = ureq::post(&endpoint)
        .timeout(Duration::from_secs(45))
        .set("Content-Type", "application/json");
    if !prof.api_key.trim().is_empty() {
        req = req.set("Authorization", &format!("Bearer {}", prof.api_key.trim()));
    }
    let resp = req
        .send_string(&body.to_string())
        .map_err(|e| format!("并行看图请求失败：{e}"))?;
    let raw = resp
        .into_string()
        .map_err(|e| format!("读取看图响应失败：{e}"))?;
    let val: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|e| format!("解析看图响应失败：{e}"))?;
    val.pointer("/choices/0/message/content")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "模型未返回图片分析内容".into())
}
