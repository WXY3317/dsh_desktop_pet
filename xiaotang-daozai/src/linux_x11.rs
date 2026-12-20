//! Ubuntu 24.04 / Linux X11 (Xorg & XWayland) 原生窗口、显示器、输入穿透与窗口检测支持。
//!
//! 全部基于纯 Rust `x11rb` 直连 X11 Socket；在纯 Wayland（无 `$DISPLAY`）环境下自动静默降级，不 panic。

#![cfg(target_os = "linux")]

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as RandrExt;
use x11rb::protocol::screensaver::ConnectionExt as ScreenSaverExt;
use x11rb::protocol::shape::{ConnectionExt as ShapeExt, SK, SO};
use x11rb::protocol::xkb::ConnectionExt as XkbExt;
use x11rb::protocol::xproto::{
    self, Atom, AtomEnum, ClientMessageEvent, ClipOrdering, ConfigureWindowAux, ConnectionExt,
    PropMode, Rectangle, Window,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as WrapperExt;

use crate::display_layout::{Bounds, Display};

struct SharedConn {
    conn: RustConnection,
    screen_num: usize,
    xkb_ready: bool,
    shape_ready: bool,
}

impl SharedConn {
    fn open() -> Option<Self> {
        if std::env::var_os("DISPLAY").is_none() {
            return None;
        }
        let (conn, screen_num) = RustConnection::connect(None).ok()?;
        let xkb_ready = conn
            .xkb_use_extension(1, 0)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some_and(|r| r.supported);
        let shape_ready = conn
            .shape_query_version()
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some();
        Some(Self {
            conn,
            screen_num,
            xkb_ready,
            shape_ready,
        })
    }

    fn root(&self) -> Window {
        self.conn.setup().roots[self.screen_num].root
    }

    fn atom(&self, name: &str) -> Option<Atom> {
        self.conn
            .intern_atom(false, name.as_bytes())
            .ok()?
            .reply()
            .ok()
            .map(|r| r.atom)
            .filter(|&a| a != 0)
    }
}

fn with_conn<T>(f: impl FnOnce(&mut SharedConn) -> Option<T>) -> Option<T> {
    static CELL: OnceLock<Mutex<Option<SharedConn>>> = OnceLock::new();
    let mutex = CELL.get_or_init(|| Mutex::new(SharedConn::open()));
    let mut guard = mutex.lock().ok()?;
    if guard.is_none() {
        *guard = SharedConn::open();
    }
    let conn = guard.as_mut()?;
    let res = f(conn);
    res
}

pub fn available() -> bool {
    with_conn(|_| Some(())).is_some()
}

fn read_u32_prop(conn: &RustConnection, win: Window, prop: Atom) -> Vec<u32> {
    conn.get_property(false, win, prop, AtomEnum::ANY, 0, 1024)
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|r| r.value32().map(|it| it.collect()))
        .unwrap_or_default()
}

fn read_string_prop(conn: &RustConnection, win: Window, prop: Atom) -> Option<String> {
    let reply = conn
        .get_property(false, win, prop, AtomEnum::ANY, 0, 4096)
        .ok()?
        .reply()
        .ok()?;
    if reply.value.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&reply.value).trim_end_matches('\0').to_string())
}

fn read_window_title(sc: &SharedConn, win: Window) -> String {
    if let Some(atom) = sc.atom("_NET_WM_NAME") {
        if let Some(s) = read_string_prop(&sc.conn, win, atom) {
            if !s.is_empty() {
                return s;
            }
        }
    }
    read_string_prop(&sc.conn, win, AtomEnum::WM_NAME.into()).unwrap_or_default()
}

fn read_window_pid(sc: &SharedConn, win: Window) -> Option<u32> {
    let atom = sc.atom("_NET_WM_PID")?;
    read_u32_prop(&sc.conn, win, atom).first().copied().filter(|&p| p > 0)
}

fn read_window_class(sc: &SharedConn, win: Window) -> String {
    read_string_prop(&sc.conn, win, AtomEnum::WM_CLASS.into())
        .map(|s| s.replace('\0', " "))
        .unwrap_or_default()
}

fn read_xft_dpi(sc: &SharedConn) -> u32 {
    if let Some(rm) = read_string_prop(&sc.conn, sc.root(), AtomEnum::RESOURCE_MANAGER.into()) {
        for line in rm.lines() {
            if let Some(rest) = line.strip_prefix("Xft.dpi:") {
                if let Ok(val) = rest.trim().parse::<f32>() {
                    if val.is_finite() && (48.0..=480.0).contains(&val) {
                        return val.round() as u32;
                    }
                }
            }
        }
    }
    if let Ok(scale) = std::env::var("GDK_SCALE") {
        if let Ok(v) = scale.trim().parse::<f32>() {
            if v.is_finite() && (0.5..=4.0).contains(&v) {
                return (96.0 * v).round() as u32;
            }
        }
    }
    96
}

fn read_net_workarea(sc: &SharedConn) -> Option<Bounds> {
    let atom = sc.atom("_NET_WORKAREA")?;
    let vals = read_u32_prop(&sc.conn, sc.root(), atom);
    if vals.len() < 4 {
        return None;
    }
    let x = vals[0] as i32;
    let y = vals[1] as i32;
    let w = vals[2] as i32;
    let h = vals[3] as i32;
    if w <= 0 || h <= 0 {
        return None;
    }
    Some(Bounds {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    })
}

fn apply_struts_to_work(sc: &SharedConn, screen_w: i32, screen_h: i32, bounds: Bounds, mut work: Bounds) -> Bounds {
    let Some(client_list_atom) = sc.atom("_NET_CLIENT_LIST") else {
        return work;
    };
    let Some(strut_partial_atom) = sc.atom("_NET_WM_STRUT_PARTIAL") else {
        return work;
    };
    let clients = read_u32_prop(&sc.conn, sc.root(), client_list_atom);
    for win in clients {
        let s = read_u32_prop(&sc.conn, win, strut_partial_atom);
        if s.len() < 12 {
            continue;
        }
        let left = s[0] as i32;
        let right = s[1] as i32;
        let top = s[2] as i32;
        let bottom = s[3] as i32;
        let left_y1 = s[4] as i32;
        let left_y2 = s[5] as i32;
        let right_y1 = s[6] as i32;
        let right_y2 = s[7] as i32;
        let top_x1 = s[8] as i32;
        let top_x2 = s[9] as i32;
        let bottom_x1 = s[10] as i32;
        let bottom_x2 = s[11] as i32;

        if top > 0 && top_x2 >= bounds.left && top_x1 <= bounds.right && top > bounds.top && top < bounds.bottom {
            work.top = work.top.max(top);
        }
        if bottom > 0 && bottom_x2 >= bounds.left && bottom_x1 <= bounds.right {
            let edge = screen_h - bottom;
            if edge > bounds.top && edge < bounds.bottom {
                work.bottom = work.bottom.min(edge);
            }
        }
        if left > 0 && left_y2 >= bounds.top && left_y1 <= bounds.bottom && left > bounds.left && left < bounds.right {
            work.left = work.left.max(left);
        }
        if right > 0 && right_y2 >= bounds.top && right_y1 <= bounds.bottom {
            let edge = screen_w - right;
            if edge > bounds.left && edge < bounds.right {
                work.right = work.right.min(edge);
            }
        }
    }
    if work.right <= work.left || work.bottom <= work.top {
        bounds
    } else {
        work
    }
}

/// 通过 XRandR + EWMH 枚举当前所有已连接显示器（含主屏、物理边界、避开 GNOME 顶栏/Dock 的工作区、DPI）。
pub fn connected_displays() -> Vec<Display> {
    with_conn(|sc| {
        let root = sc.root();
        let screen = &sc.conn.setup().roots[sc.screen_num];
        let screen_w = screen.width_in_pixels as i32;
        let screen_h = screen.height_in_pixels as i32;
        let dpi = read_xft_dpi(sc);
        let global_work = read_net_workarea(sc);

        let mut out = Vec::new();
        if let Ok(cookie) = sc.conn.randr_get_monitors(root, true) {
            if let Ok(reply) = cookie.reply() {
                for (idx, m) in reply.monitors.iter().enumerate() {
                    if m.width == 0 || m.height == 0 {
                        continue;
                    }
                    let name = sc
                        .conn
                        .get_atom_name(m.name)
                        .ok()
                        .and_then(|c| c.reply().ok())
                        .map(|r| String::from_utf8_lossy(&r.name).into_owned())
                        .unwrap_or_else(|| format!("Monitor-{}", idx + 1));
                    let bounds = Bounds {
                        left: m.x as i32,
                        top: m.y as i32,
                        right: m.x as i32 + m.width as i32,
                        bottom: m.y as i32 + m.height as i32,
                    };
                    let mut work = bounds;
                    if let Some(gw) = global_work {
                        let clipped = Bounds {
                            left: work.left.max(gw.left),
                            top: work.top.max(gw.top),
                            right: work.right.min(gw.right),
                            bottom: work.bottom.min(gw.bottom),
                        };
                        if clipped.right > clipped.left && clipped.bottom > clipped.top {
                            work = clipped;
                        }
                    }
                    work = apply_struts_to_work(sc, screen_w, screen_h, bounds, work);
                    let primary = m.primary;
                    let label = format!(
                        "显示器 {} · {} · {} × {}{}",
                        idx + 1,
                        name,
                        m.width,
                        m.height,
                        if primary { " · 主屏" } else { "" }
                    );
                    out.push(Display {
                        id: name,
                        label,
                        bounds,
                        work,
                        auto_bottom: 0,
                        primary,
                        dpi,
                    });
                }
            }
        }
        if out.is_empty() && screen_w > 0 && screen_h > 0 {
            let bounds = Bounds {
                left: 0,
                top: 0,
                right: screen_w,
                bottom: screen_h,
            };
            let work = global_work.unwrap_or(bounds);
            out.push(Display {
                id: "DISPLAY-0".into(),
                label: format!("显示器 1 · {screen_w} × {screen_h} · 主屏"),
                bounds,
                work,
                auto_bottom: 0,
                primary: true,
                dpi,
            });
        }
        if !out.is_empty() && !out.iter().any(|d| d.primary) {
            out[0].primary = true;
        }
        Some(out)
    })
    .unwrap_or_default()
}

pub fn desktop_cursor() -> Option<(i32, i32)> {
    with_conn(|sc| {
        let reply = sc.conn.query_pointer(sc.root()).ok()?.reply().ok()?;
        Some((reply.root_x as i32, reply.root_y as i32))
    })
}

/// 返回 `(left_down, right_down, middle_down, esc_down)`。
pub fn pointer_and_escape_state() -> Option<(bool, bool, bool, bool)> {
    with_conn(|sc| {
        let ptr = sc.conn.query_pointer(sc.root()).ok()?.reply().ok()?;
        let bits = u16::from(ptr.mask);
        let left = (bits & (1 << 8)) != 0;   // Button1Mask
        let middle = (bits & (1 << 9)) != 0; // Button2Mask
        let right = (bits & (1 << 10)) != 0; // Button3Mask
        let esc = is_keysym_pressed_locked(sc, 0xFF1B); // XK_Escape
        Some((left, right, middle, esc))
    })
}

fn is_keysym_pressed_locked(sc: &SharedConn, target_keysym: u32) -> bool {
    let min_kc = sc.conn.setup().min_keycode;
    let max_kc = sc.conn.setup().max_keycode;
    let count = max_kc.saturating_sub(min_kc).saturating_add(1);
    let Ok(map) = sc
        .conn
        .get_keyboard_mapping(min_kc, count)
        .ok()
        .and_then(|c| c.reply().ok())
        .ok_or(())
    else {
        return false;
    };
    let Ok(keymap) = sc
        .conn
        .query_keymap()
        .ok()
        .and_then(|c| c.reply().ok())
        .ok_or(())
    else {
        return false;
    };
    let per = map.keysyms_per_keycode as usize;
    if per == 0 {
        return false;
    }
    for (idx, chunk) in map.keysyms.chunks(per).enumerate() {
        if chunk.iter().take(2).any(|&ks| ks == target_keysym) {
            let kc = (min_kc as usize) + idx;
            let byte = kc / 8;
            let bit = kc % 8;
            if byte < keymap.keys.len() && (keymap.keys[byte] & (1 << bit)) != 0 {
                return true;
            }
        }
    }
    false
}

/// 兼容 `desktop_pet.rs` 的虚拟键码查询（左/右/中键、Esc、Shift/Ctrl/Alt）。
pub fn is_vk_down(vk: i32) -> bool {
    with_conn(|sc| {
        match vk {
            0x01 => {
                // VK_LBUTTON
                let ptr = sc.conn.query_pointer(sc.root()).ok()?.reply().ok()?;
                Some((u16::from(ptr.mask) & (1 << 8)) != 0)
            }
            0x02 => {
                // VK_RBUTTON
                let ptr = sc.conn.query_pointer(sc.root()).ok()?.reply().ok()?;
                Some((u16::from(ptr.mask) & (1 << 10)) != 0)
            }
            0x04 => {
                // VK_MBUTTON
                let ptr = sc.conn.query_pointer(sc.root()).ok()?.reply().ok()?;
                Some((u16::from(ptr.mask) & (1 << 9)) != 0)
            }
            0x1B => Some(is_keysym_pressed_locked(sc, 0xFF1B)), // Escape
            0x10 => Some(
                is_keysym_pressed_locked(sc, 0xFFE1) || is_keysym_pressed_locked(sc, 0xFFE2),
            ), // Shift
            0x11 => Some(
                is_keysym_pressed_locked(sc, 0xFFE3) || is_keysym_pressed_locked(sc, 0xFFE4),
            ), // Control
            0x12 => Some(
                is_keysym_pressed_locked(sc, 0xFFE9) || is_keysym_pressed_locked(sc, 0xFFEA),
            ), // Alt
            _ => Some(false),
        }
    })
    .unwrap_or(false)
}

pub fn is_valid_window(win: u32) -> bool {
    if win == 0 {
        return false;
    }
    with_conn(|sc| sc.conn.get_window_attributes(win).ok()?.reply().ok().map(|_| true))
        .unwrap_or(false)
}

pub fn window_rect_phys(win: u32) -> Option<(i32, i32, i32, i32)> {
    if win == 0 {
        return None;
    }
    with_conn(|sc| {
        let geom = sc.conn.get_geometry(win).ok()?.reply().ok()?;
        let pos = sc
            .conn
            .translate_coordinates(win, sc.root(), 0, 0)
            .ok()?
            .reply()
            .ok()?;
        let left = pos.dst_x as i32;
        let top = pos.dst_y as i32;
        let right = left + geom.width as i32;
        let bottom = top + geom.height as i32;
        if right <= left || bottom <= top {
            return None;
        }
        Some((left, top, right, bottom))
    })
}

/// 在本进程拥有的 X11 窗口中按标题查找（用于 `desktop_pet.rs` 查找「桌宠」窗口）。
pub fn find_own_window_by_title(title: &str) -> Option<u32> {
    let my_pid = std::process::id();
    with_conn(|sc| {
        let mut candidates = Vec::new();
        if let Some(atom) = sc.atom("_NET_CLIENT_LIST") {
            candidates.extend(read_u32_prop(&sc.conn, sc.root(), atom));
        }
        if let Ok(tree) = sc.conn.query_tree(sc.root()).ok()?.reply() {
            candidates.extend(tree.children);
        }
        let mut seen = HashSet::new();
        for win in candidates {
            if !seen.insert(win) {
                continue;
            }
            if check_window_match(sc, win, my_pid, title) {
                return Some(win);
            }
            // 某些窗口管理器会用外框 reparent 子窗口，向下检查一层
            if let Ok(sub) = sc.conn.query_tree(win).ok().and_then(|c| c.reply().ok()).ok_or(()) {
                for child in sub.children {
                    if seen.insert(child) && check_window_match(sc, child, my_pid, title) {
                        return Some(child);
                    }
                }
            }
        }
        None
    })
}

fn check_window_match(sc: &SharedConn, win: Window, my_pid: u32, title: &str) -> bool {
    if read_window_pid(sc, win) != Some(my_pid) {
        return false;
    }
    read_window_title(sc, win) == title
}

/// 用 XShape `SK::INPUT` 设置精确的鼠标命中矩形集合；传空切片即为整窗鼠标穿透！
pub fn set_window_input_rects(win: u32, rects: &[Rectangle]) -> bool {
    if win == 0 {
        return false;
    }
    with_conn(|sc| {
        if !sc.shape_ready {
            return Some(false);
        }
        let ok = sc
            .conn
            .shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, win, 0, 0, rects)
            .is_ok();
        let _ = sc.conn.flush();
        Some(ok)
    })
    .unwrap_or(false)
}

/// 将指定窗口的输入区域恢复为完整窗口矩形（取消穿透）。
pub fn set_window_passthrough(win: u32, passthrough: bool) -> bool {
    if win == 0 {
        return false;
    }
    if passthrough {
        return set_window_input_rects(win, &[]);
    }
    with_conn(|sc| {
        if !sc.shape_ready {
            return Some(false);
        }
        let geom = sc.conn.get_geometry(win).ok()?.reply().ok()?;
        let full = Rectangle {
            x: 0,
            y: 0,
            width: geom.width.max(1),
            height: geom.height.max(1),
        };
        let ok = sc
            .conn
            .shape_rectangles(
                SO::SET,
                SK::INPUT,
                ClipOrdering::UNSORTED,
                win,
                0,
                0,
                &[full],
            )
            .is_ok();
        let _ = sc.conn.flush();
        Some(ok)
    })
    .unwrap_or(false)
}

/// 配置无边框浮层窗口属性：置顶、跳过任务栏/切换器、跨工作区常驻、按需控制键盘焦点。
pub fn configure_overlay_window(win: u32, dock_type: bool, allow_focus: bool) {
    if win == 0 {
        return;
    }
    let _ = with_conn(|sc| {
        // 1. 窗口类型：主岛用 DOCK（可贴齐顶部 y=0 覆盖或紧邻 GNOME 顶栏），桌宠保持 UTILITY/NORMAL
        if dock_type {
            if let (Some(type_atom), Some(dock_atom)) = (
                sc.atom("_NET_WM_WINDOW_TYPE"),
                sc.atom("_NET_WM_WINDOW_TYPE_DOCK"),
            ) {
                let _ = sc.conn.change_property32(
                    PropMode::REPLACE,
                    win,
                    type_atom,
                    AtomEnum::ATOM,
                    &[dock_atom],
                );
            }
        }

        // 2. Motif 无边框提示
        if let Some(motif) = sc.atom("_MOTIF_WM_HINTS") {
            let hints: [u32; 5] = [2, 0, 0, 0, 0]; // MWM_HINTS_DECORATIONS = 2, decorations = 0
            let _ = sc.conn.change_property32(
                PropMode::REPLACE,
                win,
                motif,
                motif,
                &hints,
            );
        }

        // 3. EWMH 状态：ABOVE + SKIP_TASKBAR + SKIP_PAGER + STICKY
        if let Some(state_atom) = sc.atom("_NET_WM_STATE") {
            let mut states = Vec::new();
            for name in [
                "_NET_WM_STATE_ABOVE",
                "_NET_WM_STATE_SKIP_TASKBAR",
                "_NET_WM_STATE_SKIP_PAGER",
                "_NET_WM_STATE_STICKY",
            ] {
                if let Some(a) = sc.atom(name) {
                    states.push(a);
                }
            }
            if !states.is_empty() {
                let _ = sc.conn.change_property32(
                    PropMode::REPLACE,
                    win,
                    state_atom,
                    AtomEnum::ATOM,
                    &states,
                );
                // 同时通过 ClientMessage 通知已映射窗口的窗口管理器
                for pair in states.chunks(2) {
                    let a1 = pair[0];
                    let a2 = pair.get(1).copied().unwrap_or(0);
                    let ev = ClientMessageEvent::new(
                        32,
                        win,
                        state_atom,
                        [1, a1, a2, 1, 0], // _NET_WM_STATE_ADD = 1
                    );
                    let _ = sc.conn.send_event(
                        false,
                        sc.root(),
                        xproto::EventMask::SUBSTRUCTURE_REDIRECT
                            | xproto::EventMask::SUBSTRUCTURE_NOTIFY,
                        ev,
                    );
                }
            }
        }

        // 4. 所有桌面可见（_NET_WM_DESKTOP = 0xFFFFFFFF）
        if let Some(desktop_atom) = sc.atom("_NET_WM_DESKTOP") {
            let _ = sc.conn.change_property32(
                PropMode::REPLACE,
                win,
                desktop_atom,
                AtomEnum::CARDINAL,
                &[0xFFFF_FFFF],
            );
        }

        set_window_focusable_locked(sc, win, allow_focus);
        let _ = sc.conn.flush();
        Some(())
    });
}

fn set_window_focusable_locked(sc: &SharedConn, win: Window, allow_focus: bool) {
    // WM_HINTS 结构（9 个 u32）：flags = InputHint (1), input = 0/1
    let mut hints = read_u32_prop(&sc.conn, win, AtomEnum::WM_HINTS.into());
    if hints.len() < 9 {
        hints.resize(9, 0);
    }
    hints[0] |= 1; // InputHint
    hints[1] = u32::from(allow_focus);
    let _ = sc.conn.change_property32(
        PropMode::REPLACE,
        win,
        AtomEnum::WM_HINTS,
        AtomEnum::WM_HINTS,
        &hints,
    );
}

pub fn set_window_focusable(win: u32, allow_focus: bool) {
    if win == 0 {
        return;
    }
    let _ = with_conn(|sc| {
        set_window_focusable_locked(sc, win, allow_focus);
        let _ = sc.conn.flush();
        Some(())
    });
}

pub fn move_resize_window(win: u32, x: i32, y: i32, width: u32, height: u32) -> bool {
    if win == 0 || width == 0 || height == 0 {
        return false;
    }
    with_conn(|sc| {
        let aux = ConfigureWindowAux::new()
            .x(x)
            .y(y)
            .width(width)
            .height(height);
        let ok = sc.conn.configure_window(win, &aux).is_ok();
        let _ = sc.conn.flush();
        Some(ok)
    })
    .unwrap_or(false)
}

#[derive(Clone, Debug)]
pub struct ActiveWindowInfo {
    pub window: u32,
    pub pid: u32,
    pub exe: String,
    pub title: String,
    pub wm_class: String,
    pub bounds: Bounds,
    pub fullscreen: bool,
}

pub fn active_window_info() -> Option<ActiveWindowInfo> {
    with_conn(|sc| {
        let atom = sc.atom("_NET_ACTIVE_WINDOW")?;
        let win = read_u32_prop(&sc.conn, sc.root(), atom).first().copied()?;
        if win == 0 || win == sc.root() {
            return None;
        }
        let pid = read_window_pid(sc, win).unwrap_or(0);
        let exe = if pid > 0 {
            std::fs::read_link(format!("/proc/{pid}/exe"))
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let title = read_window_title(sc, win);
        let wm_class = read_window_class(sc, win);
        let geom = sc.conn.get_geometry(win).ok()?.reply().ok()?;
        let pos = sc
            .conn
            .translate_coordinates(win, sc.root(), 0, 0)
            .ok()?
            .reply()
            .ok()?;
        let bounds = Bounds {
            left: pos.dst_x as i32,
            top: pos.dst_y as i32,
            right: pos.dst_x as i32 + geom.width as i32,
            bottom: pos.dst_y as i32 + geom.height as i32,
        };
        let fullscreen = if let (Some(state_atom), Some(fs_atom)) = (
            sc.atom("_NET_WM_STATE"),
            sc.atom("_NET_WM_STATE_FULLSCREEN"),
        ) {
            read_u32_prop(&sc.conn, win, state_atom).contains(&fs_atom)
        } else {
            false
        };
        Some(ActiveWindowInfo {
            window: win,
            pid,
            exe,
            title,
            wm_class,
            bounds,
            fullscreen,
        })
    })
}

pub fn is_browser_app(exe_path: &str, wm_class: &str) -> bool {
    let base = Path::new(exe_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(exe_path)
        .to_ascii_lowercase();
    let cls = wm_class.to_ascii_lowercase();
    const BROWSERS: &[&str] = &[
        "chrome",
        "google-chrome",
        "chromium",
        "chromium-browser",
        "firefox",
        "firefox-esr",
        "microsoft-edge",
        "msedge",
        "brave",
        "brave-browser",
        "vivaldi",
        "vivaldi-bin",
        "opera",
        "zen",
        "zen-bin",
        "epiphany",
        "waterfox",
        "librewolf",
        "floorp",
        "thorium",
        "arc",
        "quark",
    ];
    BROWSERS
        .iter()
        .any(|b| base == *b || base.starts_with(&format!("{b}-")) || cls.contains(b))
}

pub(crate) fn enumerate_desktop_windows() -> Result<Vec<crate::avoidance::Candidate>, String> {
    let my_pid = std::process::id();
    with_conn(|sc| {
        let atom = sc.atom("_NET_CLIENT_LIST")?;
        let type_atom = sc.atom("_NET_WM_WINDOW_TYPE");
        let dock_atom = sc.atom("_NET_WM_WINDOW_TYPE_DOCK");
        let desktop_atom = sc.atom("_NET_WM_WINDOW_TYPE_DESKTOP");
        let clients = read_u32_prop(&sc.conn, sc.root(), atom);
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for win in clients {
            let pid = read_window_pid(sc, win).unwrap_or(0);
            if pid == 0 || pid == my_pid {
                continue;
            }
            if let Some(ta) = type_atom {
                let types = read_u32_prop(&sc.conn, win, ta);
                if dock_atom.is_some_and(|a| types.contains(&a))
                    || desktop_atom.is_some_and(|a| types.contains(&a))
                {
                    continue;
                }
            }
            let Ok(exe_pb) = std::fs::read_link(format!("/proc/{pid}/exe")) else {
                continue;
            };
            let exe = exe_pb.to_string_lossy().into_owned();
            if exe.is_empty() || !seen.insert(exe.clone()) {
                continue;
            }
            let title = read_window_title(sc, win);
            let wm_class = read_window_class(sc, win);
            let name = exe_pb
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&exe)
                .to_string();
            let browser = is_browser_app(&exe, &wm_class);
            out.push(crate::avoidance::Candidate {
                path: exe,
                name,
                title,
                browser,
            });
        }
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Some(out)
    })
    .ok_or_else(|| "当前桌面会话未提供 X11 窗口枚举（纯 Wayland 暂不支持列举其他应用窗口）".into())
}

pub fn xkb_caps_lock() -> Option<bool> {
    with_conn(|sc| {
        if !sc.xkb_ready {
            return None;
        }
        let reply = sc.conn.xkb_get_indicator_state(0x0100).ok()?.reply().ok()?; // UseCoreKbd = 0x0100
        Some((reply.state & 1) != 0)
    })
}

pub fn xkb_layout_group() -> Option<u8> {
    with_conn(|sc| {
        if !sc.xkb_ready {
            return None;
        }
        let reply = sc.conn.xkb_get_state(0x0100).ok()?.reply().ok()?;
        Some(u8::from(reply.group))
    })
}

pub fn screensaver_idle_ms() -> Option<u32> {
    with_conn(|sc| {
        let reply = sc.conn.screensaver_query_info(sc.root()).ok()?.reply().ok()?;
        Some(reply.ms_since_user_input)
    })
}
