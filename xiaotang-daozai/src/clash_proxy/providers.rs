use super::*;

/// 从 mihomo `/providers/proxies` 拉取每个 provider 下的节点归属与最近一次健康检查延迟。
pub(super) fn fetch_provider_nodes(ctrl: &str, secret: &str) -> (HashMap<String, String>, HashMap<String, u32>) {
    let mut prov_map = HashMap::new();
    let mut delays = HashMap::new();
    let mut req = ureq::get(&format!("http://{ctrl}/providers/proxies")).timeout(Duration::from_secs(4));
    if !secret.is_empty() {
        req = req.set("Authorization", &format!("Bearer {secret}"));
    }
    let Ok(resp) = req.call() else {
        return (prov_map, delays);
    };
    let Ok(raw) = resp.into_string() else {
        return (prov_map, delays);
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return (prov_map, delays);
    };
    let Some(providers) = val.get("providers").and_then(|v| v.as_object()) else {
        return (prov_map, delays);
    };
    for (pname, pval) in providers {
        if pname == "default" {
            continue;
        }
        if let Some(arr) = pval.get("proxies").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(name) = item.get("name").and_then(|v| v.as_str()) {
                    prov_map.insert(name.to_string(), pname.clone());
                    if let Some(d) = item
                        .get("history")
                        .and_then(|h| h.as_array())
                        .and_then(|a| a.last())
                        .and_then(|e| e.get("delay"))
                        .and_then(|d| d.as_u64())
                        .filter(|&d| d > 0)
                    {
                        delays.insert(name.to_string(), d as u32);
                    }
                }
            }
        }
    }
    (prov_map, delays)
}

pub(super) const SERVICE_PROBE_URLS: &[&str] = &[
    "https://chatgpt.com/",
    "https://chatgpt.com/backend-api/codex/models",
    "https://ws.chatgpt.com/",
    // Antigravity 的实际请求链：先换取 OAuth 令牌，再调用 Cloud Code API。
    // 无凭据的 GET 可能返回 4xx；mihomo 的延迟接口默认接受任意 HTTP 状态，
    // 因而这里验证的是 TLS/HTTP 可达性，不代表账号已获授权。
    "https://oauth2.googleapis.com/token",
    "https://daily-cloudcode-pa.googleapis.com/v1internal:loadCodeAssist",
];

pub(super) fn select_group_node(ctrl: &str, secret: &str, group: &str, node: &str) -> bool {
    let url = format!("http://{ctrl}/proxies/{}", url_encode(group));
    let mut req = ureq::put(&url).timeout(Duration::from_secs(4));
    if !secret.is_empty() {
        req = req.set("Authorization", &format!("Bearer {secret}"));
    }
    req.set("Content-Type", "application/json")
        .send_string(&serde_json::json!({ "name": node }).to_string())
        .is_ok()
}

pub(super) fn pin_ai_exit_if_present(ctrl: &str, secret: &str, node: &str) -> bool {
    let url = format!("http://{ctrl}/proxies/{}", url_encode("AI 出口"));
    let mut req = ureq::get(&url).timeout(Duration::from_secs(4));
    if !secret.is_empty() {
        req = req.set("Authorization", &format!("Bearer {secret}"));
    }
    let resp = match req.call() {
        Ok(resp) => resp,
        Err(ureq::Error::Status(404, _)) => return true,
        Err(_) => return false,
    };
    let Ok(raw) = resp.into_string() else { return false; };
    let Ok(info) = serde_json::from_str::<serde_json::Value>(&raw) else { return false; };
    let Some(all) = info.get("all").and_then(|v| v.as_array()) else { return false; };
    if !all.iter().any(|v| v.as_str() == Some(node)) {
        return false;
    }
    select_group_node(ctrl, secret, "AI 出口", node)
}

pub(super) fn probe_node_delay(ctrl: &str, secret: &str, node: &str, provider: Option<&str>) -> Option<u32> {
    probe_node_url(ctrl, secret, node, provider, "https://www.gstatic.com/generate_204")
}

pub(super) fn probe_node_url(ctrl: &str, secret: &str, node: &str, provider: Option<&str>, target: &str) -> Option<u32> {
    let url = if let Some(prov) = provider {
        format!(
            "http://{ctrl}/providers/proxies/{}/{}/healthcheck?timeout=3500&url={}",
            url_encode(prov),
            url_encode(node),
            url_encode(target)
        )
    } else {
        format!(
            "http://{ctrl}/proxies/{}/delay?timeout=3500&url={}",
            url_encode(node),
            url_encode(target)
        )
    };
    let mut req = ureq::get(&url).timeout(Duration::from_secs(5));
    if !secret.is_empty() {
        req = req.set("Authorization", &format!("Bearer {secret}"));
    }
    let resp = req.call().ok()?;
    let raw = resp.into_string().ok()?;
    let val = serde_json::from_str::<serde_json::Value>(&raw).ok()?;
    val.get("delay")
        .and_then(|d| d.as_u64())
        .filter(|&d| d > 0)
        .map(|d| d as u32)
}

pub(super) fn fetch_subscription_remaining(url: &str) -> Option<String> {
    let resp = ureq::get(url)
        .set("User-Agent", "clash-verge/v2.4.2")
        .timeout(Duration::from_secs(10))
        .call()
        .ok()?;
    let hdr = resp.header("subscription-userinfo")?;
    let mut upload: u64 = 0;
    let mut download: u64 = 0;
    let mut total: u64 = 0;
    for part in hdr.split(';') {
        let mut kv = part.trim().splitn(2, '=');
        let k = kv.next().unwrap_or("").trim().to_ascii_lowercase();
        let v = kv.next().unwrap_or("").trim().parse::<u64>().unwrap_or(0);
        match k.as_str() {
            "upload" => upload = v,
            "download" => download = v,
            "total" => total = v,
            _ => {}
        }
    }
    if total == 0 {
        return None;
    }
    let rem = total.saturating_sub(upload.saturating_add(download));
    Some(format_bytes(rem))
}

pub(super) fn host_from_url(url: &str) -> String {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let host = rest.split('/').next().unwrap_or("订阅");
    host.strip_prefix("www.").unwrap_or(host).to_string()
}
