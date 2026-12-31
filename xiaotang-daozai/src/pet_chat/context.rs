use super::sessions::ChatMsg;

pub(super) const CLI_FALLBACK_HISTORY_MESSAGES: usize = 80;
pub(super) const CLI_FALLBACK_HISTORY_CHARS: usize = 80_000;
pub(super) const OPENAI_HISTORY_MESSAGES: usize = 80;
pub(super) const OPENAI_HISTORY_CHARS: usize = 80_000;

/// 构造当前会话中「本轮之前」的历史对话摘要块：
/// 用于 CLI 后端（WorkBuddy / DSH）在新建会话、切后端或续聊失效重连时无缝接续上下文。
pub(super) fn build_prior_context_block(
    history: &[ChatMsg],
    max_msgs: usize,
    max_chars: usize,
) -> Option<String> {
    let mut end = history.len();
    // 跳过 send() 刚刚追加的空 assistant 占位与本轮 user 消息，避免重复
    if end > 0 && history[end - 1].role == "assistant" && history[end - 1].content.trim().is_empty()
    {
        end -= 1;
    }
    if end > 0 && history[end - 1].role == "user" {
        end -= 1;
    }
    if end == 0 {
        return None;
    }

    let mut picked: Vec<&ChatMsg> = Vec::new();
    let mut total_chars = 0usize;
    for msg in history[..end].iter().rev() {
        if msg.role != "user" && msg.role != "assistant" {
            continue;
        }
        let body = msg.content.trim();
        if body.is_empty() {
            continue;
        }
        let c = body.chars().count();
        if !picked.is_empty() && (picked.len() >= max_msgs || total_chars + c > max_chars) {
            break;
        }
        picked.push(msg);
        total_chars += c;
    }
    if picked.is_empty() {
        return None;
    }
    picked.reverse();

    let mut out = String::from("【以下是本会话之前的对话上下文，请在此基础上自然连贯地回复】\n");
    for msg in picked {
        let role_lbl = if msg.role == "user" { "用户" } else { "助手" };
        let body = msg.content.trim();
        // 单条超长历史做温和截断，防止单条粘贴日志挤占全部上下文
        if body.chars().count() > 6000 {
            let head: String = body.chars().take(6000).collect();
            out.push_str(&format!("{role_lbl}：{head}…（前文已截断）\n"));
        } else {
            out.push_str(&format!("{role_lbl}：{body}\n"));
        }
    }
    out.push_str("【以下是用户的最新消息】\n");
    Some(out)
}

/// 裁剪 OpenAI 兼容接口历史消息：从最新消息往前保留，确保始终包含最新一轮 user 消息。
pub(super) fn trim_openai_history<'a>(
    history: &'a [ChatMsg],
    max_msgs: usize,
    max_chars: usize,
) -> Vec<&'a ChatMsg> {
    let valid: Vec<&ChatMsg> = history
        .iter()
        .filter(|m| (m.role == "user" || m.role == "assistant") && !m.content.is_empty())
        .collect();
    if valid.is_empty() {
        return Vec::new();
    }
    let mut kept: Vec<&ChatMsg> = Vec::new();
    let mut total_chars = 0usize;
    for msg in valid.into_iter().rev() {
        let c = msg.content.chars().count();
        if !kept.is_empty() && (kept.len() >= max_msgs || total_chars + c > max_chars) {
            break;
        }
        kept.push(msg);
        total_chars += c;
    }
    kept.reverse();
    kept
}
