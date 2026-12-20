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
        #[cfg(target_os = "linux")]
        {
            let st = status.clone();
            let ctx_arc = ctx_slot.clone();
            let _ = std::thread::Builder::new()
                .name("daozai-global-hotkeys".into())
                .spawn(move || {
                    x11_hotkeys::run_hotkey_loop(st, action_tx, update_rx, ctx_arc);
                });
        }
        #[cfg(not(any(windows, target_os = "linux")))]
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
                    parts.push(if cfg!(target_os = "linux") { "Super" } else { "Win" });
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

#[cfg(target_os = "linux")]
mod x11_hotkeys {
    use super::*;
    use std::time::Duration;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, GrabMode, ModMask};
    use x11rb::protocol::Event as XEvent;
    use x11rb::rust_connection::RustConnection;

    const MOD_ALT: u32 = 0x0001;
    const MOD_CONTROL: u32 = 0x0002;
    const MOD_SHIFT: u32 = 0x0004;
    const MOD_WIN: u32 = 0x0008;

    #[derive(Clone, Copy)]
    struct Binding {
        action: HotkeyAction,
        keycode: u8,
        mods: u16,
    }

    fn vk_to_keysym(vk: u32) -> Option<u32> {
        match vk {
            0x41..=0x5A => Some(vk + 0x20), // 'a'..='z'
            0x30..=0x39 => Some(vk),        // '0'..='9'
            0x20 => Some(0x0020),           // Space
            0x09 => Some(0xFF09),           // Tab
            0x70..=0x7B => Some(0xFFBE + (vk - 0x70)), // F1..F12
            0xC0 => Some(b'`' as u32),
            0xBD => Some(b'-' as u32),
            0xBB => Some(b'=' as u32),
            0xDB => Some(b'[' as u32),
            0xDD => Some(b']' as u32),
            0xBA => Some(b';' as u32),
            0xDE => Some(b'\'' as u32),
            0xBC => Some(b',' as u32),
            0xBE => Some(b'.' as u32),
            0xBF => Some(b'/' as u32),
            _ => None,
        }
    }

    fn keysym_to_keycode(conn: &RustConnection, target: u32) -> Option<u8> {
        let min_kc = conn.setup().min_keycode;
        let max_kc = conn.setup().max_keycode;
        let count = max_kc.saturating_sub(min_kc).saturating_add(1);
        let reply = conn.get_keyboard_mapping(min_kc, count).ok()?.reply().ok()?;
        let per = reply.keysyms_per_keycode as usize;
        if per == 0 {
            return None;
        }
        for (idx, chunk) in reply.keysyms.chunks(per).enumerate() {
            if chunk.iter().take(2).any(|&ks| ks == target) {
                return Some(min_kc.saturating_add(idx as u8));
            }
        }
        None
    }

    fn mods_to_x11(mods: u32) -> u16 {
        let mut mask = 0u16;
        if (mods & MOD_SHIFT) != 0 {
            mask |= u16::from(ModMask::SHIFT);
        }
        if (mods & MOD_CONTROL) != 0 {
            mask |= u16::from(ModMask::CONTROL);
        }
        if (mods & MOD_ALT) != 0 {
            mask |= u16::from(ModMask::M1);
        }
        if (mods & MOD_WIN) != 0 {
            mask |= u16::from(ModMask::M4);
        }
        mask
    }

    fn lock_variants(base: u16) -> [u16; 4] {
        let caps = u16::from(ModMask::LOCK);
        let num = u16::from(ModMask::M2);
        [base, base | caps, base | num, base | caps | num]
    }

    fn ungrab_all(conn: &RustConnection, root: u32, bindings: &mut Vec<Binding>) {
        for b in bindings.drain(..) {
            for m in lock_variants(b.mods) {
                let _ = conn.ungrab_key(b.keycode, root, ModMask::from(m));
            }
        }
        let _ = conn.flush();
    }

    fn try_grab(conn: &RustConnection, root: u32, spec: &str, action: HotkeyAction) -> Result<Option<Binding>, String> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let Some((mods, vk)) = parse_hotkey(trimmed) else {
            return Err("快捷键格式无效（需包含修饰键或 F1-F12）".into());
        };
        let Some(keysym) = vk_to_keysym(vk) else {
            return Err("暂不支持该按键映射".into());
        };
        let Some(keycode) = keysym_to_keycode(conn, keysym) else {
            return Err("当前键盘布局未找到对应键码".into());
        };
        let xmods = mods_to_x11(mods);
        for m in lock_variants(xmods) {
            if conn
                .grab_key(false, root, ModMask::from(m), keycode, GrabMode::ASYNC, GrabMode::ASYNC)
                .ok()
                .and_then(|c| c.check().ok())
                .is_none()
            {
                for m2 in lock_variants(xmods) {
                    let _ = conn.ungrab_key(keycode, root, ModMask::from(m2));
                }
                let _ = conn.flush();
                return Err("该快捷键已被系统或其他程序占用".into());
            }
        }
        let _ = conn.flush();
        Ok(Some(Binding { action, keycode, mods: xmods }))
    }

    pub fn run_hotkey_loop(
        status: Arc<Mutex<HotkeyStatus>>,
        action_tx: mpsc::Sender<HotkeyAction>,
        update_rx: mpsc::Receiver<HotkeyConfig>,
        ctx_slot: Arc<Mutex<Option<egui::Context>>>,
    ) {
        let conn_res = std::env::var_os("DISPLAY").and_then(|_| RustConnection::connect(None).ok());
        let Some((conn, screen_num)) = conn_res else {
            while let Ok(cfg) = update_rx.recv() {
                let mut st = HotkeyStatus::default();
                if cfg.enabled {
                    let msg = "当前为纯 Wayland 会话，X11 全局快捷键暂不可用".to_string();
                    if !cfg.open_settings.is_empty() {
                        st.settings_ok = Some(false);
                        st.settings_err = msg.clone();
                    }
                    if !cfg.open_chat.is_empty() {
                        st.chat_ok = Some(false);
                        st.chat_err = msg;
                    }
                }
                if let Ok(mut guard) = status.lock() {
                    *guard = st;
                }
                if let Ok(guard) = ctx_slot.lock() {
                    if let Some(ctx) = guard.as_ref() {
                        ctx.request_repaint();
                    }
                }
            }
            return;
        };

        let root = conn.setup().roots[screen_num].root;
        let mut bindings: Vec<Binding> = Vec::new();
        let clean_mask = u16::from(ModMask::SHIFT)
            | u16::from(ModMask::CONTROL)
            | u16::from(ModMask::M1)
            | u16::from(ModMask::M4);

        loop {
            while let Ok(cfg) = update_rx.try_recv() {
                ungrab_all(&conn, root, &mut bindings);
                let mut st = HotkeyStatus::default();
                if cfg.enabled {
                    match try_grab(&conn, root, &cfg.open_settings, HotkeyAction::OpenSettings) {
                        Ok(Some(b)) => {
                            bindings.push(b);
                            st.settings_ok = Some(true);
                        }
                        Ok(None) => {}
                        Err(e) => {
                            st.settings_ok = Some(false);
                            st.settings_err = e;
                        }
                    }
                    match try_grab(&conn, root, &cfg.open_chat, HotkeyAction::OpenChat) {
                        Ok(Some(b)) => {
                            bindings.push(b);
                            st.chat_ok = Some(true);
                        }
                        Ok(None) => {}
                        Err(e) => {
                            st.chat_ok = Some(false);
                            st.chat_err = e;
                        }
                    }
                }
                if let Ok(mut guard) = status.lock() {
                    *guard = st;
                }
                if let Ok(guard) = ctx_slot.lock() {
                    if let Some(ctx) = guard.as_ref() {
                        ctx.request_repaint();
                    }
                }
            }

            loop {
                match conn.poll_for_event() {
                    Ok(Some(XEvent::KeyPress(ev))) => {
                        let ev_mods = u16::from(ev.state) & clean_mask;
                        if let Some(b) = bindings
                            .iter()
                            .find(|b| b.keycode == ev.detail && b.mods == ev_mods)
                        {
                            let _ = action_tx.send(b.action);
                            if let Ok(guard) = ctx_slot.lock() {
                                if let Some(ctx) = guard.as_ref() {
                                    ctx.request_repaint();
                                }
                            }
                        }
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(_) => {
                        ungrab_all(&conn, root, &mut bindings);
                        return;
                    }
                }
            }

            std::thread::sleep(Duration::from_millis(25));
        }
    }
}
