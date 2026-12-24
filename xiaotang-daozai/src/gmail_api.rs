//! Gmail REST API v1 客户端（基于 HTTPS 443 + OAuth 2.0 Bearer Token）。
//!
//! 绝大多数国内代理节点会屏蔽 IMAP 993 端口，导致 `imap.gmail.com:993` 握手直接 EOF；
//! 改走官方 Gmail REST API (`https://gmail.googleapis.com/gmail/v1/users/me/...`) 后：
//! 1. 仅使用标准 HTTPS 443 端口，兼容所有代理节点；
//! 2. 复用已授权的 `https://mail.google.com/` OAuth 2.0 令牌，无需重新登录，也不要求手动开启旧版 IMAP；
//! 3. 原生支持收信轮询、未读状态同步、标为已读/未读、移入/恢复回收站、批量已读与内嵌 `cid:` 图片提取。

use crate::gmail_oauth::{self, OAuthSecret};
use crate::mail::{self, Account, Event, Item, Status};
use crate::mail_manage::{Action, Folder, Request, Snapshot};
use base64::Engine;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const GMAIL_API_BASE: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
const GMAIL_VALIDITY: u32 = 1;
const MAX_CID_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_CID_IMAGE_PARTS: usize = 16;

fn id_cache() -> &'static Mutex<HashMap<(String, u32), String>> {
    static CACHE: OnceLock<Mutex<HashMap<(String, u32), String>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 将 Gmail 字符串消息 ID 映射为稳定的非零 `u32`（用于兼容岛仔现有的邮件 UID 索引）。
pub(crate) fn uid_for_id(id: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for &b in id.as_bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    if hash == 0 { 1 } else { hash }
}

fn remember_id(account: &Account, gmail_id: &str) -> u32 {
    let uid = uid_for_id(gmail_id);
    if let Ok(mut guard) = id_cache().lock() {
        guard.insert((mail::key(account), uid), gmail_id.to_string());
    }
    uid
}

fn lookup_id(account: &Account, uid: u32) -> Option<String> {
    id_cache().lock().ok()?.get(&(mail::key(account), uid)).cloned()
}

fn load_oauth_secret(account: &Account) -> Result<OAuthSecret, String> {
    let secret = mail::secrets::load(&account.credential_key())?;
    parse_secret_or_err(&secret)
}

fn parse_secret_or_err(secret: &str) -> Result<OAuthSecret, String> {
    gmail_oauth::parse_oauth_secret(secret).ok_or_else(|| {
        "Gmail 已取消密码登录，请在邮箱设置中删除该账号后，使用「浏览器登录 Google 邮箱」（OAuth 2.0）重新添加".to_string()
    })
}

fn build_agent_timeout(use_windows_proxy: bool, read_secs: u64) -> Result<ureq::Agent, String> {
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(12))
        .timeout_read(Duration::from_secs(read_secs))
        .timeout_write(Duration::from_secs(15));
    if use_windows_proxy {
        let proxy_url = crate::mail::windows_proxy_url()
            .ok_or_else(|| "未检测到可用的 Windows 手动 HTTP 代理，请检查系统代理设置".to_string())?;
        let proxy = ureq::Proxy::new(&proxy_url).map_err(|_| "Windows 系统代理地址无效".to_string())?;
        builder = builder.proxy(proxy);
    }
    Ok(builder.build())
}

fn api_call(
    account: &Account,
    oauth: &OAuthSecret,
    method: &str,
    path_and_query: &str,
    json_body: Option<&str>,
) -> Result<String, String> {
    api_call_timeout(account, oauth, method, path_and_query, json_body, 20)
}

fn api_call_timeout(
    account: &Account,
    oauth: &OAuthSecret,
    method: &str,
    path_and_query: &str,
    json_body: Option<&str>,
    read_secs: u64,
) -> Result<String, String> {
    let key = account.credential_key();
    let use_proxy = account.uses_windows_proxy();
    let agent = build_agent_timeout(use_windows_proxy_flag(use_proxy), read_secs)?;
    let url = format!("{GMAIL_API_BASE}{path_and_query}");

    for attempt in 0..2 {
        let token = gmail_oauth::access_token(&key, oauth, use_proxy, attempt > 0)
            .map_err(|e| e.message().to_string())?;
        let req = agent
            .request(method, &url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Accept", "application/json");
        let resp = if let Some(body) = json_body {
            req.set("Content-Type", "application/json").send_string(body)
        } else if method.eq_ignore_ascii_case("POST") {
            req.set("Content-Length", "0").send_bytes(&[])
        } else {
            req.call()
        };
        match resp {
            Ok(ok) => return ok.into_string().map_err(|e| format!("读取 Gmail 响应失败：{e}")),
            Err(ureq::Error::Status(401, _)) if attempt == 0 => {
                gmail_oauth::invalidate_access_token(&key);
                continue;
            }
            Err(ureq::Error::Status(401, _)) => {
                gmail_oauth::invalidate_access_token(&key);
                return Err("Gmail 授权已失效，请在设置中重新通过浏览器登录授权".into());
            }
            Err(ureq::Error::Status(403, response)) => {
                let body = response.into_string().unwrap_or_default();
                let lower = body.to_ascii_lowercase();
                if lower.contains("accessnotconfigured")
                    || lower.contains("has not been used")
                    || lower.contains("service_disabled")
                {
                    return Err("Google Cloud 项目尚未启用 Gmail API：请到控制台「API 和服务 → 库」搜索并启用 Gmail API 后重试".into());
                }
                if lower.contains("insufficient") || lower.contains("scope") {
                    return Err("Gmail 授权权限不足，请删除该账号后重新通过浏览器登录并勾选访问 Gmail 权限".into());
                }
                return Err("Gmail API 拒绝访问（403），请确认已在 Google Cloud 启用 Gmail API".into());
            }
            Err(ureq::Error::Status(404, _)) => {
                return Err("这封邮件已被移走或删除，请刷新列表".into());
            }
            Err(ureq::Error::Status(code, _)) => {
                return Err(format!("Gmail 服务返回异常状态（HTTP {code}）"));
            }
            Err(ureq::Error::Transport(t)) => {
                let detail = t.to_string();
                if use_proxy {
                    return Err(format!("通过 Windows 系统代理连接 Gmail 失败：{detail}"));
                }
                return Err(format!("连接 Gmail 失败（国内网络建议在连接方式中选择「使用 Windows 手动代理」）：{detail}"));
            }
        }
    }
    Err("Gmail 认证失败，请重新授权".into())
}

fn use_windows_proxy_flag(flag: bool) -> bool {
    flag
}

#[derive(serde::Deserialize)]
struct MessageListResp {
    #[serde(default)]
    messages: Vec<MessageRef>,
}

#[derive(serde::Deserialize)]
struct MessageRef {
    id: String,
}

#[derive(serde::Deserialize)]
struct RawMessageResp {
    id: String,
    #[serde(default, rename = "labelIds")]
    label_ids: Vec<String>,
    #[serde(default, rename = "internalDate")]
    internal_date: Option<String>,
    #[serde(default)]
    raw: Option<String>,
}

#[derive(serde::Deserialize)]
struct MinimalMessageResp {
    #[serde(default, rename = "labelIds")]
    label_ids: Vec<String>,
}

fn decode_base64url(raw: &str) -> Result<Vec<u8>, String> {
    let compact: String = raw.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(compact.trim_end_matches('='))
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(&compact))
        .map_err(|_| "Gmail 邮件正文解码失败".to_string())
}

fn list_message_ids(
    account: &Account,
    oauth: &OAuthSecret,
    label_query: &str,
    max_results: usize,
) -> Result<Vec<String>, String> {
    let path = format!("/messages?{label_query}&maxResults={max_results}");
    let body = api_call(account, oauth, "GET", &path, None)?;
    let parsed: MessageListResp =
        serde_json::from_str(&body).map_err(|_| "解析 Gmail 邮件列表失败".to_string())?;
    let mut ids = Vec::with_capacity(parsed.messages.len());
    for m in parsed.messages {
        remember_id(account, &m.id);
        ids.push(m.id);
    }
    Ok(ids)
}

fn item_from_raw(account: &Account, resp: &RawMessageResp) -> Result<(Item, bool), String> {
    let uid = remember_id(account, &resp.id);
    let seen = !resp.label_ids.iter().any(|l| l.eq_ignore_ascii_case("UNREAD"));
    let raw_b64 = resp.raw.as_deref().unwrap_or_default();
    let bytes = if raw_b64.is_empty() { Vec::new() } else { decode_base64url(raw_b64)? };
    let parsed = mail::parse_message(&bytes);
    mail::remember_reply_meta(&account.email, uid, &parsed.reply_addr, &parsed.message_id);
    let received_unix = resp
        .internal_date
        .as_deref()
        .and_then(|ms| ms.parse::<i64>().ok())
        .map(|ms| ms / 1000);
    let time = received_unix
        .and_then(|secs| chrono::DateTime::from_timestamp(secs, 0))
        .map(|dt| dt.with_timezone(&chrono::Local).format("%m-%d %H:%M").to_string())
        .unwrap_or_default();
    let item = Item {
        account: account.email.clone(),
        from: if parsed.from.is_empty() { account.email.clone() } else { parsed.from.clone() },
        subject: if parsed.subject.is_empty() { "（无主题）".into() } else { parsed.subject.clone() },
        time,
        code: mail::code_of(&parsed),
        summary: mail::body_of(&parsed).into(),
        html: parsed.html.clone().into(),
        links: mail::links_of(&parsed),
        attachments: parsed.attachments,
        meeting: mail::meeting_of(&parsed.calendar),
        received_unix,
        uid,
    };
    Ok((item, seen))
}

fn fetch_raw_item(account: &Account, oauth: &OAuthSecret, gmail_id: &str) -> Result<(Item, bool), String> {
    let path = format!("/messages/{gmail_id}?format=raw");
    let body = api_call(account, oauth, "GET", &path, None)?;
    let resp: RawMessageResp =
        serde_json::from_str(&body).map_err(|_| "解析 Gmail 邮件内容失败".to_string())?;
    item_from_raw(account, &resp)
}

fn fetch_seen_flag(account: &Account, oauth: &OAuthSecret, gmail_id: &str) -> Result<bool, String> {
    let path = format!("/messages/{gmail_id}?format=minimal&fields=labelIds");
    let body = api_call(account, oauth, "GET", &path, None)?;
    let resp: MinimalMessageResp =
        serde_json::from_str(&body).map_err(|_| "解析 Gmail 邮件状态失败".to_string())?;
    Ok(!resp.label_ids.iter().any(|l| l.eq_ignore_ascii_case("UNREAD")))
}

fn resolve_gmail_id(account: &Account, oauth: &OAuthSecret, folder: Folder, uid: u32) -> Result<String, String> {
    if let Some(id) = lookup_id(account, uid) {
        return Ok(id);
    }
    let label = if folder == Folder::Trash { "labelIds=TRASH" } else { "labelIds=INBOX" };
    let _ = list_message_ids(account, oauth, label, 60)?;
    lookup_id(account, uid).ok_or_else(|| "未找到该 Gmail 邮件，请刷新列表后重试".to_string())
}

/// 测试连接：验证 OAuth 令牌、代理与 Gmail API 是否可用。
pub(crate) fn probe(account: &Account, password: &str) -> Result<(), String> {
    let oauth = parse_secret_or_err(password)?;
    let _ = api_call(account, &oauth, "GET", "/profile", None)?;
    Ok(())
}

/// 通过 Gmail REST API v1（HTTPS 443）发送一封 RFC 2822 原始邮件。
pub(crate) fn send_raw(account: &Account, raw_mime: &[u8]) -> Result<(), String> {
    let oauth = load_oauth_secret(account)?;
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw_mime);
    let body = serde_json::json!({ "raw": encoded }).to_string();
    let _ = api_call(account, &oauth, "POST", "/messages/send", Some(&body))?;
    Ok(())
}

/// 邮件管理操作（加载未读状态、标为已读/未读、全部已读、移入/恢复回收站）。
pub(crate) fn manage(request: &Request) -> Result<Snapshot, String> {
    let account = &request.account;
    let oauth = load_oauth_secret(account)?;

    match request.action {
        Action::Load => {}
        Action::Read { uid, seen } => {
            let id = resolve_gmail_id(account, &oauth, request.folder, uid)?;
            let body = if seen {
                r#"{"removeLabelIds":["UNREAD"]}"#
            } else {
                r#"{"addLabelIds":["UNREAD"]}"#
            };
            let _ = api_call(account, &oauth, "POST", &format!("/messages/{id}/modify"), Some(body))?;
        }
        Action::ReadAll => {
            let unread_ids = list_message_ids(account, &oauth, "labelIds=INBOX&labelIds=UNREAD", 100)?;
            if !unread_ids.is_empty() {
                let body = serde_json::json!({
                    "ids": unread_ids,
                    "removeLabelIds": ["UNREAD"],
                })
                .to_string();
                let _ = api_call(account, &oauth, "POST", "/messages/batchModify", Some(&body))?;
            }
        }
        Action::Move { uid } => {
            let id = resolve_gmail_id(account, &oauth, request.folder, uid)?;
            let endpoint = if request.folder == Folder::Inbox {
                format!("/messages/{id}/trash")
            } else {
                format!("/messages/{id}/untrash")
            };
            let _ = api_call(account, &oauth, "POST", &endpoint, None)?;
        }
    }

    let label = if request.folder == Folder::Trash { "labelIds=TRASH" } else { "labelIds=INBOX" };
    let limit = request.known.len().clamp(20, 60);
    let ids = list_message_ids(account, &oauth, label, limit)?;
    let mut entries = Vec::with_capacity(ids.len());
    let mut items = Vec::new();

    for id in ids {
        let uid = uid_for_id(&id);
        let reuse = request.validity == Some(GMAIL_VALIDITY) && request.known.contains(&uid);
        if reuse {
            if let Ok(seen) = fetch_seen_flag(account, &oauth, &id) {
                entries.push((uid, seen));
            }
        } else if let Ok((item, seen)) = fetch_raw_item(account, &oauth, &id) {
            entries.push((uid, seen));
            items.push(item);
        }
    }

    Ok(Snapshot {
        validity: GMAIL_VALIDITY,
        entries,
        items,
    })
}

fn collect_cid_parts(
    part: &mailparse::ParsedMail<'_>,
    wanted: &HashSet<String>,
    out: &mut HashMap<String, Vec<u8>>,
) {
    if out.len() >= MAX_CID_IMAGE_PARTS {
        return;
    }
    if !part.subparts.is_empty() {
        for sub in &part.subparts {
            collect_cid_parts(sub, wanted, out);
        }
        return;
    }
    let cid = part
        .headers
        .iter()
        .find(|h| h.get_key().eq_ignore_ascii_case("Content-ID"))
        .map(|h| crate::mail::fetch::normalize_cid(&h.get_value()))
        .filter(|id| !id.is_empty());
    let Some(cid) = cid.filter(|id| wanted.contains(id)) else { return };
    if let Ok(decoded) = part.get_body_raw() {
        if !decoded.is_empty() && decoded.len() <= MAX_CID_IMAGE_BYTES {
            out.insert(cid, decoded);
        }
    }
}

/// 按需从 Gmail REST API 拉取阅读窗口所需的 `cid:` 内嵌图片。
pub(crate) fn fetch_cid_images(
    account: &Account,
    folder: Folder,
    uid: u32,
    wanted: &[String],
) -> Result<HashMap<String, Vec<u8>>, String> {
    let wanted_set: HashSet<String> = wanted
        .iter()
        .map(|c| crate::mail::fetch::normalize_cid(c))
        .filter(|c| !c.is_empty())
        .collect();
    if wanted_set.is_empty() || uid == 0 {
        return Ok(HashMap::new());
    }
    let oauth = load_oauth_secret(account)?;
    let id = resolve_gmail_id(account, &oauth, folder, uid)?;
    let body = api_call(account, &oauth, "GET", &format!("/messages/{id}?format=raw"), None)?;
    let resp: RawMessageResp =
        serde_json::from_str(&body).map_err(|_| "解析 Gmail 邮件图片失败".to_string())?;
    let raw_bytes = decode_base64url(resp.raw.as_deref().unwrap_or_default())?;
    let parsed = mailparse::parse_mail(&raw_bytes).map_err(|_| "解析 Gmail MIME 结构失败".to_string())?;
    let mut out = HashMap::new();
    collect_cid_parts(&parsed, &wanted_set, &mut out);
    Ok(out)
}

/// 按需从 Gmail REST API 拉取指定附件字节。
pub(crate) fn fetch_attachment(
    account: &Account,
    folder: Folder,
    uid: u32,
    target: &mail::Attachment,
) -> Result<Vec<u8>, String> {
    let mut batch = fetch_attachments_batch(account, folder, uid, std::slice::from_ref(target))?;
    batch
        .pop()
        .map(|(_, bytes)| bytes)
        .ok_or_else(|| format!("未在 Gmail 邮件中找到附件「{}」", target.filename))
}

/// 单次请求从 Gmail REST API 批量提取同一封邮件的多个附件。
pub(crate) fn fetch_attachments_batch(
    account: &Account,
    folder: Folder,
    uid: u32,
    targets: &[mail::Attachment],
) -> Result<Vec<(String, Vec<u8>)>, String> {
    if uid == 0 || targets.is_empty() {
        return Ok(Vec::new());
    }
    let oauth = load_oauth_secret(account)?;
    let id = resolve_gmail_id(account, &oauth, folder, uid)?;
    let body = api_call_timeout(account, &oauth, "GET", &format!("/messages/{id}?format=raw"), None, 60)?;
    let resp: RawMessageResp =
        serde_json::from_str(&body).map_err(|_| "解析 Gmail 邮件附件失败".to_string())?;
    let raw_bytes = decode_base64url(resp.raw.as_deref().unwrap_or_default())?;
    let mut out = Vec::with_capacity(targets.len());
    for target in targets {
        let bytes = mail::extract_attachment_bytes_from_raw(&raw_bytes, target)?;
        out.push((target.filename.clone(), bytes));
    }
    Ok(out)
}

fn sleep_stop(stop: &AtomicBool, secs: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !stop.load(Ordering::Relaxed) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        std::thread::sleep(left.min(Duration::from_millis(400)));
    }
    true
}

/// Gmail 后台持续收信循环（走 HTTPS 443 REST API，避免代理节点封锁 IMAP 993 端口）。
pub(crate) fn worker(
    account: Account,
    stop: std::sync::Arc<AtomicBool>,
    interval: std::sync::Arc<AtomicU64>,
    ev: Sender<Event>,
) {
    let mut known_ids: HashSet<String> = HashSet::new();
    let mut initialized = false;
    let mut failures: u32 = 0;

    while !stop.load(Ordering::Relaxed) {
        let _ = ev.send(Event::Status {
            account: account.email.clone(),
            status: Status::Connecting,
        });
        let oauth = match load_oauth_secret(&account) {
            Ok(s) => s,
            Err(e) => {
                let _ = ev.send(Event::Status {
                    account: account.email.clone(),
                    status: Status::Auth(e),
                });
                let delay = 30u64.saturating_mul(2u64.pow(failures.min(2))).min(60);
                failures = failures.saturating_add(1);
                if sleep_stop(&stop, delay) {
                    return;
                }
                continue;
            }
        };

        // 首次连接或重连后先验证拉取收件箱列表。
        let init_result = (|| -> Result<(), String> {
            let ids = list_message_ids(&account, &oauth, "labelIds=INBOX", 20)?;
            if !initialized {
                // 从旧到新发送，保证 recent[0] 为最新邮件。
                for id in ids.iter().rev() {
                    if stop.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    if let Ok((item, _)) = fetch_raw_item(&account, &oauth, id) {
                        let _ = ev.send(Event::Mail { item, new: false });
                    }
                    known_ids.insert(id.clone());
                }
                initialized = true;
            } else {
                let fresh: Vec<String> = ids.into_iter().filter(|id| !known_ids.contains(id)).collect();
                for id in fresh.into_iter().rev() {
                    if stop.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    if let Ok((item, _)) = fetch_raw_item(&account, &oauth, &id) {
                        let _ = ev.send(Event::Mail { item, new: true });
                    }
                    known_ids.insert(id);
                }
            }
            Ok(())
        })();

        if let Err(err) = init_result {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let _ = ev.send(Event::Status {
                account: account.email.clone(),
                status: Status::Failed(err),
            });
            let delay = 15u64.saturating_mul(2u64.pow(failures.min(3))).min(60);
            failures = failures.saturating_add(1);
            if sleep_stop(&stop, delay) {
                return;
            }
            continue;
        }

        failures = 0;
        let _ = ev.send(Event::Status {
            account: account.email.clone(),
            status: Status::Ready,
        });

        // 轻量 HTTPS 轮询：每 20~30 秒检查一次最新 15 封收件箱 ID，几乎零开销。
        loop {
            let poll_secs = interval.load(Ordering::Relaxed).clamp(15, 30);
            if sleep_stop(&stop, poll_secs) {
                return;
            }
            match list_message_ids(&account, &oauth, "labelIds=INBOX", 15) {
                Ok(ids) => {
                    let fresh: Vec<String> = ids.into_iter().filter(|id| !known_ids.contains(id)).collect();
                    for id in fresh.into_iter().rev() {
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        if let Ok((item, _)) = fetch_raw_item(&account, &oauth, &id) {
                            let _ = ev.send(Event::Mail { item, new: true });
                        }
                        known_ids.insert(id);
                    }
                    if known_ids.len() > 200 {
                        // 防止长期运行内存增长，保留最近收到的 ID。
                        known_ids = list_message_ids(&account, &oauth, "labelIds=INBOX", 60)
                            .unwrap_or_default()
                            .into_iter()
                            .collect();
                    }
                }
                Err(err) => {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let _ = ev.send(Event::Status {
                        account: account.email.clone(),
                        status: Status::Failed(err),
                    });
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uid_for_id_is_deterministic_and_nonzero() {
        let a = uid_for_id("192a3b4c5d6e7f80");
        let b = uid_for_id("192a3b4c5d6e7f80");
        let c = uid_for_id("192a3b4c5d6e7f81");
        assert_ne!(a, 0);
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn parses_gmail_raw_message_into_item_and_unread_flag() {
        let account = Account {
            email: "demo@gmail.com".into(),
            provider: mail::Provider::Gmail,
            custom: None,
            enabled: true,
            use_windows_proxy: true,
        };
        let mime = concat!(
            "From: GitHub <noreply@github.com>\r\n",
            "Subject: Verification code 482913\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n\r\n",
            "Your login code is 482913.\r\n"
        );
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mime.as_bytes());
        let resp = RawMessageResp {
            id: "1940abcdef123456".into(),
            label_ids: vec!["INBOX".into(), "UNREAD".into()],
            internal_date: Some("1765500000000".into()),
            raw: Some(raw),
        };
        let (item, seen) = item_from_raw(&account, &resp).unwrap();
        assert!(!seen);
        assert_eq!(item.from, "GitHub");
        assert_eq!(item.subject, "Verification code 482913");
        assert_eq!(item.code.as_deref(), Some("482913"));
        assert_eq!(item.received_unix, Some(1_765_500_000));
        assert_eq!(item.uid, uid_for_id("1940abcdef123456"));
    }

    #[test]
    fn extracts_cid_inline_images_from_raw_mime() {
        let png = b"\x89PNG\r\n\x1a\nfakepng";
        let b64 = base64::engine::general_purpose::STANDARD.encode(png);
        let mime = format!(
            "From: a@b.c\r\nSubject: img\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=BND\r\n\r\n\
            --BND\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<img src=\"cid:logo01@gmail\">\r\n\
            --BND\r\nContent-Type: image/png\r\nContent-ID: <logo01@gmail>\r\nContent-Transfer-Encoding: base64\r\n\r\n{b64}\r\n--BND--\r\n"
        );
        let parsed = mailparse::parse_mail(mime.as_bytes()).unwrap();
        let wanted: HashSet<String> = ["logo01@gmail".to_string()].into_iter().collect();
        let mut out = HashMap::new();
        collect_cid_parts(&parsed, &wanted, &mut out);
        assert_eq!(out.get("logo01@gmail").map(Vec::as_slice), Some(png.as_slice()));
    }

    #[test]
    fn parses_gmail_attachments_and_extracts_bytes_on_demand() {
        let account = Account {
            email: "demo@gmail.com".into(),
            provider: mail::Provider::Gmail,
            custom: None,
            enabled: true,
            use_windows_proxy: true,
        };
        let pdf = b"%PDF-1.4 gmail-invoice";
        let pdf_b64 = base64::engine::general_purpose::STANDARD.encode(pdf);
        let mime = format!(
            "From: Billing <bill@example.com>\r\n\
Subject: Invoice\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=GML\r\n\r\n\
--GML\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nSee attachment.\r\n\
--GML\r\nContent-Type: application/pdf; name=\"invoice.pdf\"\r\nContent-Disposition: attachment; filename=\"invoice.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{pdf_b64}\r\n\
--GML--\r\n"
        );
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mime.as_bytes());
        let resp = RawMessageResp {
            id: "1940abcdef999999".into(),
            label_ids: vec!["INBOX".into()],
            internal_date: Some("1765500000000".into()),
            raw: Some(raw),
        };
        let (item, _) = item_from_raw(&account, &resp).unwrap();
        assert_eq!(item.attachments.len(), 1);
        assert_eq!(item.attachments[0].filename, "invoice.pdf");
        assert_eq!(item.attachments[0].part, "2");
        let extracted = mail::extract_attachment_bytes_from_raw(mime.as_bytes(), &item.attachments[0]).unwrap();
        assert_eq!(extracted, pdf);
    }
}
