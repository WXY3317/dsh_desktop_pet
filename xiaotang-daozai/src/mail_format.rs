//! 邮件正文的轻量排版：把邮件拆成「标题 / 段落 / 列表 / 引用 / 分隔线」，
//! 让阅读窗口不再是一整段纯文本。不引入 HTML 渲染引擎，只保留能提升可读性的结构。

use crate::mail;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// 正文里的大标题
    Title,
    /// 小标题
    Heading,
    Body,
    Bullet,
    /// 有序列表项，文本自带 `1. ` 这样的序号
    Numbered,
    Quote,
    /// 段落之间的空隙（不是一条线）
    Gap,
    /// 真正的分隔线
    Divider,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub kind: Kind,
    pub text: String,
    pub rich: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReaderImage {
    pub src: String,
    pub alt: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReaderCell {
    pub lines: Vec<String>,
    pub header: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReaderTable {
    pub rows: Vec<Vec<ReaderCell>>,
    /// 单元格多行且列数适中时用卡片网格展示，否则用结构化数据表展示。
    pub cards: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReaderLink {
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetricCard {
    pub label: String,
    pub value: String,
    pub delta: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Block {
    Line(Line),
    Image(ReaderImage),
    Table(ReaderTable),
    Link(ReaderLink),
    Metrics(Vec<MetricCard>),
}

/// 正文排版行。HTML 原文优先；纯图片/空壳 HTML 会退回 text/plain，
/// 避免营销邮件只剩一片空白。两者都按「实际文字量」择优。
pub fn lines(html: &str, text: &str) -> Vec<Line> {
    let html = clean(html);
    let text = clean(text);
    let plain = if text.trim().is_empty() { Vec::new() } else { from_text(&text) };
    let rich = if html.trim().is_empty() { Vec::new() } else { from_html(&html) };
    let score = |v: &[Line]| -> usize {
        v.iter()
            .filter(|l| !matches!(l.kind, Kind::Gap | Kind::Divider))
            .map(|l| l.text.chars().count())
            .sum()
    };
    // 只在 HTML 明显是空壳（纯图片、只剩追踪像素）时回退；结构化排版本身
    // 会丢掉标签与空白，短邮件里字符数天然略少于 text/plain，不能用 >= 比较。
    if rich.is_empty() || score(&rich) * 2 < score(&plain) { plain } else { rich }
}

/// 零宽空格、零宽连接符、软连字符都不占位，留着只会让断行和复制变得古怪。
fn clean(text: &str) -> std::borrow::Cow<'_, str> {
    let noisy = |c: char| matches!(c, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{feff}' | '\u{00ad}');
    if text.contains(noisy) {
        std::borrow::Cow::Owned(text.chars().filter(|c| !noisy(*c)).collect())
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

/// 列表项与阅读窗口共用。真实 HTML 邮件必须走 `from_html`：
/// multipart 邮件的 text/plain 版本通常已把标题、列表和段落全部压平。
pub fn item_lines(item: &mail::Item) -> Vec<Line> {
    lines(&item.html, &item.summary)
}

fn from_text(text: &str) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut gap = false;
    for raw in text.replace("\r\n", "\n").lines() {
        let line = raw.trim();
        if line.is_empty() {
            gap = true;
            continue;
        }
        let (kind, body) = split_marked(line);
        if kind == Kind::Divider {
            if !out.is_empty() && !matches!(out.last(), Some(Line { kind: Kind::Divider, .. })) {
                out.push(Line { kind: Kind::Divider, text: String::new(), rich:false });
            }
            gap = false;
            continue;
        }
        let body = body.trim();
        if body.is_empty() {
            gap = true;
            continue;
        }
        // 同一种列表的相邻项之间不额外留白，列表切换或段落之间才留一点。
        let list_run = matches!(
            (kind, out.last().map(|l| l.kind)),
            (Kind::Bullet, Some(Kind::Bullet)) | (Kind::Numbered, Some(Kind::Numbered))
        );
        if gap && !list_run && !out.is_empty() && !matches!(out.last(), Some(Line { kind: Kind::Gap | Kind::Divider, .. })) {
            out.push(Line { kind: Kind::Gap, text: String::new(), rich:false });
        }
        gap = false;
        out.push(Line { kind, text: body.to_string(), rich:false });
    }
    while matches!(out.last(), Some(Line { kind: Kind::Gap | Kind::Divider, .. })) {
        out.pop();
    }
    out
}

/// 行首标记 → 块类型。`## ` 标题、`• ` 列表、`1. ` 有序列表、`> ` 引用、`---` 分隔线。
fn split_marked(line: &str) -> (Kind, &str) {
    if let Some(rest) = line.strip_prefix("## ") {
        (Kind::Heading, rest)
    } else if let Some(rest) = line.strip_prefix("• ") {
        (Kind::Bullet, rest)
    } else if is_numbered(line) {
        (Kind::Numbered, line)
    } else if let Some(rest) = line.strip_prefix("> ") {
        (Kind::Quote, rest)
    } else if let Some(rest) = line.strip_prefix("# ") {
        (Kind::Title, rest)
    } else if line == "---" {
        (Kind::Divider, "")
    } else {
        (Kind::Body, line)
    }
}

/// `1. ` / `12. ` 这类有序列表前缀。位数限三位，免得把 `2026.10 版本` 当成列表。
fn is_numbered(line: &str) -> bool {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && digits <= 3 && line[digits..].starts_with(". ")
}

pub(crate) fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let tail = &rest[index..];
        let end = tail.as_bytes().iter().take(11).position(|&byte| byte == b';');
        let Some(end) = end else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "nbsp" | "#160" | "ensp" | "emsp" | "thinsp" | "#8194" | "#8195" | "#8201" => Some(' '),
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "middot" | "#183" | "bull" | "#8226" => Some('·'),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            "hellip" => Some('…'),
            "copy" => Some('©'),
            "reg" => Some('®'),
            // 零宽字符与软连字符交给 `clean` 统一清除，这里先映射成实体本身。
            "zwnj" => Some('\u{200c}'),
            "zwj" => Some('\u{200d}'),
            "shy" => Some('\u{00ad}'),
            other => other
                .strip_prefix("#x")
                .or_else(|| other.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| other.strip_prefix('#').and_then(|dec| dec.parse::<u32>().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// 布局表格：明确声明 presentation，或「零间距 + 没有可见边框」。
/// 只看开始标签的属性，免得带 cellpadding 的真实数据表格被当成排版外壳。
fn is_layout_table(attrs: &str) -> bool {
    use std::sync::OnceLock;
    static BORDER: OnceLock<regex::Regex> = OnceLock::new();
    static STYLE_BORDER: OnceLock<regex::Regex> = OnceLock::new();
    static ZERO_GAP: OnceLock<regex::Regex> = OnceLock::new();
    let lower = attrs.to_ascii_lowercase();
    if lower.contains("presentation") {
        return true;
    }
    let border = BORDER.get_or_init(|| regex::Regex::new(r#"(?i)\bborder\s*=\s*["']?([0-9]+)"#).expect("border"));
    let visible = border
        .captures(&lower)
        .and_then(|caps| caps.get(1))
        .and_then(|m| m.as_str().parse::<u32>().ok())
        .is_some_and(|width| width > 0)
        || STYLE_BORDER.get_or_init(|| regex::Regex::new(r"(?i)\bborder\s*:\s*[1-9]").expect("style"))
            .is_match(&lower);
    if visible {
        return false;
    }
    ZERO_GAP
        .get_or_init(|| regex::Regex::new(r#"(?i)\b(?:cellpadding|cellspacing)\s*=\s*["']?0\b"#).expect("gap"))
        .is_match(&lower)
}

/// 图片的 `alt` 只有在真正描述内容时才值得占一行；`logo`、`icon`、追踪像素
/// 这类装饰性替代文字会让正文多出一串噪音。
fn image_alt(tag: &str) -> Option<String> {
    use std::sync::OnceLock;
    static ALT: OnceLock<regex::Regex> = OnceLock::new();
    let alt = ALT.get_or_init(|| regex::Regex::new(r#"(?is)\balt\s*=\s*["']([^"']*)["']"#).expect("alt"));
    let text = alt.captures(tag)?.get(1)?.as_str().trim().to_string();
    let lower = text.to_ascii_lowercase();
    let noise = ["logo", "icon", "spacer", "pixel", "banner", "avatar", "image", "图片", "图标", "头像", "配图"];
    if text.chars().count() < 2 || noise.iter().any(|word| lower == *word) {
        None
    } else {
        Some(text)
    }
}

/// 按元素层级跳过隐藏块，避免嵌套标签提前结束隐藏范围。
pub(crate) fn visible_html(html:&str)->String {
    use std::sync::OnceLock;
    static TAG:OnceLock<regex::Regex>=OnceLock::new();
    static HIDDEN:OnceLock<regex::Regex>=OnceLock::new();
    let tag=TAG.get_or_init(||regex::Regex::new(r#"(?is)<\s*(/?)\s*([a-z][a-z0-9:-]*)\b((?:"[^"]*"|'[^']*'|[^'">])*)>"#).unwrap());
    let hidden=HIDDEN.get_or_init(||regex::Regex::new(r#"(?is)(?:^|\s)hidden(?:\s|=|/|$)|\bstyle\s*=\s*["'][^"']*(?:display\s*:\s*none|mso-hide\s*:\s*all|visibility\s*:\s*hidden)[^"']*["']"#).unwrap());
    let mut out=String::with_capacity(html.len());let mut stack:Vec<String>=Vec::new();let mut cursor=0;
    for cap in tag.captures_iter(html){
        let hit=cap.get(0).unwrap();let name=cap[2].to_ascii_lowercase();let attrs=&cap[3];
        if stack.is_empty(){out.push_str(&html[cursor..hit.start()]);}
        if &cap[1]=="/" {
            if let Some(at)=stack.iter().rposition(|n|n==&name){stack.truncate(at);}
            else if stack.is_empty(){out.push_str(hit.as_str());}
        }else{
            let skip=!stack.is_empty()||hidden.is_match(attrs);
            if !skip{out.push_str(hit.as_str());}
            if skip&&!attrs.trim_end().ends_with('/')&&!matches!(name.as_str(),"area"|"base"|"br"|"col"|"embed"|"hr"|"img"|"input"|"link"|"meta"|"param"|"source"|"track"|"wbr"){stack.push(name);}
        }
        cursor=hit.end();
    }
    if stack.is_empty(){out.push_str(&html[cursor..]);}out
}

fn extract_attr(tag: &str, name: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let target = name.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // 跳过属性值内部
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            i += 1;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            continue;
        }
        let boundary = i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b'<';
        if boundary
            && i + target.len() <= bytes.len()
            && bytes[i..i + target.len()].eq_ignore_ascii_case(target)
        {
            let mut j = i + target.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j >= bytes.len() {
                    return None;
                }
                if bytes[j] == b'"' || bytes[j] == b'\'' {
                    let quote = bytes[j];
                    let start = j + 1;
                    let mut end = start;
                    while end < bytes.len() && bytes[end] != quote {
                        end += 1;
                    }
                    return Some(tag[start..end].to_string());
                } else {
                    let start = j;
                    let mut end = start;
                    while end < bytes.len() && !bytes[end].is_ascii_whitespace() && bytes[end] != b'>' && bytes[end] != b'/' {
                        end += 1;
                    }
                    return Some(tag[start..end].to_string());
                }
            }
        }
        i += 1;
    }
    None
}

fn parse_px(value: &str) -> Option<u32> {
    let trimmed = value.trim().trim_end_matches(|c: char| c.eq_ignore_ascii_case(&'p') || c.eq_ignore_ascii_case(&'x')).trim();
    if trimmed.is_empty() || trimmed.ends_with('%') {
        return None;
    }
    trimmed.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0).map(|v| v.round() as u32)
}

fn extract_dimension(tag: &str, name: &str) -> Option<u32> {
    if let Some(raw) = extract_attr(tag, name) {
        if let Some(px) = parse_px(&raw) {
            return Some(px);
        }
    }
    let style = extract_attr(tag, "style")?;
    for decl in style.split(';') {
        let Some((k, v)) = decl.split_once(':') else { continue };
        if k.trim().eq_ignore_ascii_case(name) {
            if let Some(px) = parse_px(v) {
                return Some(px);
            }
        }
    }
    None
}

fn parse_reader_image(tag: &str) -> Option<ReaderImage> {
    let raw_src = extract_attr(tag, "src")
        .filter(|s| !s.trim().is_empty())
        .or_else(|| extract_attr(tag, "data-src").filter(|s| !s.trim().is_empty()))?;
    let mut src = decode(&raw_src).trim().to_string();
    if src.starts_with("//") {
        src = format!("https:{src}");
    }
    let lower = src.to_ascii_lowercase();
    let valid_scheme = lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("cid:")
        || lower.starts_with("data:image/");
    if !valid_scheme {
        return None;
    }
    if lower.starts_with("data:image/") {
        src.retain(|c| !matches!(c, '\r' | '\n' | '\t'));
    }
    let width = extract_dimension(tag, "width");
    let height = extract_dimension(tag, "height");
    // 跳过 1x1 / 极小追踪像素。
    if width.is_some_and(|w| w <= 2) || height.is_some_and(|h| h <= 2)
        || (width.is_some_and(|w| w <= 4) && height.is_some_and(|h| h <= 4))
    {
        return None;
    }
    let alt = extract_attr(tag, "alt").map(|s| decode(&s).trim().to_string()).unwrap_or_default();
    Some(ReaderImage { src, alt, width, height })
}

fn strip_cell_html(raw: &str) -> Vec<String> {
    use std::sync::OnceLock;
    static BR: OnceLock<regex::Regex> = OnceLock::new();
    static TAGS: OnceLock<regex::Regex> = OnceLock::new();
    let br = BR.get_or_init(|| regex::Regex::new(r"(?i)<br\s*/?>|</p>|</div>|</li>").unwrap());
    let tags = TAGS.get_or_init(|| regex::Regex::new(r"(?s)<[^>]+>").unwrap());
    let s = br.replace_all(raw, "\n");
    let s = tags.replace_all(&s, " ");
    let s = decode(&s);
    let s = clean(&s);
    s.split('\n')
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect()
}

fn parse_leaf_table(inner: &str) -> Option<ReaderTable> {
    use std::sync::OnceLock;
    static ROW: OnceLock<regex::Regex> = OnceLock::new();
    static CELL_RE: OnceLock<regex::Regex> = OnceLock::new();
    let lower = inner.to_ascii_lowercase();
    if lower.contains("<table") || lower.contains("<img") {
        return None;
    }
    let row_re = ROW.get_or_init(|| regex::Regex::new(r"(?is)<tr\b[^>]*>(.*?)</tr\s*>").unwrap());
    let cell_re = CELL_RE.get_or_init(|| regex::Regex::new(r"(?is)<(t[hd])\b[^>]*>(.*?)</t[hd]\s*>").unwrap());
    let mut rows: Vec<Vec<ReaderCell>> = Vec::new();
    let mut max_cols = 0usize;
    let mut multi_line_cells = 0usize;
    let mut total_cells = 0usize;

    for rcap in row_re.captures_iter(inner) {
        let row_html = rcap.get(1).map(|m| m.as_str()).unwrap_or_default();
        let mut cells = Vec::new();
        for ccap in cell_re.captures_iter(row_html) {
            let header = ccap.get(1).is_some_and(|m| m.as_str().eq_ignore_ascii_case("th"));
            let body = ccap.get(2).map(|m| m.as_str()).unwrap_or_default();
            let lines = strip_cell_html(body);
            let char_count: usize = lines.iter().map(|l| l.chars().count()).sum();
            if char_count > 180 {
                return None;
            }
            if !lines.is_empty() {
                total_cells += 1;
                if lines.len() >= 2 {
                    multi_line_cells += 1;
                }
            }
            cells.push(ReaderCell { lines, header });
        }
        // 去掉整行都空的装饰行
        if cells.iter().all(|c| c.lines.is_empty()) {
            continue;
        }
        max_cols = max_cols.max(cells.len());
        rows.push(cells);
        if rows.len() > 60 {
            return None;
        }
    }
    if rows.is_empty() || !(2..=6).contains(&max_cols) || total_cells < 2 {
        return None;
    }
    // 只有 1 行且所有单元格都很短，或者多行都有 2..=6 列才视为结构化表格/卡片网格。
    let multi_col_rows = rows.iter().filter(|r| r.iter().filter(|c| !c.lines.is_empty()).count() >= 2).count();
    if multi_col_rows == 0 {
        return None;
    }
    let cards = rows.len() <= 6 && multi_line_cells >= 2 && multi_line_cells * 2 >= total_cells;
    Some(ReaderTable { rows, cards })
}

fn extract_reader_tables(html: &str, tables: &mut Vec<ReaderTable>) -> String {
    use std::sync::OnceLock;
    static TABLE_TAG: OnceLock<regex::Regex> = OnceLock::new();
    let tag_re = TABLE_TAG.get_or_init(|| regex::Regex::new(r"(?is)<\s*(/?)\s*table\b[^>]*>").unwrap());

    let mut current = html.to_string();
    for _ in 0..3 {
        let mut stack: Vec<(usize, usize)> = Vec::new();
        let mut replacements: Vec<(usize, usize, String)> = Vec::new();
        for cap in tag_re.captures_iter(&current) {
            let m = cap.get(0).unwrap();
            let is_close = &cap[1] == "/";
            if !is_close {
                stack.push((m.start(), m.end()));
            } else if let Some((open_start, open_end)) = stack.pop() {
                // 只处理最内层且未与已收集替换重叠的叶表格
                let inner = &current[open_end..m.start()];
                if !inner.to_ascii_lowercase().contains("<table")
                    && replacements.last().is_none_or(|(_, prev_end, _)| open_start >= *prev_end)
                {
                    if let Some(table) = parse_leaf_table(inner) {
                        let idx = tables.len();
                        tables.push(table);
                        replacements.push((open_start, m.end(), format!("\n\u{e000}TBL:{idx}\u{e001}\n")));
                    }
                }
            }
        }
        if replacements.is_empty() {
            break;
        }
        let mut next = String::with_capacity(current.len());
        let mut cursor = 0;
        for (start, end, repl) in replacements {
            next.push_str(&current[cursor..start]);
            next.push_str(&repl);
            cursor = end;
        }
        next.push_str(&current[cursor..]);
        current = next;
    }
    current
}

fn extract_reader_links(html: &str, links: &mut Vec<ReaderLink>) -> String {
    use std::sync::OnceLock;
    static ANCHOR: OnceLock<regex::Regex> = OnceLock::new();
    static TAGS: OnceLock<regex::Regex> = OnceLock::new();
    let anchor = ANCHOR.get_or_init(|| {
        regex::Regex::new(r#"(?is)<a\b([^>]*)>(.*?)</a\s*>"#).unwrap()
    });
    let tags = TAGS.get_or_init(|| regex::Regex::new(r"(?s)<[^>]+>").unwrap());
    anchor
        .replace_all(html, |caps: &regex::Captures| {
            let full = caps.get(0).map(|m| m.as_str()).unwrap_or_default();
            let attrs = caps.get(1).map(|m| m.as_str()).unwrap_or_default();
            let inner = caps.get(2).map(|m| m.as_str()).unwrap_or_default();
            if inner.to_ascii_lowercase().contains("<img") || inner.contains('\u{e000}') {
                return inner.to_string();
            }
            let Some(href) = extract_attr(attrs, "href") else { return full.to_string(); };
            let decoded_href = decode(&href);
            let Some(url) = mail::web_url(&decoded_href) else { return full.to_string(); };
            let label = clean(&decode(&tags.replace_all(inner, " ")))
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let len = label.chars().count();
            if len == 0 || len > 56 {
                return inner.to_string();
            }
            let idx = links.len();
            links.push(ReaderLink { label, url });
            format!("\u{e000}LNK:{idx}\u{e001}")
        })
        .into_owned()
}

fn style_font_size(style: &str) -> Option<f32> {
    for decl in style.split(';') {
        let Some((k, v)) = decl.split_once(':') else { continue };
        if k.trim().eq_ignore_ascii_case("font-size") {
            let v = v.trim().to_ascii_lowercase();
            if let Some(num) = v.strip_suffix("px").and_then(|s| s.trim().parse::<f32>().ok()) {
                return Some(num);
            }
            if let Some(num) = v.strip_suffix("pt").and_then(|s| s.trim().parse::<f32>().ok()) {
                return Some(num * 1.33);
            }
        }
    }
    None
}

fn style_is_bold(style: &str) -> bool {
    for decl in style.split(';') {
        let Some((k, v)) = decl.split_once(':') else { continue };
        if k.trim().eq_ignore_ascii_case("font-weight") {
            let v = v.trim().to_ascii_lowercase();
            if v == "bold" || v == "bolder" || v.parse::<u32>().is_ok_and(|w| w >= 600) {
                return true;
            }
        }
    }
    false
}

fn apply_css_typography(html: &str) -> String {
    use std::sync::OnceLock;
    static STYLED_BLOCK: OnceLock<regex::Regex> = OnceLock::new();
    let re = STYLED_BLOCK.get_or_init(|| {
        regex::Regex::new(r#"(?is)<(div|p|span|td)\b([^>]*\bstyle\s*=\s*(?:"[^"]*"|'[^']*')[^>]*)>([^<>]{1,64})</(?:div|p|span|td)\s*>"#).unwrap()
    });
    re.replace_all(html, |caps: &regex::Captures| {
        let full = caps.get(0).map(|m| m.as_str()).unwrap_or_default();
        let tag = caps.get(1).map(|m| m.as_str()).unwrap_or_default();
        let attrs = caps.get(2).map(|m| m.as_str()).unwrap_or_default();
        let inner = caps.get(3).map(|m| m.as_str()).unwrap_or_default();
        if inner.trim().is_empty() || inner.contains('\u{e000}') {
            return full.to_string();
        }
        let Some(style) = extract_attr(attrs, "style") else { return full.to_string(); };
        let size = style_font_size(&style);
        let bold = style_is_bold(&style);
        let is_block = !tag.eq_ignore_ascii_case("span");
        if size.is_some_and(|s| s >= 20.0) {
            format!("\n\n# {}\n\n", inner.trim())
        } else if size.is_some_and(|s| s >= 16.0) && (bold || is_block) {
            format!("\n\n## {}\n\n", inner.trim())
        } else if bold && inner.trim().chars().count() <= 32 {
            if is_block {
                format!("\n**{}**\n", inner.trim())
            } else {
                format!("**{}**", inner.trim())
            }
        } else {
            full.to_string()
        }
    })
    .into_owned()
}

fn is_metric_value(text: &str) -> bool {
    let s = text.trim();
    let len = s.chars().count();
    if len == 0 || len > 18 || !s.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    s.chars().all(|c| {
        c.is_ascii_digit()
            || matches!(
                c,
                '.' | ',' | '%' | '¥' | '￥' | '$' | '€' | '元' | '次' | '人' | '万' | '亿' | 'k' | 'K' | 'm' | 'M' | 's' | ' '
            )
    })
}

fn is_metric_delta(text: &str) -> bool {
    let s = text.trim();
    let rest = s
        .strip_prefix('+')
        .or_else(|| s.strip_prefix('-'))
        .or_else(|| s.strip_prefix('↑'))
        .or_else(|| s.strip_prefix('↓'))
        .or_else(|| s.strip_prefix('▲'))
        .or_else(|| s.strip_prefix('▼'));
    rest.is_some_and(|r| is_metric_value(r.trim()))
}

fn is_metric_label(text: &str) -> bool {
    let s = text.trim().trim_matches('*').trim();
    let len = s.chars().count();
    if !(2..=18).contains(&len) || is_metric_value(s) || is_metric_delta(s) {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("http") || s.ends_with('>') || s.ends_with('›') {
        return false;
    }
    !s.chars().any(|c| matches!(c, '。' | '！' | '？' | '，' | '；' | ':' | '：'))
}

fn group_metric_cards(blocks: Vec<Block>) -> Vec<Block> {
    fn line_text(b: &Block) -> Option<&str> {
        match b {
            Block::Line(l) if matches!(l.kind, Kind::Body | Kind::Heading) => Some(l.text.as_str()),
            _ => None,
        }
    }
    let mut out: Vec<Block> = Vec::with_capacity(blocks.len());
    let mut i = 0usize;
    let next_non_gap = |blocks: &[Block], mut idx: usize| -> usize {
        while idx < blocks.len() && matches!(&blocks[idx], Block::Line(l) if l.kind == Kind::Gap) {
            idx += 1;
        }
        idx
    };

    while i < blocks.len() {
        let mut cursor = i;
        let mut cards = Vec::new();
        loop {
            let label_idx = if cards.is_empty() { cursor } else { next_non_gap(&blocks, cursor) };
            let Some(label) = blocks.get(label_idx).and_then(line_text).filter(|t| is_metric_label(t)) else {
                break;
            };
            let val_idx = next_non_gap(&blocks, label_idx + 1);
            let Some(val) = blocks.get(val_idx).and_then(line_text).filter(|t| is_metric_value(t)) else {
                break;
            };
            let after_val = next_non_gap(&blocks, val_idx + 1);
            let (delta, next_cursor) = if let Some(d) = blocks.get(after_val).and_then(line_text).filter(|t| is_metric_delta(t)) {
                (Some(d.trim().to_string()), after_val + 1)
            } else {
                (None, val_idx + 1)
            };
            cards.push(MetricCard {
                label: label.trim().trim_matches('*').trim().to_string(),
                value: val.trim().to_string(),
                delta,
            });
            cursor = next_cursor;
        }
        if cards.len() >= 2 {
            out.push(Block::Metrics(cards));
            i = cursor;
        } else {
            out.push(blocks[i].clone());
            i += 1;
        }
    }
    out
}

/// 独立阅读窗口使用的正文块：保留段落排版、表格、卡片、链接并按原文顺序嵌入图片。
pub fn reader_blocks(html: &str, text: &str) -> Vec<Block> {
    let html = clean(html);
    let text = clean(text);
    let plain = if text.trim().is_empty() { Vec::new() } else { from_text(&text) };
    let rich = if html.trim().is_empty() { Vec::new() } else { from_html_blocks(&html, true) };
    let has_rich_objects = rich.iter().any(|b| matches!(b, Block::Image(_) | Block::Table(_) | Block::Metrics(_)));
    let rich_text_score: usize = rich
        .iter()
        .map(|b| match b {
            Block::Line(l) if !matches!(l.kind, Kind::Gap | Kind::Divider) => l.text.chars().count(),
            Block::Link(l) => l.label.chars().count(),
            Block::Table(t) => t.rows.iter().flatten().flat_map(|c| c.lines.iter()).map(|s| s.chars().count()).sum(),
            Block::Metrics(ms) => ms.iter().map(|m| m.label.chars().count() + m.value.chars().count()).sum(),
            _ => 0,
        })
        .sum();
    let plain_score: usize = plain
        .iter()
        .filter(|l| !matches!(l.kind, Kind::Gap | Kind::Divider))
        .map(|l| l.text.chars().count())
        .sum();
    if rich.is_empty() {
        return group_metric_cards(plain.into_iter().map(Block::Line).collect());
    }
    if !has_rich_objects && rich_text_score * 2 < plain_score {
        return group_metric_cards(plain.into_iter().map(Block::Line).collect());
    }
    if has_rich_objects && rich_text_score == 0 && !plain.is_empty() {
        let mut combined = rich;
        combined.push(Block::Line(Line { kind: Kind::Divider, text: String::new(), rich: false }));
        combined.extend(plain.into_iter().map(Block::Line));
        return group_metric_cards(combined);
    }
    group_metric_cards(rich)
}

pub fn item_reader_blocks(item: &mail::Item) -> Vec<Block> {
    reader_blocks(&item.html, &item.summary)
}

fn from_html(html: &str) -> Vec<Line> {
    from_html_blocks(html, false)
        .into_iter()
        .filter_map(|block| match block {
            Block::Line(line) => Some(line),
            _ => None,
        })
        .collect()
}

fn from_html_blocks(html: &str, keep_images: bool) -> Vec<Block> {
    use std::sync::OnceLock;
    static COMMENT: OnceLock<regex::Regex> = OnceLock::new();
    static LAYOUT: OnceLock<regex::Regex> = OnceLock::new();
    static SCRIPT: OnceLock<regex::Regex> = OnceLock::new();
    static ORDERED: OnceLock<regex::Regex> = OnceLock::new();
    static ORDERED_ITEM: OnceLock<regex::Regex> = OnceLock::new();
    static MARK: OnceLock<regex::Regex> = OnceLock::new();
    static STRONG: OnceLock<regex::Regex> = OnceLock::new();
    static HEADER_CELL: OnceLock<regex::Regex> = OnceLock::new();
    static IMAGE: OnceLock<regex::Regex> = OnceLock::new();
    static CELL: OnceLock<regex::Regex> = OnceLock::new();
    static HARD: OnceLock<regex::Regex> = OnceLock::new();
    static SOFT: OnceLock<regex::Regex> = OnceLock::new();
    static TAGS: OnceLock<regex::Regex> = OnceLock::new();
    static INLINE_LINK_TOKEN: OnceLock<regex::Regex> = OnceLock::new();

    // 注释里可能塞着整段 Outlook 条件代码（按钮文案会因此出现两次），整段丢弃。
    let comment = COMMENT.get_or_init(|| regex::Regex::new(r"(?s)<!--.*?-->").expect("comment"));
    // 用 table 做排版（而不是装数据）时，单元格之间不能插「·」，否则会串成一句。
    // 判断依据放在闭包里：既看 role="presentation"，也看「零间距且没有可见边框」，
    // 否则带 cellpadding 的真实数据表格会被误伤。
    let layout = LAYOUT.get_or_init(|| regex::Regex::new(r"(?is)<table\b([^>]*)>(.*?)</table\s*>").expect("layout"));
    let script = SCRIPT.get_or_init(|| {
        regex::Regex::new(r"(?is)<(?:script|style|head)[^>]*>.*?</(?:script|style|head)>").expect("script")
    });
    // 有序列表按出现顺序编号；ol 之外的 li 仍然走项目符号。
    let ordered = ORDERED.get_or_init(|| regex::Regex::new(r"(?is)<ol\b[^>]*>(.*?)</ol\s*>").expect("ol"));
    let ordered_item = ORDERED_ITEM.get_or_init(|| regex::Regex::new(r"(?is)<li\b[^>]*>").expect("li"));
    let mark = MARK.get_or_init(|| {
        regex::Regex::new(r"(?is)<hr\s*/?>|<h[12][^>]*>|<h[3-6][^>]*>|<li[^>]*>|<blockquote[^>]*>").expect("mark")
    });
    let strong = STRONG.get_or_init(|| regex::Regex::new(r"(?i)</?(?:strong|b)\b[^>]*>").expect("strong"));
    // 表头和数据单元格一样按「·」分隔，但保留粗体以便和正文区分。
    let header_cell = HEADER_CELL.get_or_init(|| regex::Regex::new(r"(?i)<th\b[^>]*>|</th\s*>").expect("th"));
    // 纯文本模式下只把有信息量的 alt 留成占位；阅读窗口模式保留可加载图片。
    let image = IMAGE.get_or_init(|| regex::Regex::new(r"(?is)<img\b[^>]*>").expect("img"));
    let cell = CELL.get_or_init(|| regex::Regex::new(r"(?i)</t[dh]>").expect("cell"));
    let hard = HARD.get_or_init(|| {
        regex::Regex::new(r"(?i)</p>|</h[1-6]>|</blockquote>|</table>|</ul>|</ol>|</pre>").expect("hard")
    });
    let soft = SOFT.get_or_init(|| regex::Regex::new(r"(?i)<br\s*/?>|</div>|</tr>|</li>").expect("soft"));
    let tags = TAGS.get_or_init(|| regex::Regex::new(r"(?s)<[^>]+>").expect("tag"));
    let inline_link_token = INLINE_LINK_TOKEN.get_or_init(|| regex::Regex::new(r"\u{e000}LNK:(\d+)\u{e001}").unwrap());

    let s = comment.replace_all(html, " ");
    let s = visible_html(&s);
    let s = script.replace_all(&s, " ");
    let mut tables: Vec<ReaderTable> = Vec::new();
    let mut links: Vec<ReaderLink> = Vec::new();
    let s = if keep_images {
        let s = extract_reader_tables(&s, &mut tables);
        let s = extract_reader_links(&s, &mut links);
        apply_css_typography(&s)
    } else {
        s.into_owned()
    };
    let s = layout.replace_all(&s, |caps: &regex::Captures| {
        let attrs = caps.get(1).map(|m| m.as_str()).unwrap_or_default();
        if !is_layout_table(attrs) {
            return caps.get(0).map(|m| m.as_str()).unwrap_or_default().to_string();
        }
        let inner = caps.get(2).map(|m| m.as_str()).unwrap_or_default();
        cell.replace_all(inner, "\n").into_owned()
    });
    let s = ordered.replace_all(&s, |caps: &regex::Captures| {
        let inner = caps.get(1).map(|m| m.as_str()).unwrap_or_default();
        let mut nth = 0usize;
        ordered_item
            .replace_all(inner, |_: &regex::Captures| {
                nth += 1;
                format!("\n{nth}. ")
            })
            .into_owned()
    });
    let s = mark.replace_all(&s, |caps: &regex::Captures| {
        let raw = caps.get(0).map(|m| m.as_str()).unwrap_or_default().to_ascii_lowercase();
        if raw.starts_with("<hr") {
            "\n\n---\n\n".to_string()
        } else if raw.starts_with("<h1") || raw.starts_with("<h2") {
            "\n\n# ".to_string()
        } else if raw.starts_with("<h") {
            "\n\n## ".to_string()
        } else if raw.starts_with("<li") {
            "\n• ".to_string()
        } else {
            "\n> ".to_string()
        }
    });
    let s = strong.replace_all(&s, "**");
    let mut images: Vec<ReaderImage> = Vec::new();
    let s = image.replace_all(&s, |caps: &regex::Captures| {
        let tag = caps.get(0).map(|m| m.as_str()).unwrap_or_default();
        if keep_images {
            if let Some(img) = parse_reader_image(tag) {
                let idx = images.len();
                images.push(img);
                return format!("\n\u{e000}IMG:{idx}\u{e001}\n");
            }
        }
        image_alt(tag).map(|alt| format!("[图片：{alt}]")).unwrap_or_default()
    });
    let s = header_cell.replace_all(&s, |caps: &regex::Captures| {
        if caps.get(0).is_some_and(|m| m.as_str().starts_with("</")) { "** · " } else { "**" }
    });
    let s = cell.replace_all(&s, " · ");
    let s = hard.replace_all(&s, "\n\n");
    let s = soft.replace_all(&s, "\n");
    let s = tags.replace_all(&s, "");
    let s = decode(&s);
    let s = clean(&s);

    let mut out: Vec<Block> = Vec::new();
    let mut gap = false;
    let mut pending_kind: Option<Kind> = None;
    let last_kind = |out: &[Block]| -> Option<Kind> {
        match out.last() {
            Some(Block::Line(l)) => Some(l.kind),
            _ => None,
        }
    };
    for raw in s.split('\n') {
        let joined = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        let line = joined.trim().trim_end_matches('·').trim();
        if line.is_empty() {
            gap = true;
            continue;
        }
        // HTML 里的 `<h1>\n  标题\n</h1>`、`<h2><img .../></h2>` 或 `<b><img/></b>` 会把标记单独留在上一行；
        // 暂存块类型交给下一行正文，或遇到图片/表格时丢弃，绝不把字面 `#`/`##` 显示出来。
        match line {
            "#" => {
                pending_kind = Some(Kind::Title);
                continue;
            }
            "##" => {
                pending_kind = Some(Kind::Heading);
                continue;
            }
            ">" => {
                pending_kind = Some(Kind::Quote);
                continue;
            }
            "•" => {
                pending_kind = Some(Kind::Bullet);
                continue;
            }
            _ if line.chars().all(|c| c == '*') => {
                continue;
            }
            _ => {}
        }
        if keep_images {
            if let Some(idx) = line
                .strip_prefix("\u{e000}IMG:")
                .and_then(|rest| rest.strip_suffix('\u{e001}'))
                .and_then(|num| num.parse::<usize>().ok())
                .filter(|&idx| idx < images.len())
            {
                pending_kind = None;
                if gap && !out.is_empty() && !matches!(last_kind(&out), Some(Kind::Gap | Kind::Divider)) {
                    out.push(Block::Line(Line { kind: Kind::Gap, text: String::new(), rich: true }));
                }
                gap = false;
                out.push(Block::Image(images[idx].clone()));
                continue;
            }
            if let Some(idx) = line
                .strip_prefix("\u{e000}TBL:")
                .and_then(|rest| rest.strip_suffix('\u{e001}'))
                .and_then(|num| num.parse::<usize>().ok())
                .filter(|&idx| idx < tables.len())
            {
                pending_kind = None;
                if gap && !out.is_empty() && !matches!(last_kind(&out), Some(Kind::Gap | Kind::Divider)) {
                    out.push(Block::Line(Line { kind: Kind::Gap, text: String::new(), rich: true }));
                }
                gap = false;
                out.push(Block::Table(tables[idx].clone()));
                continue;
            }
            if let Some(idx) = line
                .strip_prefix("\u{e000}LNK:")
                .and_then(|rest| rest.strip_suffix('\u{e001}'))
                .and_then(|num| num.parse::<usize>().ok())
                .filter(|&idx| idx < links.len())
            {
                pending_kind = None;
                if gap && !out.is_empty() && !matches!(last_kind(&out), Some(Kind::Gap | Kind::Divider)) {
                    out.push(Block::Line(Line { kind: Kind::Gap, text: String::new(), rich: true }));
                }
                gap = false;
                out.push(Block::Link(links[idx].clone()));
                continue;
            }
        }
        // 行内混排的链接令牌还原成普通标签文字，避免出现私有区字符。
        let resolved = if keep_images && line.contains('\u{e000}') {
            inline_link_token
                .replace_all(line, |caps: &regex::Captures| {
                    caps.get(1)
                        .and_then(|m| m.as_str().parse::<usize>().ok())
                        .and_then(|idx| links.get(idx))
                        .map(|l| l.label.as_str())
                        .unwrap_or_default()
                        .to_string()
                })
                .into_owned()
        } else {
            line.to_string()
        };
        let line = resolved.trim();
        if line.is_empty() || line.chars().all(|c| c == '*') {
            continue;
        }
        let (mut kind, body) = split_marked(line);
        if kind == Kind::Body {
            if let Some(pk) = pending_kind.take() {
                kind = pk;
            }
        } else {
            pending_kind = None;
        }
        if kind == Kind::Divider {
            if !out.is_empty() && last_kind(&out) != Some(Kind::Divider) {
                out.push(Block::Line(Line { kind: Kind::Divider, text: String::new(), rich: true }));
            }
            gap = false;
            continue;
        }
        let body = body.trim();
        if body.is_empty() {
            continue;
        }
        let list_run = matches!(
            (kind, last_kind(&out)),
            (Kind::Bullet, Some(Kind::Bullet)) | (Kind::Numbered, Some(Kind::Numbered))
        );
        if gap && !list_run && !out.is_empty() && !matches!(last_kind(&out), Some(Kind::Gap | Kind::Divider)) {
            out.push(Block::Line(Line { kind: Kind::Gap, text: String::new(), rich: true }));
        }
        gap = false;
        out.push(Block::Line(Line { kind, text: body.to_string(), rich: true }));
    }
    while matches!(last_kind(&out), Some(Kind::Gap | Kind::Divider)) {
        out.pop();
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoding_many_unterminated_entities_is_bounded(){
        let text=format!("{}中文&#x10ffff;&amp;", "&".repeat(250_000));
        let start=std::time::Instant::now();
        let decoded=decode(&text);
        assert!(start.elapsed()<std::time::Duration::from_secs(2));
        assert_eq!(decoded,format!("{}中文{}&","&".repeat(250_000),'\u{10ffff}'));
    }

    #[test]
    fn nested_hidden_blocks_never_leak_into_the_body() {
        let out=lines("<div style=\"display:none\"><span>预览</span><p>隐藏验证码 123456</p></div><p>正式正文</p>","");
        assert_eq!(out.iter().map(|l|l.text.as_str()).collect::<Vec<_>>(),["正式正文"]);
    }

    #[test]
    fn plain_text_keeps_literal_asterisks_and_paragraphs() {
        let out=lines("","保留 ** 原始字符\n\n第二段");
        assert_eq!(out[0].text,"保留 ** 原始字符");
        assert_eq!(out[1].kind,Kind::Gap);
    }

    #[test]
    fn html_headings_lists_and_quotes_keep_their_kind() {
        let html = r#"<html><head><style>p{color:red}</style></head><body>
            <h1>本周周报</h1><p>完成 <b>三件事</b>：</p>
            <ul><li>修复登录</li><li>同步版本</li></ul>
            <blockquote>注意：周五前提交</blockquote><hr><p>谢谢</p></body></html>"#;
        let lines = lines(html, "");
        assert_eq!(lines[0].kind, Kind::Title);
        assert_eq!(lines[0].text, "本周周报");
        assert!(lines.iter().any(|l| l.kind == Kind::Bullet && l.text == "修复登录"));
        let quote=lines.iter().find(|l| l.kind == Kind::Quote).expect("应有一行引用");
        assert_eq!(quote.text, "注意：周五前提交");
        assert!(lines.iter().any(|l| l.kind == Kind::Divider));
        assert!(!lines.iter().any(|l| l.text.contains("color:red")), "style 应被丢弃");
    }

    #[test]
    fn entities_are_decoded() {
        let lines = lines("<p>价格 &lt; 100 &amp; 包邮&nbsp;·&nbsp;限今天</p>", "");
        assert_eq!(lines[0].text, "价格 < 100 & 包邮 · 限今天");
    }

    #[test]
    fn plain_text_marks_become_blocks() {
        let text = "## 今日摘要\n第一段\n\n• 事项一\n• 事项二\n\n> 提醒：明天截止\n---\n最后一行";
        let lines = lines("", text);
        assert_eq!(lines[0].kind, Kind::Heading);
        assert_eq!(lines[1].kind, Kind::Body);
        assert_eq!(lines[2].kind, Kind::Gap);
        assert_eq!(lines[3].kind, Kind::Bullet);
        assert!(lines.iter().any(|l| l.kind == Kind::Quote && l.text.starts_with("提醒")));
        assert!(lines.iter().any(|l| l.kind == Kind::Divider));
        assert_eq!(lines.last().unwrap().text, "最后一行");
    }

    #[test]
    fn real_newsletter_html_keeps_structure_and_bold() {
        let html = r#"<html><head><style>p{color:red}</style></head><body>
            <h1>订单确认</h1>
            <p>您好，<strong>订单已支付</strong>，明细如下：</p>
            <table><tr><td>商品</td><td>金额</td></tr><tr><td>会员</td><td>¥99</td></tr></table>
            <ul><li>发货时间：明天</li><li>发票：电子</li></ul>
            <blockquote>如有疑问请联系客服</blockquote><hr><p>感谢支持</p></body></html>"#;
        let out = lines(html, "订单确认 您好 订单已支付");
        assert_eq!(out[0].kind, Kind::Title, "h1 应是大标题");
        assert!(out.iter().any(|l| l.text.contains("**订单已支付**")), "strong 应保留粗体标记");
        assert!(out.iter().any(|l| l.text == "商品 · 金额"), "表格单元格应分隔而不是粘连");
        assert_eq!(out.iter().filter(|l| l.kind == Kind::Bullet).count(), 2);
        assert!(out.iter().any(|l| l.kind == Kind::Quote));
        assert!(out.iter().any(|l| l.kind == Kind::Divider));
        assert!(!out.iter().any(|l| l.text.contains("color:red")));
    }

    #[test]
    fn preheader_and_conditional_comments_do_not_reach_the_body() {
        let html = r#"<html><body>
            <div style="display:none;max-height:0;overflow:hidden">&#8203;&#8203; 这是一段只为收件箱预览存在的填充文字 &#8203;</div>
            <!--[if mso]><table><tr><td><b>打开网页版</b></td></tr></table><![endif]-->
            <p>真正的正文。</p></body></html>"#;
        let out = lines(html, "");
        assert_eq!(out.len(), 1, "隐藏块与条件注释都不应变成正文：{out:?}");
        assert_eq!(out[0].text, "真正的正文。");
    }

    #[test]
    fn ordered_list_numbers_survive_conversion() {
        let out = lines("<ol><li>先备份</li><li>再升级</li><li>最后验证</li></ol>", "");
        let numbered: Vec<_> = out.iter().filter(|l| l.kind == Kind::Numbered).map(|l| l.text.as_str()).collect();
        assert_eq!(numbered, ["1. 先备份", "2. 再升级", "3. 最后验证"]);
    }

    #[test]
    fn data_table_keeps_columns_and_bolds_its_header() {
        let html = r#"<table border="1" cellpadding="6" cellspacing="0">
            <tr><th>项目</th><th>数值</th></tr><tr><td>未读</td><td>12</td></tr></table>"#;
        let out = lines(html, "");
        assert!(out.iter().any(|l| l.text.contains("**项目**")), "表头应加粗：{out:?}");
        assert!(out.iter().any(|l| l.text.contains("未读 · 12")), "数据表格的列不能被拆散：{out:?}");
    }

    #[test]
    fn layout_table_is_flattened_instead_of_joined_by_dots() {
        let html = r#"<table role="presentation" cellpadding="0" cellspacing="0"><tr>
            <td><img src="logo.png"></td><td>首页</td><td>关于我们</td></tr></table>"#;
        let out = lines(html, "");
        assert!(!out.iter().any(|l| l.text.contains('·')), "布局表格不该串成一行：{out:?}");
        assert!(out.iter().any(|l| l.text.contains("首页")));
    }

    #[test]
    fn zero_width_padding_is_cleaned() {
        let out = lines("<p>验证码\u{200b}已\u{200b}发送</p>", "");
        assert_eq!(out[0].text, "验证码已发送");
        let plain = lines("", "第一行\u{feff}\n\n第二行");
        assert_eq!(plain[0].text, "第一行");
    }

    #[test]
    fn images_keep_only_meaningful_alt_text() {
        let html = r#"<p>订单截图如下：<img src="order.png" alt="订单截图"></p>
            <p><img src="logo.png" alt="logo"><img src="pixel.gif" alt=""></p>"#;
        let out = lines(html, "");
        assert!(out.iter().any(|l| l.text == "订单截图如下：[图片：订单截图]"), "{out:?}");
        assert!(!out.iter().any(|l| l.text.to_ascii_lowercase().contains("logo")), "装饰图不该留下噪音：{out:?}");
    }

    #[test]
    fn image_only_html_falls_back_to_plain_text() {
        let html = r#"<html><body><img src="cid:a"><img src="cid:b"></body></html>"#;
        let out = lines(html, "尊敬的客户，您的账单已生成。");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "尊敬的客户，您的账单已生成。");
    }

    #[test]
    fn item_lines_uses_html_even_when_plain_text_exists() {
        let item = mail::Item {
            account: "a@qq.com".into(), from: "团队".into(), subject: "周报".into(),
            time: "09:41".into(), code: None, received_unix: None,
            summary: "本周周报 完成三件事".into(),
            html: "<h2>本周周报</h2><ul><li>完成三件事</li></ul>".into(),
            links: vec![], attachments: vec![], meeting: None, uid: 7,
        };
        let out = item_lines(&item);
        assert_eq!(out[0].kind, Kind::Title, "不能退化成压平的 text/plain");
        assert!(out.iter().any(|l| l.kind == Kind::Bullet && l.text == "完成三件事"));
    }

    #[test]
    fn structures_free_html_stays_flat() {
        let lines = lines("<div>一</div><div>二</div><div>三</div>", "");
        assert_eq!(lines.iter().filter(|l| l.kind == Kind::Body).count(), 3);
        assert!(!lines.iter().any(|l| l.kind == Kind::Divider));
    }

    #[test]
    fn reader_blocks_keep_images_in_order_and_skip_tracking_pixels() {
        let html = r#"<html><body>
            <p><img src="https://img.example.com/banner.png?a=1&amp;b=2" alt="飘带" width="600" height="80"></p>
            <p>尊敬的先生，您好！</p>
            <p><img src="cid:chart01@bank.cn" alt="账单图"></p>
            <p><img src="data:image/png;base64,iVBORw0KGgo=" alt="签名"></p>
            <img src="https://track.example.com/open.gif" width="1" height="1" alt="">
            <img src="javascript:alert(1)" alt="bad">
        </body></html>"#;
        let blocks = reader_blocks(html, "");
        let images: Vec<_> = blocks.iter().filter_map(|b| match b { Block::Image(img) => Some(img), _ => None }).collect();
        assert_eq!(images.len(), 3, "应保留远程/cid/data 三类合法图片，过滤追踪像素与非法协议：{images:?}");
        assert_eq!(images[0].src, "https://img.example.com/banner.png?a=1&b=2");
        assert_eq!(images[0].alt, "飘带");
        assert_eq!(images[0].width, Some(600));
        assert_eq!(images[1].src, "cid:chart01@bank.cn");
        assert_eq!(images[2].src, "data:image/png;base64,iVBORw0KGgo=");
        assert!(matches!(&blocks[0], Block::Image(_)));
        assert!(matches!(&blocks[1], Block::Line(l) if l.text.contains("尊敬的先生"))
            || matches!(&blocks[2], Block::Line(l) if l.text.contains("尊敬的先生")));
    }

    #[test]
    fn reader_blocks_keep_image_only_html_and_append_plain_fallback() {
        let html = r#"<html><body><img src="cid:bill-poster" alt="账单海报"></body></html>"#;
        let blocks = reader_blocks(html, "您的账单已生成");
        assert!(blocks.iter().any(|b| matches!(b, Block::Image(img) if img.src == "cid:bill-poster")));
        assert!(blocks.iter().any(|b| matches!(b, Block::Line(l) if l.text == "您的账单已生成")));
    }

    #[test]
    fn reader_blocks_extract_tables_links_headings_and_metric_cards() {
        let html = r#"<html><body>
            <div style="font-size:20px;font-weight:bold">极光运营周报</div>
            <p><a href="https://example.com/apps">更多应用 &gt;</a></p>
            <div>APP启动次数</div><div>66</div><div>- 15</div>
            <div>活跃用户</div><div>2</div><div>- 0</div>
            <div>七日留存数</div><div>0.00%</div><div>- 0.00%</div>
            <table><tr><th>币种</th><th>本期应还</th></tr><tr><td>人民币</td><td>¥409.01</td></tr></table>
        </body></html>"#;
        let blocks = reader_blocks(html, "");
        assert!(blocks.iter().any(|b| matches!(b, Block::Line(l) if l.kind == Kind::Title && l.text == "极光运营周报")));
        assert!(blocks.iter().any(|b| matches!(b, Block::Link(l) if l.label == "更多应用 >" && l.url == "https://example.com/apps")));
        let metrics = blocks.iter().find_map(|b| match b { Block::Metrics(m) => Some(m), _ => None }).expect("应合并连续指标为卡片网格");
        assert_eq!(metrics.len(), 3);
        assert_eq!(metrics[0].label, "APP启动次数");
        assert_eq!(metrics[0].value, "66");
        assert_eq!(metrics[0].delta.as_deref(), Some("- 15"));
        let table = blocks.iter().find_map(|b| match b { Block::Table(t) => Some(t), _ => None }).expect("应保留数据表格");
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[1][1].lines, vec!["¥409.01"]);
    }

    #[test]
    fn headings_with_newlines_and_images_never_emit_orphan_hashes() {
        let html = r#"<html><body>
            <h3>
              <img src="https://github.githubassets.com/logo.png" width="32" height="32" alt="GitHub">
            </h3>
            <h1>
              <strong>@WXY3317</strong>, a personal access token was created on your account.
            </h1>
            <h3>
              Hey <strong>WXY3317</strong>!
            </h3>
            <p>A fine-grained personal access token has been added to your account.</p>
        </body></html>"#;
        let blocks = reader_blocks(html, "");
        for b in &blocks {
            if let Block::Line(l) = b {
                assert!(
                    l.text != "#" && l.text != "##" && !l.text.starts_with("# ") && !l.text.starts_with("## "),
                    "不应输出裸 # / ## 标记：{b:?}"
                );
            }
        }
        assert!(matches!(&blocks[0], Block::Image(img) if img.src.contains("logo.png")));
        assert!(blocks.iter().any(|b| matches!(b, Block::Line(l) if l.kind == Kind::Title && l.text.contains("@WXY3317"))));
        assert!(blocks.iter().any(|b| matches!(b, Block::Line(l) if l.kind == Kind::Heading && l.text.contains("Hey"))));
        assert!(blocks.iter().any(|b| matches!(b, Block::Line(l) if l.kind == Kind::Body && l.text.contains("fine-grained"))));
    }
}
