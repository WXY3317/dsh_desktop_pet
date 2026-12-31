const CUSTOM_BYPASS_TAG: &str = "# daozai-bypass";

fn parse_ipv4_cidr(s: &str) -> Option<(std::net::Ipv4Addr, u8)> {
    let (ip_str, prefix_str) = s.split_once('/')?;
    let ip: std::net::Ipv4Addr = ip_str.parse().ok()?;
    let prefix: u8 = prefix_str.parse().ok()?;
    if prefix == 0 || prefix > 32 {
        return None;
    }
    let mask = u32::MAX.checked_shl(32 - prefix as u32).unwrap_or(0);
    let net = std::net::Ipv4Addr::from(u32::from(ip) & mask);
    Some((net, prefix))
}

fn parse_ipv6_cidr(s: &str) -> Option<(std::net::Ipv6Addr, u8)> {
    let (ip_str, prefix_str) = s.split_once('/')?;
    let ip: std::net::Ipv6Addr = ip_str.parse().ok()?;
    let prefix: u8 = prefix_str.parse().ok()?;
    if prefix < 8 || prefix > 128 {
        return None;
    }
    Some((ip, prefix))
}

fn parse_ipv4_wildcard(s: &str) -> Option<(std::net::Ipv4Addr, u8)> {
    let prefix_str = s.strip_suffix(".*")?;
    let parts: Vec<&str> = prefix_str.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let mut octets = [0u8; 4];
    for (i, p) in parts.iter().enumerate() {
        octets[i] = p.parse::<u8>().ok()?;
    }
    let prefix = (parts.len() as u8) * 8;
    Some((std::net::Ipv4Addr::from(octets), prefix))
}

/// 校验并规范化用户输入的一条直连白名单条目（支持 IPv4 / IPv4 CIDR / IPv4 通配符 / IPv6 / IPv6 CIDR / 域名，
/// 也支持直接粘贴 `http://100.112.115.20:5666/path` 或 `100.112.115.20:5666`）。
pub fn normalize_bypass_entry(raw: &str) -> Result<String, String> {
    let mut s = raw.trim();
    if s.is_empty() {
        return Err("请输入有效的 IP、网段或域名".into());
    }
    let had_scheme = s.starts_with("http://") || s.starts_with("https://");
    if let Some(rest) = s.strip_prefix("http://").or_else(|| s.strip_prefix("https://")) {
        s = rest.split('/').next().unwrap_or("");
        s = s.split('?').next().unwrap_or("");
        s = s.split('#').next().unwrap_or("");
    }
    if s.starts_with('[') {
        if let Some(end) = s.find(']') {
            s = &s[1..end];
        }
    } else if !s.contains('/') || had_scheme {
        if let Some((host, port)) = s.rsplit_once(':') {
            if !host.contains(':') && !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
                s = host;
            }
        }
    }
    let s = s.trim();
    if s.is_empty() || s.len() > 253 || s.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | '#')) {
        return Err(format!("「{raw}」格式无效，请输入 IP、网段（如 192.168.50.0/24）或域名"));
    }
    if let Ok(ip) = s.parse::<std::net::Ipv4Addr>() {
        return Ok(ip.to_string());
    }
    if let Some((net, prefix)) = parse_ipv4_cidr(s) {
        return Ok(format!("{net}/{prefix}"));
    }
    if parse_ipv4_wildcard(s).is_some() {
        return Ok(s.to_string());
    }
    if let Ok(ip6) = s.parse::<std::net::Ipv6Addr>() {
        return Ok(ip6.to_string());
    }
    if let Some((ip6, prefix)) = parse_ipv6_cidr(s) {
        return Ok(format!("{ip6}/{prefix}"));
    }
    let lower = s.to_ascii_lowercase();
    let lower = if let Some(rest) = lower.strip_prefix("+.") {
        format!("*.{rest}")
    } else {
        lower
    };
    let domain_body = lower.strip_prefix("*.").unwrap_or(&lower);
    let valid_domain = !domain_body.is_empty()
        && !domain_body.starts_with('.')
        && !domain_body.ends_with('.')
        && !domain_body.contains("..")
        && domain_body.contains('.')
        && domain_body
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.'));
    if valid_domain {
        return Ok(lower);
    }
    Err(format!("「{raw}」格式无效，支持 IP（100.112.115.20）、网段（192.168.50.0/24）或域名（*.nas.local）"))
}

/// 返回界面展示用的简短类型标签。
pub fn bypass_entry_kind(entry: &str) -> &'static str {
    if entry.parse::<std::net::Ipv4Addr>().is_ok() {
        "IP"
    } else if parse_ipv4_cidr(entry).is_some() || parse_ipv4_wildcard(entry).is_some() {
        "网段"
    } else if entry.parse::<std::net::Ipv6Addr>().is_ok() || parse_ipv6_cidr(entry).is_some() {
        "IPv6"
    } else {
        "域名"
    }
}

fn ipv4_cidr_to_wininet_tokens(net: std::net::Ipv4Addr, prefix: u8) -> Vec<String> {
    let base = u32::from(net);
    let [a, b, c, _] = net.octets();
    if prefix == 32 {
        return vec![net.to_string()];
    }
    if prefix >= 28 {
        let count = 1u32 << (32 - prefix);
        return (0..count).map(|i| std::net::Ipv4Addr::from(base + i).to_string()).collect();
    }
    if prefix >= 24 {
        return vec![format!("{a}.{b}.{c}.*")];
    }
    if prefix >= 16 {
        let count = 1u32 << (24 - prefix);
        if count <= 64 {
            return (0..count).map(|i| format!("{a}.{b}.{}.*", c as u32 + i)).collect();
        }
        return vec![format!("{a}.{b}.*")];
    }
    if prefix >= 8 {
        let count = 1u32 << (16 - prefix);
        if count <= 64 {
            return (0..count).map(|i| format!("{a}.{}.*", b as u32 + i)).collect();
        }
        return vec![format!("{a}.*")];
    }
    vec![format!("{net}/{prefix}")]
}

pub(super) fn bypass_entry_wininet_tokens(entry: &str) -> Vec<String> {
    if let Ok(ip) = entry.parse::<std::net::Ipv4Addr>() {
        return vec![ip.to_string()];
    }
    if let Some((net, prefix)) = parse_ipv4_cidr(entry) {
        return ipv4_cidr_to_wininet_tokens(net, prefix);
    }
    if parse_ipv4_wildcard(entry).is_some() {
        return vec![entry.to_string()];
    }
    if entry.parse::<std::net::Ipv6Addr>().is_ok() || parse_ipv6_cidr(entry).is_some() {
        return Vec::new();
    }
    vec![entry.to_string()]
}

fn bypass_entry_mihomo_parts(entry: &str) -> (Option<String>, Option<String>, Option<String>) {
    // 返回 (fake_ip_filter, route_exclude_cidr, clash_rule)
    if let Ok(ip) = entry.parse::<std::net::Ipv4Addr>() {
        let cidr = format!("{ip}/32");
        return (None, Some(cidr.clone()), Some(format!("IP-CIDR,{cidr},DIRECT,no-resolve")));
    }
    if let Some((net, prefix)) = parse_ipv4_cidr(entry) {
        let cidr = format!("{net}/{prefix}");
        return (None, Some(cidr.clone()), Some(format!("IP-CIDR,{cidr},DIRECT,no-resolve")));
    }
    if let Some((net, prefix)) = parse_ipv4_wildcard(entry) {
        let cidr = format!("{net}/{prefix}");
        return (None, Some(cidr.clone()), Some(format!("IP-CIDR,{cidr},DIRECT,no-resolve")));
    }
    if let Ok(ip6) = entry.parse::<std::net::Ipv6Addr>() {
        let cidr = format!("{ip6}/128");
        return (None, Some(cidr.clone()), Some(format!("IP-CIDR6,{cidr},DIRECT,no-resolve")));
    }
    if let Some((ip6, prefix)) = parse_ipv6_cidr(entry) {
        let cidr = format!("{ip6}/{prefix}");
        return (None, Some(cidr.clone()), Some(format!("IP-CIDR6,{cidr},DIRECT,no-resolve")));
    }
    let rule = if let Some(suffix) = entry.strip_prefix("*.") {
        format!("DOMAIN-SUFFIX,{suffix},DIRECT")
    } else {
        format!("DOMAIN,{entry},DIRECT")
    };
    (Some(entry.to_string()), None, Some(rule))
}

/// 为 `data/config.yaml` 同步内置 Tailscale/CGNAT 绕过配置与用户自定义直连白名单（幂等、支持增删）：
/// - 内置规则补齐 `*.ts.net`、`100.64.0.0/10`、`fd7a:115c:a1e0::/48`；
/// - 自定义规则以 `# daozai-bypass` 标记写入 `fake-ip-filter`、`tun.route-exclude-address` 与 `rules`，删改时自动清理重建。
pub(super) fn ensure_tailscale_bypass_in_config_yaml(raw: &str) -> (String, bool) {
    sync_bypass_rules_in_config_yaml(raw, &[])
}

pub(super) fn sync_bypass_rules_in_config_yaml(raw: &str, custom_rules: &[String]) -> (String, bool) {
    let cleaned_lines: Vec<&str> = raw
        .lines()
        .filter(|line| !line.trim_end().ends_with(CUSTOM_BYPASS_TAG))
        .collect();
    let base = if cleaned_lines.is_empty() {
        String::new()
    } else {
        let mut s = cleaned_lines.join("\n");
        s.push('\n');
        s
    };

    let mut custom_fake_ips: Vec<String> = Vec::new();
    let mut custom_excludes: Vec<String> = Vec::new();
    let mut custom_clash_rules: Vec<String> = Vec::new();
    for entry in custom_rules {
        let (fip, exc, rule) = bypass_entry_mihomo_parts(entry);
        if let Some(f) = fip {
            if !custom_fake_ips.contains(&f) {
                custom_fake_ips.push(f);
            }
        }
        if let Some(e) = exc {
            if !custom_excludes.contains(&e) {
                custom_excludes.push(e);
            }
        }
        if let Some(r) = rule {
            if !custom_clash_rules.contains(&r) {
                custom_clash_rules.push(r);
            }
        }
    }

    let need_builtin_fake_ip = base.contains("fake-ip-filter:") && !base.contains("ts.net");
    let has_tun_block = base.contains("\ntun:\n") || base.starts_with("tun:\n") || base.contains("\ntun:\r\n");
    let has_route_exclude = base.contains("route-exclude-address:");
    let need_builtin_tun = has_tun_block && !has_route_exclude;
    let need_rule_ts = base.contains("rules:") && !base.contains("DOMAIN-SUFFIX,ts.net,DIRECT");
    let need_rule_v4 = base.contains("rules:") && !base.contains("100.64.0.0/10");
    let need_rule_v6 = base.contains("rules:") && !base.contains("fd7a:115c:a1e0::/48");

    let mut out: Vec<String> = Vec::new();
    let mut inserted_fake_ip = false;
    let mut inserted_tun_exclude = false;
    let mut inserted_rules = false;
    let mut in_tun = false;

    for line in base.lines() {
        let trimmed = line.trim();
        if trimmed == "tun:" {
            in_tun = true;
        } else if in_tun && !line.starts_with(' ') && !trimmed.is_empty() {
            if need_builtin_tun && !inserted_tun_exclude {
                out.push("  route-exclude-address:".into());
                out.push("    - 100.64.0.0/10".into());
                out.push("    - fd7a:115c:a1e0::/48".into());
                for exc in &custom_excludes {
                    out.push(format!("    - {exc} {CUSTOM_BYPASS_TAG}"));
                }
                inserted_tun_exclude = true;
            }
            in_tun = false;
        }

        out.push(line.to_string());

        if !inserted_fake_ip && trimmed == "fake-ip-filter:" {
            if need_builtin_fake_ip {
                out.push("    - \"*.ts.net\"".into());
            }
            for f in &custom_fake_ips {
                out.push(format!("    - \"{f}\" {CUSTOM_BYPASS_TAG}"));
            }
            inserted_fake_ip = true;
        }
        if in_tun && !inserted_tun_exclude {
            if has_route_exclude && trimmed == "route-exclude-address:" {
                for exc in &custom_excludes {
                    out.push(format!("    - {exc} {CUSTOM_BYPASS_TAG}"));
                }
                inserted_tun_exclude = true;
            } else if need_builtin_tun && trimmed.starts_with("auto-route:") {
                out.push("  route-exclude-address:".into());
                out.push("    - 100.64.0.0/10".into());
                out.push("    - fd7a:115c:a1e0::/48".into());
                for exc in &custom_excludes {
                    out.push(format!("    - {exc} {CUSTOM_BYPASS_TAG}"));
                }
                inserted_tun_exclude = true;
            }
        }
        if !inserted_rules
            && (trimmed == "- IP-CIDR,100.64.0.0/10,DIRECT,no-resolve"
                || (need_rule_v4 && trimmed == "rules:"))
        {
            if need_rule_v4 {
                out.push("  - IP-CIDR,100.64.0.0/10,DIRECT,no-resolve".into());
            }
            if need_rule_v6 {
                out.push("  - IP-CIDR6,fd7a:115c:a1e0::/48,DIRECT,no-resolve".into());
            }
            if need_rule_ts {
                out.push("  - DOMAIN-SUFFIX,ts.net,DIRECT".into());
            }
            for r in &custom_clash_rules {
                out.push(format!("  - {r} {CUSTOM_BYPASS_TAG}"));
            }
            inserted_rules = true;
        }
    }

    if in_tun && need_builtin_tun && !inserted_tun_exclude {
        out.push("  route-exclude-address:".into());
        out.push("    - 100.64.0.0/10".into());
        out.push("    - fd7a:115c:a1e0::/48".into());
        for exc in &custom_excludes {
            out.push(format!("    - {exc} {CUSTOM_BYPASS_TAG}"));
        }
    }

    let mut body = out.join("\n");
    if !body.is_empty() {
        body.push('\n');
    }
    let normalized_raw = raw.replace("\r\n", "\n");
    let changed = body != normalized_raw;
    (body, changed)
}
