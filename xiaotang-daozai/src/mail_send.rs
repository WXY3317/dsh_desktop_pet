//! 邮件发送引擎：
//! - Gmail：通过 `gmail_api::send_raw` 走官方 HTTPS 443 REST API（兼容代理与 OAuth 2.0 令牌）。
//! - QQ / 163 / 126 / 腾讯企业邮 / iCloud / 自定义邮箱：通过原生 TLS（465 隐式 TLS 或 587 STARTTLS）直连 SMTP。

use crate::mail::{Account, Provider};
use base64::Engine;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 一封待发送的邮件草稿。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutgoingMail {
    pub to: String,
    pub cc: String,
    pub subject: String,
    pub body: String,
    /// 回复场景下原邮件的 Message-ID，用于写入 `In-Reply-To` / `References`。
    pub in_reply_to: Option<String>,
}

/// 解析逗号/分号/换行分隔的收件人列表，提取规范邮箱地址并校验合法性。
pub fn parse_recipients(raw: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for token in raw.split([',', '，', ';', '；', '\n', '\r']) {
        let piece = token.trim();
        if piece.is_empty() {
            continue;
        }
        let addr = if let (Some(l), Some(r)) = (piece.rfind('<'), piece.rfind('>')) {
            if l < r {
                piece[l + 1..r].trim()
            } else {
                piece
            }
        } else {
            piece
        };
        let addr = addr.trim_matches(|c| matches!(c, '"' | '\'' | ' ' | '\t'));
        if !is_valid_email(addr) {
            return Err(format!("邮箱地址格式无效：{piece}"));
        }
        if !out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(addr)) {
            out.push(addr.to_string());
        }
    }
    Ok(out)
}

fn is_valid_email(addr: &str) -> bool {
    if addr.is_empty() || addr.len() > 254 || addr.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let Some((local, domain)) = addr.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

/// RFC 2047 UTF-8 Base64 编码邮件头（主题等含非 ASCII 字符时自动编码）。
fn encode_header_utf8(value: &str) -> String {
    let clean: String = value.chars().filter(|&c| c != '\r' && c != '\n').collect();
    if clean.is_ascii() {
        clean
    } else {
        let b64 = base64::engine::general_purpose::STANDARD.encode(clean.as_bytes());
        format!("=?UTF-8?B?{b64}?=")
    }
}

/// 构造标准 RFC 2822 + UTF-8 Base64 MIME 原始邮件字节流。
pub fn build_mime(
    from: &str,
    to: &[String],
    cc: &[String],
    subject: &str,
    body: &str,
    in_reply_to: Option<&str>,
) -> Vec<u8> {
    let now_rfc2822 = chrono::Local::now().to_rfc2822();
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let domain = from.split_once('@').map(|(_, d)| d).unwrap_or("daozai.local");
    let msg_id = format!("<daozai-{nonce}-{}.{domain}>", std::process::id());

    let mut out = String::with_capacity(body.len() * 2 + 512);
    out.push_str(&format!("From: <{from}>\r\n"));
    out.push_str(&format!("To: {}\r\n", to.join(", ")));
    if !cc.is_empty() {
        out.push_str(&format!("Cc: {}\r\n", cc.join(", ")));
    }
    out.push_str(&format!("Subject: {}\r\n", encode_header_utf8(subject)));
    out.push_str(&format!("Date: {now_rfc2822}\r\n"));
    out.push_str(&format!("Message-ID: {msg_id}\r\n"));
    if let Some(reply_id) = in_reply_to.map(str::trim).filter(|s| !s.is_empty() && !s.contains(['\r', '\n'])) {
        let wrapped = if reply_id.starts_with('<') && reply_id.ends_with('>') {
            reply_id.to_string()
        } else {
            format!("<{reply_id}>")
        };
        out.push_str(&format!("In-Reply-To: {wrapped}\r\n"));
        out.push_str(&format!("References: {wrapped}\r\n"));
    }
    out.push_str("MIME-Version: 1.0\r\n");
    out.push_str("Content-Type: text/plain; charset=UTF-8\r\n");
    out.push_str("Content-Transfer-Encoding: base64\r\n");
    out.push_str("\r\n");

    let normalized = body.replace("\r\n", "\n").replace('\n', "\r\n");
    let b64 = base64::engine::general_purpose::STANDARD.encode(normalized.as_bytes());
    for chunk in b64.as_bytes().chunks(76) {
        if let Ok(line) = std::str::from_utf8(chunk) {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    out.into_bytes()
}

/// 根据收信服务商推导 SMTP 主机、端口与是否使用 STARTTLS。
pub fn smtp_endpoint(account: &Account) -> Result<(String, u16, bool), String> {
    match account.provider {
        Provider::Qq => Ok(("smtp.qq.com".into(), 465, false)),
        Provider::Mail163 => Ok(("smtp.163.com".into(), 465, false)),
        Provider::Mail126 => Ok(("smtp.126.com".into(), 465, false)),
        Provider::Exmail => Ok(("smtp.exmail.qq.com".into(), 465, false)),
        Provider::ICloud => Ok(("smtp.mail.me.com".into(), 587, true)),
        Provider::Custom => {
            let (imap_host, _, _) = account.endpoint()?;
            let smtp_host = if let Some(rest) = imap_host.strip_prefix("imap.") {
                format!("smtp.{rest}")
            } else if let Some(rest) = imap_host.strip_prefix("IMAP.") {
                format!("smtp.{rest}")
            } else {
                imap_host
            };
            Ok((smtp_host, 465, false))
        }
        Provider::Gmail => Err("Gmail 请走官方 HTTPS API 发送".into()),
        Provider::Microsoft => Err(crate::mail::MICROSOFT_UNSUPPORTED.into()),
    }
}

/// 发送邮件（按服务商自动走 Gmail REST API 或 SMTP TLS）。
#[cfg(any(windows, target_os = "linux"))]
pub fn send(account: &Account, draft: &OutgoingMail) -> Result<String, String> {
    let from = account.email.trim();
    if !is_valid_email(from) {
        return Err("发件人邮箱地址无效".into());
    }
    let to = parse_recipients(&draft.to)?;
    if to.is_empty() {
        return Err("请填写至少一个收件人邮箱地址".into());
    }
    let cc = parse_recipients(&draft.cc)?;
    let subject = draft.subject.trim();
    if subject.is_empty() {
        return Err("请填写邮件主题".into());
    }
    let raw_mime = build_mime(from, &to, &cc, subject, &draft.body, draft.in_reply_to.as_deref());

    if account.provider == Provider::Gmail {
        crate::gmail_api::send_raw(account, &raw_mime)?;
        return Ok(format!("已通过 {} 发送邮件", account.email));
    }

    let (_, _, username) = account.endpoint()?;
    let (host, port, starttls) = smtp_endpoint(account)?;
    let password = crate::mail::secrets::load(&account.credential_key())?;
    let mut rcpts = to;
    rcpts.extend(cc);
    send_smtp(&host, port, starttls, &username, &password, from, &rcpts, &raw_mime)?;
    Ok(format!("已通过 {} 发送邮件", account.email))
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn send(_account: &Account, _draft: &OutgoingMail) -> Result<String, String> {
    Err("当前平台不支持发送邮件".into())
}

#[cfg(any(windows, target_os = "linux"))]
fn send_smtp(
    host: &str,
    port: u16,
    starttls: bool,
    username: &str,
    password: &str,
    from: &str,
    rcpts: &[String],
    raw_mime: &[u8],
) -> Result<(), String> {
    let tls = native_tls::TlsConnector::builder()
        .min_protocol_version(Some(native_tls::Protocol::Tlsv12))
        .build()
        .map_err(|e| format!("SMTP TLS 初始化失败：{e}"))?;
    let tcp = TcpStream::connect((host, port)).map_err(|e| format!("无法连接发件服务器 {host}:{port}：{e}"))?;
    let timeout = Some(Duration::from_secs(20));
    let _ = tcp.set_read_timeout(timeout);
    let _ = tcp.set_write_timeout(timeout);

    if starttls {
        let mut plain = SmtpConn::new(tcp);
        plain.expect_code(220, "等待 SMTP 服务器问候")?;
        plain.cmd_expect("EHLO daozai.local", 250, "SMTP 握手")?;
        plain.cmd_expect("STARTTLS", 220, "升级 TLS 加密")?;
        let raw_tcp = plain.into_inner();
        let stream = tls
            .connect(host, raw_tcp)
            .map_err(|e| format!("SMTP TLS 握手失败：{e}"))?;
        let mut secure = SmtpConn::new(stream);
        smtp_session(&mut secure, username, password, from, rcpts, raw_mime)
    } else {
        let stream = tls
            .connect(host, tcp)
            .map_err(|e| format!("SMTP TLS 握手失败：{e}"))?;
        let mut secure = SmtpConn::new(stream);
        secure.expect_code(220, "等待 SMTP 服务器问候")?;
        smtp_session(&mut secure, username, password, from, rcpts, raw_mime)
    }
}

struct SmtpConn<S: Read + Write> {
    reader: BufReader<S>,
}

impl<S: Read + Write> SmtpConn<S> {
    fn new(stream: S) -> Self {
        Self {
            reader: BufReader::new(stream),
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn into_inner(self) -> S {
        self.reader.into_inner()
    }

    fn read_reply(&mut self) -> Result<(u16, String), String> {
        let mut lines = Vec::new();
        let mut code = 0u16;
        for _ in 0..64 {
            let mut line = String::new();
            let n = self
                .reader
                .read_line(&mut line)
                .map_err(|e| format!("读取 SMTP 响应失败：{e}"))?;
            if n == 0 {
                return Err("SMTP 服务器意外断开连接".into());
            }
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.len() >= 3 {
                if let Ok(parsed) = trimmed[..3].parse::<u16>() {
                    code = parsed;
                }
            }
            lines.push(trimmed.to_string());
            let cont = trimmed.as_bytes().get(3) == Some(&b'-');
            if !cont {
                break;
            }
        }
        Ok((code, lines.join(" | ")))
    }

    fn send_line(&mut self, line: &str) -> Result<(), String> {
        let writer = self.reader.get_mut();
        writer
            .write_all(line.as_bytes())
            .and_then(|_| writer.write_all(b"\r\n"))
            .and_then(|_| writer.flush())
            .map_err(|e| format!("发送 SMTP 指令失败：{e}"))
    }

    fn expect_code(&mut self, expected: u16, stage: &str) -> Result<String, String> {
        let (code, text) = self.read_reply()?;
        if code == expected {
            Ok(text)
        } else {
            Err(format!("{stage}失败（{code}）：{text}"))
        }
    }

    fn cmd_expect(&mut self, cmd: &str, expected: u16, stage: &str) -> Result<String, String> {
        self.send_line(cmd)?;
        self.expect_code(expected, stage)
    }
}

fn dot_stuff_data(raw_mime: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw_mime.len() + 32);
    let mut at_line_start = true;
    for &b in raw_mime {
        if at_line_start && b == b'.' {
            out.push(b'.');
        }
        out.push(b);
        at_line_start = b == b'\n';
    }
    if !out.ends_with(b"\r\n") {
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b".\r\n");
    out
}

fn smtp_session<S: Read + Write>(
    conn: &mut SmtpConn<S>,
    username: &str,
    password: &str,
    from: &str,
    rcpts: &[String],
    raw_mime: &[u8],
) -> Result<(), String> {
    let ehlo = conn.cmd_expect("EHLO daozai.local", 250, "SMTP 握手")?;
    let supports_plain = ehlo.to_ascii_uppercase().contains("PLAIN");
    let supports_login = ehlo.to_ascii_uppercase().contains("LOGIN");

    // 优先 AUTH LOGIN（QQ / 163 / 126 / Exmail 通用），不支持时退回 AUTH PLAIN。
    if supports_login || !supports_plain {
        let b64_user = base64::engine::general_purpose::STANDARD.encode(username.as_bytes());
        let b64_pass = base64::engine::general_purpose::STANDARD.encode(password.as_bytes());
        conn.cmd_expect("AUTH LOGIN", 334, "SMTP 登录认证")?;
        conn.cmd_expect(&b64_user, 334, "SMTP 账号验证")?;
        conn.cmd_expect(&b64_pass, 235, "SMTP 授权码验证")?;
    } else {
        let mut plain_bytes = Vec::with_capacity(username.len() + password.len() + 2);
        plain_bytes.push(0);
        plain_bytes.extend_from_slice(username.as_bytes());
        plain_bytes.push(0);
        plain_bytes.extend_from_slice(password.as_bytes());
        let b64 = base64::engine::general_purpose::STANDARD.encode(&plain_bytes);
        conn.cmd_expect(&format!("AUTH PLAIN {b64}"), 235, "SMTP 认证")?;
    }

    conn.cmd_expect(&format!("MAIL FROM:<{from}>"), 250, "设置发件人")?;
    for rcpt in rcpts {
        conn.cmd_expect(&format!("RCPT TO:<{rcpt}>"), 250, &format!("设置收件人 {rcpt}"))?;
    }
    conn.cmd_expect("DATA", 354, "准备写入邮件正文")?;
    let payload = dot_stuff_data(raw_mime);
    {
        let writer = conn.reader.get_mut();
        writer
            .write_all(&payload)
            .and_then(|_| writer.flush())
            .map_err(|e| format!("写入邮件正文失败：{e}"))?;
    }
    conn.expect_code(250, "提交发送邮件")?;
    let _ = conn.send_line("QUIT");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct MockSmtp {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl Read for MockSmtp {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl Write for MockSmtp {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.output.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn parses_multiple_recipients_and_rejects_bad_address() {
        let parsed = parse_recipients("Alice <alice@example.com>, bob@163.com；ALICE@example.com").unwrap();
        assert_eq!(parsed, vec!["alice@example.com", "bob@163.com"]);
        assert!(parse_recipients("not-an-email").is_err());
    }

    #[test]
    fn builds_utf8_mime_with_reply_headers_and_roundtrips_with_mailparse() {
        let mime = build_mime(
            "me@163.com",
            &["target@gmail.com".into()],
            &["cc@qq.com".into()],
            "Re: 周报反馈",
            "收到，谢谢！\n第二行内容",
            Some("<orig-123@gmail.com>"),
        );
        let parsed = crate::mail::parse_message(&mime);
        assert_eq!(parsed.reply_addr, "me@163.com");
        assert_eq!(parsed.subject, "Re: 周报反馈");
        assert!(parsed.text.contains("收到，谢谢！"));
        assert!(parsed.text.contains("第二行内容"));
        let raw_text = String::from_utf8(mime).unwrap();
        assert!(raw_text.contains("In-Reply-To: <orig-123@gmail.com>"));
        assert!(raw_text.contains("References: <orig-123@gmail.com>"));
        assert!(raw_text.contains("Cc: cc@qq.com"));
    }

    #[test]
    fn smtp_session_authenticates_and_dot_stuffs_body() {
        let replies = concat!(
            "250-smtp.163.com\r\n",
            "250 AUTH LOGIN PLAIN\r\n",
            "334 VXNlcm5hbWU6\r\n",
            "334 UGFzc3dvcmQ6\r\n",
            "235 Authentication successful\r\n",
            "250 Mail OK\r\n",
            "250 Mail OK\r\n",
            "354 End data with <CR><LF>.<CR><LF>\r\n",
            "250 Mail OK queued\r\n"
        );
        let mock = MockSmtp {
            input: Cursor::new(replies.as_bytes().to_vec()),
            output: Vec::new(),
        };
        let mut conn = SmtpConn::new(mock);
        smtp_session(
            &mut conn,
            "me@163.com",
            "auth-code",
            "me@163.com",
            &["friend@gmail.com".into()],
            b"Subject: hi\r\n\r\n.leading dot line\r\n",
        )
        .unwrap();
        let sent = String::from_utf8(conn.reader.into_inner().output).unwrap();
        assert!(sent.contains("EHLO daozai.local\r\n"));
        assert!(sent.contains("AUTH LOGIN\r\n"));
        assert!(sent.contains("MAIL FROM:<me@163.com>\r\n"));
        assert!(sent.contains("RCPT TO:<friend@gmail.com>\r\n"));
        assert!(sent.contains("..leading dot line\r\n.\r\n"));
        assert!(sent.contains("QUIT\r\n"));
    }

    #[test]
    fn smtp_endpoints_map_each_provider() {
        let mk = |provider| Account {
            email: "u@example.com".into(),
            provider,
            custom: None,
            enabled: true,
            use_windows_proxy: false,
        };
        assert_eq!(smtp_endpoint(&mk(Provider::Mail163)).unwrap(), ("smtp.163.com".into(), 465, false));
        assert_eq!(smtp_endpoint(&mk(Provider::Qq)).unwrap(), ("smtp.qq.com".into(), 465, false));
        assert_eq!(smtp_endpoint(&mk(Provider::ICloud)).unwrap(), ("smtp.mail.me.com".into(), 587, true));
    }
}
