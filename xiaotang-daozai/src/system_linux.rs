//! Ubuntu 24.04 / Linux 系统状态采样（音量、网络、大写锁定、电源、锁屏、空闲、全屏、文件选择器与通知监听）。

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use crate::display_layout::Bounds;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NetworkKind {
    Wifi,
    Ethernet,
    #[default]
    Other,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub volume: Option<(u32, bool)>,
    pub audio_endpoint: Option<String>,
    pub caps: bool,
    pub network: bool,
    pub network_kind: NetworkKind,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Observation {
    pub system: Snapshot,
    pub input: Option<crate::input::State>,
    pub fullscreen: Option<Bounds>,
}

/// 后台采样线程：仅在状态发生变化时推送到 UI 并请求重绘，避免主线程卡顿。
pub fn observe(
    ctx: eframe::egui::Context,
    initial: Snapshot,
    input: Option<crate::input::State>,
) -> Receiver<Observation> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("daozai-system".into())
        .spawn(move || {
            let mut current = Observation {
                system: initial,
                input,
                fullscreen: None,
            };
            let mut delivered = None;
            let mut sampled = crate::poll_clock::PollClock::default();
            let mut input_at = sampled;
            loop {
                if input_at.ready(Duration::from_millis(600)) {
                    current.input = crate::input::State::read();
                    input_at = crate::poll_clock::PollClock::now();
                }
                if sampled.ready(Duration::from_millis(800)) {
                    current.system = Snapshot::read();
                    current.fullscreen = fullscreen();
                    sampled = crate::poll_clock::PollClock::now();
                }
                if delivered.as_ref() != Some(&current) {
                    match tx.try_send(current.clone()) {
                        Ok(()) => {
                            delivered = Some(current.clone());
                            ctx.request_repaint();
                        }
                        Err(mpsc::TrySendError::Disconnected(_)) => return,
                        Err(mpsc::TrySendError::Full(_)) => {}
                    }
                }
                std::thread::sleep(Duration::from_millis(120));
            }
        })
        .ok();
    rx
}

impl Snapshot {
    pub fn read() -> Self {
        let (volume, audio_endpoint) = read_volume_and_sink();
        let (network, network_kind) = read_network();
        let caps = read_caps_lock();
        Self {
            volume,
            audio_endpoint,
            caps,
            network,
            network_kind,
        }
    }

    pub fn changes(&self, old: &Self) -> Vec<(String, String)> {
        let mut out = vec![];
        if self.audio_endpoint == old.audio_endpoint && self.volume != old.volume {
            if let Some((v, mute)) = self.volume {
                out.push((
                    "系统音量".into(),
                    if mute {
                        "已静音".into()
                    } else {
                        format!("音量 {v}%")
                    },
                ));
            }
        }
        if self.caps != old.caps {
            out.push((
                "大写锁定".into(),
                if self.caps { "已开启" } else { "已关闭" }.into(),
            ));
        }
        if self.network != old.network || (self.network && self.network_kind != old.network_kind) {
            let kind = if self.network {
                self.network_kind
            } else {
                old.network_kind
            };
            let status = if self.network {
                "网络已连接"
            } else {
                "网络已断开"
            };
            out.push((
                "网络连接".into(),
                match kind {
                    NetworkKind::Wifi => format!("Wi-Fi · {status}"),
                    NetworkKind::Ethernet => format!("以太网 · {status}"),
                    NetworkKind::Other => status.into(),
                },
            ));
        }
        out
    }
}

fn cmd_stdout(prog: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// 读取主音量与默认音频输出：优先 Ubuntu 24.04 默认 PipeWire `wpctl`，失败回退 `pactl`。
fn read_volume_and_sink() -> (Option<(u32, bool)>, Option<String>) {
    if let Some(out) = cmd_stdout("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"]) {
        // 格式: "Volume: 0.65" 或 "Volume: 0.65 [MUTED]"
        let muted = out.contains("MUTED");
        if let Some(num) = out
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<f32>().ok())
        {
            let pct = (num * 100.0).round().clamp(0.0, 150.0) as u32;
            let sink = cmd_stdout("pactl", &["get-default-sink"]).map(|s| s.trim().to_string());
            return (Some((pct.min(100), muted)), sink);
        }
    }
    if let Some(vol_out) = cmd_stdout("pactl", &["get-sink-volume", "@DEFAULT_SINK@"]) {
        let pct = vol_out
            .split('%')
            .next()
            .and_then(|head| head.split('/').last())
            .and_then(|s| s.trim().parse::<u32>().ok());
        let muted = cmd_stdout("pactl", &["get-sink-mute", "@DEFAULT_SINK@"])
            .is_some_and(|s| s.to_ascii_lowercase().contains("yes"));
        let sink = cmd_stdout("pactl", &["get-default-sink"]).map(|s| s.trim().to_string());
        if let Some(p) = pct {
            return (Some((p.min(100), muted)), sink);
        }
    }
    (None, None)
}

/// 设置系统主音量（0..100）并解除静音。
pub fn set_volume(percent: u32) {
    let clamped = percent.min(100);
    let ratio = format!("{:.2}", clamped as f32 / 100.0);
    if Command::new("wpctl")
        .args(["set-mute", "@DEFAULT_AUDIO_SINK@", "0"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        let _ = Command::new("wpctl")
            .args(["set-volume", "@DEFAULT_AUDIO_SINK@", &ratio])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        return;
    }
    let _ = Command::new("pactl")
        .args(["set-sink-mute", "@DEFAULT_SINK@", "0"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = Command::new("pactl")
        .args(["set-sink-volume", "@DEFAULT_SINK@", &format!("{clamped}%")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// 切换主输出静音状态。
pub fn toggle_mute() -> Option<bool> {
    if Command::new("wpctl")
        .args(["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        return read_volume_and_sink().0.map(|(_, m)| m);
    }
    if Command::new("pactl")
        .args(["set-sink-mute", "@DEFAULT_SINK@", "toggle"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        return read_volume_and_sink().0.map(|(_, m)| m);
    }
    None
}

fn read_caps_lock() -> bool {
    if let Ok(entries) = std::fs::read_dir("/sys/class/leds") {
        for ent in entries.flatten() {
            let name = ent.file_name().to_string_lossy().to_ascii_lowercase();
            if name.ends_with("::capslock") {
                if let Ok(raw) = std::fs::read_to_string(ent.path().join("brightness")) {
                    if raw.trim() == "1" {
                        return true;
                    }
                }
            }
        }
    }
    crate::linux_x11::xkb_caps_lock().unwrap_or(false)
}

fn read_network() -> (bool, NetworkKind) {
    let mut connected = false;
    let mut kind = NetworkKind::Other;
    let Ok(entries) = std::fs::read_dir("/sys/class/net") else {
        return (true, NetworkKind::Other);
    };
    for ent in entries.flatten() {
        let name = ent.file_name().to_string_lossy().to_string();
        if name == "lo"
            || name.starts_with("docker")
            || name.starts_with("br-")
            || name.starts_with("veth")
            || name.starts_with("virbr")
            || name.starts_with("tun")
            || name.starts_with("utun")
            || name.starts_with("Meta")
            || name.starts_with("tailscale")
        {
            continue;
        }
        let path = ent.path();
        let state = std::fs::read_to_string(path.join("operstate"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let carrier = std::fs::read_to_string(path.join("carrier"))
            .unwrap_or_default()
            .trim()
            == "1";
        if state != "up" && !(state == "unknown" && carrier) {
            continue;
        }
        connected = true;
        if path.join("wireless").is_dir() || name.starts_with("wl") {
            kind = NetworkKind::Wifi;
        } else if kind != NetworkKind::Wifi {
            kind = NetworkKind::Ethernet;
        }
    }
    (connected, kind)
}

/// 读取电源与电池电量（`/sys/class/power_supply`）。台式机无电池时返回 `(None, true)`。
pub fn read_power() -> (Option<u8>, bool) {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else {
        return (None, true);
    };
    let mut battery_pct: Option<u8> = None;
    let mut ac_online: Option<bool> = None;
    let mut charging_status = false;

    for ent in entries.flatten() {
        let path = ent.path();
        let kind = std::fs::read_to_string(path.join("type"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match kind.as_str() {
            "battery" => {
                // 跳过外设蓝牙/HID 电池（只看本机系统电池）
                let scope = std::fs::read_to_string(path.join("scope"))
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase();
                if scope == "device" {
                    continue;
                }
                if let Ok(cap) = std::fs::read_to_string(path.join("capacity")) {
                    if let Ok(v) = cap.trim().parse::<u8>() {
                        battery_pct = Some(v.min(100));
                    }
                }
                let st = std::fs::read_to_string(path.join("status"))
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase();
                if matches!(st.as_str(), "charging" | "full" | "not charging") {
                    charging_status = true;
                }
            }
            "mains" | "usb" => {
                if let Ok(on) = std::fs::read_to_string(path.join("online")) {
                    if on.trim() == "1" {
                        ac_online = Some(true);
                    } else if ac_online.is_none() {
                        ac_online = Some(false);
                    }
                }
            }
            _ => {}
        }
    }
    let charging = ac_online.unwrap_or(if battery_pct.is_some() {
        charging_status
    } else {
        true
    });
    (battery_pct, charging)
}

/// 检测锁屏状态（Ubuntu GNOME / Freedesktop ScreenSaver D-Bus）。
pub fn screen_locked() -> bool {
    static CACHE: std::sync::Mutex<Option<(Instant, bool)>> = std::sync::Mutex::new(None);
    if let Ok(guard) = CACHE.lock() {
        if let Some((at, val)) = *guard {
            if at.elapsed() < Duration::from_secs(2) {
                return val;
            }
        }
    }
    let locked = (|| -> Option<bool> {
        let conn = zbus::blocking::Connection::session().ok()?;
        for (dest, path, iface) in [
            (
                "org.gnome.ScreenSaver",
                "/org/gnome/ScreenSaver",
                "org.gnome.ScreenSaver",
            ),
            (
                "org.freedesktop.ScreenSaver",
                "/org/freedesktop/ScreenSaver",
                "org.freedesktop.ScreenSaver",
            ),
        ] {
            if let Ok(reply) = conn.call_method(Some(dest), path, Some(iface), "GetActive", &()) {
                if let Ok(active) = reply.body().deserialize::<bool>() {
                    return Some(active);
                }
            }
        }
        None
    })()
    .unwrap_or(false);
    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some((Instant::now(), locked));
    }
    locked
}

/// 返回用户距上次键鼠输入的空闲秒数（优先 GNOME Mutter IdleMonitor，支持 Wayland & Xorg；回退 XScreenSaver）。
pub fn idle_seconds() -> f64 {
    static CACHE: std::sync::Mutex<Option<(Instant, f64)>> = std::sync::Mutex::new(None);
    if let Ok(guard) = CACHE.lock() {
        if let Some((at, val)) = *guard {
            if at.elapsed() < Duration::from_secs(1) {
                return val;
            }
        }
    }
    let secs = (|| -> Option<f64> {
        if let Ok(conn) = zbus::blocking::Connection::session() {
            if let Ok(reply) = conn.call_method(
                Some("org.gnome.Mutter.IdleMonitor"),
                "/org/gnome/Mutter/IdleMonitor/Core",
                Some("org.gnome.Mutter.IdleMonitor"),
                "GetIdletime",
                &(),
            ) {
                if let Ok(ms) = reply.body().deserialize::<u64>() {
                    return Some(ms as f64 / 1000.0);
                }
            }
        }
        crate::linux_x11::screensaver_idle_ms().map(|ms| ms as f64 / 1000.0)
    })()
    .unwrap_or(0.0);
    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some((Instant::now(), secs));
    }
    secs
}

pub fn fullscreen() -> Option<Bounds> {
    let info = crate::linux_x11::active_window_info()?;
    if info.pid == std::process::id() {
        return None;
    }
    if info.fullscreen {
        return Some(info.bounds);
    }
    for d in crate::display_layout::connected() {
        let b = d.bounds;
        if info.bounds.left <= b.left
            && info.bounds.top <= b.top
            && info.bounds.right >= b.right
            && info.bounds.bottom >= b.bottom
        {
            return Some(b);
        }
    }
    None
}

pub(crate) fn avoidance_windows() -> Result<Vec<crate::avoidance::Candidate>, String> {
    crate::linux_x11::enumerate_desktop_windows()
}

// ---------------- 文件选择器、打开与文件管理器定位 ----------------

#[derive(Debug)]
pub struct PickerError(String);
impl PickerError {
    pub fn code(&self) -> &str {
        &self.0
    }
}

pub fn pick_files() -> Result<Vec<PathBuf>, PickerError> {
    pick_files_for("选择文件", true)
}

pub fn pick_files_for(title: &str, multiple: bool) -> Result<Vec<PathBuf>, PickerError> {
    let mut cmd = Command::new("zenity");
    cmd.args(["--file-selection", "--title", title, "--separator=\n"]);
    if multiple {
        cmd.arg("--multiple");
    }
    if let Ok(out) = cmd.stdin(Stdio::null()).stderr(Stdio::null()).output() {
        if out.status.success() {
            let paths = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect();
            return Ok(paths);
        }
        if out.status.code() == Some(1) {
            return Ok(Vec::new()); // 用户取消
        }
    }
    let mut kd = Command::new("kdialog");
    kd.args(["--title", title, "--getopenfilename"]);
    if multiple {
        kd.args(["--multiple", "--separate-output"]);
    }
    if let Ok(out) = kd.stdin(Stdio::null()).stderr(Stdio::null()).output() {
        if out.status.success() {
            let paths = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect();
            return Ok(paths);
        }
        return Ok(Vec::new());
    }
    Err(PickerError("未安装 zenity 或 kdialog 文件选择器".into()))
}

pub fn open_path(p: &Path) -> Result<(), String> {
    let mut cmd = Command::new("xdg-open");
    cmd.arg(p);
    crate::child_process::spawn(&mut cmd)
        .map(|_| ())
        .map_err(|e| format!("无法调用 xdg-open 打开：{} ({e})", p.display()))
}

pub fn reveal_path(p: &Path) {
    let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if let Ok(url) = url::Url::from_file_path(&abs) {
        let uri = url.to_string();
        if let Ok(conn) = zbus::blocking::Connection::session() {
            let uris = vec![uri.as_str()];
            if conn
                .call_method(
                    Some("org.freedesktop.FileManager1"),
                    "/org/freedesktop/FileManager1",
                    Some("org.freedesktop.FileManager1"),
                    "ShowItems",
                    &(uris, ""),
                )
                .is_ok()
            {
                return;
            }
        }
    }
    let target = if abs.is_dir() {
        abs.as_path()
    } else {
        abs.parent().unwrap_or(abs.as_path())
    };
    let _ = open_path(target);
}

// ---------------- 桌面通知监听（D-Bus Freedesktop Notifications Monitor） ----------------

pub enum Incoming {
    Revoked,
    Status(String),
    Message(String, String, String, Option<crate::app::Unread>),
}

pub struct Notifications {
    rx: Receiver<Incoming>,
}

impl Notifications {
    pub fn try_recv(&self) -> Result<Incoming, mpsc::TryRecvError> {
        self.rx.try_recv()
    }
}

pub fn connect_with_settings(
    ctx: eframe::egui::Context,
    settings: &crate::model::Settings,
) -> Result<Notifications, PickerError> {
    let qq_only = settings.qq_only;
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("daozai-dbus-notify-monitor".into())
        .spawn(move || {
            run_dbus_notify_monitor(tx, ctx, qq_only);
        })
        .map_err(|e| PickerError(e.to_string()))?;
    Ok(Notifications { rx })
}

fn run_dbus_notify_monitor(
    tx: mpsc::Sender<Incoming>,
    ctx: eframe::egui::Context,
    qq_only: bool,
) {
    // 尝试用独立 Session Bus 连接启用 BecomeMonitor 监听所有桌面通知；失败时只上报友好状态
    let conn = match zbus::blocking::Connection::session() {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(Incoming::Status(format!("无法连接 D-Bus 会话总线：{e}")));
            ctx.request_repaint();
            return;
        }
    };
    let rules = vec!["type='method_call',interface='org.freedesktop.Notifications',member='Notify'"];
    if conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus.Monitoring"),
            "BecomeMonitor",
            &(rules, 0u32),
        )
        .is_err()
    {
        let _ = tx.send(Incoming::Status(
            "当前桌面 D-Bus 未开放通知监听权限".into(),
        ));
        ctx.request_repaint();
        return;
    }
    let _ = tx.send(Incoming::Status(if qq_only {
        "已连接 Linux 桌面通知（仅监听 QQ）".into()
    } else {
        "已连接 Linux 桌面通知".into()
    }));
    ctx.request_repaint();

    let iter = zbus::blocking::MessageIterator::from(&conn);
    for msg in iter.flatten() {
        let header = msg.header();
        if header.member().map(|m| m.as_str()) != Some("Notify") {
            continue;
        }
        let body = msg.body();
        let Ok((app_name, _replaces_id, _icon, summary, text, _actions, hints, _timeout)): Result<
            (
                String,
                u32,
                String,
                String,
                String,
                Vec<String>,
                HashMap<String, zbus::zvariant::OwnedValue>,
                i32,
            ),
            _,
        > = body.deserialize()
        else {
            continue;
        };
        if app_name == "岛仔" || app_name.eq_ignore_ascii_case("daozai") {
            continue;
        }
        let desktop_entry = hints
            .get("desktop-entry")
            .and_then(|v| <&str>::try_from(v).ok())
            .unwrap_or("")
            .to_string();
        let app_id = if desktop_entry.is_empty() {
            app_name.clone()
        } else {
            desktop_entry
        };
        let lower = format!("{} {}", app_name, app_id).to_ascii_lowercase();
        let is_qq = lower.contains("qq") || lower.contains("tencent-qq");
        if qq_only && !is_qq {
            continue;
        }
        let combined = if summary.is_empty() {
            text
        } else if text.is_empty() {
            summary
        } else {
            format!("{summary}\n{text}")
        };
        if tx
            .send(Incoming::Message(app_name, app_id, combined, None))
            .is_err()
        {
            break;
        }
        ctx.request_repaint();
    }
}
