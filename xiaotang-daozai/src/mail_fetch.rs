//! 按 MIME 结构获取正文、日程与附件元信息，避免把图片、压缩包等附件二进制提前下载到常驻进程。
use super::{Account, Attachment, Item, Parsed, body_of, code_of, links_of, meeting_of, parse_message};
use imap_proto::{BodyStructure, ContentEncoding, MessageSection, SectionPath};
use std::io::{Read, Write};

fn bodystructure_filename(common: &imap_proto::BodyContentCommon<'_>) -> Option<String> {
    if let Some(disp) = &common.disposition {
        if let Some(params) = &disp.params {
            if let Some(name) = super::extract_param_filename(params.iter().copied(), "filename") {
                return Some(name);
            }
        }
    }
    if let Some(params) = &common.ty.params {
        if let Some(name) = super::extract_param_filename(params.iter().copied(), "name") {
            return Some(name);
        }
    }
    None
}

fn estimated_decoded_size(other: &imap_proto::BodyContentSinglePart<'_>) -> u64 {
    let octets = other.octets as u64;
    match other.transfer_encoding {
        ContentEncoding::Base64 => (octets * 3) / 4,
        _ => octets,
    }
}

fn section_from_path(path: &[u32]) -> String {
    if path.is_empty() {
        "1".to_string()
    } else {
        path.iter().map(u32::to_string).collect::<Vec<_>>().join(".")
    }
}

fn parts(
    body: &BodyStructure<'_>,
    path: &mut Vec<u32>,
    out: &mut Vec<Vec<u32>>,
    attachments: &mut Vec<(Attachment, bool)>,
) {
    match body {
        BodyStructure::Multipart { bodies, .. } => {
            for (i, sub) in bodies.iter().enumerate() {
                path.push(i as u32 + 1);
                parts(sub, path, out, attachments);
                path.pop();
            }
        }
        BodyStructure::Text { common, other, .. } => {
            let ty = &common.ty;
            let mime = format!("{}/{}", ty.ty.to_ascii_lowercase(), ty.subtype.to_ascii_lowercase());
            let is_explicit_attachment = common
                .disposition
                .as_ref()
                .is_some_and(|d| d.ty.eq_ignore_ascii_case("attachment"));
            if ty.subtype.eq_ignore_ascii_case("calendar") {
                out.push(if path.is_empty() { vec![1] } else { path.clone() });
            } else if (ty.subtype.eq_ignore_ascii_case("plain") || ty.subtype.eq_ignore_ascii_case("html"))
                && !is_explicit_attachment
            {
                out.push(if path.is_empty() { vec![1] } else { path.clone() });
            } else if super::is_candidate_attachment(&mime, is_explicit_attachment) {
                let filename = bodystructure_filename(common).unwrap_or_default();
                let content_id = other.id.map(normalize_cid).filter(|id| !id.is_empty());
                attachments.push((
                    Attachment {
                        filename,
                        mime,
                        size: estimated_decoded_size(other),
                        part: section_from_path(path),
                        content_id,
                    },
                    is_explicit_attachment,
                ));
            }
        }
        BodyStructure::Basic { common, other, .. } => {
            let ty = &common.ty;
            let mime = format!("{}/{}", ty.ty.to_ascii_lowercase(), ty.subtype.to_ascii_lowercase());
            let is_explicit_attachment = common
                .disposition
                .as_ref()
                .is_some_and(|d| d.ty.eq_ignore_ascii_case("attachment"));
            if ty.ty.eq_ignore_ascii_case("application") && ty.subtype.eq_ignore_ascii_case("ics") {
                out.push(if path.is_empty() { vec![1] } else { path.clone() });
            } else if super::is_candidate_attachment(&mime, is_explicit_attachment) {
                let filename = bodystructure_filename(common).unwrap_or_default();
                let content_id = other.id.map(normalize_cid).filter(|id| !id.is_empty());
                attachments.push((
                    Attachment {
                        filename,
                        mime,
                        size: estimated_decoded_size(other),
                        part: section_from_path(path),
                        content_id,
                    },
                    is_explicit_attachment,
                ));
            }
        }
        BodyStructure::Message { common, other, envelope, .. } => {
            let is_explicit_attachment = common
                .disposition
                .as_ref()
                .is_some_and(|d| d.ty.eq_ignore_ascii_case("attachment"));
            let filename = bodystructure_filename(common)
                .or_else(|| {
                    envelope
                        .subject
                        .and_then(|raw| std::str::from_utf8(raw).ok())
                        .map(super::decode_rfc2047_str)
                        .filter(|s| !s.is_empty())
                        .map(|s| format!("{s}.eml"))
                })
                .unwrap_or_else(|| "forwarded.eml".to_string());
            let content_id = other.id.map(normalize_cid).filter(|id| !id.is_empty());
            attachments.push((
                Attachment {
                    filename,
                    mime: "message/rfc822".to_string(),
                    size: estimated_decoded_size(other),
                    part: section_from_path(path),
                    content_id,
                },
                is_explicit_attachment,
            ));
        }
    }
}

fn make_item(parsed: Parsed, fetch: &imap::types::Fetch, account: &Account) -> Item {
    let uid = fetch.uid.unwrap_or(0);
    super::remember_reply_meta(&account.email, uid, &parsed.reply_addr, &parsed.message_id);
    Item {
        received_unix: fetch.internal_date().map(|d| d.timestamp()),
        account: account.email.clone(),
        from: if parsed.from.is_empty() { account.email.clone() } else { parsed.from.clone() },
        subject: if parsed.subject.is_empty() { "（无主题）".into() } else { parsed.subject.clone() },
        time: fetch
            .internal_date()
            .map(|d| d.with_timezone(&chrono::Local).format("%m-%d %H:%M").to_string())
            .unwrap_or_default(),
        code: code_of(&parsed),
        summary: body_of(&parsed).into(),
        html: parsed.html.clone().into(),
        links: links_of(&parsed),
        attachments: parsed.attachments,
        meeting: meeting_of(&parsed.calendar),
        uid,
    }
}

/// 服务器明确拒绝了这条命令（NO / BAD）：连接仍然同步，可以换一种方式读这封信。
/// 其他错误（超时、解析失败、连接中断）说明响应没读完，这条连接已经不能再用，
/// 必须交给上层断开重连；继续发命令会读到上一条命令残留的响应。
fn rejected(error:&imap::Error)->bool{matches!(error,imap::Error::No(_)|imap::Error::Bad(_))}

// 部分旧服务器没有 BODYSTRUCTURE 或 MIME 分段支持，继续使用原有完整读取路径。
fn legacy<S:Read+Write>(session:&mut imap::Session<S>,uid:u32,account:&Account)->Result<Option<Item>,()>{
    let fetched=match session.uid_fetch(uid.to_string(),"(UID INTERNALDATE BODY.PEEK[HEADER] BODY.PEEK[TEXT])"){
        Ok(fetched)=>fetched,Err(error) if rejected(&error)=>return Ok(None),Err(_)=>return Err(()),
    };
    let Some(fetch)=fetched.iter().find(|f|f.uid==Some(uid))else{return Ok(None)};
    let Some(header)=fetch.header() else{return Ok(None)};
    let mut raw=header.to_vec();raw.extend_from_slice(b"\r\n");
    if let Some(text)=fetch.text(){raw.extend_from_slice(text);}
    Ok(Some(make_item(parse_message(&raw),fetch,account)))
}

pub(crate) fn item<S:Read+Write>(session:&mut imap::Session<S>,uid:u32,account:&Account)->Result<Option<Item>,()>{
    let fetched=match session.uid_fetch(uid.to_string(),"(UID INTERNALDATE BODYSTRUCTURE BODY.PEEK[HEADER])"){
        Ok(fetched)=>fetched,Err(error) if rejected(&error)=>return legacy(session,uid,account),Err(_)=>return Err(()),
    };
    let Some(fetch)=fetched.iter().find(|f|f.uid==Some(uid))else{return Ok(None)};
    let Some(body)=fetch.bodystructure()else{return legacy(session,uid,account)};
    let mut selected = Vec::new();
    let mut attachment_candidates = Vec::new();
    parts(body, &mut Vec::new(), &mut selected, &mut attachment_candidates);
    let Some(header)=fetch.header() else{return legacy(session,uid,account)};
    let mut parsed=parse_message(header);
    for path in selected {
        let section=path.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
        let result=session.uid_fetch(uid.to_string(),format!("(UID BODY.PEEK[{section}.MIME] BODY.PEEK[{section}])"));
        let part=match result{Ok(part)=>part,Err(error) if rejected(&error)=>return legacy(session,uid,account),Err(_)=>return Err(())};
        let data=part.iter().find(|f|f.uid==Some(uid)).and_then(|f|Some((
            f.section(&SectionPath::Part(path.clone(),Some(MessageSection::Mime)))?,
            f.section(&SectionPath::Part(path,None))?,
        )));
        let Some((header,body))=data else{return legacy(session,uid,account)};
        let mut raw=Vec::with_capacity(header.len()+body.len()+2);raw.extend_from_slice(header);
        if !header.ends_with(b"\r\n\r\n"){raw.extend_from_slice(b"\r\n");}
        raw.extend_from_slice(body);
        let part=parse_message(&raw);
        parsed.text.push_str(&part.text);parsed.html.push_str(&part.html);parsed.calendar.push_str(&part.calendar);
        parsed.emphasized.extend(part.emphasized);
    }
    if !parsed.text.trim().is_empty(){parsed.emphasized.clear();}
    parsed.attachments = super::finalize_attachments(attachment_candidates, &parsed.html);
    Ok(Some(make_item(parsed,fetch,account)))
}

const MAX_CID_IMAGE_OCTETS: u32 = 8 * 1024 * 1024;
const MAX_CID_IMAGE_PARTS: usize = 16;

pub(crate) fn normalize_cid(raw: &str) -> String {
    super::normalize_cid_str(raw)
}

fn image_parts(
    body: &BodyStructure<'_>,
    path: &mut Vec<u32>,
    wanted: &std::collections::HashSet<String>,
    out: &mut Vec<(Vec<u32>, Option<String>)>,
) {
    if out.len() >= MAX_CID_IMAGE_PARTS {
        return;
    }
    match body {
        BodyStructure::Multipart { bodies, .. } => {
            for (i, sub) in bodies.iter().enumerate() {
                path.push(i as u32 + 1);
                image_parts(sub, path, wanted, out);
                path.pop();
            }
        }
        BodyStructure::Basic { common, other, .. } | BodyStructure::Text { common, other, .. } => {
            if other.octets > MAX_CID_IMAGE_OCTETS {
                return;
            }
            let cid = other.id.map(normalize_cid).filter(|id| !id.is_empty());
            let is_image = common.ty.ty.eq_ignore_ascii_case("image");
            let cid_match = cid.as_ref().is_some_and(|id| wanted.contains(id));
            if cid_match || (is_image && cid.is_none()) {
                out.push((if path.is_empty() { vec![1] } else { path.clone() }, cid));
            }
        }
        BodyStructure::Message { .. } => {}
    }
}

pub(crate) fn fetch_cid_images_from_session<S: Read + Write>(
    session: &mut imap::Session<S>,
    uid: u32,
    wanted: &[String],
) -> Result<std::collections::HashMap<String, Vec<u8>>, String> {
    let wanted_set: std::collections::HashSet<String> = wanted.iter().map(|c| normalize_cid(c)).filter(|c| !c.is_empty()).collect();
    if wanted_set.is_empty() || uid == 0 {
        return Ok(std::collections::HashMap::new());
    }
    let fetched = session
        .uid_fetch(uid.to_string(), "(UID BODYSTRUCTURE)")
        .map_err(|_| "读取邮件图片结构失败".to_string())?;
    let Some(fetch) = fetched.iter().find(|f| f.uid == Some(uid)) else {
        return Ok(std::collections::HashMap::new());
    };
    let Some(body) = fetch.bodystructure() else {
        return Ok(std::collections::HashMap::new());
    };
    let mut selected = Vec::new();
    image_parts(body, &mut Vec::new(), &wanted_set, &mut selected);
    let mut out = std::collections::HashMap::new();
    for (path, known_cid) in selected {
        let section = path.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
        let Ok(part) = session.uid_fetch(uid.to_string(), format!("(UID BODY.PEEK[{section}.MIME] BODY.PEEK[{section}])")) else {
            continue;
        };
        let Some((header, body_bytes)) = part.iter().find(|f| f.uid == Some(uid)).and_then(|f| {
            Some((
                f.section(&SectionPath::Part(path.clone(), Some(MessageSection::Mime)))?,
                f.section(&SectionPath::Part(path, None))?,
            ))
        }) else {
            continue;
        };
        let mut raw = Vec::with_capacity(header.len() + body_bytes.len() + 2);
        raw.extend_from_slice(header);
        if !header.ends_with(b"\r\n\r\n") {
            raw.extend_from_slice(b"\r\n");
        }
        raw.extend_from_slice(body_bytes);
        let Ok(parsed) = mailparse::parse_mail(&raw) else { continue };
        let header_cid = parsed
            .headers
            .iter()
            .find(|h| h.get_key().eq_ignore_ascii_case("Content-ID"))
            .map(|h| normalize_cid(&h.get_value()))
            .filter(|id| !id.is_empty());
        let cid = known_cid.or(header_cid);
        let Some(cid) = cid.filter(|id| wanted_set.contains(id)) else { continue };
        if let Ok(decoded) = parsed.get_body_raw() {
            if !decoded.is_empty() && decoded.len() <= MAX_CID_IMAGE_OCTETS as usize {
                out.insert(cid, decoded);
            }
        }
    }
    Ok(out)
}

pub(crate) fn fetch_cid_images(
    account: &Account,
    folder: crate::mail_manage::Folder,
    uid: u32,
    wanted: &[String],
) -> Result<std::collections::HashMap<String, Vec<u8>>, String> {
    if wanted.is_empty() || uid == 0 {
        return Ok(std::collections::HashMap::new());
    }
    if account.provider == super::Provider::Gmail {
        return crate::gmail_api::fetch_cid_images(account, folder, uid, wanted);
    }
    let password = super::secrets::load(&account.credential_key())?;
    let mut session = super::net::connect(account, &password)?;
    let mailbox = if folder == crate::mail_manage::Folder::Trash {
        crate::mail_manage::find_trash(&mut session)?
    } else {
        "INBOX".to_string()
    };
    session.examine(&mailbox).map_err(|_| "无法打开邮件文件夹".to_string())?;
    let result = fetch_cid_images_from_session(&mut session, uid, wanted);
    let _ = session.logout();
    result
}

fn parse_section_path(section: &str) -> Option<Vec<u32>> {
    let trimmed = section.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for seg in trimmed.split('.') {
        let n = seg.parse::<u32>().ok()?;
        if n == 0 {
            return None;
        }
        out.push(n);
    }
    (!out.is_empty()).then_some(out)
}

fn combine_mime_and_body(header: &[u8], body: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(header.len() + body.len() + 4);
    raw.extend_from_slice(header);
    if header.ends_with(b"\r\n\r\n") || header.ends_with(b"\n\n") {
        // 已包含头体分隔空行
    } else if header.ends_with(b"\r\n") || header.ends_with(b"\n") {
        raw.extend_from_slice(b"\r\n");
    } else if !header.is_empty() {
        raw.extend_from_slice(b"\r\n\r\n");
    }
    raw.extend_from_slice(body);
    raw
}

fn fetch_full_raw_from_session<S: Read + Write>(
    session: &mut imap::Session<S>,
    uid: u32,
) -> Result<Vec<u8>, String> {
    let fetched = session
        .uid_fetch(uid.to_string(), "(UID BODY.PEEK[HEADER] BODY.PEEK[TEXT])")
        .map_err(|_| "下载邮件原文失败，请检查网络连接".to_string())?;
    let matching = |f: &&imap::types::Fetch| f.uid == Some(uid) || f.uid.is_none();
    let header = fetched
        .iter()
        .filter(matching)
        .find_map(|f| f.header())
        .ok_or_else(|| "未在邮箱中找到该邮件，请刷新列表".to_string())?;
    let body = fetched
        .iter()
        .filter(matching)
        .find_map(|f| f.text())
        .unwrap_or_default();
    Ok(combine_mime_and_body(header, body))
}

pub(crate) fn fetch_attachment_from_session<S: Read + Write>(
    session: &mut imap::Session<S>,
    uid: u32,
    target: &Attachment,
    cached_full_raw: &mut Option<Vec<u8>>,
) -> Result<Vec<u8>, String> {
    if uid == 0 {
        return Err("邮件标识无效".into());
    }
    if target.size > super::MAX_ATTACHMENT_BYTES as u64 {
        return Err(format!("附件「{}」超过 50 MB 下载上限", target.filename));
    }

    // 优先按 MIME 分段精确拉取，避免下载整封邮件及其他附件。
    if let Some(path) = parse_section_path(&target.part) {
        let section = path.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
        match session.uid_fetch(
            uid.to_string(),
            format!("(UID BODY.PEEK[{section}.MIME] BODY.PEEK[{section}])"),
        ) {
            Ok(fetched) => {
                let matching = |f: &&imap::types::Fetch| f.uid == Some(uid) || f.uid.is_none();
                let header = fetched
                    .iter()
                    .filter(matching)
                    .find_map(|f| f.section(&SectionPath::Part(path.clone(), Some(MessageSection::Mime))));
                let body_bytes = fetched
                    .iter()
                    .filter(matching)
                    .find_map(|f| f.section(&SectionPath::Part(path.clone(), None)));
                if let (Some(header), Some(body_bytes)) = (header, body_bytes) {
                    let raw = combine_mime_and_body(header, body_bytes);
                    if let Ok(parsed) = mailparse::parse_mail(&raw) {
                        if let Ok(decoded) = parsed.get_body_raw() {
                            if decoded.len() > super::MAX_ATTACHMENT_BYTES {
                                return Err(format!("附件「{}」超过 50 MB 下载上限", target.filename));
                            }
                            return Ok(decoded);
                        }
                    }
                }
            }
            Err(err) if rejected(&err) => {
                // 服务器不支持分段拉取时回退整封原文提取
            }
            Err(_) => {
                return Err("下载附件时连接中断，请重试".into());
            }
        }
    }

    // 兜底：部分服务器不支持 `x.MIME` 或单段附件无 `.MIME` 子段，拉取整封邮件定位附件。
    if cached_full_raw.is_none() {
        *cached_full_raw = Some(fetch_full_raw_from_session(session, uid)?);
    }
    let full_raw = cached_full_raw.as_deref().unwrap_or_default();
    super::extract_attachment_bytes_from_raw(full_raw, target)
}

/// 按需下载单个附件的原始字节（Gmail 走 REST API，其余邮箱走 IMAP 分段拉取）。
pub(crate) fn fetch_attachment(
    account: &Account,
    folder: crate::mail_manage::Folder,
    uid: u32,
    target: &Attachment,
) -> Result<Vec<u8>, String> {
    if uid == 0 {
        return Err("邮件标识无效".into());
    }
    if account.provider == super::Provider::Gmail {
        return crate::gmail_api::fetch_attachment(account, folder, uid, target);
    }
    let password = super::secrets::load(&account.credential_key())?;
    let mut session = super::net::connect(account, &password)?;
    let mailbox = if folder == crate::mail_manage::Folder::Trash {
        crate::mail_manage::find_trash(&mut session)?
    } else {
        "INBOX".to_string()
    };
    session.examine(&mailbox).map_err(|_| "无法打开邮件文件夹".to_string())?;
    let mut cached_full = None;
    let result = fetch_attachment_from_session(&mut session, uid, target, &mut cached_full);
    let _ = session.logout();
    result
}

/// 单次连接批量下载一封邮件中的多个附件（用于「全部保存」）。
pub(crate) fn fetch_attachments_batch(
    account: &Account,
    folder: crate::mail_manage::Folder,
    uid: u32,
    targets: &[Attachment],
) -> Result<Vec<(String, Vec<u8>)>, String> {
    if uid == 0 || targets.is_empty() {
        return Ok(Vec::new());
    }
    if account.provider == super::Provider::Gmail {
        return crate::gmail_api::fetch_attachments_batch(account, folder, uid, targets);
    }
    let password = super::secrets::load(&account.credential_key())?;
    let mut session = super::net::connect(account, &password)?;
    let mailbox = if folder == crate::mail_manage::Folder::Trash {
        crate::mail_manage::find_trash(&mut session)?
    } else {
        "INBOX".to_string()
    };
    session.examine(&mailbox).map_err(|_| "无法打开邮件文件夹".to_string())?;
    let mut cached_full = None;
    let mut out = Vec::with_capacity(targets.len());
    for target in targets {
        let bytes = fetch_attachment_from_session(&mut session, uid, target, &mut cached_full)?;
        out.push((target.filename.clone(), bytes));
    }
    let _ = session.logout();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Cursor,sync::{Arc,Mutex}};
    #[derive(Debug)]
    struct Wire{input:Cursor<Vec<u8>>,output:Arc<Mutex<Vec<u8>>>}
    impl Read for Wire{fn read(&mut self,buf:&mut [u8])->std::io::Result<usize>{self.input.read(buf)}}
    impl Write for Wire{
        fn write(&mut self,buf:&[u8])->std::io::Result<usize>{self.output.lock().unwrap().extend_from_slice(buf);Ok(buf.len())}
        fn flush(&mut self)->std::io::Result<()>{Ok(())}
    }
    fn run(reply:String)->(Item,String){
        let output=Arc::new(Mutex::new(Vec::new()));
        let wire=Wire{input:Cursor::new(format!("a1 OK login\r\n{reply}").into_bytes()),output:output.clone()};
        let mut session=imap::Client::new(wire).login("test","test").unwrap();
        let account=Account {custom: None, email:"test@example.com".into(),provider:super::super::Provider::Qq,enabled:true,use_windows_proxy:false};
        let item=item(&mut session,42,&account).unwrap().unwrap();
        let commands=String::from_utf8(output.lock().unwrap().clone()).unwrap();(item,commands)
    }
    fn literal(text:&str)->String{format!("{{{}}}\r\n{text}",text.len())}
    fn wire(input:&str)->(imap::Session<Wire>,Arc<Mutex<Vec<u8>>>){
        let output=Arc::new(Mutex::new(Vec::new()));
        let wire=Wire{input:Cursor::new(format!("a1 OK login\r\n{input}").into_bytes()),output:output.clone()};
        (imap::Client::new(wire).login("test","test").unwrap(),output)
    }
    fn account()->Account{Account {custom: None, email:"test@example.com".into(),provider:super::super::Provider::Qq,enabled:true,use_windows_proxy:false}}
    #[test]
    fn out_of_sync_response_reports_an_error_instead_of_crashing(){
        // 用户崩溃日志：vendor\imap\src\client.rs:1369 的标签断言。a2 的位置收到上一条命令迟到的 a1 结束行。
        let (mut session,output)=wire("a1 OK late\r\n* 1 FETCH (UID 42 BODY[HEADER] {9}\r\nSubject:\n)\r\na2 OK fetch\r\n");
        assert!(item(&mut session,42,&account()).is_err(),"错位的连接应交给上层重连");
        let commands=String::from_utf8(output.lock().unwrap().clone()).unwrap();
        assert!(!commands.contains("BODY.PEEK[TEXT]"),"连接失步后不能再发备用读取命令");
        assert!(matches!(session.noop(),Err(imap::Error::ConnectionLost)));
    }
    #[test]
    fn unparseable_fetch_does_not_reuse_the_connection(){
        let (mut session,output)=wire("* 1 FETCH (UID 42 BODYSTRUCTURE ((((\r\na2 OK fetch\r\n* 1 FETCH (UID 42 BODY[HEADER] {9}\r\nSubject:\n BODY[TEXT] {1}\r\nx)\r\na3 OK fetch\r\n");
        assert!(item(&mut session,42,&account()).is_err());
        let commands=String::from_utf8(output.lock().unwrap().clone()).unwrap();
        assert!(!commands.contains("BODY.PEEK[TEXT]"));
    }
    #[test]
    fn server_rejection_still_falls_back_on_the_same_connection(){
        let header="Subject: Old server\r\nContent-Type: text/plain\r\n\r\n";
        let (mut session,_)=wire(&format!("a2 NO unsupported\r\n* 1 FETCH (UID 42 BODY[HEADER] {} BODY[TEXT] {})\r\na3 OK fetch\r\n",literal(header),literal("Full text")));
        let item=item(&mut session,42,&account()).unwrap().unwrap();
        assert_eq!(item.summary.as_ref(),"Full text");
    }

    #[test]
    fn qq_empty_body_structure_accepts_nil_transfer_encoding(){
        let response=b"* 1 FETCH (UID 42 BODYSTRUCTURE (\"TEXT\" \"PLAIN\" (\"CHARSET\" \"UTF-8\") NIL NIL NIL 0 0 NIL NIL NIL))\r\n";
        assert!(imap_proto::parse_response(response).is_ok(),"空邮件的 NIL 编码不能让后续收信响应错位");
    }
    #[test]
    fn large_binary_attachment_is_never_requested_and_full_text_is_kept(){
        let header="From: sender@example.com\r\nSubject: Login code\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n";
        let body=format!("Your verification code is 834921.\r\n{}\r\nEnd of message", "long body ".repeat(10000));
        let mime="Content-Type: text/plain; charset=utf-8\r\n\r\n";
        let structure=r#"(("TEXT" "PLAIN" ("CHARSET" "UTF-8") NIL NIL "7BIT" 100000 1)("APPLICATION" "ZIP" NIL NIL NIL "BASE64" 33554432) "MIXED")"#;
        let reply=format!("* 1 FETCH (UID 42 BODYSTRUCTURE {structure} BODY[HEADER] {})\r\na2 OK fetch\r\n* 1 FETCH (UID 42 BODY[1.MIME] {} BODY[1] {})\r\na3 OK fetch\r\n",literal(header),literal(mime),literal(&body));
        let (item,commands)=run(reply);
        assert_eq!(item.code.as_deref(),Some("834921"));assert_eq!(item.summary.as_ref(),body.replace("\r\n","\n"));
        assert!(!commands.contains("BODY.PEEK[TEXT]") && !commands.contains("BODY.PEEK[2]"),"不能下载 32 MiB 二进制附件");
        let copy=item.clone();assert_eq!(item.summary.as_ptr(),copy.summary.as_ptr(),"列表、详情和独立阅读窗口应共享正文");
    }
    #[test]
    fn unsupported_structure_falls_back_without_marking_mail_read(){
        let header="Subject: Old server\r\nContent-Type: text/plain\r\n\r\n";
        let reply=format!("a2 BAD unsupported\r\n* 1 FETCH (UID 42 BODY[HEADER] {} BODY[TEXT] {})\r\na3 OK fetch\r\n",literal(header),literal("Full text"));
        let (item,commands)=run(reply);assert_eq!(item.summary.as_ref(),"Full text");
        assert!(commands.contains("BODY.PEEK[TEXT]"));assert!(!commands.contains("BODY[TEXT]"));
    }
    #[test]
    fn nested_alternatives_preserve_html_links_encoding_and_calendar(){
        use base64::Engine;
        let header="Subject: Meeting\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n";
        let structure=r#"((("TEXT" "PLAIN" ("CHARSET" "UTF-8") NIL NIL "QUOTED-PRINTABLE" 100 1)("TEXT" "HTML" ("CHARSET" "UTF-8") NIL NIL "BASE64" 100 1) "ALTERNATIVE")("IMAGE" "PNG" NIL NIL NIL "BASE64" 10000000)("TEXT" "CALENDAR" ("CHARSET" "UTF-8") NIL NIL "BASE64" 100 1) "MIXED")"#;
        let html=base64::engine::general_purpose::STANDARD.encode("<p>会议资料</p><a href=\"https://example.com/doc?a=1&amp;b=2\">打开文档</a>");
        let calendar=base64::engine::general_purpose::STANDARD.encode("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:test-meeting\r\nSUMMARY:项目评审\r\nDTSTART:20261104T060000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
        let mut reply=format!("* 1 FETCH (UID 42 BODYSTRUCTURE {structure} BODY[HEADER] {})\r\na2 OK fetch\r\n",literal(header));
        for (i,(path,kind,encoding,body)) in [
            ("1.1","plain","quoted-printable","Your verification code is =38=33=34=39=32=31."),
            ("1.2","html","base64",html.as_str()),("3","calendar","base64",calendar.as_str()),
        ].into_iter().enumerate(){
            let mime=format!("Content-Type: text/{kind}; charset=utf-8\r\nContent-Transfer-Encoding: {encoding}\r\n\r\n");
            reply.push_str(&format!("* 1 FETCH (UID 42 BODY[{path}.MIME] {} BODY[{path}] {})\r\na{} OK fetch\r\n",literal(&mime),literal(body),i+3));
        }
        let (item,commands)=run(reply);
        assert_eq!(item.code.as_deref(),Some("834921"));
        assert_eq!(item.links[0].url,"https://example.com/doc?a=1&b=2");assert_eq!(item.links[0].label,"打开文档");
        assert_eq!(item.meeting.unwrap().title,"项目评审");assert!(!commands.contains("BODY.PEEK[2]"));
    }

    #[test]
    fn cid_image_fetch_downloads_only_matching_small_inline_images(){
        use base64::Engine;
        let payload = b"\x89PNG\r\n\x1a\nhello";
        let b64 = base64::engine::general_purpose::STANDARD.encode(payload);
        let structure = r#"(("TEXT" "HTML" ("CHARSET" "UTF-8") NIL NIL "7BIT" 64 1)("IMAGE" "PNG" NIL "<banner@bank.cn>" NIL "BASE64" 32)("APPLICATION" "ZIP" NIL "<huge@bank.cn>" NIL "BASE64" 20000000) "RELATED")"#;
        let mime = "Content-Type: image/png\r\nContent-ID: <banner@bank.cn>\r\nContent-Transfer-Encoding: base64\r\n\r\n";
        let reply = format!(
            "* 1 FETCH (UID 42 BODYSTRUCTURE {structure})\r\na2 OK fetch\r\n* 1 FETCH (UID 42 BODY[2.MIME] {} BODY[2] {})\r\na3 OK fetch\r\n",
            literal(mime),
            literal(&b64)
        );
        let (mut session, output) = wire(&reply);
        let map = fetch_cid_images_from_session(&mut session, 42, &["cid:banner@bank.cn".into(), "huge@bank.cn".into()]).unwrap();
        assert_eq!(map.get("banner@bank.cn").map(Vec::as_slice), Some(payload.as_slice()));
        assert!(!map.contains_key("huge@bank.cn"));
        let commands = String::from_utf8(output.lock().unwrap().clone()).unwrap();
        assert!(commands.contains("BODY.PEEK[2.MIME]") && !commands.contains("BODY.PEEK[3"));
    }

    #[test]
    fn bodystructure_extracts_chinese_invoice_attachments_without_downloading_bodies() {
        use base64::Engine;
        let utf8_pdf = base64::engine::general_purpose::STANDARD.encode("安徽高速通行发票.pdf".as_bytes());
        let gbk_xml = base64::engine::general_purpose::STANDARD.encode([0xB7, 0xA2, 0xC6, 0xB1, b'.', b'x', b'm', b'l']);
        let header = "From: 安徽省高速公路联网运营有限公司 <etc@anhui.cn>\r\nSubject: 【皖AAS7077】安徽高速通行发票\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n";
        let body = "【皖AAS7077】安徽高速通行发票，敬请查阅! 详情见附件。";
        let mime = "Content-Type: text/plain; charset=utf-8\r\n\r\n";
        let structure = format!(
            r#"(("TEXT" "PLAIN" ("CHARSET" "UTF-8") NIL NIL "7BIT" 80 1)("APPLICATION" "PDF" ("NAME" "=?UTF-8?B?{utf8_pdf}?=") NIL NIL "BASE64" 40000 NIL ("ATTACHMENT" ("FILENAME" "=?UTF-8?B?{utf8_pdf}?=")) NIL)("APPLICATION" "OCTET-STREAM" NIL NIL NIL "BASE64" 20000 NIL ("ATTACHMENT" ("FILENAME*0*" "UTF-8''%E5%AE%89%E5%BE%BD" "FILENAME*1*" "%E5%8F%91%E7%A5%A8.ofd")) NIL)("TEXT" "XML" ("NAME" "=?GBK?B?{gbk_xml}?=") NIL NIL "BASE64" 4000 10 NIL NIL NIL) "MIXED")"#
        );
        let reply = format!(
            "* 1 FETCH (UID 42 BODYSTRUCTURE {structure} BODY[HEADER] {})\r\na2 OK fetch\r\n* 1 FETCH (UID 42 BODY[1.MIME] {} BODY[1] {})\r\na3 OK fetch\r\n",
            literal(header),
            literal(mime),
            literal(body)
        );
        let (item, commands) = run(reply);
        assert_eq!(item.attachments.len(), 3);
        assert_eq!(item.attachments[0].filename, "安徽高速通行发票.pdf");
        assert_eq!(item.attachments[0].mime, "application/pdf");
        assert_eq!(item.attachments[0].part, "2");
        assert_eq!(item.attachments[0].size, 30_000);
        assert_eq!(item.attachments[1].filename, "安徽发票.ofd");
        assert_eq!(item.attachments[1].part, "3");
        assert_eq!(item.attachments[2].filename, "发票.xml");
        assert_eq!(item.attachments[2].part, "4");
        assert!(
            !commands.contains("BODY.PEEK[2]")
                && !commands.contains("BODY.PEEK[3]")
                && !commands.contains("BODY.PEEK[4]"),
            "同步收信阶段不能提前下载附件二进制"
        );
    }

    #[test]
    fn on_demand_attachment_fetch_downloads_single_part_and_falls_back_on_rejection() {
        use base64::Engine;
        let payload = b"%PDF-1.4 highway-invoice-content";
        let b64 = base64::engine::general_purpose::STANDARD.encode(payload);
        let att = Attachment {
            filename: "发票.pdf".into(),
            mime: "application/pdf".into(),
            size: payload.len() as u64,
            part: "2".into(),
            content_id: None,
        };

        // 1) 正常分段快速拉取路径
        let mime = "Content-Type: application/pdf\r\nContent-Transfer-Encoding: base64\r\n\r\n";
        let reply = format!(
            "* 1 FETCH (UID 42 BODY[2.MIME] {} BODY[2] {})\r\na2 OK fetch\r\n",
            literal(mime),
            literal(&b64)
        );
        let (mut session, output) = wire(&reply);
        let mut cache = None;
        let got = fetch_attachment_from_session(&mut session, 42, &att, &mut cache).unwrap();
        assert_eq!(got, payload);
        let commands = String::from_utf8(output.lock().unwrap().clone()).unwrap();
        assert!(commands.contains("BODY.PEEK[2.MIME] BODY.PEEK[2]"));
        assert!(!commands.contains("BODY.PEEK[TEXT]"));

        // 2) 服务器拒绝分段拉取时回退整封原文提取
        let full_hdr = "From: a@b.c\r\nSubject: inv\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n";
        let full_body = format!(
            "--B\r\nContent-Type: text/plain\r\n\r\nhi\r\n--B\r\nContent-Type: application/pdf; name=\"inv.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{b64}\r\n--B--\r\n"
        );
        let fallback_reply = format!(
            "a2 NO unsupported section\r\n* 1 FETCH (UID 42 BODY[HEADER] {} BODY[TEXT] {})\r\na3 OK fetch\r\n",
            literal(full_hdr),
            literal(&full_body)
        );
        let (mut session, _) = wire(&fallback_reply);
        let mut cache = None;
        let got = fetch_attachment_from_session(&mut session, 42, &att, &mut cache).unwrap();
        assert_eq!(got, payload);
    }

    #[test]
    #[ignore="使用已配置邮箱进行只读对比；不打印账号、凭据或邮件内容"]
    fn live_segment_fetch_matches_legacy_for_recent_mail(){
        let account=super::super::load_accounts().into_iter().find(|a|a.enabled).expect("需要一个已配置邮箱");
        let password=super::super::secrets::load(&account.credential_key()).expect("读取凭据失败");
        let mut session=super::super::net::connect(&account,&password).expect("连接失败");
        session.examine("INBOX").unwrap();
        let unread=session.uid_search("UNSEEN").unwrap();
        let mut uids=session.uid_search("ALL").unwrap().into_iter().collect::<Vec<_>>();uids.sort_unstable();
        let mut count=0;
        for uid in uids.into_iter().rev().take(20){
            let old=legacy(&mut session,uid,&account).expect("旧路径读取失败").unwrap();
            let new=item(&mut session,uid,&account).expect("分段读取失败").unwrap();
            assert!(old.subject==new.subject && old.from==new.from && old.time==new.time,"元信息不一致");
            assert!(old.summary==new.summary,"正文不一致，旧长度={}，新长度={}",old.summary.len(),new.summary.len());
            assert!(old.code==new.code,"验证码不一致");assert!(old.links==new.links,"链接不一致");assert!(old.meeting==new.meeting,"日程不一致");
            count+=1;
        }
        assert!(count>0,"收件箱为空，不能据此确认读取兼容性");
        assert_eq!(unread,session.uid_search("UNSEEN").unwrap(),"只读检查不能改变未读状态");session.logout().unwrap();
        println!("compared_messages={count} content_equal=true unread_unchanged=true");
    }
}
