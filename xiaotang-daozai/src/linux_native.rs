//! Linux 原生主窗口桥接层（Ubuntu 24.04 Xorg / XWayland 优先，纯 Wayland 优雅降级）。
//!
//! 职责对齐 `native.rs`：
//! - 多屏物理坐标精确定位（支持顶部 / 左侧 / 右侧 / 底部停靠、水平偏移、避开 GNOME 顶栏、OLED 像素偏移）
//! - 逐帧 XShape `ShapeInput` 区域裁剪：透明画布 100% 鼠标穿透，仅岛体 / 提醒卡片 / 拖入区域响应指针
//! - 动态控制焦点接收（非输入态不抢占前台窗口，输入态恢复键盘与 IBus/Fcitx5 中文输入法）
//! - 前台窗口变化与自动避让检测

#![cfg(target_os = "linux")]

use std::time::{Duration, Instant};

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use x11rb::protocol::xproto::Rectangle;

use crate::display_layout::{island_origin, Bounds};
use crate::linux_x11;
use crate::model::{Dock, Settings};

pub struct Window {
    x11_win: Option<u32>,
    last_pos: Option<(i32, i32)>,
    last_size: Option<(u32, u32)>,
    last_input_rects: Vec<(i16, i16, u16, u16)>,
    last_editing: Option<bool>,
    last_active_win: u32,
    last_display_sig: Vec<(String, Bounds)>,
    last_display_check: Instant,
    placed_bounds: Option<Bounds>,
}

impl Window {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        let x11_win = cc
            .window_handle()
            .ok()
            .and_then(|h| match h.as_raw() {
                RawWindowHandle::Xlib(w) if w.window != 0 => Some(w.window as u32),
                RawWindowHandle::Xcb(w) => Some(w.window.get()),
                _ => None,
            });
        if let Some(win) = x11_win {
            linux_x11::configure_overlay_window(win, true, false);
        }
        let sig: Vec<_> = linux_x11::connected_displays()
            .into_iter()
            .map(|d| (d.id, d.bounds))
            .collect();
        Some(Self {
            x11_win,
            last_pos: None,
            last_size: None,
            last_input_rects: Vec::new(),
            last_editing: None,
            last_active_win: 0,
            last_display_sig: sig,
            last_display_check: Instant::now(),
            placed_bounds: None,
        })
    }

    pub fn is_x11(&self) -> bool {
        self.x11_win.is_some()
    }

    pub fn place_on_display(
        &mut self,
        scale: f32,
        bounds: Bounds,
        offset: f32,
        dock: Dock,
        shift: (i32, i32),
        horizontal_width: f32,
    ) -> bool {
        let Some(win) = self.x11_win else {
            return false;
        };
        if !scale.is_finite() || scale <= 0.0 || bounds.right <= bounds.left || bounds.bottom <= bounds.top {
            return false;
        }
        let (logical_w, logical_h) = if dock.is_side() {
            (crate::side_dock::SIDE_W, crate::side_dock::SIDE_H)
        } else {
            (
                horizontal_width + crate::app::CANVAS_W - crate::app::WIN_W,
                crate::app::WIN_H,
            )
        };
        let phys_w = (logical_w * scale).round().max(1.0) as u32;
        let phys_h = (logical_h * scale).round().max(1.0) as u32;

        let (x, y) = match dock {
            Dock::Top => {
                let Some((mut bx, by)) = island_origin(bounds, logical_w, scale) else {
                    return false;
                };
                let max_shift = (((bounds.right - bounds.left) as f32 / scale - crate::display_layout::horizontal_half_extent(horizontal_width) * 2.0).max(0.0) / 2.0) * scale;
                bx += (offset.clamp(-1.0, 1.0) * max_shift).round() as i32;
                (bx + shift.0, by + shift.1)
            }
            Dock::Bottom => {
                let Some((mut bx, _)) = island_origin(bounds, logical_w, scale) else {
                    return false;
                };
                let max_shift = (((bounds.right - bounds.left) as f32 / scale - crate::display_layout::horizontal_half_extent(horizontal_width) * 2.0).max(0.0) / 2.0) * scale;
                bx += (offset.clamp(-1.0, 1.0) * max_shift).round() as i32;
                (bx + shift.0, bounds.bottom - phys_h as i32 + shift.1)
            }
            Dock::Left => {
                let avail_h = (bounds.bottom - bounds.top - phys_h as i32).max(0) as f32;
                let ratio = ((offset + 1.0) * 0.5).clamp(0.0, 1.0);
                let by = bounds.top + (avail_h * ratio).round() as i32;
                (bounds.left + shift.0, by + shift.1)
            }
            Dock::Right => {
                let avail_h = (bounds.bottom - bounds.top - phys_h as i32).max(0) as f32;
                let ratio = ((offset + 1.0) * 0.5).clamp(0.0, 1.0);
                let by = bounds.top + (avail_h * ratio).round() as i32;
                (bounds.right - phys_w as i32 + shift.0, by + shift.1)
            }
        };

        let ok = linux_x11::move_resize_window(win, x, y, phys_w, phys_h);
        if ok {
            self.last_pos = Some((x, y));
            self.last_size = Some((phys_w, phys_h));
            self.placed_bounds = Some(bounds);
        }
        ok
    }

    pub fn logical_origin(&self, scale: f32) -> Option<egui::Pos2> {
        if !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        if let Some(win) = self.x11_win {
            if let Some((l, t, _, _)) = linux_x11::window_rect_phys(win) {
                return Some(egui::pos2(l as f32 / scale, t as f32 / scale));
            }
        }
        self.last_pos
            .map(|(x, y)| egui::pos2(x as f32 / scale, y as f32 / scale))
    }

    pub fn take_display_change(&mut self) -> bool {
        if self.last_display_check.elapsed() < Duration::from_secs(2) {
            return false;
        }
        self.last_display_check = Instant::now();
        let sig: Vec<_> = linux_x11::connected_displays()
            .into_iter()
            .map(|d| (d.id, d.bounds))
            .collect();
        if sig != self.last_display_sig {
            self.last_display_sig = sig;
            return true;
        }
        false
    }

    pub fn take_foreground_change(&mut self) -> bool {
        let Some(info) = linux_x11::active_window_info() else {
            return false;
        };
        let my_pid = std::process::id();
        if info.pid == my_pid {
            return false;
        }
        if self.last_active_win != 0 && self.last_active_win != info.window {
            self.last_active_win = info.window;
            return true;
        }
        self.last_active_win = info.window;
        false
    }

    pub fn browser_at_top(&mut self, settings: &Settings) -> Option<bool> {
        let info = linux_x11::active_window_info()?;
        if info.pid == std::process::id() {
            return Some(false);
        }
        let matched = (settings.avoid_browsers
            && linux_x11::is_browser_app(&info.exe, &info.wm_class))
            || crate::avoidance::contains_app(&settings.avoid_apps, &info.exe);
        if !matched {
            return Some(false);
        }
        let Some(bounds) = self.placed_bounds else {
            return Some(false);
        };
        let overlaps = info.bounds.left < bounds.right
            && info.bounds.right > bounds.left
            && info.bounds.top <= bounds.top + 48
            && info.bounds.bottom > bounds.top;
        Some(overlaps)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        _region: (f32, f32, f32, f32),
        hit: (f32, f32, f32, f32),
        notice_hit: Option<(f32, f32, f32, f32)>,
        file_drop_zone: Option<(f32, f32, f32, f32)>,
        ppp: f32,
        editing: bool,
    ) {
        let Some(win) = self.x11_win else {
            return;
        };
        let to_rect = |(x, y, w, h): (f32, f32, f32, f32)| -> Option<Rectangle> {
            if w <= 0.5 || h <= 0.5 {
                return None;
            }
            let rx = (x * ppp).floor().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            let ry = (y * ppp).floor().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            let rw = (w * ppp).ceil().clamp(1.0, u16::MAX as f32) as u16;
            let rh = (h * ppp).ceil().clamp(1.0, u16::MAX as f32) as u16;
            Some(Rectangle {
                x: rx,
                y: ry,
                width: rw,
                height: rh,
            })
        };

        let mut rects = Vec::with_capacity(3);
        if let Some(r) = to_rect(hit) {
            rects.push(r);
        }
        if let Some(r) = notice_hit.and_then(to_rect) {
            rects.push(r);
        }
        if let Some(r) = file_drop_zone.and_then(to_rect) {
            rects.push(r);
        }
        let sig: Vec<(i16, i16, u16, u16)> = rects
            .iter()
            .map(|r| (r.x, r.y, r.width, r.height))
            .collect();
        if sig != self.last_input_rects {
            linux_x11::set_window_input_rects(win, &rects);
            self.last_input_rects = sig;
        }
        if self.last_editing != Some(editing) {
            linux_x11::set_window_focusable(win, editing);
            self.last_editing = Some(editing);
        }
    }

    pub fn capture_exclusion_supported(&self) -> bool {
        false
    }
}
