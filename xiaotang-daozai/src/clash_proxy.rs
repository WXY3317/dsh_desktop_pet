//! 原生 Rust 1:1 Clash / mihomo 代理控制器（完整同步 `dsh_codex/pet/clash_integration.py` 与 `clash_engine`）：
//!
//! - 启停 `clash_engine/core/verge-mihomo.exe`（无控制台窗口）并自动读写 Windows WinINET 系统代理；
//! - 完整读写 `clash_engine/settings.json` 与 `allowances.json`：多订阅管理（切换、添加链接、导入 YAML、重命名、移除）、
//!   订阅剩余流量查询（解析 `Subscription-Userinfo` 响应头）、`direct_cn` 国内直连、`country_priority` 国家优先级排序；
//! - 通过 mihomo REST API 支持代理模式切换（规则/全局/直连）、一键全部节点测速、按国家快速切线、节点切换与本次会话流量统计。

mod elevation;
pub use elevation::*;
mod providers;
use providers::*;
mod bypass;
pub use bypass::*;
mod system_proxy;
use system_proxy::*;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 1:1 对齐 `clash_engine/src/countries.py` 国家目录（code, 中文名, 关键词列表）。
pub const COUNTRY_CATALOG: &[(&str, &str, &[&str])] = &[
    ("SG", "新加坡", &["新加坡", "狮城", "singapore", "sgp", "sg"]),
    ("JP", "日本", &["日本", "东京", "大阪", "埼玉", "japan", "tokyo", "osaka", "jp"]),
    ("HK", "香港", &["香港", "hong kong", "hongkong", "hk"]),
    ("TW", "台湾", &["台湾", "台灣", "台北", "taiwan", "taipei", "tw"]),
    ("KR", "韩国", &["韩国", "首尔", "korea", "seoul", "kr"]),
    ("US", "美国", &["美国", "洛杉矶", "圣何塞", "西雅图", "硅谷", "纽约", "达拉斯", "usa", "united states", "america", "us"]),
    ("GB", "英国", &["英国", "伦敦", "united kingdom", "britain", "london", "uk", "gb"]),
    ("DE", "德国", &["德国", "法兰克福", "germany", "frankfurt", "berlin", "de"]),
    ("FR", "法国", &["法国", "巴黎", "france", "paris", "fr"]),
    ("CA", "加拿大", &["加拿大", "多伦多", "温哥华", "canada", "toronto", "vancouver", "ca"]),
    ("AU", "澳大利亚", &["澳大利亚", "澳洲", "悉尼", "墨尔本", "australia", "sydney", "melbourne", "au"]),
    ("NL", "荷兰", &["荷兰", "阿姆斯特丹", "netherlands", "amsterdam", "nl"]),
    ("CH", "瑞士", &["瑞士", "苏黎世", "switzerland", "zurich", "ch"]),
    ("SE", "瑞典", &["瑞典", "斯德哥尔摩", "sweden", "stockholm", "se"]),
    ("IN", "印度", &["印度", "孟买", "india", "mumbai", "in"]),
    ("TH", "泰国", &["泰国", "曼谷", "thailand", "bangkok", "th"]),
    ("MY", "马来西亚", &["马来西亚", "吉隆坡", "malaysia", "kuala lumpur", "my"]),
    ("RU", "俄罗斯", &["俄罗斯", "莫斯科", "russia", "moscow", "ru"]),
    ("TR", "土耳其", &["土耳其", "伊斯坦布尔", "turkey", "istanbul", "tr"]),
    ("AE", "阿联酋", &["阿联酋", "迪拜", "dubai", "ae"]),
    ("MO", "澳门", &["澳门", "澳門", "macau", "macao", "mo"]),
];

pub fn country_name(code: &str) -> String {
    let up = code.trim().to_ascii_uppercase();
    for &(c, name, _) in COUNTRY_CATALOG {
        if c == up {
            return name.to_string();
        }
    }
    code.trim_start_matches("custom:").to_string()
}

pub fn node_matches_country(node: &str, code: &str) -> bool {
    let up = code.trim().to_ascii_uppercase();
    let nl = node.to_ascii_lowercase();
    for &(c, _, kws) in COUNTRY_CATALOG {
        if c == up {
            return kws.iter().any(|k| nl.contains(&k.to_ascii_lowercase()));
        }
    }
    false
}

pub fn is_real_proxy_node(node: &str) -> bool {
    let t = node.trim();
    if t.is_empty() {
        return false;
    }
    if matches!(t, "DIRECT" | "REJECT" | "自动选择" | "故障转移" | "节点选择" | "漏网之鱼") {
        return false;
    }
    for skip in ["剩余流量", "套餐到期", "官网", "距离下次重置", "过期时间", "网址", "群组"] {
        if t.contains(skip) {
            return false;
        }
    }
    true
}

/// 返回当前订阅节点中实际存在的国家代码列表（按 `priority` 优先排序，再补充其它匹配的常见国家）。
pub fn available_countries(nodes: &[String], priority: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for code in priority {
        let up = code.trim().to_ascii_uppercase();
        if !up.is_empty()
            && !out.contains(&up)
            && nodes.iter().any(|n| is_real_proxy_node(n) && node_matches_country(n, &up))
        {
            out.push(up);
        }
    }
    for &(code, _, _) in COUNTRY_CATALOG {
        let up = code.to_string();
        if !out.contains(&up)
            && nodes.iter().any(|n| is_real_proxy_node(n) && node_matches_country(n, code))
        {
            out.push(up);
        }
    }
    out
}

pub fn format_bytes(mut v: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut f = v as f64;
    for (i, unit) in UNITS.iter().enumerate() {
        if f < 1024.0 || i == UNITS.len() - 1 {
            return if i == 0 {
                format!("{v} B")
            } else {
                format!("{f:.2} {unit}")
            };
        }
        f /= 1024.0;
        v /= 1024;
    }
    format!("{f:.2} TB")
}

pub fn format_speed(bps: u64) -> String {
    const UNITS: [&str; 4] = ["B/s", "KB/s", "MB/s", "GB/s"];
    let mut f = bps as f64;
    for (i, unit) in UNITS.iter().enumerate() {
        if f < 1024.0 || i == UNITS.len() - 1 {
            return if i == 0 {
                format!("{bps} B/s")
            } else if f >= 100.0 {
                format!("{f:.0} {unit}")
            } else {
                format!("{f:.1} {unit}")
            };
        }
        f /= 1024.0;
    }
    format!("{f:.1} GB/s")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProxySource {
    pub enabled: bool,
    pub label: String,
    pub kind: String, // "http" | "file"
    pub url: String,
    pub path: String,
}

impl ProxySource {
    pub fn display_label(&self) -> String {
        if !self.label.trim().is_empty() {
            return self.label.trim().to_string();
        }
        if !self.url.trim().is_empty() {
            return host_from_url(&self.url);
        }
        if !self.path.trim().is_empty() {
            return Path::new(&self.path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("本地配置")
                .to_string();
        }
        "订阅".into()
    }
}

#[derive(Clone, Debug, Default)]
pub struct ProxyUiState {
    pub url_input: String,
    pub yaml_path_input: String,
    pub bypass_input: String,
    pub bypass_tip: String,
    pub bypass_tip_err: bool,
    pub rename_idx: Option<usize>,
    pub rename_buf: String,
    pub add_country_code: String,
    pub tip_msg: String,
    pub island_sub_page: usize,
    pub island_last_active_sub: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct ClashSnapshot {
    pub engine_dir: Option<PathBuf>,
    pub connected: bool,
    pub busy: bool,
    pub refreshing_nodes: bool,
    pub testing_delays: bool,
    pub checking_allowance: bool,
    pub port: u16,
    pub mode: String, // "rule" | "global" | "direct"
    /// 虚拟网卡 TUN 模式开关（默认开启，同步 clash_engine/settings.json 的 tun_mode）。
    pub tun_mode: bool,
    /// mihomo 内核当前实际 TUN 激活状态（读取 GET /configs -> tun.enable）。
    pub tun_active: bool,
    pub group: String,
    pub current_node: String,
    pub delay_ms: Option<u32>,
    pub nodes: Vec<String>,
    /// 节点延迟（ms）；`0` 表示本次测速超时/不可达。
    pub node_delays: HashMap<String, u32>,
    /// 节点所属的 proxy-provider 名称（如 `"sub0"`），用于调用 mihomo `/providers/proxies/{p}/{node}/healthcheck`。
    pub node_providers: HashMap<String, String>,
    pub session_bytes: u64,
    /// 实时上行网速（字节/秒）。
    pub up_bps: u64,
    /// 实时下行网速（字节/秒）。
    pub down_bps: u64,
    pub sources: Vec<ProxySource>,
    pub allowances: HashMap<String, String>,
    pub direct_cn: bool,
    pub country_priority: Vec<String>,
    /// 用户自定义的代理直连放行条目（IP / CIDR 网段 / 通配符 / 域名），同步 clash_engine/settings.json。
    pub bypass_rules: Vec<String>,
    /// 灵动岛代理页选中的国家代码；`None` 表示「自动」（全国家最低延迟）。
    pub selected_country: Option<String>,
    pub status_text: String,
    pub action_tip: String,
}

#[derive(Clone)]
pub struct ClashService {
    state: Arc<Mutex<ClashSnapshot>>,
    child: Arc<Mutex<Option<Child>>>,
    last_auto_test: Arc<Mutex<Option<Instant>>>,
    last_traffic: Arc<Mutex<Option<(Instant, u64, u64)>>>,
    last_traffic_poll: Arc<Mutex<Option<Instant>>>,
    last_tun_retry: Arc<Mutex<Option<Instant>>>,
    tun_retrying: Arc<AtomicBool>,
    sub_generation: Arc<AtomicU64>,
    pub ui: ProxyUiState,
}

impl Default for ClashService {
    fn default() -> Self {
        Self::new("")
    }
}

impl ClashService {
    pub fn new(custom_dir: &str) -> Self {
        let dir = find_clash_engine_dir(custom_dir);
        let (port, ctrl, secret) = dir
            .as_deref()
            .map(read_engine_params)
            .unwrap_or((7897, "127.0.0.1:9097".into(), String::new()));
        let (sources, direct_cn, country_priority, tun_mode, bypass_rules) = dir
            .as_deref()
            .map(load_engine_settings)
            .unwrap_or_else(|| (Vec::new(), true, vec!["SG".into(), "KR".into(), "US".into()], true, Vec::new()));
        let allowances = dir.as_deref().map(load_allowances).unwrap_or_default();
        // 仅当系统代理确实指向本内核端口且本内核 API 在线时，才判定为已连接（避免被其他端口如 7897 误判）
        let connected = is_system_proxy_enabled_for_port(port) && controller_alive(&ctrl, &secret);
        let init_bypass = bypass_rules.clone();
        let snap = ClashSnapshot {
            engine_dir: dir,
            connected,
            busy: false,
            testing_delays: false,
            checking_allowance: false,
            port,
            mode: "rule".into(),
            tun_mode,
            tun_active: false,
            sources,
            allowances,
            direct_cn,
            country_priority,
            bypass_rules,
            status_text: if connected {
                format!("代理已连接（127.0.0.1:{port}）")
            } else {
                "代理未连接".into()
            },
            ..Default::default()
        };
        let svc = Self {
            state: Arc::new(Mutex::new(snap)),
            child: Arc::new(Mutex::new(None)),
            last_auto_test: Arc::new(Mutex::new(if connected { Some(Instant::now()) } else { None })),
            last_traffic: Arc::new(Mutex::new(None)),
            last_traffic_poll: Arc::new(Mutex::new(None)),
            last_tun_retry: Arc::new(Mutex::new(None)),
            tun_retrying: Arc::new(AtomicBool::new(false)),
            sub_generation: Arc::new(AtomicU64::new(0)),
            ui: ProxyUiState {
                add_country_code: "HK".into(),
                ..Default::default()
            },
        };
        // 若代理已在运行，启动时同步一次系统代理绕过规则（含 Tailscale/CGNAT 与自定义白名单）并后台拉取节点与延迟；若 TUN 未激活则自动尝试开启
        if connected {
            let _ = set_system_proxy(true, port, &init_bypass);
            let bg = svc.clone();
            std::thread::Builder::new()
                .name("daozai-clash-init".into())
                .spawn(move || {
                    bg.refresh_nodes_blocking();
                    let snap = bg.snapshot();
                    if snap.connected && snap.tun_mode && !snap.tun_active {
                        if let Some(dir) = snap.engine_dir {
                            let (_port, ctrl, secret) = read_engine_params(&dir);
                            let active = patch_mihomo_tun(&ctrl, &secret, true);
                            let mut st = bg.state.lock().unwrap_or_else(|e| e.into_inner());
                            if st.connected && st.tun_mode {
                                st.tun_active = active;
                            }
                        }
                    }
                })
                .ok();
        }
        svc
    }

    pub fn snapshot(&self) -> ClashSnapshot {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    #[cfg(test)]
    pub(crate) fn set_test_snapshot(&self, f: impl FnOnce(&mut ClashSnapshot)) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut st);
    }

    pub fn set_custom_dir(&self, custom_dir: &str) {
        let dir = find_clash_engine_dir(custom_dir);
        let (port, _, _) = dir
            .as_deref()
            .map(read_engine_params)
            .unwrap_or((7897, "127.0.0.1:9097".into(), String::new()));
        let (sources, direct_cn, country_priority, tun_mode, bypass_rules) = dir
            .as_deref()
            .map(load_engine_settings)
            .unwrap_or_else(|| (Vec::new(), true, vec!["SG".into(), "KR".into(), "US".into()], true, Vec::new()));
        let allowances = dir.as_deref().map(load_allowances).unwrap_or_default();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.engine_dir = dir;
        st.port = port;
        st.sources = sources;
        st.direct_cn = direct_cn;
        st.country_priority = country_priority;
        st.tun_mode = tun_mode;
        st.bypass_rules = bypass_rules;
        st.allowances = allowances;
    }

    pub fn toggle(&self, ctx: eframe::egui::Context) {
        let want_connect = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.busy {
                return;
            }
            st.busy = true;
            let connect = !st.connected;
            st.status_text = if connect {
                "正在连接代理…".into()
            } else {
                "正在断开代理…".into()
            };
            connect
        };
        ctx.request_repaint();
        let me = self.clone();
        std::thread::Builder::new()
            .name("daozai-clash-toggle".into())
            .spawn(move || {
                let res = if want_connect {
                    me.connect_blocking()
                } else {
                    me.disconnect_blocking()
                };
                let ok_connect = res.is_ok();
                {
                    let mut st = me.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.busy = false;
                    match res {
                        Ok(msg) => st.status_text = msg,
                        Err(err) => st.status_text = err,
                    }
                    if !want_connect {
                        *me.last_auto_test.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    }
                }
                if want_connect && ok_connect {
                    {
                        let mut st = me.state.lock().unwrap_or_else(|e| e.into_inner());
                        st.selected_country = None;
                    }
                    me.refresh_nodes_blocking();
                    // 打开代理时自动测速并选择延迟最低的国家与节点
                    me.test_and_pick_best_blocking(None, Some(&ctx));
                }
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn refresh_nodes(&self, ctx: eframe::egui::Context) {
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.refreshing_nodes {
                return;
            }
            st.refreshing_nodes = true;
            st.action_tip = "正在刷新节点与流量…".into();
        }
        ctx.request_repaint();
        let me = self.clone();
        std::thread::Builder::new()
            .name("daozai-clash-refresh".into())
            .spawn(move || {
                me.refresh_nodes_blocking();
                {
                    let mut st = me.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.refreshing_nodes = false;
                    if st.nodes.is_empty() {
                        st.action_tip = "未获取到代理节点（请确认代理内核已运行）".into();
                    } else {
                        st.action_tip = format!("已刷新：共 {} 个节点，当前线路 {}", st.nodes.len(), st.current_node);
                    }
                }
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn set_tun_mode(&self, enabled: bool, ctx: eframe::egui::Context) {
        let (dir, connected) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.tun_mode = enabled;
            (st.engine_dir.clone(), st.connected)
        };
        if let Some(ref d) = dir {
            let _ = save_tun_mode(d, enabled);
        }
        ctx.request_repaint();
        if !connected {
            return;
        }
        let me = self.clone();
        std::thread::Builder::new()
            .name("daozai-clash-tun".into())
            .spawn(move || {
                if let Some(d) = dir {
                    let (_port, ctrl, secret) = read_engine_params(&d);
                    let active = patch_mihomo_tun(&ctrl, &secret, enabled);
                    let mut st = me.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.tun_active = active;
                    if enabled && !active {
                        st.action_tip = "虚拟网卡 TUN 未能激活（需要以管理员身份运行内核），当前已保持系统代理正常可用".into();
                    } else if enabled {
                        st.action_tip = "已开启虚拟网卡 TUN 模式".into();
                    } else {
                        st.action_tip = "已关闭虚拟网卡 TUN 模式".into();
                    }
                }
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn set_mode(&self, mode: &str, ctx: eframe::egui::Context) {
        let mode_str = mode.to_ascii_lowercase();
        let me = self.clone();
        std::thread::Builder::new()
            .name("daozai-clash-mode".into())
            .spawn(move || {
                if let Some(dir) = me.snapshot().engine_dir {
                    let (_port, ctrl, secret) = read_engine_params(&dir);
                    let url = format!("http://{ctrl}/configs");
                    let mut req = ureq::request("PATCH", &url).timeout(Duration::from_secs(4));
                    if !secret.is_empty() {
                        req = req.set("Authorization", &format!("Bearer {secret}"));
                    }
                    let body = serde_json::json!({ "mode": mode_str }).to_string();
                    if req
                        .set("Content-Type", "application/json")
                        .send_string(&body)
                        .is_ok()
                    {
                        let mut st = me.state.lock().unwrap_or_else(|e| e.into_inner());
                        st.mode = mode_str;
                    }
                }
                ctx.request_repaint();
            })
            .ok();
    }

    /// 当代理已连接且开启了 TUN 模式、但虚拟网卡未激活时，后台按节流间隔自动重新打开 TUN。
    pub fn maybe_auto_retry_tun(&self, ctx: &eframe::egui::Context) {
        const TUN_RETRY_INTERVAL: Duration = Duration::from_secs(10);
        let dir = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.connected || !st.tun_mode || st.tun_active || st.busy || st.refreshing_nodes {
                return;
            }
            st.engine_dir.clone()
        };
        let Some(dir) = dir else {
            return;
        };
        if self.tun_retrying.load(Ordering::Acquire) {
            return;
        }
        let due = {
            let mut guard = self.last_tun_retry.lock().unwrap_or_else(|e| e.into_inner());
            match *guard {
                Some(t0) if t0.elapsed() < TUN_RETRY_INTERVAL => false,
                _ => {
                    *guard = Some(Instant::now());
                    true
                }
            }
        };
        if !due {
            return;
        }
        if self
            .tun_retrying
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let me = self.clone();
        let ctx = ctx.clone();
        if std::thread::Builder::new()
            .name("daozai-clash-tun-retry".into())
            .spawn(move || {
                struct ResetGuard(Arc<AtomicBool>);
                impl Drop for ResetGuard {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                    }
                }
                let _guard = ResetGuard(me.tun_retrying.clone());
                let (_port, ctrl, secret) = read_engine_params(&dir);
                if !controller_alive(&ctrl, &secret) {
                    return;
                }
                let active = if query_mihomo_tun(&ctrl, &secret) == Some(true) {
                    true
                } else {
                    patch_mihomo_tun(&ctrl, &secret, true)
                };
                {
                    let mut st = me.state.lock().unwrap_or_else(|e| e.into_inner());
                    if st.connected && st.tun_mode {
                        st.tun_active = active;
                        if active {
                            if st.status_text.contains("TUN 未能激活") {
                                st.status_text = format!("代理已连接（127.0.0.1:{}），TUN 已激活", st.port);
                            }
                            if st.action_tip.contains("TUN 未能激活") {
                                st.action_tip = "虚拟网卡 TUN 已自动重新开启".into();
                            }
                        }
                    }
                }
                ctx.request_repaint();
            })
            .is_err()
        {
            self.tun_retrying.store(false, Ordering::Release);
        }
    }

    /// 每隔 10 分钟在已连接状态下自动测速并切换到当前所选国家（或全局）内延迟最低的节点。
    pub fn maybe_auto_test(&self, ctx: &eframe::egui::Context) {
        self.maybe_auto_retry_tun(ctx);
        const AUTO_TEST_INTERVAL: Duration = Duration::from_secs(600);
        let due = {
            let mut guard = self.last_auto_test.lock().unwrap_or_else(|e| e.into_inner());
            match *guard {
                Some(t0) if t0.elapsed() >= AUTO_TEST_INTERVAL => {
                    *guard = Some(Instant::now());
                    true
                }
                None => {
                    let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    if st.connected {
                        *guard = Some(Instant::now());
                    }
                    false
                }
                _ => false,
            }
        };
        if !due {
            return;
        }
        let snap = self.snapshot();
        if snap.connected && !snap.busy && !snap.testing_delays && !snap.nodes.is_empty() {
            self.test_and_select_best(ctx.clone());
        }
    }

    /// 一键测试延迟，测试完成后自动切换到所选国家（或全部节点）中延迟最低的节点。
    pub fn test_and_select_best(&self, ctx: eframe::egui::Context) {
        let country = self.snapshot().selected_country;
        let me = self.clone();
        std::thread::Builder::new()
            .name("daozai-clash-best".into())
            .spawn(move || {
                me.test_and_pick_best_blocking(country.as_deref(), Some(&ctx));
            })
            .ok();
    }

    /// 在灵动岛或设置页选择国家：记住目标国家，若已连接则立即对该国家节点测速并切到延迟最低的节点。
    pub fn select_country_and_pick_best(&self, country: Option<String>, ctx: eframe::egui::Context) {
        let connected = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.selected_country = country.clone();
            st.connected
        };
        ctx.request_repaint();
        if !connected {
            return;
        }
        let me = self.clone();
        std::thread::Builder::new()
            .name("daozai-clash-country-best".into())
            .spawn(move || {
                if me.snapshot().nodes.is_empty() {
                    me.refresh_nodes_blocking();
                }
                me.test_and_pick_best_blocking(country.as_deref(), Some(&ctx));
            })
            .ok();
    }

    pub fn test_all_delays(&self, ctx: eframe::egui::Context) {
        self.test_and_select_best(ctx);
    }

    /// 并行测速（分批并发，1-2 秒完成）并在测试完成后自动切换到候选集合中延迟最低的节点。
    fn test_and_pick_best_blocking(&self, country_filter: Option<&str>, ctx: Option<&eframe::egui::Context>) {
        let sub_gen = self.sub_generation.load(Ordering::Acquire);
        let snap = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.testing_delays || st.nodes.is_empty() {
                return;
            }
            st.testing_delays = true;
            st.action_tip = "正在并发测速并优选最低延迟节点…".into();
            st.clone()
        };
        if let Some(c) = ctx {
            c.request_repaint();
        }

        let Some(dir) = snap.engine_dir else {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.testing_delays = false;
            return;
        };
        let (_port, ctrl, secret) = read_engine_params(&dir);

        // 确保已获取 proxy-provider 映射（mihomo 中 provider 节点必须通过 /providers/proxies/{p}/{node}/healthcheck 测速）
        let mut node_providers = snap.node_providers.clone();
        if node_providers.is_empty() {
            let (provs, _) = fetch_provider_nodes(&ctrl, &secret);
            if self.sub_generation.load(Ordering::Acquire) != sub_gen {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.testing_delays = false;
                if let Some(c) = ctx {
                    c.request_repaint();
                }
                return;
            }
            if !provs.is_empty() {
                node_providers = provs.clone();
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.node_providers = provs;
            }
        }

        let all_real: Vec<String> = snap
            .nodes
            .iter()
            .filter(|n| is_real_proxy_node(n))
            .take(64)
            .cloned()
            .collect();
        let candidates: Vec<String> = if let Some(code) = country_filter {
            let filtered: Vec<String> = all_real
                .iter()
                .filter(|n| node_matches_country(n, code))
                .cloned()
                .collect();
            if filtered.is_empty() {
                all_real
            } else {
                filtered
            }
        } else {
            all_real
        };

        let total = candidates.len();
        let mut ok_count: usize = 0;
        let mut best: Option<(String, u32)> = None;
        let mut service_ok_count = 0;
        for chunk in candidates.chunks(8) {
            if self.sub_generation.load(Ordering::Acquire) != sub_gen {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.testing_delays = false;
                if let Some(c) = ctx {
                    c.request_repaint();
                }
                return;
            }
            let results: Vec<(String, Option<u32>, bool)> = std::thread::scope(|s| {
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|node| {
                        let ctrl_ref = &ctrl;
                        let secret_ref = &secret;
                        let n = node.clone();
                        let prov = node_providers.get(node).cloned();
                        s.spawn(move || {
                            let ms = probe_node_delay(ctrl_ref, secret_ref, &n, prov.as_deref());
                            let services_ok = ms.is_some() && std::thread::scope(|scope| {
                                let checks: Vec<_> = SERVICE_PROBE_URLS.iter().map(|url| {
                                    scope.spawn(|| probe_node_url(ctrl_ref, secret_ref, &n, prov.as_deref(), url).is_some())
                                }).collect();
                                checks.into_iter().all(|check| check.join().unwrap_or(false))
                            });
                            (n, ms, services_ok)
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .filter_map(|h| h.join().ok())
                    .collect()
            });
            if self.sub_generation.load(Ordering::Acquire) != sub_gen {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.testing_delays = false;
                if let Some(c) = ctx {
                    c.request_repaint();
                }
                return;
            }
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                for (node, ms_opt, services_ok) in results {
                    if let Some(ms) = ms_opt {
                        ok_count += 1;
                        st.node_delays.insert(node.clone(), ms);
                        if st.current_node == node {
                            st.delay_ms = Some(ms);
                        }
                        if services_ok {
                            service_ok_count += 1;
                        }
                        if services_ok && best.as_ref().is_none_or(|(_, bms)| ms < *bms) {
                            best = Some((node, ms));
                        }
                    } else {
                        // 0 表示本次测速超时/不可达，便于界面明确展示「超时」而非一直「--」
                        st.node_delays.insert(node.clone(), 0);
                        if st.current_node == node {
                            st.delay_ms = Some(0);
                        }
                    }
                }
            }
            if let Some(c) = ctx {
                c.request_repaint();
            }
        }

        if self.sub_generation.load(Ordering::Acquire) != sub_gen {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.testing_delays = false;
            if let Some(c) = ctx {
                c.request_repaint();
            }
            return;
        }

        let summary = if let Some((best_node, best_ms)) = best {
            let group = self.snapshot().group;
            let switched = !group.is_empty()
                && pin_ai_exit_if_present(&ctrl, &secret, &best_node)
                && select_group_node(&ctrl, &secret, &group, &best_node);
            if switched {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.current_node = best_node.clone();
                st.delay_ms = Some(best_ms);
                format!("测速完成：{ok_count}/{total} 可用，{service_ok_count} 个可连接 ChatGPT 和 Antigravity，已优选 {best_node} ({best_ms} ms)")
            } else {
                format!("测速完成：{service_ok_count} 个节点通过服务检测，但切换代理组失败，请检查订阅和 AI 出口配置")
            }
        } else {
            format!("测速完成：{ok_count}/{total} 可用，但没有节点同时通过 ChatGPT 和 Antigravity 连通性检测，已保留当前节点")
        };

        let actual_tun = query_mihomo_tun(&ctrl, &secret);
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.testing_delays = false;
            if self.sub_generation.load(Ordering::Acquire) == sub_gen {
                st.action_tip = summary;
                if let Some(active) = actual_tun {
                    st.tun_active = active;
                    if active && st.status_text.contains("TUN 未能激活") {
                        st.status_text = format!("代理已连接（127.0.0.1:{}），TUN 已激活", st.port);
                    }
                }
            }
        }
        *self.last_auto_test.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        if let Some(c) = ctx {
            c.request_repaint();
        }
    }

    pub fn select_node(&self, group: String, node: String, ctx: eframe::egui::Context) {
        let me = self.clone();
        std::thread::Builder::new()
            .name("daozai-clash-select".into())
            .spawn(move || {
                let dir = me.snapshot().engine_dir;
                if let Some(dir) = dir {
                    let (_port, ctrl, secret) = read_engine_params(&dir);
                    if select_group_node(&ctrl, &secret, &group, &node) {
                        if !pin_ai_exit_if_present(&ctrl, &secret, &node) {
                            me.state.lock().unwrap_or_else(|e| e.into_inner()).action_tip =
                                "节点已切换，但 AI 出口未同步；ChatGPT 可能仍使用另一条线路".into();
                        }
                        me.refresh_nodes_blocking();
                        let prov = me.snapshot().node_providers.get(&node).cloned();
                        if let Some(ms) = probe_node_delay(&ctrl, &secret, &node, prov.as_deref()) {
                            let mut st = me.state.lock().unwrap_or_else(|e| e.into_inner());
                            st.delay_ms = Some(ms);
                            st.node_delays.insert(node, ms);
                        }
                    }
                }
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn switch_country(&self, code: &str, ctx: eframe::egui::Context) -> bool {
        let snap = self.snapshot();
        let up = code.trim().to_ascii_uppercase();
        let keywords: &[&str] = COUNTRY_CATALOG
            .iter()
            .find(|&&(c, _, _)| c == up)
            .map(|&(_, _, kws)| kws)
            .unwrap_or(&[]);
        if snap.group.is_empty() || keywords.is_empty() {
            return false;
        }
        let target = snap.nodes.iter().find(|n| {
            let nl = n.to_ascii_lowercase();
            keywords.iter().any(|k| nl.contains(&k.to_ascii_lowercase()))
        });
        if let Some(node) = target.cloned() {
            self.select_node(snap.group, node, ctx);
            true
        } else {
            false
        }
    }

    // ---- 订阅管理（1:1 读写 clash_engine/settings.json & allowances.json） ----

    pub fn select_source(&self, idx: usize, ctx: eframe::egui::Context) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if idx >= st.sources.len() || st.sources[idx].enabled || st.busy || st.refreshing_nodes {
            return;
        }
        let sub_gen = self.sub_generation.fetch_add(1, Ordering::AcqRel) + 1;
        for (i, s) in st.sources.iter_mut().enumerate() {
            s.enabled = i == idx;
        }
        let active_label = st.sources[idx].display_label();
        let active_is_http = st.sources[idx].kind == "http";
        let dir = st.engine_dir.clone();
        let sources = st.sources.clone();
        let direct_cn = st.direct_cn;
        let prio = st.country_priority.clone();
        let connected = st.connected;
        let prev_mode = st.mode.clone();
        let tun_mode = st.tun_mode;
        let bypass_rules = st.bypass_rules.clone();
        // 立刻清空旧订阅的节点列表、延迟与国家筛选，避免切换期间界面残留上一个订阅的状态
        st.nodes.clear();
        st.node_delays.clear();
        st.node_providers.clear();
        st.current_node.clear();
        st.delay_ms = None;
        st.selected_country = None;
        st.refreshing_nodes = true;
        st.status_text = format!("正在切换订阅「{active_label}」…");
        drop(st);
        ctx.request_repaint();

        if let Some(dir) = dir {
            let _ = save_engine_settings(&dir, &sources, direct_cn, &prio);
            let _ = sync_config_yaml_with_active_source(&dir, &sources, &bypass_rules);
            // 关键：必须删除旧的 providers/sub0.yaml 缓存，否则 mihomo 在 interval=3600 内会继续加载旧订阅节点
            if active_is_http {
                let _ = std::fs::remove_file(dir.join("data").join("providers").join("sub0.yaml"));
            }
            let me = self.clone();
            std::thread::Builder::new()
                .name("daozai-clash-reload-sub".into())
                .spawn(move || {
                    let (_port, ctrl, secret) = read_engine_params(&dir);
                    let alive = connected || controller_alive(&ctrl, &secret);
                    if alive {
                        let cfg = dir.join("data").join("config.yaml");
                        let reloaded = reload_mihomo_config(&ctrl, &secret, &cfg);
                        if active_is_http {
                            let _ = update_mihomo_provider(&ctrl, &secret, "sub0");
                        }
                        if reloaded {
                            std::thread::sleep(Duration::from_millis(500));
                            // config.yaml 默认写死 tun.enable: false 与 mode: rule，热重载后需恢复运行态
                            if !prev_mode.is_empty() && prev_mode != "rule" {
                                let _ = patch_mihomo_mode(&ctrl, &secret, &prev_mode);
                            }
                            if tun_mode {
                                let active = patch_mihomo_tun(&ctrl, &secret, true);
                                let mut st = me.state.lock().unwrap_or_else(|e| e.into_inner());
                                st.tun_active = active;
                            }
                        }
                        me.refresh_nodes_blocking();
                        {
                            let mut st = me.state.lock().unwrap_or_else(|e| e.into_inner());
                            st.refreshing_nodes = false;
                            if st.nodes.is_empty() {
                                st.status_text = format!("已切换「{active_label}」，暂未拉取到可用节点");
                            } else {
                                st.status_text = format!("已切换订阅「{active_label}」");
                            }
                        }
                        ctx.request_repaint();
                        // 若旧订阅测速线程尚在收尾，短暂等待其按 generation 退出后再对新订阅测速优选
                        for _ in 0..50 {
                            if me.sub_generation.load(Ordering::Acquire) != sub_gen {
                                return;
                            }
                            if !me.snapshot().testing_delays {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        if me.sub_generation.load(Ordering::Acquire) == sub_gen {
                            me.test_and_pick_best_blocking(None, Some(&ctx));
                        }
                    } else {
                        let mut st = me.state.lock().unwrap_or_else(|e| e.into_inner());
                        st.refreshing_nodes = false;
                        st.status_text = format!("已切换订阅「{active_label}」，连接代理后加载节点");
                    }
                    ctx.request_repaint();
                })
                .ok();
        } else {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.refreshing_nodes = false;
            st.status_text = format!("已切换订阅「{active_label}」");
            ctx.request_repaint();
        }
    }

    pub fn add_url_source(&mut self, url: String) -> Result<(), String> {
        let u = url.trim().to_string();
        if !(u.starts_with("http://") || u.starts_with("https://")) {
            return Err("请输入 http:// 或 https:// 订阅地址".into());
        }
        let label = host_from_url(&u);
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for s in &mut st.sources {
            s.enabled = false;
        }
        st.sources.push(ProxySource {
            enabled: true,
            label,
            kind: "http".into(),
            url: u,
            path: String::new(),
        });
        let dir = st.engine_dir.clone();
        let sources = st.sources.clone();
        let direct_cn = st.direct_cn;
        let prio = st.country_priority.clone();
        drop(st);
        if let Some(dir) = dir {
            save_engine_settings(&dir, &sources, direct_cn, &prio)?;
        }
        Ok(())
    }

    pub fn add_file_source(&mut self, path: String) -> Result<(), String> {
        let p = path.trim().trim_matches('"').to_string();
        if !Path::new(&p).is_file() {
            return Err(format!("找不到本地 YAML 文件：{p}"));
        }
        let label = Path::new(&p)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("本地配置")
            .to_string();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for s in &mut st.sources {
            s.enabled = false;
        }
        st.sources.push(ProxySource {
            enabled: true,
            label,
            kind: "file".into(),
            url: String::new(),
            path: p,
        });
        let dir = st.engine_dir.clone();
        let sources = st.sources.clone();
        let direct_cn = st.direct_cn;
        let prio = st.country_priority.clone();
        drop(st);
        if let Some(dir) = dir {
            save_engine_settings(&dir, &sources, direct_cn, &prio)?;
        }
        Ok(())
    }

    pub fn rename_source(&self, idx: usize, new_name: &str) {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(src) = st.sources.get_mut(idx) {
            src.label = trimmed.chars().take(80).collect();
        } else {
            return;
        }
        let dir = st.engine_dir.clone();
        let sources = st.sources.clone();
        let direct_cn = st.direct_cn;
        let prio = st.country_priority.clone();
        drop(st);
        if let Some(dir) = dir {
            let _ = save_engine_settings(&dir, &sources, direct_cn, &prio);
        }
    }

    pub fn remove_source(&self, idx: usize) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if idx >= st.sources.len() {
            return;
        }
        let was_enabled = st.sources[idx].enabled;
        st.sources.remove(idx);
        if was_enabled {
            if let Some(first) = st.sources.first_mut() {
                first.enabled = true;
            }
        }
        let dir = st.engine_dir.clone();
        let sources = st.sources.clone();
        let direct_cn = st.direct_cn;
        let prio = st.country_priority.clone();
        drop(st);
        if let Some(dir) = dir {
            let _ = save_engine_settings(&dir, &sources, direct_cn, &prio);
        }
    }

    pub fn set_direct_cn(&self, val: bool) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.direct_cn == val {
            return;
        }
        st.direct_cn = val;
        let dir = st.engine_dir.clone();
        let sources = st.sources.clone();
        let prio = st.country_priority.clone();
        drop(st);
        if let Some(dir) = dir {
            let _ = save_engine_settings(&dir, &sources, val, &prio);
        }
    }

    pub fn add_country(&self, code: &str) {
        let up = code.trim().to_ascii_uppercase();
        if up.is_empty() {
            return;
        }
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.country_priority.iter().any(|c| c == &up) {
            return;
        }
        st.country_priority.push(up);
        let dir = st.engine_dir.clone();
        let sources = st.sources.clone();
        let direct_cn = st.direct_cn;
        let prio = st.country_priority.clone();
        drop(st);
        if let Some(dir) = dir {
            let _ = save_engine_settings(&dir, &sources, direct_cn, &prio);
        }
    }

    pub fn move_country(&self, idx: usize, delta: isize) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let target = idx as isize + delta;
        if target < 0 || (target as usize) >= st.country_priority.len() || idx >= st.country_priority.len() {
            return;
        }
        st.country_priority.swap(idx, target as usize);
        let dir = st.engine_dir.clone();
        let sources = st.sources.clone();
        let direct_cn = st.direct_cn;
        let prio = st.country_priority.clone();
        drop(st);
        if let Some(dir) = dir {
            let _ = save_engine_settings(&dir, &sources, direct_cn, &prio);
        }
    }

    pub fn remove_country(&self, idx: usize) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if idx >= st.country_priority.len() || st.country_priority.len() <= 1 {
            return;
        }
        st.country_priority.remove(idx);
        let dir = st.engine_dir.clone();
        let sources = st.sources.clone();
        let direct_cn = st.direct_cn;
        let prio = st.country_priority.clone();
        drop(st);
        if let Some(dir) = dir {
            let _ = save_engine_settings(&dir, &sources, direct_cn, &prio);
        }
    }

    /// 添加一条或多条直连白名单（支持逗号/分号/空格分隔，自动识别 IP、CIDR 网段、通配符或域名，支持直接粘贴带端口的网址），
    /// 并实时同步系统代理与 mihomo 配置。
    pub fn add_bypass_rules(&self, raw_input: &str, ctx: eframe::egui::Context) -> Result<Vec<String>, String> {
        let pieces: Vec<&str> = raw_input
            .split(|c: char| matches!(c, ',' | '，' | ';' | '；' | '\n' | '\r' | '\t' | ' '))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if pieces.is_empty() {
            return Err("请输入要放行的 IP、网段（如 192.168.50.0/24）或域名".into());
        }
        let mut normalized = Vec::new();
        for piece in pieces {
            let item = normalize_bypass_entry(piece)?;
            if !normalized.iter().any(|x: &String| x.eq_ignore_ascii_case(&item)) {
                normalized.push(item);
            }
        }
        let (added, dir, sources, bypass_rules, connected, port) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut added = Vec::new();
            for item in normalized {
                if !st.bypass_rules.iter().any(|x| x.eq_ignore_ascii_case(&item)) {
                    st.bypass_rules.push(item.clone());
                    added.push(item);
                }
            }
            if added.is_empty() {
                return Err("该 IP / 网段已在直连白名单中".into());
            }
            (
                added,
                st.engine_dir.clone(),
                st.sources.clone(),
                st.bypass_rules.clone(),
                st.connected,
                st.port,
            )
        };
        if let Some(dir) = dir.as_deref() {
            let _ = save_bypass_rules(dir, &bypass_rules);
            let _ = sync_config_yaml_with_active_source(dir, &sources, &bypass_rules);
        }
        if connected {
            let _ = set_system_proxy(true, port, &bypass_rules);
            self.reload_bypass_in_mihomo(ctx.clone());
        }
        ctx.request_repaint();
        Ok(added)
    }

    pub fn remove_bypass_rule(&self, idx: usize, ctx: eframe::egui::Context) -> Option<String> {
        let (removed, dir, sources, bypass_rules, connected, port) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if idx >= st.bypass_rules.len() {
                return None;
            }
            let removed = st.bypass_rules.remove(idx);
            (
                removed,
                st.engine_dir.clone(),
                st.sources.clone(),
                st.bypass_rules.clone(),
                st.connected,
                st.port,
            )
        };
        if let Some(dir) = dir.as_deref() {
            let _ = save_bypass_rules(dir, &bypass_rules);
            let _ = sync_config_yaml_with_active_source(dir, &sources, &bypass_rules);
        }
        if connected {
            let _ = set_system_proxy(true, port, &bypass_rules);
            self.reload_bypass_in_mihomo(ctx.clone());
        }
        ctx.request_repaint();
        Some(removed)
    }

    fn reload_bypass_in_mihomo(&self, ctx: eframe::egui::Context) {
        let snap = self.snapshot();
        let Some(dir) = snap.engine_dir else {
            return;
        };
        let prev_mode = snap.mode;
        let tun_mode = snap.tun_mode;
        let prev_group = snap.group;
        let prev_node = snap.current_node;
        let me = self.clone();
        std::thread::Builder::new()
            .name("daozai-clash-reload-bypass".into())
            .spawn(move || {
                let (_port, ctrl, secret) = read_engine_params(&dir);
                if !controller_alive(&ctrl, &secret) {
                    return;
                }
                let cfg = dir.join("data").join("config.yaml");
                if reload_mihomo_config(&ctrl, &secret, &cfg) {
                    std::thread::sleep(Duration::from_millis(350));
                    if !prev_mode.is_empty() && prev_mode != "rule" {
                        let _ = patch_mihomo_mode(&ctrl, &secret, &prev_mode);
                    }
                    if tun_mode {
                        let active = patch_mihomo_tun(&ctrl, &secret, true);
                        let mut st = me.state.lock().unwrap_or_else(|e| e.into_inner());
                        st.tun_active = active;
                    }
                    if !prev_group.is_empty() && !prev_node.is_empty() {
                        let _ = pin_ai_exit_if_present(&ctrl, &secret, &prev_node);
                        let _ = select_group_node(&ctrl, &secret, &prev_group, &prev_node);
                    }
                }
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn refresh_allowances(&self, ctx: eframe::egui::Context) {
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.checking_allowance {
                return;
            }
            st.checking_allowance = true;
        }
        ctx.request_repaint();
        let me = self.clone();
        std::thread::Builder::new()
            .name("daozai-clash-allowance".into())
            .spawn(move || {
                let snap = me.snapshot();
                let mut updated: HashMap<String, String> = HashMap::new();
                for src in &snap.sources {
                    if src.kind == "http" && !src.url.is_empty() {
                        if let Some(rem) = fetch_subscription_remaining(&src.url) {
                            updated.insert(src.url.clone(), rem);
                        }
                    }
                }
                {
                    let mut st = me.state.lock().unwrap_or_else(|e| e.into_inner());
                    for (k, v) in &updated {
                        st.allowances.insert(k.clone(), v.clone());
                    }
                    st.checking_allowance = false;
                }
                if let Some(dir) = snap.engine_dir {
                    if !updated.is_empty() {
                        persist_allowances(&dir, &updated);
                    }
                }
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn shutdown(&self) {
        if let Some(mut child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = set_system_proxy(false, 7897, &[]);
        }
    }

    fn connect_blocking(&self) -> Result<String, String> {
        let snap = self.snapshot();
        let dir = snap
            .engine_dir
            .ok_or_else(|| "未找到 clash_engine 目录，请在代理设置中指定路径".to_string())?;
        let exe = dir.join("core").join("verge-mihomo.exe");
        let data_dir = dir.join("data");
        let cfg = data_dir.join("config.yaml");
        if !exe.is_file() {
            return Err(format!("找不到内核文件：{}", exe.display()));
        }
        if !cfg.is_file() {
            return Err(format!("找不到代理配置：{}", cfg.display()));
        }
        // 将当前勾选的订阅与自定义直连白名单同步写入 data/config.yaml，避免内核仍加载旧配置
        let sub_changed = sync_config_yaml_with_active_source(&dir, &snap.sources, &snap.bypass_rules);
        let (port, ctrl, secret) = read_engine_params(&dir);

        if !controller_alive(&ctrl, &secret) {
            // 若当前岛仔本身尚未处于管理员权限，才单独通过 UAC 提权拉起 mihomo；
            // 若岛仔已以管理员身份运行，则直接走下方 Command::new 继承管理员令牌，
            // 既能直接激活 TUN，又能避免二次 UAC 并由 self.child 干净管理内核生命周期。
            #[cfg(windows)]
            if snap.tun_mode && !is_process_elevated() {
                if launch_elevated_mihomo(&exe, &data_dir, &cfg, &dir).is_ok() {
                    for _ in 0..45 {
                        if controller_alive(&ctrl, &secret) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(120));
                    }
                }
            }
            // 若提权启动未响应或 UAC 被取消，自动回退普通权限直接拉起内核，保证系统代理可用
            if !controller_alive(&ctrl, &secret) {
                let mut cmd = Command::new(&exe);
                cmd.args(["-d", &data_dir.to_string_lossy(), "-f", &cfg.to_string_lossy()])
                    .current_dir(&dir)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                }
                let spawned = cmd.spawn().map_err(|e| format!("启动 mihomo 失败：{e}"))?;
                *self.child.lock().unwrap_or_else(|e| e.into_inner()) = Some(spawned);
                for _ in 0..40 {
                    if controller_alive(&ctrl, &secret) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(120));
                }
            }
        } else if sub_changed {
            let _ = reload_mihomo_config(&ctrl, &secret, &cfg);
            std::thread::sleep(Duration::from_millis(600));
        }
        if !controller_alive(&ctrl, &secret) {
            return Err(format!("代理内核未能启动（控制端口 {ctrl} 无响应）"));
        }
        // 默认开启规则模式 (rule) 与虚拟网卡 TUN 模式（若 tun_mode 开启）
        let _ = patch_mihomo_mode(&ctrl, &secret, "rule");
        let tun_active = if snap.tun_mode {
            patch_mihomo_tun(&ctrl, &secret, true)
        } else {
            false
        };
        set_system_proxy(true, port, &snap.bypass_rules)?;
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.connected = true;
        st.port = port;
        st.mode = "rule".into();
        st.tun_active = tun_active;
        if snap.tun_mode && !tun_active {
            Ok(format!("系统代理已连接（127.0.0.1:{port}），但 TUN 未能激活；Antigravity 等不读取系统代理的程序可能直连失败"))
        } else {
            Ok(format!("代理已连接（127.0.0.1:{port}）"))
        }
    }

    fn disconnect_blocking(&self) -> Result<String, String> {
        let snap = self.snapshot();
        let port = snap.port;
        if let Some(dir) = snap.engine_dir {
            let (_p, ctrl, secret) = read_engine_params(&dir);
            if controller_alive(&ctrl, &secret) {
                let _ = patch_mihomo_tun(&ctrl, &secret, false);
            }
        }
        let _ = set_system_proxy(false, port, &[]);
        if let Some(mut child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.connected = false;
        st.tun_active = false;
        st.delay_ms = None;
        Ok("代理已断开".into())
    }

    fn refresh_nodes_blocking(&self) {
        let Some(dir) = self.snapshot().engine_dir else {
            return;
        };
        let (_port, ctrl, secret) = read_engine_params(&dir);

        // 1. 读当前代理模式与 TUN 状态
        let mut mode_out: Option<String> = None;
        let mut tun_out: Option<bool> = None;
        {
            let mut req = ureq::get(&format!("http://{ctrl}/configs")).timeout(Duration::from_secs(3));
            if !secret.is_empty() {
                req = req.set("Authorization", &format!("Bearer {secret}"));
            }
            if let Ok(resp) = req.call() {
                if let Ok(raw) = resp.into_string() {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                        if let Some(m) = v.get("mode").and_then(|x| x.as_str()) {
                            mode_out = Some(m.to_ascii_lowercase());
                        }
                        if let Some(te) = v.get("tun").and_then(|t| t.get("enable")).and_then(|x| x.as_bool()) {
                            tun_out = Some(te);
                        }
                    }
                }
            }
        }

        // 2. 读会话累计流量
        let mut session_bytes: Option<u64> = None;
        {
            let mut req = ureq::get(&format!("http://{ctrl}/connections")).timeout(Duration::from_secs(3));
            if !secret.is_empty() {
                req = req.set("Authorization", &format!("Bearer {secret}"));
            }
            if let Ok(resp) = req.call() {
                if let Ok(raw) = resp.into_string() {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                        let up = v.get("uploadTotal").and_then(|x| x.as_u64()).unwrap_or(0);
                        let down = v.get("downloadTotal").and_then(|x| x.as_u64()).unwrap_or(0);
                        session_bytes = Some(up.saturating_add(down));
                    }
                }
            }
        }

        // 3. 读代理组与节点列表及历史延迟
        let url = format!("http://{ctrl}/proxies");
        let mut req = ureq::get(&url).timeout(Duration::from_secs(4));
        if !secret.is_empty() {
            req = req.set("Authorization", &format!("Bearer {secret}"));
        }
        let Ok(resp) = req.call() else { return };
        let Ok(raw) = resp.into_string() else { return };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else { return };
        let Some(proxies) = val.get("proxies").and_then(|v| v.as_object()) else {
            return;
        };

        let mut chosen_group = String::new();
        let mut current = String::new();
        let mut all_nodes: Vec<String> = Vec::new();
        for (name, item) in proxies {
            let kind = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if kind != "Selector" || name == "GLOBAL" {
                continue;
            }
            if let Some(all) = item.get("all").and_then(|v| v.as_array()) {
                let list: Vec<String> = all
                    .iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect();
                if list.len() > all_nodes.len() {
                    chosen_group = name.clone();
                    current = item
                        .get("now")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    all_nodes = list;
                }
            }
        }

        let (node_providers, prov_delays) = fetch_provider_nodes(&ctrl, &secret);

        let mut delays: HashMap<String, u32> = prov_delays;
        for n in &all_nodes {
            if let Some(d) = proxies
                .get(n)
                .and_then(|p| p.get("history"))
                .and_then(|h| h.as_array())
                .and_then(|arr| arr.last())
                .and_then(|e| e.get("delay"))
                .and_then(|d| d.as_u64())
                .filter(|&d| d > 0)
            {
                delays.insert(n.clone(), d as u32);
            }
        }
        let mut active_delay = delays.get(&current).copied().filter(|&d| d > 0);
        if active_delay.is_none() && !current.is_empty() && !matches!(current.as_str(), "DIRECT" | "REJECT") {
            let prov = node_providers.get(&current).map(String::as_str);
            if let Some(ms) = probe_node_delay(&ctrl, &secret, &current, prov) {
                active_delay = Some(ms);
                delays.insert(current.clone(), ms);
            }
        }

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(m) = mode_out {
            st.mode = m;
        }
        if let Some(t) = tun_out {
            st.tun_active = t;
        }
        if let Some(b) = session_bytes {
            st.session_bytes = b;
        }
        if !node_providers.is_empty() {
            st.node_providers = node_providers;
        }
        if !chosen_group.is_empty() {
            st.group = chosen_group;
            st.current_node = current;
            st.nodes = all_nodes;
            if active_delay.is_some() {
                st.delay_ms = active_delay;
            }
            for (k, v) in delays {
                if v > 0 {
                    st.node_delays.insert(k, v);
                }
            }
        }
    }

    /// 灵动岛代理页可见时，每 1.2 秒后台采样一次 `/connections` 计算实时上下行网速与最新累计流量。
    pub fn poll_traffic_if_due(&self, ctx: &eframe::egui::Context, visible: bool) {
        let (connected, dir) = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (st.connected, st.engine_dir.clone())
        };
        if !connected {
            if let Ok(mut st) = self.state.lock() {
                st.up_bps = 0;
                st.down_bps = 0;
            }
            if let Ok(mut lt) = self.last_traffic.lock() {
                *lt = None;
            }
            return;
        }
        if !visible {
            return;
        }
        let Some(dir) = dir else { return };
        let due = {
            let mut lp = self.last_traffic_poll.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            if lp.map_or(true, |t| now.duration_since(t) >= Duration::from_millis(1200)) {
                *lp = Some(now);
                true
            } else {
                false
            }
        };
        if !due {
            return;
        }

        let me = self.clone();
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new()
            .name("clash-traffic-poll".into())
            .spawn(move || {
                let (_, ctrl, secret) = read_engine_params(&dir);
                let mut req = ureq::get(&format!("http://{ctrl}/connections"))
                    .timeout(Duration::from_secs(2));
                if !secret.is_empty() {
                    req = req.set("Authorization", &format!("Bearer {secret}"));
                }
                let Ok(resp) = req.call() else { return };
                let Ok(raw) = resp.into_string() else { return };
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else { return };
                let up = v.get("uploadTotal").and_then(|x| x.as_u64()).unwrap_or(0);
                let down = v.get("downloadTotal").and_then(|x| x.as_u64()).unwrap_or(0);
                let now = Instant::now();
                let (up_bps, down_bps) = {
                    let mut lt = me.last_traffic.lock().unwrap_or_else(|e| e.into_inner());
                    let speeds = if let Some((prev_t, prev_up, prev_down)) = *lt {
                        let dt = now.duration_since(prev_t).as_secs_f64();
                        if dt > 0.15 {
                            let du = up.saturating_sub(prev_up) as f64 / dt;
                            let dd = down.saturating_sub(prev_down) as f64 / dt;
                            (du.round() as u64, dd.round() as u64)
                        } else {
                            (0, 0)
                        }
                    } else {
                        (0, 0)
                    };
                    *lt = Some((now, up, down));
                    speeds
                };
                if let Ok(mut st) = me.state.lock() {
                    st.session_bytes = up.saturating_add(down);
                    st.up_bps = up_bps;
                    st.down_bps = down_bps;
                }
                ctx.request_repaint();
            });
    }
}

fn load_engine_settings(dir: &Path) -> (Vec<ProxySource>, bool, Vec<String>, bool, Vec<String>) {
    let mut sources = Vec::new();
    let mut direct_cn = true;
    let mut prio = vec!["SG".to_string(), "KR".to_string(), "US".to_string()];
    let mut tun_mode = true;
    let mut bypass_rules = Vec::new();
    let Ok(raw) = std::fs::read_to_string(dir.join("settings.json")) else {
        return (sources, direct_cn, prio, tun_mode, bypass_rules);
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return (sources, direct_cn, prio, tun_mode, bypass_rules);
    };
    if let Some(arr) = val.get("sources").and_then(|v| v.as_array()) {
        for item in arr {
            let Some(obj) = item.as_object() else { continue };
            sources.push(ProxySource {
                enabled: obj.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
                label: obj.get("label").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                kind: obj.get("type").and_then(|v| v.as_str()).unwrap_or("http").to_string(),
                url: obj.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                path: obj.get("path").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            });
        }
    }
    if let Some(d) = val.get("direct_cn").and_then(|v| v.as_bool()) {
        direct_cn = d;
    }
    if let Some(t) = val.get("tun_mode").and_then(|v| v.as_bool()) {
        tun_mode = t;
    }
    if let Some(arr) = val.get("country_priority").and_then(|v| v.as_array()) {
        let parsed: Vec<String> = arr
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.trim().to_ascii_uppercase()))
            .filter(|s| !s.is_empty())
            .collect();
        if !parsed.is_empty() {
            prio = parsed;
        }
    }
    if let Some(arr) = val.get("bypass_rules").and_then(|v| v.as_array()) {
        for x in arr {
            if let Some(s) = x.as_str() {
                if let Ok(norm) = normalize_bypass_entry(s) {
                    if !bypass_rules.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&norm)) {
                        bypass_rules.push(norm);
                    }
                }
            }
        }
    }
    (sources, direct_cn, prio, tun_mode, bypass_rules)
}

fn save_bypass_rules(dir: &Path, bypass_rules: &[String]) -> Result<(), String> {
    let path = dir.join("settings.json");
    let mut root = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    root.insert(
        "bypass_rules".into(),
        serde_json::Value::Array(
            bypass_rules
                .iter()
                .map(|r| serde_json::Value::String(r.clone()))
                .collect(),
        ),
    );
    let bytes = serde_json::to_vec_pretty(&serde_json::Value::Object(root))
        .map_err(|e| format!("序列化代理配置失败：{e}"))?;
    crate::model::atomic_write(&path, &bytes).map_err(|e| format!("保存 settings.json 失败：{e}"))
}

fn save_tun_mode(dir: &Path, tun_mode: bool) -> Result<(), String> {
    let path = dir.join("settings.json");
    let mut root = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    root.insert("tun_mode".into(), serde_json::Value::Bool(tun_mode));
    let bytes = serde_json::to_vec_pretty(&serde_json::Value::Object(root))
        .map_err(|e| format!("序列化代理配置失败：{e}"))?;
    crate::model::atomic_write(&path, &bytes).map_err(|e| format!("保存 settings.json 失败：{e}"))
}

fn save_engine_settings(
    dir: &Path,
    sources: &[ProxySource],
    direct_cn: bool,
    country_priority: &[String],
) -> Result<(), String> {
    let path = dir.join("settings.json");
    let mut root = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();

    let src_vals: Vec<serde_json::Value> = sources
        .iter()
        .map(|s| {
            let mut m = serde_json::Map::new();
            m.insert("enabled".into(), serde_json::Value::Bool(s.enabled));
            m.insert("label".into(), serde_json::Value::String(s.label.clone()));
            m.insert("type".into(), serde_json::Value::String(s.kind.clone()));
            if s.kind == "file" {
                m.insert("path".into(), serde_json::Value::String(s.path.clone()));
            } else {
                m.insert("url".into(), serde_json::Value::String(s.url.clone()));
            }
            serde_json::Value::Object(m)
        })
        .collect();
    let active_val = sources
        .iter()
        .position(|s| s.enabled)
        .and_then(|i| src_vals.get(i).cloned())
        .unwrap_or(serde_json::Value::Null);

    root.insert("sources".into(), serde_json::Value::Array(src_vals));
    root.insert("source".into(), active_val);
    root.insert("direct_cn".into(), serde_json::Value::Bool(direct_cn));
    root.insert(
        "country_priority".into(),
        serde_json::Value::Array(
            country_priority
                .iter()
                .map(|c| serde_json::Value::String(c.clone()))
                .collect(),
        ),
    );
    let bytes = serde_json::to_vec_pretty(&serde_json::Value::Object(root))
        .map_err(|e| format!("序列化代理配置失败：{e}"))?;
    crate::model::atomic_write(&path, &bytes).map_err(|e| format!("保存 settings.json 失败：{e}"))
}

fn patch_mihomo_mode(ctrl: &str, secret: &str, mode: &str) -> bool {
    let url = format!("http://{ctrl}/configs");
    let mut req = ureq::request("PATCH", &url).timeout(Duration::from_secs(4));
    if !secret.is_empty() {
        req = req.set("Authorization", &format!("Bearer {secret}"));
    }
    let body = serde_json::json!({ "mode": mode }).to_string();
    req.set("Content-Type", "application/json")
        .send_string(&body)
        .is_ok()
}

fn send_mihomo_tun_patch(ctrl: &str, secret: &str, enable: bool) -> bool {
    let url = format!("http://{ctrl}/configs");
    let mut req = ureq::request("PATCH", &url).timeout(Duration::from_secs(4));
    if !secret.is_empty() {
        req = req.set("Authorization", &format!("Bearer {secret}"));
    }
    let body = serde_json::json!({ "tun": { "enable": enable } }).to_string();
    req.set("Content-Type", "application/json")
        .send_string(&body)
        .is_ok()
}

fn patch_tun_with_retry<S, Q, W>(enable: bool, mut send: S, mut query: Q, mut sleep: W) -> bool
where
    S: FnMut(bool) -> bool,
    Q: FnMut() -> Option<bool>,
    W: FnMut(Duration),
{
    if !enable {
        let _ = send(false);
        for attempt in 0..10 {
            if query() == Some(false) {
                return false;
            }
            if attempt < 9 {
                sleep(Duration::from_millis(200));
            }
        }
        return query().unwrap_or(false);
    }

    // 开启 TUN 失败时，自动先关闭重置再重新打开，最多重试 3 轮
    const MAX_ROUNDS: usize = 3;
    const POLL_ATTEMPTS: usize = 12;
    for round in 0..MAX_ROUNDS {
        if round > 0 {
            let _ = send(false);
            sleep(Duration::from_millis(400));
        }
        let _ = send(true);
        for attempt in 0..POLL_ATTEMPTS {
            if query() == Some(true) {
                return true;
            }
            if attempt + 1 < POLL_ATTEMPTS {
                sleep(Duration::from_millis(250));
            }
        }
    }
    false
}

fn patch_mihomo_tun(ctrl: &str, secret: &str, enable: bool) -> bool {
    patch_tun_with_retry(
        enable,
        |val| send_mihomo_tun_patch(ctrl, secret, val),
        || query_mihomo_tun(ctrl, secret),
        std::thread::sleep,
    )
}

fn query_mihomo_tun(ctrl: &str, secret: &str) -> Option<bool> {
    let url = format!("http://{ctrl}/configs");
    let mut req = ureq::get(&url).timeout(Duration::from_secs(3));
    if !secret.is_empty() {
        req = req.set("Authorization", &format!("Bearer {secret}"));
    }
    let raw = req.call().ok()?.into_string().ok()?;
    let v = serde_json::from_str::<serde_json::Value>(&raw).ok()?;
    v.get("tun")?.get("enable")?.as_bool()
}

fn load_allowances(dir: &Path) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Ok(raw) = std::fs::read_to_string(dir.join("allowances.json")) else {
        return out;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return out;
    };
    if let Some(obj) = val.as_object() {
        for (url, info) in obj {
            if let Some(rem) = info.get("remaining").and_then(|v| v.as_str()) {
                if !rem.trim().is_empty() {
                    out.insert(url.clone(), rem.trim().to_string());
                }
            }
        }
    }
    out
}

fn persist_allowances(dir: &Path, entries: &HashMap<String, String>) {
    let path = dir.join("allowances.json");
    let mut root = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let now = chrono::Utc::now().timestamp();
    for (url, rem) in entries {
        root.insert(
            url.clone(),
            serde_json::json!({ "remaining": rem, "updated": now }),
        );
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(&serde_json::Value::Object(root)) {
        let _ = crate::model::atomic_write(&path, &bytes);
    }
}

pub fn find_clash_engine_dir(custom: &str) -> Option<PathBuf> {
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let cwd = std::env::current_dir().ok();
    find_clash_engine_dir_from(custom, exe_dir.as_deref(), cwd.as_deref())
}

fn find_clash_engine_dir_from(custom: &str, exe_dir: Option<&Path>, cwd: Option<&Path>) -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    let trimmed = custom.trim();
    let custom_path = Path::new(trimmed);
    if !trimmed.is_empty() && custom_path.is_absolute() {
        cands.push(custom_path.to_path_buf());
    }
    for base in [exe_dir, cwd].into_iter().flatten() {
        // Release、便携版和测试版的可执行文件深度不同；从程序位置逐级寻找项目资源。
        for ancestor in base.ancestors().take(8) {
            if !trimmed.is_empty() && !custom_path.is_absolute() {
                cands.push(ancestor.join(custom_path));
            }
            cands.push(ancestor.join("clash_engine"));
        }
    }
    cands
        .into_iter()
        .find(|p| p.join("core").join("verge-mihomo.exe").is_file())
}

fn read_engine_params(dir: &Path) -> (u16, String, String) {
    let mut port: u16 = 7897;
    let mut ctrl = "127.0.0.1:9097".to_string();
    let mut secret = String::new();
    if let Ok(raw) = std::fs::read_to_string(dir.join("settings.json")) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(s) = val.get("secret").and_then(|v| v.as_str()) {
                secret = s.trim().to_string();
            }
        }
    }
    if let Ok(raw) = std::fs::read_to_string(dir.join("data").join("config.yaml")) {
        for line in raw.lines().take(60) {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("mixed-port:") {
                if let Ok(p) = rest.trim().parse::<u16>() {
                    port = p;
                }
            } else if let Some(rest) = t.strip_prefix("external-controller:") {
                let v = rest.trim().trim_matches(|c| c == '\'' || c == '"');
                if !v.is_empty() {
                    ctrl = v.to_string();
                }
            } else if secret.is_empty() {
                if let Some(rest) = t.strip_prefix("secret:") {
                    secret = rest.trim().trim_matches(|c| c == '\'' || c == '"').to_string();
                }
            }
        }
    }
    (port, ctrl, secret)
}

fn controller_alive(ctrl: &str, secret: &str) -> bool {
    let url = format!("http://{ctrl}/version");
    let mut req = ureq::get(&url).timeout(Duration::from_millis(600));
    if !secret.is_empty() {
        req = req.set("Authorization", &format!("Bearer {secret}"));
    }
    req.call().is_ok()
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// 将 `settings.json` 中当前启用的订阅（HTTP 链接或本地 YAML）同步写入 `data/config.yaml` 的 `sub0` provider，
/// 同时确保 Tailscale / CGNAT 与用户自定义直连白名单就绪。
fn sync_config_yaml_with_active_source(dir: &Path, sources: &[ProxySource], bypass_rules: &[String]) -> bool {
    let cfg_path = dir.join("data").join("config.yaml");
    let Ok(raw) = std::fs::read_to_string(&cfg_path) else {
        return false;
    };
    let (mut working, bypass_changed) = sync_bypass_rules_in_config_yaml(&raw, bypass_rules);
    let mut sub_changed = false;
    let mut is_file_active = false;
    let mut active_file_path = String::new();

    if let Some(active) = sources.iter().find(|s| s.enabled) {
        let is_http = active.kind == "http" && !active.url.trim().is_empty();
        let is_file = active.kind == "file" && !active.path.trim().is_empty();
        if is_http || is_file {
            is_file_active = is_file;
            active_file_path = active.path.trim().to_string();
            let target_type = if is_http { "http" } else { "file" };
            let target_url = if is_http { active.url.trim() } else { "" };
            let mut in_sub0 = false;
            let mut out_lines: Vec<String> = Vec::new();
            for line in working.lines() {
                let trimmed = line.trim();
                if trimmed == "sub0:" {
                    in_sub0 = true;
                } else if in_sub0 && !line.starts_with("    ") && !trimmed.is_empty() {
                    in_sub0 = false;
                }
                if in_sub0 && line.starts_with("    type:") {
                    let new_line = format!("    type: {target_type}");
                    if line != new_line {
                        sub_changed = true;
                    }
                    out_lines.push(new_line);
                } else if in_sub0 && line.starts_with("    url:") {
                    let new_line = format!("    url: \"{target_url}\"");
                    if line != new_line {
                        sub_changed = true;
                    }
                    out_lines.push(new_line);
                } else {
                    out_lines.push(line.to_string());
                }
            }
            if sub_changed {
                let mut body = out_lines.join("\n");
                body.push('\n');
                working = body;
            }
        }
    }

    if sub_changed || bypass_changed {
        let _ = crate::model::atomic_write(&cfg_path, working.as_bytes());
    }
    let sub0_cache = dir.join("data").join("providers").join("sub0.yaml");
    if is_file_active {
        let src_path = Path::new(&active_file_path);
        if src_path.is_file() {
            if let Some(parent) = sub0_cache.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::copy(src_path, &sub0_cache);
            sub_changed = true;
        }
    } else if sub_changed {
        let _ = std::fs::remove_file(&sub0_cache);
    }
    sub_changed || bypass_changed
}

/// 通知正在运行的 mihomo 热重载 `data/config.yaml`（切换订阅后立即生效）。
fn reload_mihomo_config(ctrl: &str, secret: &str, cfg_path: &Path) -> bool {
    let url = format!("http://{ctrl}/configs?force=true");
    let mut req = ureq::put(&url).timeout(Duration::from_secs(15));
    if !secret.is_empty() {
        req = req.set("Authorization", &format!("Bearer {secret}"));
    }
    let body = serde_json::json!({ "path": cfg_path.to_string_lossy() }).to_string();
    req.set("Content-Type", "application/json")
        .send_string(&body)
        .is_ok()
}

/// 强制 mihomo 立即从远端拉取指定 proxy-provider（如 `sub0`），不等待缓存过期。
fn update_mihomo_provider(ctrl: &str, secret: &str, provider: &str) -> bool {
    let url = format!("http://{ctrl}/providers/proxies/{}", url_encode(provider));
    let mut req = ureq::put(&url).timeout(Duration::from_secs(15));
    if !secret.is_empty() {
        req = req.set("Authorization", &format!("Bearer {secret}"));
    }
    req.send_string("").is_ok()
}

#[cfg(test)]
mod elevation_tests {
    use super::*;

    #[test]
    fn auto_elevate_policy_respects_flags_and_env() {
        assert!(should_auto_elevate(&[], false));
        assert!(should_auto_elevate(&["--calendar".into()], false));
        assert!(!should_auto_elevate(&[], true));
        assert!(!should_auto_elevate(&["--no-elevate".into()], false));
        assert!(!should_auto_elevate(&["--collect-diagnostics".into()], false));
        assert!(!should_auto_elevate(&["--sdk-profile-island".into()], false));
    }

    #[test]
    fn windows_arg_quoting_handles_spaces_and_quotes() {
        assert_eq!(quote_windows_arg("--calendar"), "--calendar");
        assert_eq!(quote_windows_arg(""), "\"\"");
        assert_eq!(quote_windows_arg("hello world"), "\"hello world\"");
        assert_eq!(quote_windows_arg(r#"a"b"#), r#""a\"b""#);
        assert_eq!(quote_windows_arg(r#"C:\my dir\"#), r#""C:\my dir\\""#);
    }
}

#[cfg(test)]
mod engine_path_tests {
    use super::*;

    #[test]
    fn finds_project_engine_from_nested_test_binary() {
        let root = std::env::temp_dir().join(format!("daozai-engine-path-{}", std::process::id()));
        let project = root.join("checkout");
        let engine = project.join("clash_engine");
        std::fs::create_dir_all(engine.join("core")).unwrap();
        std::fs::write(engine.join("core/verge-mihomo.exe"), []).unwrap();
        let exe_dir = project.join("target/acceptance/builds/hash");
        let stale = root.join("old-machine/clash_engine");
        assert_eq!(find_clash_engine_dir_from(stale.to_str().unwrap(), Some(&exe_dir), None), Some(engine.clone()));
        assert_eq!(find_clash_engine_dir_from("clash_engine", Some(&exe_dir), None), Some(engine.clone()));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod tun_retry_tests {
    use super::*;

    #[test]
    fn retries_tun_enable_with_reset_until_active() {
        let mut sent = Vec::new();
        let enable_rounds = std::cell::Cell::new(0usize);
        let ok = patch_tun_with_retry(
            true,
            |v| {
                sent.push(v);
                if v {
                    enable_rounds.set(enable_rounds.get() + 1);
                }
                true
            },
            || Some(enable_rounds.get() >= 2),
            |_| {},
        );
        assert!(ok);
        assert_eq!(sent, vec![true, false, true]);
    }

    #[test]
    fn returns_false_after_exhausting_tun_enable_retries() {
        let mut sent = Vec::new();
        let ok = patch_tun_with_retry(
            true,
            |v| {
                sent.push(v);
                true
            },
            || Some(false),
            |_| {},
        );
        assert!(!ok);
        assert_eq!(sent, vec![true, false, true, false, true]);
    }

    #[test]
    fn disables_tun_without_re_enabling() {
        let mut sent = Vec::new();
        let ok = patch_tun_with_retry(
            false,
            |v| {
                sent.push(v);
                true
            },
            || Some(false),
            |_| {},
        );
        assert!(!ok);
        assert_eq!(sent, vec![false]);
    }
}

#[cfg(test)]
mod subscription_switch_tests {
    use super::*;

    #[test]
    fn select_source_switches_enabled_resets_country_and_bumps_generation() {
        let svc = ClashService::default();
        svc.set_test_snapshot(|st| {
            st.engine_dir = None;
            st.connected = true;
            st.busy = false;
            st.refreshing_nodes = false;
            st.selected_country = Some("JP".into());
            st.current_node = "日本-01".into();
            st.nodes = vec!["日本-01".into(), "美国-01".into()];
            st.delay_ms = Some(120);
            st.sources = vec![
                ProxySource {
                    enabled: true,
                    label: "sub-1.example.com".into(),
                    kind: "http".into(),
                    url: "https://sub-1.example.com/sub".into(),
                    path: String::new(),
                },
                ProxySource {
                    enabled: false,
                    label: "备用节点".into(),
                    kind: "http".into(),
                    url: "https://sub-2.example.com/sub".into(),
                    path: String::new(),
                },
            ];
        });
        let ctx = eframe::egui::Context::default();
        let gen_before = svc.sub_generation.load(Ordering::Acquire);

        // 点击已启用的订阅不会重复切换
        svc.select_source(0, ctx.clone());
        assert_eq!(svc.sub_generation.load(Ordering::Acquire), gen_before);
        assert_eq!(svc.snapshot().selected_country.as_deref(), Some("JP"));

        // 切换到第二个订阅应切换 enabled、清空旧节点与国家筛选、并递增 generation
        svc.select_source(1, ctx);
        let snap = svc.snapshot();
        assert_eq!(svc.sub_generation.load(Ordering::Acquire), gen_before + 1);
        assert!(!snap.sources[0].enabled);
        assert!(snap.sources[1].enabled);
        assert!(snap.nodes.is_empty());
        assert!(snap.current_node.is_empty());
        assert_eq!(snap.delay_ms, None);
        assert_eq!(snap.selected_country, None);
        assert!(!snap.refreshing_nodes);
        assert!(snap.status_text.contains("备用节点"));
    }

    #[test]
    fn system_proxy_bypass_covers_tailscale_cgnat_and_magicdns() {
        let custom = vec!["198.19.10.0/24".into(), "45.67.89.10".into(), "*.nas.home".into()];
        let bypass = system_proxy_bypass(&custom);
        let tokens: Vec<&str> = bypass.split(';').collect();
        assert!(tokens.contains(&"100.64.*"));
        assert!(tokens.contains(&"100.112.*"));
        assert!(tokens.contains(&"100.127.*"));
        assert!(!tokens.contains(&"100.63.*"));
        assert!(!tokens.contains(&"100.128.*"));
        assert!(tokens.contains(&"*.ts.net"));
        assert!(tokens.contains(&"198.19.10.*"));
        assert!(tokens.contains(&"45.67.89.10"));
        assert!(tokens.contains(&"*.nas.home"));
        assert_eq!(tokens.last().copied(), Some("<local>"));
    }

    #[test]
    fn normalize_bypass_entry_parses_urls_ips_cidrs_wildcards_and_domains() {
        assert_eq!(normalize_bypass_entry("http://100.112.115.20:5666/web").unwrap(), "100.112.115.20");
        assert_eq!(normalize_bypass_entry("100.112.115.20:5666").unwrap(), "100.112.115.20");
        assert_eq!(normalize_bypass_entry("192.168.50.1/24").unwrap(), "192.168.50.0/24");
        assert_eq!(normalize_bypass_entry("10.20.*").unwrap(), "10.20.*");
        assert_eq!(normalize_bypass_entry("+.Synology.ME").unwrap(), "*.synology.me");
        assert_eq!(normalize_bypass_entry("fd7a:115c:a1e0::/48").unwrap(), "fd7a:115c:a1e0::/48");
        assert!(normalize_bypass_entry("0.0.0.0/0").is_err());
        assert!(normalize_bypass_entry("not a valid host").is_err());
    }

    #[test]
    fn config_yaml_custom_bypass_sync_supports_add_and_clean_remove() {
        let sample = "dns:\n  fake-ip-filter:\n    - \"*.lan\"\ntun:\n  enable: false\n  auto-route: true\nrules:\n  - IP-CIDR,100.64.0.0/10,DIRECT,no-resolve\n  - MATCH,自动选择\n";
        let (patched, changed) = ensure_tailscale_bypass_in_config_yaml(sample);
        assert!(changed);
        assert!(patched.contains("    - \"*.ts.net\""));
        assert!(patched.contains("  route-exclude-address:\n    - 100.64.0.0/10\n    - fd7a:115c:a1e0::/48"));
        assert!(patched.contains("  - IP-CIDR6,fd7a:115c:a1e0::/48,DIRECT,no-resolve"));
        assert!(patched.contains("  - DOMAIN-SUFFIX,ts.net,DIRECT"));
        let (again, changed_again) = ensure_tailscale_bypass_in_config_yaml(&patched);
        assert!(!changed_again);
        assert_eq!(again, patched);

        let custom = vec!["198.19.10.0/24".into(), "*.nas.home".into()];
        let (with_custom, c1) = sync_bypass_rules_in_config_yaml(&patched, &custom);
        assert!(c1);
        assert!(with_custom.contains("    - 198.19.10.0/24 # daozai-bypass"));
        assert!(with_custom.contains("  - IP-CIDR,198.19.10.0/24,DIRECT,no-resolve # daozai-bypass"));
        assert!(with_custom.contains("    - \"*.nas.home\" # daozai-bypass"));
        assert!(with_custom.contains("  - DOMAIN-SUFFIX,nas.home,DIRECT # daozai-bypass"));

        let (removed, c2) = sync_bypass_rules_in_config_yaml(&with_custom, &[]);
        assert!(c2);
        assert!(!removed.contains("daozai-bypass"));
        assert_eq!(removed, patched);
    }
}
