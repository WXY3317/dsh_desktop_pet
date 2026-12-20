//! Gmail OAuth 2.0（PKCE 浏览器授权 + IMAP XOAUTH2 认证）。
//!
//! 流程与 Thunderbird 一致：
//! 1. 本地起临时回环监听 `127.0.0.1:<port>/callback`，唤起系统浏览器完成 Google 登录与授权；
//! 2. 用授权码换取 `refresh_token` 和 `access_token`，`refresh_token` 仅保存在 Windows 凭据管理器；
//! 3. 连接 `imap.gmail.com:993` 时自动刷新 `access_token`，通过 `AUTHENTICATE XOAUTH2` 登录。
//!
//! 安全边界：不内置、不冒用任何第三方客户端（如 Thunderbird）的 OAuth Client ID / Secret；
//! 用户导入或填写自己的 Google Cloud Desktop OAuth 凭证后，即可一键浏览器登录任意 Gmail 账号。

use base64::Engine;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const GOOGLE_USERINFO_URL: &str = "https://openidconnect.googleapis.com/v1/userinfo";
pub const GOOGLE_CONSOLE_CREDENTIALS_URL: &str = "https://console.cloud.google.com/apis/credentials";
const GMAIL_SCOPE: &str = "https://mail.google.com/ openid email";
const CLIENT_KEYRING_NAME: &str = "__daozai_gmail_oauth_client__";
const SECRET_PREFIX: &str = "oauth2:";

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OAuthClient {
    pub client_id: String,
    pub client_secret: String,
}

impl OAuthClient {
    pub fn is_valid(&self) -> bool {
        !self.client_id.trim().is_empty() && !self.client_secret.trim().is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OAuthSecret {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
}

pub fn is_oauth_secret(raw: &str) -> bool {
    raw.starts_with(SECRET_PREFIX)
}

pub fn parse_oauth_secret(raw: &str) -> Option<OAuthSecret> {
    let json = raw.strip_prefix(SECRET_PREFIX)?;
    let secret: OAuthSecret = serde_json::from_str(json).ok()?;
    if secret.client_id.trim().is_empty() || secret.refresh_token.trim().is_empty() {
        return None;
    }
    Some(secret)
}

pub fn encode_oauth_secret(secret: &OAuthSecret) -> String {
    format!("{SECRET_PREFIX}{}", serde_json::to_string(secret).unwrap_or_default())
}

/// 解析 Google Cloud Console 下载的 `client_secret_*.json`（支持 `installed` / `web` / 扁平 JSON）。
pub fn parse_client_json(raw: &str) -> Result<OAuthClient, String> {
    let val: serde_json::Value =
        serde_json::from_str(raw.trim()).map_err(|_| "不是有效的 JSON 凭证文件".to_string())?;
    let node = val
        .get("installed")
        .or_else(|| val.get("web"))
        .unwrap_or(&val);
    let client_id = node
        .get("client_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "JSON 中缺少 client_id 字段".to_string())?;
    let client_secret = node
        .get("client_secret")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "JSON 中缺少 client_secret 字段".to_string())?;
    Ok(OAuthClient {
        client_id: client_id.to_string(),
        client_secret: client_secret.to_string(),
    })
}

pub fn load_saved_client() -> Option<OAuthClient> {
    if let (Ok(id), Ok(secret)) = (
        std::env::var("DAOZAI_GMAIL_OAUTH_CLIENT_ID"),
        std::env::var("DAOZAI_GMAIL_OAUTH_CLIENT_SECRET"),
    ) {
        let client = OAuthClient {
            client_id: id.trim().to_string(),
            client_secret: secret.trim().to_string(),
        };
        if client.is_valid() {
            return Some(client);
        }
    }
    let raw = crate::mail::secrets::load(CLIENT_KEYRING_NAME).ok()?;
    serde_json::from_str::<OAuthClient>(&raw).ok().filter(OAuthClient::is_valid)
}

pub fn save_client(client: &OAuthClient) -> Result<(), String> {
    let clean = OAuthClient {
        client_id: client.client_id.trim().to_string(),
        client_secret: client.client_secret.trim().to_string(),
    };
    if !clean.is_valid() {
        return Err("请填写完整的 Google OAuth Client ID 和 Client Secret".into());
    }
    let raw = serde_json::to_string(&clean).map_err(|_| "无法序列化 OAuth 客户端配置".to_string())?;
    crate::mail::secrets::save(CLIENT_KEYRING_NAME, &raw)
}

pub fn clear_client() {
    crate::mail::secrets::delete(CLIENT_KEYRING_NAME);
}

// ---------------------------------------------------------------- Access Token 缓存与刷新

static TOKEN_CACHE: OnceLock<Mutex<HashMap<String, (String, Instant)>>> = OnceLock::new();

fn token_cache() -> &'static Mutex<HashMap<String, (String, Instant)>> {
    TOKEN_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn cache_access_token(credential_key: &str, token: String, expires_in_secs: u64) {
    let ttl = expires_in_secs.saturating_sub(90).max(60);
    if let Ok(mut map) = token_cache().lock() {
        map.insert(credential_key.to_string(), (token, Instant::now() + Duration::from_secs(ttl)));
    }
}

pub fn invalidate_access_token(credential_key: &str) {
    if let Ok(mut map) = token_cache().lock() {
        map.remove(credential_key);
    }
}

fn build_http_agent(use_windows_proxy: bool) -> Result<ureq::Agent, String> {
    let mut builder = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(15))
        .redirects(3);
    if use_windows_proxy {
        #[cfg(any(windows, target_os = "linux"))]
        {
            let proxy_url = crate::quota::system_proxy().ok_or_else(|| {
                if cfg!(target_os = "linux") {
                    "未检测到可用的系统手动 HTTP 代理，请检查 Clash 或系统代理设置".to_string()
                } else {
                    "未检测到可用的 Windows 手动 HTTP 代理，请检查 Clash 或系统代理设置".to_string()
                }
            })?;
            let proxy = ureq::Proxy::new(&proxy_url).map_err(|_| "系统代理地址无效".to_string())?;
            builder = builder.proxy(proxy);
        }
    }
    Ok(builder.build())
}

#[derive(Debug)]
pub enum TokenError {
    Revoked(String),
    Network(String),
}

impl TokenError {
    pub fn message(&self) -> &str {
        match self {
            TokenError::Revoked(s) | TokenError::Network(s) => s,
        }
    }
}

pub fn access_token(
    credential_key: &str,
    secret: &OAuthSecret,
    use_windows_proxy: bool,
    force_refresh: bool,
) -> Result<String, TokenError> {
    if !force_refresh {
        if let Ok(map) = token_cache().lock() {
            if let Some((token, expiry)) = map.get(credential_key) {
                if Instant::now() < *expiry {
                    return Ok(token.clone());
                }
            }
        }
    }
    let agent = build_http_agent(use_windows_proxy).map_err(TokenError::Network)?;
    let form = [
        ("client_id", secret.client_id.as_str()),
        ("client_secret", secret.client_secret.as_str()),
        ("refresh_token", secret.refresh_token.as_str()),
        ("grant_type", "refresh_token"),
    ];
    let response = match agent.post(GOOGLE_TOKEN_URL).send_form(&form) {
        Ok(resp) => resp,
        Err(ureq::Error::Status(status, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            if body.contains("invalid_grant") || status == 400 || status == 401 {
                invalidate_access_token(credential_key);
                return Err(TokenError::Revoked("Google 授权已失效或被撤销，请重新在浏览器授权登录".into()));
            }
            return Err(TokenError::Network(format!("刷新 Google 授权令牌失败（HTTP {status}）")));
        }
        Err(_) => {
            let hint = if use_windows_proxy {
                "无法通过代理连接 Google 授权服务器，请检查 Clash / 系统代理是否运行"
            } else {
                "无法直连 Google 授权服务器，如使用 Clash 等代理请将连接方式切为「使用 Windows 手动代理」"
            };
            return Err(TokenError::Network(hint.into()));
        }
    };
    let raw = response
        .into_string()
        .map_err(|_| TokenError::Network("读取 Google 授权响应失败".into()))?;
    let json: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|_| TokenError::Network("Google 授权服务器返回格式异常".into()))?;
    let token = json
        .get("access_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| TokenError::Network("Google 未返回 access_token".into()))?
        .to_string();
    let expires_in = json.get("expires_in").and_then(|v| v.as_u64()).unwrap_or(3500);
    cache_access_token(credential_key, token.clone(), expires_in);
    Ok(token)
}

// ---------------------------------------------------------------- PKCE + 浏览器回环登录

pub struct LoginResult {
    pub email: String,
    pub secret: String,
    pub access_token: String,
    pub expires_in: u64,
    pub use_windows_proxy: bool,
}

pub struct BrowserLogin {
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<Result<LoginResult, String>>,
    pub auth_url: String,
}

impl BrowserLogin {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn try_recv(&self) -> Option<Result<LoginResult, String>> {
        self.rx.try_recv().ok()
    }
}

impl Drop for BrowserLogin {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let rng = SystemRandom::new();
    let mut buf = [0u8; N];
    rng.fill(&mut buf).map_err(|_| "生成安全随机数失败".to_string())?;
    Ok(buf)
}

fn pkce_challenge(verifier: &str) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest.as_ref())
}

fn build_auth_url(
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    challenge: &str,
    login_hint: Option<&str>,
) -> String {
    let mut parsed = url::Url::parse(GOOGLE_AUTH_URL).expect("google auth url");
    {
        let mut q = parsed.query_pairs_mut();
        q.append_pair("client_id", client_id);
        q.append_pair("redirect_uri", redirect_uri);
        q.append_pair("response_type", "code");
        q.append_pair("scope", GMAIL_SCOPE);
        q.append_pair("access_type", "offline");
        q.append_pair("prompt", "consent");
        q.append_pair("code_challenge", challenge);
        q.append_pair("code_challenge_method", "S256");
        q.append_pair("state", state);
        if let Some(hint) = login_hint.map(str::trim).filter(|s| s.contains('@')) {
            q.append_pair("login_hint", hint);
        }
    }
    parsed.into()
}

fn parse_callback_query(request_line: &str) -> Result<HashMap<String, String>, String> {
    let path = request_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| "浏览器回调请求格式无效".to_string())?;
    let full = format!("http://127.0.0.1{path}");
    let parsed = url::Url::parse(&full).map_err(|_| "浏览器回调地址解析失败".to_string())?;
    Ok(parsed.query_pairs().into_owned().collect())
}

fn email_from_id_token(id_token: &str) -> Option<String> {
    let payload_b64 = id_token.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64.as_bytes())
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload_b64.as_bytes()))
        .ok()?;
    let val: serde_json::Value = serde_json::from_slice(&decoded).ok()?;
    val.get("email")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| s.contains('@'))
        .map(str::to_string)
}

fn fetch_userinfo_email(agent: &ureq::Agent, access_token: &str) -> Option<String> {
    let resp = agent
        .get(GOOGLE_USERINFO_URL)
        .set("Authorization", &format!("Bearer {access_token}"))
        .call()
        .ok()?;
    let raw = resp.into_string().ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    val.get("email")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| s.contains('@'))
        .map(str::to_string)
}

fn write_http_html(stream: &mut std::net::TcpStream, status: &str, title: &str, detail: &str) {
    let html = format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><title>{title}</title>\
        <style>body{{font-family:'Segoe UI','Microsoft YaHei',sans-serif;background:#f2f4f8;color:#14181f;\
        display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0}}\
        .card{{background:#fff;border:1px solid #e2e6ee;border-radius:14px;padding:28px 34px;max-width:420px;text-align:center;\
        box-shadow:0 8px 24px rgba(15,23,42,.06)}}h2{{margin:0 0 10px;font-size:19px}}p{{margin:0;color:#64748b;font-size:14px;line-height:1.6}}</style></head>\
        <body><div class=\"card\"><h2>{title}</h2><p>{detail}</p></div></body></html>"
    );
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

pub fn start_browser_login(
    client: OAuthClient,
    login_hint: Option<String>,
    use_windows_proxy: bool,
) -> Result<BrowserLogin, String> {
    if !client.is_valid() {
        return Err("请先配置 Google OAuth Client ID 和 Client Secret".into());
    }
    let verifier_bytes = random_bytes::<32>()?;
    let code_verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(verifier_bytes);
    let challenge = pkce_challenge(&code_verifier);
    let state_bytes = random_bytes::<16>()?;
    let state: String = state_bytes.iter().map(|b| format!("{b:02x}")).collect();

    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("无法启动本地授权回调服务：{e}"))?;
    let port = listener.local_addr().map_err(|e| format!("无法获取回调端口：{e}"))?.port();
    listener.set_nonblocking(true).map_err(|e| format!("回调服务初始化失败：{e}"))?;

    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let auth_url = build_auth_url(&client.client_id, &redirect_uri, &state, &challenge, login_hint.as_deref());
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_thread = cancel.clone();
    let (tx, rx) = mpsc::channel();

    let _ = std::thread::Builder::new().name("daozai-gmail-oauth".into()).spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(180);
        let result = (|| -> Result<LoginResult, String> {
            let mut stream = loop {
                if cancel_thread.load(Ordering::Relaxed) {
                    return Err("已取消 Google 浏览器登录".into());
                }
                if Instant::now() >= deadline {
                    return Err("等待浏览器授权超时（3 分钟），请重试".into());
                }
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(80));
                    }
                    Err(e) => return Err(format!("接收浏览器回调失败：{e}")),
                }
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).map_err(|e| format!("读取回调数据失败：{e}"))?;
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or_default();
            let params = parse_callback_query(first_line)?;

            if let Some(err) = params.get("error") {
                write_http_html(&mut stream, "400 Bad Request", "Google 授权未完成", "你取消了授权或账号拒绝了访问，可以关闭此页面返回岛仔。");
                return Err(format!("Google 授权被拒绝或取消（{err}）"));
            }
            if params.get("state").map(String::as_str) != Some(state.as_str()) {
                write_http_html(&mut stream, "400 Bad Request", "授权校验失败", "安全 state 不匹配，请返回岛仔重新发起登录。");
                return Err("授权回调安全校验失败（state 不匹配）".into());
            }
            let Some(code) = params.get("code").filter(|c| !c.is_empty()) else {
                write_http_html(&mut stream, "400 Bad Request", "未收到授权码", "回调中缺少 code 参数，请返回岛仔重试。");
                return Err("回调中缺少授权码".into());
            };

            write_http_html(
                &mut stream,
                "200 OK",
                "Google 邮箱授权成功",
                "岛仔正在完成 Gmail 连接配置，你可以关闭此标签页返回岛仔。",
            );

            let agent = build_http_agent(use_windows_proxy)?;
            let form = [
                ("code", code.as_str()),
                ("client_id", client.client_id.as_str()),
                ("client_secret", client.client_secret.as_str()),
                ("redirect_uri", redirect_uri.as_str()),
                ("code_verifier", code_verifier.as_str()),
                ("grant_type", "authorization_code"),
            ];
            let resp = match agent.post(GOOGLE_TOKEN_URL).send_form(&form) {
                Ok(r) => r,
                Err(ureq::Error::Status(status, r)) => {
                    let body = r.into_string().unwrap_or_default();
                    return Err(format!("换取 Google 令牌失败（HTTP {status}）：{}", body.chars().take(160).collect::<String>()));
                }
                Err(_) => {
                    let hint = if use_windows_proxy {
                        "换取令牌时代理连接失败，请检查 Clash / Windows 代理设置"
                    } else {
                        "无法直连 oauth2.googleapis.com，请将连接方式切为「使用 Windows 手动代理」后重试"
                    };
                    return Err(hint.into());
                }
            };
            let raw = resp.into_string().map_err(|_| "读取 Google 令牌响应失败".to_string())?;
            let json: serde_json::Value = serde_json::from_str(&raw).map_err(|_| "解析 Google 令牌响应失败".to_string())?;
            let access_token = json
                .get("access_token")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Google 未返回 access_token".to_string())?
                .to_string();
            let refresh_token = json
                .get("refresh_token")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Google 未返回 refresh_token，请在 Google 账号安全页移除旧授权后重试".to_string())?
                .to_string();
            let expires_in = json.get("expires_in").and_then(|v| v.as_u64()).unwrap_or(3500);

            let email = json
                .get("id_token")
                .and_then(|v| v.as_str())
                .and_then(email_from_id_token)
                .or_else(|| fetch_userinfo_email(&agent, &access_token))
                .or_else(|| login_hint.filter(|s| s.contains('@')))
                .ok_or_else(|| "已获取令牌但未能识别 Gmail 地址，请先在上方填写邮箱后再授权".to_string())?;

            let secret = encode_oauth_secret(&OAuthSecret {
                client_id: client.client_id,
                client_secret: client.client_secret,
                refresh_token,
            });
            Ok(LoginResult {
                email,
                secret,
                access_token,
                expires_in,
                use_windows_proxy,
            })
        })();
        let _ = tx.send(result);
    });

    Ok(BrowserLogin { cancel, rx, auth_url })
}

/// 打开原生文件选择框导入 Google Cloud 下载的 `client_secret_*.json`（仅在 Windows 设置页点击按钮时调用）。
#[cfg(windows)]
pub fn pick_client_json_file() -> Option<Result<OAuthClient, String>> {
    use std::path::PathBuf;
    let output = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-Command",
            "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Filter = 'Google OAuth JSON (*.json)|*.json|All Files (*.*)|*.*'; $d.Title = '选择 Google Cloud OAuth 桌面端凭证 JSON'; if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8; Write-Output $d.FileName }",
        ])
        .output()
        .ok()?;
    let path_str = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path_str.is_empty() {
        return None;
    }
    let path = PathBuf::from(path_str);
    let raw = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) => return Some(Err(format!("读取凭证文件失败：{e}"))),
    };
    Some(parse_client_json(&raw))
}

#[cfg(target_os = "linux")]
pub fn pick_client_json_file() -> Option<Result<OAuthClient, String>> {
    let files = crate::system::pick_files_for("选择 Google Cloud OAuth 桌面端凭证 JSON", false).ok()?;
    let path = files.into_iter().next()?;
    let raw = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) => return Some(Err(format!("读取凭证文件失败：{e}"))),
    };
    Some(parse_client_json(&raw))
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn pick_client_json_file() -> Option<Result<OAuthClient, String>> {
    None
}

// ---------------------------------------------------------------- IMAP XOAUTH2

pub struct Xoauth2 {
    pub user: String,
    pub token: String,
}

impl Xoauth2 {
    pub fn initial_response(&self) -> String {
        format!("user={}\x01auth=Bearer {}\x01\x01", self.user, self.token)
    }
}

#[cfg(any(windows, target_os = "linux"))]
impl imap::Authenticator for Xoauth2 {
    type Response = String;

    fn process(&self, challenge: &[u8]) -> Self::Response {
        if challenge.is_empty() {
            self.initial_response()
        } else {
            // 收到非空错误 JSON 质询时必须回复空行以结束 XOAUTH2 握手。
            String::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_google_desktop_and_flat_oauth_client_json() {
        let desktop = r#"{"installed":{"client_id":"123.apps.googleusercontent.com","client_secret":"GOCSPX-abc","redirect_uris":["http://localhost"]}}"#;
        let c = parse_client_json(desktop).unwrap();
        assert_eq!(c.client_id, "123.apps.googleusercontent.com");
        assert_eq!(c.client_secret, "GOCSPX-abc");

        let flat = r#"{"client_id":"flat-id","client_secret":"flat-secret"}"#;
        let c2 = parse_client_json(flat).unwrap();
        assert_eq!(c2.client_id, "flat-id");
        assert_eq!(c2.client_secret, "flat-secret");

        assert!(parse_client_json("{}").is_err());
    }

    #[test]
    fn encodes_and_decodes_oauth_keyring_secret_and_distinguishes_app_password() {
        let secret = OAuthSecret {
            client_id: "id".into(),
            client_secret: "sec".into(),
            refresh_token: "1//refresh".into(),
        };
        let encoded = encode_oauth_secret(&secret);
        assert!(is_oauth_secret(&encoded));
        assert_eq!(parse_oauth_secret(&encoded), Some(secret));
        assert!(!is_oauth_secret("abcd efgh ijkl mnop"));
        assert!(parse_oauth_secret("abcd efgh ijkl mnop").is_none());
    }

    #[test]
    fn builds_pkce_auth_url_and_parses_callback_and_id_token() {
        let challenge = pkce_challenge("test-verifier");
        let url = build_auth_url("cid", "http://127.0.0.1:43210/callback", "st123", &challenge, Some("me@gmail.com"));
        assert!(url.contains("scope=https%3A%2F%2Fmail.google.com%2F+openid+email"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("access_type=offline"));
        assert!(url.contains("login_hint=me%40gmail.com"));

        let params = parse_callback_query("GET /callback?state=st123&code=4%2F0Abc HTTP/1.1").unwrap();
        assert_eq!(params.get("state").map(String::as_str), Some("st123"));
        assert_eq!(params.get("code").map(String::as_str), Some("4/0Abc"));

        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(r#"{"email":"user@gmail.com"}"#);
        let jwt = format!("eyJhbGciOiJSUzI1NiJ9.{payload}.sig");
        assert_eq!(email_from_id_token(&jwt).as_deref(), Some("user@gmail.com"));
    }

    #[test]
    fn xoauth2_formats_initial_response_and_aborts_on_error_challenge() {
        let auth = Xoauth2 { user: "alice@gmail.com".into(), token: "ya29.token".into() };
        assert_eq!(auth.initial_response(), "user=alice@gmail.com\x01auth=Bearer ya29.token\x01\x01");
        #[cfg(windows)]
        {
            use imap::Authenticator;
            assert_eq!(auth.process(b""), "user=alice@gmail.com\x01auth=Bearer ya29.token\x01\x01");
            assert_eq!(auth.process(br#"{"status":"400"}"#), "");
        }
    }
}
