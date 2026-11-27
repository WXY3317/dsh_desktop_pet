//! 原生 Rust Clash / mihomo 代理控制器（复用 `dsh_codex/clash_engine` 核心与配置）。
//!
//! - 启停 `clash_engine/core/verge-mihomo.exe`（无控制台窗口）；
//! - 读写 Windows WinINET 系统代理（无需管理员权限，支持立即通知系统刷新）；
//! - 通过 mihomo REST API 查询代理组、当前节点、延迟并一键切换节点。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct ClashSnapshot {
    pub engine_dir: Option<PathBuf>,
    pub connected: bool,
    pub busy: bool,
    pub port: u16,
    pub group: String,
    pub current_node: String,
    pub delay_ms: Option<u32>,
    pub nodes: Vec<String>,
    pub status_text: String,
}

#[derive(Clone)]
pub struct ClashService {
    state: Arc<Mutex<ClashSnapshot>>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Default for ClashService {
    fn default() -> Self {
        Self::new("")
    }
}

impl ClashService {
    pub fn new(custom_dir: &str) -> Self {
        let dir = find_clash_engine_dir(custom_dir);
        let (port, _ctrl, _secret) = dir
            .as_deref()
            .map(read_engine_params)
            .unwrap_or((7897, "127.0.0.1:9097".into(), String::new()));
        let connected = is_system_proxy_enabled();
        let snap = ClashSnapshot {
            engine_dir: dir,
            connected,
            busy: false,
            port,
            status_text: if connected { "代理已连接".into() } else { "代理未连接".into() },
            ..Default::default()
        };
        Self {
            state: Arc::new(Mutex::new(snap)),
            child: Arc::new(Mutex::new(None)),
        }
    }

    pub fn snapshot(&self) -> ClashSnapshot {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_custom_dir(&self, custom_dir: &str) {
        let dir = find_clash_engine_dir(custom_dir);
        let (port, _, _) = dir
            .as_deref()
            .map(read_engine_params)
            .unwrap_or((7897, "127.0.0.1:9097".into(), String::new()));
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.engine_dir = dir;
        st.port = port;
    }

    pub fn toggle(&self, ctx: eframe::egui::Context) {
        let want_connect = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.busy {
                return;
            }
            st.busy = true;
            let connect = !st.connected;
            st.status_text = if connect { "正在连接代理…".into() } else { "正在断开代理…".into() };
            connect
        };
        ctx.request_repaint();
        let me = self.clone();
        std::thread::Builder::new()
            .name("daozai-clash-toggle".into())
            .spawn(move || {
                let res = if want_connect { me.connect_blocking() } else { me.disconnect_blocking() };
                {
                    let mut st = me.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.busy = false;
                    match res {
                        Ok(msg) => st.status_text = msg,
                        Err(err) => st.status_text = err,
                    }
                }
                if want_connect {
                    me.refresh_nodes_blocking();
                }
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn refresh_nodes(&self, ctx: eframe::egui::Context) {
        let me = self.clone();
        std::thread::Builder::new()
            .name("daozai-clash-refresh".into())
            .spawn(move || {
                me.refresh_nodes_blocking();
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn select_node(&self, group: String, node: String, ctx: eframe::egui::Context) {
        let me = self.clone();
        std::thread::Builder::new()
            .name("daozai-clash-select".into())
            .spawn(move || {
                let dir = me.snapshot().engine_dir;
                if let Some(dir) = dir {
                    let (_port, ctrl, secret) = read_engine_params(&dir);
                    let url = format!("http://{ctrl}/proxies/{}", url_encode(&group));
                    let mut req = ureq::put(&url).timeout(Duration::from_secs(4));
                    if !secret.is_empty() {
                        req = req.set("Authorization", &format!("Bearer {secret}"));
                    }
                    let body = serde_json::json!({ "name": node }).to_string();
                    if req.set("Content-Type", "application/json").send_string(&body).is_ok() {
                        me.refresh_nodes_blocking();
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
            let _ = set_system_proxy(false, 7897);
        }
    }

    fn connect_blocking(&self) -> Result<String, String> {
        let dir = self
            .snapshot()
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
        let (port, ctrl, secret) = read_engine_params(&dir);

        // 若控制器未响应，则拉起 verge-mihomo.exe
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
            for _ in 0..20 {
                if controller_alive(&ctrl, &secret) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(120));
            }
        }
        set_system_proxy(true, port)?;
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.connected = true;
        st.port = port;
        Ok(format!("代理已连接（127.0.0.1:{port}）"))
    }

    fn disconnect_blocking(&self) -> Result<String, String> {
        let port = self.snapshot().port;
        let _ = set_system_proxy(false, port);
        if let Some(mut child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.connected = false;
        st.delay_ms = None;
        Ok("代理已断开".into())
    }

    fn refresh_nodes_blocking(&self) {
        let Some(dir) = self.snapshot().engine_dir else {
            return;
        };
        let (_port, ctrl, secret) = read_engine_params(&dir);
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
        // 寻找主 Selector 代理组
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
                    current = item.get("now").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    all_nodes = list;
                }
            }
        }
        let delay = proxies
            .get(&current)
            .and_then(|p| p.get("history"))
            .and_then(|h| h.as_array())
            .and_then(|arr| arr.last())
            .and_then(|e| e.get("delay"))
            .and_then(|d| d.as_u64())
            .filter(|&d| d > 0)
            .map(|d| d as u32);

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !chosen_group.is_empty() {
            st.group = chosen_group;
            st.current_node = current;
            st.nodes = all_nodes;
            st.delay_ms = delay;
        }
    }
}

pub fn find_clash_engine_dir(custom: &str) -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    let trimmed = custom.trim();
    if !trimmed.is_empty() {
        cands.push(PathBuf::from(trimmed));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join("clash_engine"));
            if let Some(p2) = dir.parent().and_then(|p| p.parent()) {
                cands.push(p2.join("dsh_codex").join("clash_engine"));
                if let Some(p3) = p2.parent() {
                    cands.push(p3.join("dsh_codex").join("clash_engine"));
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        cands.push(cwd.join("clash_engine"));
        if let Some(parent) = cwd.parent() {
            cands.push(parent.join("dsh_codex").join("clash_engine"));
        }
    }
    cands.push(PathBuf::from(r"G:\dsh_codex\dsh_codex\clash_engine"));
    cands.into_iter().find(|p| p.join("core").join("verge-mihomo.exe").is_file())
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

#[cfg(windows)]
fn is_system_proxy_enabled() -> bool {
    use windows::core::w;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
    };
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings"),
            0,
            KEY_QUERY_VALUE,
            &mut key,
        )
        .0 != 0
        {
            return false;
        }
        let mut val: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let rc = RegQueryValueExW(
            key,
            w!("ProxyEnable"),
            None,
            None,
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut size),
        );
        let _ = RegCloseKey(key);
        rc.0 == 0 && val != 0
    }
}

#[cfg(not(windows))]
fn is_system_proxy_enabled() -> bool {
    false
}

#[cfg(windows)]
fn set_system_proxy(enable: bool, port: u16) -> Result<(), String> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
        REG_DWORD, REG_SZ,
    };
    #[link(name = "wininet")]
    extern "system" {
        fn InternetSetOptionW(h: *mut std::ffi::c_void, opt: u32, buf: *mut std::ffi::c_void, len: u32) -> i32;
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings"),
            0,
            KEY_SET_VALUE,
            &mut key,
        )
        .0 != 0
        {
            return Err("无法打开 Windows 系统代理注册表".into());
        }
        let flag: u32 = if enable { 1 } else { 0 };
        let flag_bytes = flag.to_le_bytes();
        let _ = RegSetValueExW(key, w!("ProxyEnable"), 0, REG_DWORD, Some(&flag_bytes));
        if enable {
            let server = wide(&format!("127.0.0.1:{port}"));
            let sbytes = std::slice::from_raw_parts(server.as_ptr() as *const u8, server.len() * 2);
            let _ = RegSetValueExW(key, w!("ProxyServer"), 0, REG_SZ, Some(sbytes));
            let ovr = wide("localhost;127.*;10.*;172.16.*;192.168.*;<local>");
            let obytes = std::slice::from_raw_parts(ovr.as_ptr() as *const u8, ovr.len() * 2);
            let _ = RegSetValueExW(key, w!("ProxyOverride"), 0, REG_SZ, Some(obytes));
        }
        let _ = RegCloseKey(key);
        let _ = InternetSetOptionW(std::ptr::null_mut(), 39, std::ptr::null_mut(), 0); // INTERNET_OPTION_SETTINGS_CHANGED
        let _ = InternetSetOptionW(std::ptr::null_mut(), 37, std::ptr::null_mut(), 0); // INTERNET_OPTION_REFRESH
        let _ = PCWSTR::null();
    }
    Ok(())
}

#[cfg(not(windows))]
fn set_system_proxy(_enable: bool, _port: u16) -> Result<(), String> {
    Ok(())
}
