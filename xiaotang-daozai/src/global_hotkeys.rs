//! Windows 全局快捷键管理：支持从任意窗口一键唤起「岛仔设置」与「AI 对话」。

use std::sync::{
    atomic::{AtomicU32, Ordering},
    mpsc, Arc, Mutex,
};

use eframe::egui;

pub const DEFAULT_HOTKEY_SETTINGS: &str = "Alt+Shift+S";
pub const DEFAULT_HOTKEY_CHAT: &str = "Alt+Shift+A";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyAction {
    OpenSettings,
    OpenChat,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HotkeyStatus {
    pub settings_ok: Option<bool>,
    pub settings_err: String,
    pub chat_ok: Option<bool>,
    pub chat_err: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HotkeyConfig {
    enabled: bool,
    open_settings: String,
    open_chat: String,
}

pub enum CaptureResult {
    None,
    Cancelled,
    Captured(String),
}

pub struct GlobalHotkeyManager {
    last_cfg: Option<HotkeyConfig>,
    pub recording: Option<HotkeyAction>,
    status: Arc<Mutex<HotkeyStatus>>,
    action_rx: mpsc::Receiver<HotkeyAction>,
    update_tx: mpsc::Sender<HotkeyConfig>,
    worker_tid: Arc<AtomicU32>,
    ctx_slot: Arc<Mutex<Option<egui::Context>>>,
}

impl Default for GlobalHotkeyManager {
    fn default() -> Self {
        Self::new()
    }
}

impl GlobalHotkeyManager {
    pub fn new() -> Self {
        let status = Arc::new(Mutex::new(HotkeyStatus::default()));
        let (action_tx, action_rx) = mpsc::channel();
        let (update_tx, update_rx) = mpsc::channel::<HotkeyConfig>();
        let worker_tid = Arc::new(AtomicU32::new(0));
        let ctx_slot: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));

        #[cfg(windows)]
        {
            let st = status.clone();
            let tid_arc = worker_tid.clone();
            let ctx_arc = ctx_slot.clone();
            let _ = std::thread::Builder::new()
                .name("daozai-global-hotkeys".into())
                .spawn(move || {
                    win32::run_hotkey_loop(st, action_tx, update_rx, tid_arc, ctx_arc);
                });
        }
        #[cfg(not(windows))]
        {
            let _ = (action_tx, update_rx);
        }

        Self {
            last_cfg: None,
            recording: None,
            status,
            action_rx,
            update_tx,
            worker_tid,
            ctx_slot,
        }
    }

    pub fn status(&self) -> HotkeyStatus {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// 同步配置到全局热键线程，并取出本帧触发的动作列表。
    pub fn sync_and_poll(
        &mut self,
        ctx: &egui::Context,
        enabled: bool,
        open_settings: &str,
        open_chat: &str,
    ) -> Vec<HotkeyAction> {
        if let Ok(mut slot) = self.ctx_slot.lock() {
            if slot.is_none() {
                *slot = Some(ctx.clone());
            }
        }
        // 正在录键时暂时注销系统全局热键，避免录制已有快捷键时被系统直接拦截触发
        let effective_enabled = enabled && self.recording.is_none();
        let cfg = HotkeyConfig {
            enabled: effective_enabled,
            open_settings: open_settings.trim().to_string(),
            open_chat: open_chat.trim().to_string(),
        };
        if self.last_cfg.as_ref() != Some(&cfg) {
            let tid = self.worker_tid.load(Ordering::Acquire);
            // 等到后台线程就绪（已拿到线程 ID）再发配置，避免首次唤醒丢失
            if cfg!(not(windows)) || tid != 0 {
                self.last_cfg = Some(cfg.clone());
                let _ = self.update_tx.send(cfg);
                #[cfg(windows)]
                win32::wake_thread(tid);
            }
        }

        let mut actions = Vec::new();
        while let Ok(act) = self.action_rx.try_recv() {
            actions.push(act);
        }
        actions
    }
}

/// 将 `"Alt+Shift+A"` 拆分为用于键帽展示的标签列表。
pub fn split_hotkey_tokens(spec: &str) -> Vec<String> {
    spec.split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// 在设置页录制快捷键：支持 Esc 取消，需至少包含一个修饰键（或单独 F1..=F12）。
pub fn capture_egui_hotkey(ctx: &egui::Context) -> CaptureResult {
    let mut result = CaptureResult::None;
    ctx.input(|i| {
        if i.key_pressed(egui::Key::Escape) {
            result = CaptureResult::Cancelled;
            return;
        }
        let m = i.modifiers;
        let has_mod = m.ctrl || m.alt || m.shift || m.command;
        for ev in &i.events {
            if let egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                ..
            } = ev
            {
                let Some(key_name) = egui_key_to_name(*key) else {
                    continue;
                };
                let is_fn_key = matches!(
                    key,
                    egui::Key::F1
                        | egui::Key::F2
                        | egui::Key::F3
                        | egui::Key::F4
                        | egui::Key::F5
                        | egui::Key::F6
                        | egui::Key::F7
                        | egui::Key::F8
                        | egui::Key::F9
                        | egui::Key::F10
                        | egui::Key::F11
                        | egui::Key::F12
                );
                if !has_mod && !is_fn_key {
                    continue;
                }
                let mut parts: Vec<&str> = Vec::new();
                if m.ctrl {
                    parts.push("Ctrl");
                }
                if m.alt {
                    parts.push("Alt");
                }
                if m.shift {
                    parts.push("Shift");
                }
                if m.mac_cmd || (m.command && !m.ctrl) {
                    parts.push("Win");
                }
                parts.push(key_name);
                result = CaptureResult::Captured(parts.join("+"));
                break;
            }
        }
    });
    result
}

fn egui_key_to_name(key: egui::Key) -> Option<&'static str> {
    use egui::Key::*;
    Some(match key {
        A => "A",
        B => "B",
        C => "C",
        D => "D",
        E => "E",
        F => "F",
        G => "G",
        H => "H",
        I => "I",
        J => "J",
        K => "K",
        L => "L",
        M => "M",
        N => "N",
        O => "O",
        P => "P",
        Q => "Q",
        R => "R",
        S => "S",
        T => "T",
        U => "U",
        V => "V",
        W => "W",
        X => "X",
        Y => "Y",
        Z => "Z",
        Num0 => "0",
        Num1 => "1",
        Num2 => "2",
        Num3 => "3",
        Num4 => "4",
        Num5 => "5",
        Num6 => "6",
        Num7 => "7",
        Num8 => "8",
        Num9 => "9",
        F1 => "F1",
        F2 => "F2",
        F3 => "F3",
        F4 => "F4",
        F5 => "F5",
        F6 => "F6",
        F7 => "F7",
        F8 => "F8",
        F9 => "F9",
        F10 => "F10",
        F11 => "F11",
        F12 => "F12",
        Space => "Space",
        Tab => "Tab",
        Backtick => "`",
        Minus => "-",
        Equals => "=",
        OpenBracket => "[",
        CloseBracket => "]",
        Semicolon => ";",
        Quote => "'",
        Comma => ",",
        Period => ".",
        Slash => "/",
        _ => return None,
    })
}

/// 将 `"Alt+Shift+A"` 解析为 Win32 `(modifiers, vk)`（含 `MOD_NOREPEAT`）。
pub fn parse_hotkey(spec: &str) -> Option<(u32, u32)> {
    const MOD_ALT: u32 = 0x0001;
    const MOD_CONTROL: u32 = 0x0002;
    const MOD_SHIFT: u32 = 0x0004;
    const MOD_WIN: u32 = 0x0008;
    const MOD_NOREPEAT: u32 = 0x4000;

    let mut mods: u32 = 0;
    let mut vk: Option<u32> = None;
    for raw in spec.split('+') {
        let tok = raw.trim();
        if tok.is_empty() {
            continue;
        }
        match tok.to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" => mods |= MOD_CONTROL,
            "ALT" => mods |= MOD_ALT,
            "SHIFT" => mods |= MOD_SHIFT,
            "WIN" | "SUPER" | "META" => mods |= MOD_WIN,
            other => {
                vk = parse_vk(other);
            }
        }
    }
    let vk = vk?;
    let is_fn = (0x70..=0x7B).contains(&vk);
    if mods == 0 && !is_fn {
        return None;
    }
    Some((mods | MOD_NOREPEAT, vk))
}

fn parse_vk(tok: &str) -> Option<u32> {
    if tok.len() == 1 {
        let b = tok.as_bytes()[0];
        if b.is_ascii_uppercase() || b.is_ascii_digit() {
            return Some(b as u32);
        }
        return match b {
            b'`' => Some(0xC0),
            b'-' => Some(0xBD),
            b'=' => Some(0xBB),
            b'[' => Some(0xDB),
            b']' => Some(0xDD),
            b';' => Some(0xBA),
            b'\'' => Some(0xDE),
            b',' => Some(0xBC),
            b'.' => Some(0xBE),
            b'/' => Some(0xBF),
            _ => None,
        };
    }
    Some(match tok {
        "SPACE" => 0x20,
        "TAB" => 0x09,
        "F1" => 0x70,
        "F2" => 0x71,
        "F3" => 0x72,
        "F4" => 0x73,
        "F5" => 0x74,
        "F6" => 0x75,
        "F7" => 0x76,
        "F8" => 0x77,
        "F9" => 0x78,
        "F10" => 0x79,
        "F11" => 0x7A,
        "F12" => 0x7B,
        _ => return None,
    })
}

#[cfg(windows)]
mod win32 {
    use super::*;

    const ID_SETTINGS: i32 = 0x5101;
    const ID_CHAT: i32 = 0x5102;
    const WM_HOTKEY: u32 = 0x0312;
    const WM_APP_RELOAD: u32 = 0x8000 + 17;

    #[repr(C)]
    #[derive(Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Msg {
        hwnd: *mut std::ffi::c_void,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
        lprivate: u32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterHotKey(hwnd: *mut std::ffi::c_void, id: i32, fs_modifiers: u32, vk: u32) -> i32;
        fn UnregisterHotKey(hwnd: *mut std::ffi::c_void, id: i32) -> i32;
        fn PeekMessageW(msg: *mut Msg, hwnd: *mut std::ffi::c_void, min: u32, max: u32, remove: u32) -> i32;
        fn GetMessageW(msg: *mut Msg, hwnd: *mut std::ffi::c_void, min: u32, max: u32) -> i32;
        fn PostThreadMessageW(tid: u32, msg: u32, wparam: usize, lparam: isize) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    pub fn wake_thread(tid: u32) {
        if tid != 0 {
            unsafe {
                PostThreadMessageW(tid, WM_APP_RELOAD, 0, 0);
            }
        }
    }

    fn apply_config(cfg: &HotkeyConfig, status: &Arc<Mutex<HotkeyStatus>>) {
        unsafe {
            UnregisterHotKey(std::ptr::null_mut(), ID_SETTINGS);
            UnregisterHotKey(std::ptr::null_mut(), ID_CHAT);
        }
        let mut next = HotkeyStatus::default();
        if cfg.enabled {
            if !cfg.open_settings.is_empty() {
                match parse_hotkey(&cfg.open_settings) {
                    Some((mods, vk)) => {
                        let ok = unsafe { RegisterHotKey(std::ptr::null_mut(), ID_SETTINGS, mods, vk) != 0 };
                        next.settings_ok = Some(ok);
                        if !ok {
                            next.settings_err = "已被其他程序占用".into();
                        }
                    }
                    None => {
                        next.settings_ok = Some(false);
                        next.settings_err = "快捷键格式无效".into();
                    }
                }
            }
            if !cfg.open_chat.is_empty() {
                if cfg.open_chat.eq_ignore_ascii_case(&cfg.open_settings) {
                    next.chat_ok = Some(false);
                    next.chat_err = "与「打开设置」快捷键重复".into();
                } else {
                    match parse_hotkey(&cfg.open_chat) {
                        Some((mods, vk)) => {
                            let ok = unsafe { RegisterHotKey(std::ptr::null_mut(), ID_CHAT, mods, vk) != 0 };
                            next.chat_ok = Some(ok);
                            if !ok {
                                next.chat_err = "已被其他程序占用".into();
                            }
                        }
                        None => {
                            next.chat_ok = Some(false);
                            next.chat_err = "快捷键格式无效".into();
                        }
                    }
                }
            }
        }
        if let Ok(mut st) = status.lock() {
            *st = next;
        }
    }

    pub fn run_hotkey_loop(
        status: Arc<Mutex<HotkeyStatus>>,
        action_tx: mpsc::Sender<HotkeyAction>,
        update_rx: mpsc::Receiver<HotkeyConfig>,
        worker_tid: Arc<AtomicU32>,
        ctx_slot: Arc<Mutex<Option<egui::Context>>>,
    ) {
        // 先调用一次 PeekMessageW 创建线程消息队列，再发布线程 ID，防止 PostThreadMessageW 失败
        let mut msg = Msg::default();
        unsafe {
            PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, 0);
            let tid = GetCurrentThreadId();
            worker_tid.store(tid, Ordering::Release);
        }

        loop {
            while let Ok(cfg) = update_rx.try_recv() {
                apply_config(&cfg, &status);
                if let Ok(guard) = ctx_slot.lock() {
                    if let Some(ctx) = guard.as_ref() {
                        ctx.request_repaint();
                    }
                }
            }

            let ret = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
            if ret <= 0 {
                break;
            }
            if msg.message == WM_HOTKEY {
                let id = msg.wparam as i32;
                let act = if id == ID_SETTINGS {
                    Some(HotkeyAction::OpenSettings)
                } else if id == ID_CHAT {
                    Some(HotkeyAction::OpenChat)
                } else {
                    None
                };
                if let Some(act) = act {
                    let _ = action_tx.send(act);
                    if let Ok(guard) = ctx_slot.lock() {
                        if let Some(ctx) = guard.as_ref() {
                            ctx.request_repaint();
                        }
                    }
                }
            }
        }

        unsafe {
            UnregisterHotKey(std::ptr::null_mut(), ID_SETTINGS);
            UnregisterHotKey(std::ptr::null_mut(), ID_CHAT);
        }
    }
}
