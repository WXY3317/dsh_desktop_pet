use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;
use eframe::egui;

use super::attachments::build_multimodal_user_content;
use super::config::DshProviderProfile;
use super::context::{OPENAI_HISTORY_MESSAGES, OPENAI_HISTORY_CHARS, trim_openai_history};
use super::StreamEvent;
use super::sessions::ChatMsg;

pub(super) fn normalize_chat_endpoint(api_url: &str) -> String {
    let base = api_url.trim().trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_string()
    } else if base.is_empty() {
        "https://api.deepseek.com/v1/chat/completions".to_string()
    } else if base.ends_with("/v1") || base.ends_with("/v4") {
        format!("{base}/chat/completions")
    } else {
        format!("{base}/v1/chat/completions")
    }
}

pub(super) fn test_connection_blocking(
    api_url: &str,
    model: &str,
    api_key: &str,
    timeout_secs: u64,
) -> Result<String, String> {
    let endpoint = normalize_chat_endpoint(api_url);
    let model = if model.is_empty() { "deepseek-chat" } else { model };
    let body = serde_json::json!({
        "model": model,
        "messages": [{ "role": "user", "content": "ping" }],
        "max_tokens": 1,
        "stream": false
    });
    let mut req = ureq::post(&endpoint)
        .timeout(Duration::from_secs(timeout_secs))
        .set("Content-Type", "application/json");
    if !api_key.is_empty() {
        req = req.set("Authorization", &format!("Bearer {api_key}"));
    }
    match req.send_string(&body.to_string()) {
        Ok(resp) => Ok(format!("连接成功（HTTP {}）", resp.status())),
        Err(ureq::Error::Status(code, resp)) => {
            let detail = resp.into_string().unwrap_or_default();
            let short: String = detail.chars().take(120).collect();
            if code == 401 || code == 403 {
                Err(format!("认证失败（HTTP {code}）：{short}"))
            } else {
                Err(format!("请求失败（HTTP {code}）：{short}"))
            }
        }
        Err(e) => Err(format!("网络连接失败：{e}")),
    }
}

pub(super) fn stream_openai_compatible(
    prof: &DshProviderProfile,
    system_prompt: &str,
    history: &[ChatMsg],
    attached: &[PathBuf],
    cancel: &AtomicBool,
    tx: &mpsc::Sender<StreamEvent>,
    ctx: &egui::Context,
) {
    let endpoint = normalize_chat_endpoint(&prof.base_url);
    let is_local = endpoint.starts_with("http://127.0.0.1") || endpoint.starts_with("http://localhost");
    if prof.api_key.trim().is_empty() && !is_local {
        let _ = tx.send(StreamEvent::Error(
            "请先在「岛仔设置 → AI 对话」填写 API Key，或切换为 WorkBuddy 后端".into(),
        ));
        return;
    }
    let model = prof.effective_model();

    let mut msgs = Vec::new();
    if !system_prompt.is_empty() {
        msgs.push(serde_json::json!({ "role": "system", "content": system_prompt }));
    }
    let filtered = trim_openai_history(history, OPENAI_HISTORY_MESSAGES, OPENAI_HISTORY_CHARS);
    let last_idx = filtered.len().saturating_sub(1);
    for (i, m) in filtered.iter().enumerate() {
        if i == last_idx && m.role == "user" && !attached.is_empty() {
            msgs.push(serde_json::json!({
                "role": "user",
                "content": build_multimodal_user_content(&m.content, attached),
            }));
        } else {
            msgs.push(serde_json::json!({ "role": m.role, "content": m.content }));
        }
    }

    let mut payload = serde_json::json!({
        "model": model,
        "messages": msgs,
        "stream": true,
        "temperature": prof.temperature,
        "max_tokens": prof.max_tokens,
    });
    if prof.thinking == "enabled" {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert(
                "reasoning_effort".into(),
                serde_json::Value::String(prof.reasoning_effort.clone()),
            );
        }
    }

    let mut req = ureq::post(&endpoint)
        .timeout(Duration::from_secs(prof.timeout.max(10) as u64))
        .set("Content-Type", "application/json");
    if !prof.api_key.trim().is_empty() {
        req = req.set("Authorization", &format!("Bearer {}", prof.api_key.trim()));
    }
    let resp = match req.send_string(&payload.to_string()) {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(StreamEvent::Error(format!("请求失败：{e}")));
            return;
        }
    };

    let reader = BufReader::new(resp.into_reader());
    for line_res in reader.lines() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(line) = line_res else { break };
        let trimmed = line.trim();
        if !trimmed.starts_with("data:") {
            continue;
        }
        let payload = trimmed.trim_start_matches("data:").trim();
        if payload == "[DONE]" {
            break;
        }
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(payload) {
            if let Some(delta) = val.pointer("/choices/0/delta/content").and_then(|v| v.as_str()) {
                if !delta.is_empty() {
                    let _ = tx.send(StreamEvent::Delta(delta.to_string()));
                    ctx.request_repaint();
                }
            }
        }
    }
    let _ = tx.send(StreamEvent::Done);
}
