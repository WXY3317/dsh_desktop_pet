use std::path::Path;

pub(super) fn truncate_single_line(s: &str, max_chars: usize) -> String {
    let cleaned: String = s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut out: String = cleaned.chars().take(max_chars).collect();
    if cleaned.chars().count() > max_chars {
        out.push('…');
    }
    out
}

/// 将 WorkBuddy / DSH 工具调用转成简洁直观的中文实时进度文案。
pub(super) fn describe_tool_status(tool_name: &str, input: Option<&serde_json::Value>) -> String {
    let lower = tool_name.trim().to_ascii_lowercase();
    let get_str = |keys: &[&str]| -> Option<String> {
        let obj = input?.as_object()?;
        for k in keys {
            if let Some(s) = obj.get(*k).and_then(|v| v.as_str()) {
                let t = s.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
        None
    };
    if lower.contains("bash")
        || lower.contains("pwsh")
        || lower.contains("powershell")
        || lower.contains("shell")
        || lower.contains("exec")
        || lower.contains("command")
        || lower.contains("terminal")
    {
        if let Some(cmd) = get_str(&["command", "CommandLine", "cmd", "script", "input"]) {
            return format!("正在执行命令：{}", truncate_single_line(&cmd, 34));
        }
        return "正在执行命令…".into();
    }
    if lower.contains("read") || lower.contains("view") || lower == "cat" {
        if let Some(p) = get_str(&["file_path", "path", "Path", "AbsolutePath", "TargetFile", "target_file", "file"]) {
            let base = Path::new(&p)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&p);
            return format!("正在查看文件：{}", truncate_single_line(base, 28));
        }
        return "正在查看文件…".into();
    }
    if lower.contains("edit")
        || lower.contains("write")
        || lower.contains("replace")
        || lower.contains("patch")
        || lower.contains("create")
        || lower == "sed_file"
    {
        if let Some(p) = get_str(&["file_path", "path", "Path", "AbsolutePath", "TargetFile", "target_file", "file"]) {
            let base = Path::new(&p)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&p);
            return format!("正在修改文件：{}", truncate_single_line(base, 28));
        }
        return "正在修改文件…".into();
    }
    if lower.contains("grep")
        || lower.contains("glob")
        || lower.contains("find")
        || lower.contains("list")
        || lower == "ls"
        || lower.contains("search")
    {
        if lower.contains("web") || lower.contains("internet") {
            return "正在联网检索资料…".into();
        }
        return "正在检索文件与代码…".into();
    }
    if lower.contains("web") || lower.contains("fetch") || lower.contains("browser") || lower.contains("url") {
        return "正在联网获取资料…".into();
    }
    if lower.contains("subagent") {
        return "正在调度子任务…".into();
    }
    if lower.contains("image") {
        return "正在处理图像…".into();
    }
    if lower.is_empty() {
        "正在执行操作…".into()
    } else {
        format!("正在调用 {}…", truncate_single_line(tool_name, 20))
    }
}

/// 精简桌面 Agent 返回结果后再交给豆包全双工语音播报，降低二次生成延迟并避免念出大段代码块。
pub(super) fn compact_tool_result_for_voice(text: &str) -> String {
    let mut out = String::new();
    let mut in_code_block = false;
    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block || trimmed.is_empty() {
            continue;
        }
        // 跳过纯 Markdown 表格分隔行
        if trimmed.starts_with('|') && trimmed.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) {
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches('#')
            .trim_start_matches('-')
            .trim_start_matches('*')
            .trim()
            .replace("**", "")
            .replace('`', "");
        if cleaned.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&cleaned);
        if out.chars().count() >= 480 {
            break;
        }
    }
    let final_txt = if out.trim().is_empty() {
        text.trim().to_string()
    } else {
        out
    };
    let chars: Vec<char> = final_txt.chars().collect();
    if chars.len() > 480 {
        let mut s: String = chars.into_iter().take(480).collect();
        s.push('…');
        s
    } else {
        final_txt
    }
}
