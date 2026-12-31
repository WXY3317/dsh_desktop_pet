use super::*;

#[cfg(windows)]
pub(super) fn is_valid_window(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::IsWindow;
    hwnd != 0 && unsafe { IsWindow(HWND(hwnd as *mut _)).as_bool() }
}

#[cfg(not(windows))]
pub(super) fn is_valid_window(_hwnd: isize) -> bool {
    false
}

#[cfg(windows)]
pub(super) fn find_pet_window_hwnd() -> Option<isize> {
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId,
    };

    struct FindCtx {
        target_pid: u32,
        found: Option<isize>,
    }

    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        let ctx = &mut *(data.0 as *mut FindCtx);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != ctx.target_pid {
            return BOOL(1);
        }
        let mut buf = [0u16; 32];
        let len = GetWindowTextW(hwnd, &mut buf);
        if len > 0 && String::from_utf16_lossy(&buf[..len as usize]) == "桌宠" {
            ctx.found = Some(hwnd.0 as isize);
            return BOOL(0);
        }
        BOOL(1)
    }

    let mut ctx = FindCtx {
        target_pid: unsafe { GetCurrentProcessId() },
        found: None,
    };
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&mut ctx as *mut FindCtx as isize));
    }
    ctx.found
}

#[cfg(not(windows))]
pub(super) fn find_pet_window_hwnd() -> Option<isize> {
    None
}

#[cfg(windows)]
pub(super) fn window_rect_phys(hwnd: isize) -> Option<Rect> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindow};
    if hwnd == 0 {
        return None;
    }
    let h = HWND(hwnd as *mut _);
    unsafe {
        if !IsWindow(h).as_bool() {
            return None;
        }
        let mut r = RECT::default();
        GetWindowRect(h, &mut r).ok()?;
        if r.right <= r.left || r.bottom <= r.top {
            return None;
        }
        Some(Rect::from_min_max(
            Pos2::new(r.left as f32, r.top as f32),
            Pos2::new(r.right as f32, r.bottom as f32),
        ))
    }
}

#[cfg(not(windows))]
pub(super) fn window_rect_phys(_hwnd: isize) -> Option<Rect> {
    None
}

#[cfg(windows)]
pub(super) fn apply_pet_window_passthrough(hwnd: isize, passthrough: bool) -> bool {
    use windows::Win32::Foundation::{COLORREF, HWND};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, IsWindow, SetLayeredWindowAttributes, SetWindowLongPtrW, GWL_EXSTYLE,
        LWA_ALPHA, WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut _);
    unsafe {
        if !IsWindow(h).as_bool() {
            return false;
        }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let transparent = WS_EX_TRANSPARENT.0 as isize;
        let layered = WS_EX_LAYERED.0 as isize;
        if passthrough {
            if (ex & (transparent | layered)) != (transparent | layered) {
                SetWindowLongPtrW(h, GWL_EXSTYLE, ex | transparent | layered);
                // 与 native.rs 保持一致：切入 WS_EX_LAYERED 时初始化整窗 alpha=255，避免 OpenGL 透明窗隐身
                let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);
            }
        } else if (ex & transparent) != 0 {
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex & !(transparent | layered));
        }
    }
    true
}

#[cfg(not(windows))]
pub(super) fn apply_pet_window_passthrough(_hwnd: isize, _passthrough: bool) -> bool {
    false
}

#[cfg(windows)]
pub(super) fn global_cursor_pos_phys() -> Option<Pos2> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt) }.ok()?;
    Some(Pos2::new(pt.x as f32, pt.y as f32))
}

#[cfg(not(windows))]
pub(super) fn global_cursor_pos_phys() -> Option<Pos2> {
    None
}

#[cfg(windows)]
pub(super) fn enumerate_monitor_areas_win32(zoom_factor: f32) -> Vec<MonitorArea> {
    use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

    struct CollectCtx {
        zoom: f32,
        areas: Vec<MonitorArea>,
    }

    unsafe extern "system" fn visit(
        monitor: HMONITOR,
        _: HDC,
        _: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            let b = info.rcMonitor;
            let w = info.rcWork;
            if b.right > b.left && b.bottom > b.top {
                let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
                if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_err()
                    || dpi_x == 0
                {
                    dpi_x = 96;
                }
                let ctx = &mut *(data.0 as *mut CollectCtx);
                let bounds = Rect::from_min_max(
                    Pos2::new(b.left as f32, b.top as f32),
                    Pos2::new(b.right as f32, b.bottom as f32),
                );
                let work = if w.right > w.left && w.bottom > w.top {
                    Rect::from_min_max(
                        Pos2::new(w.left as f32, w.top as f32),
                        Pos2::new(w.right as f32, w.bottom as f32),
                    )
                } else {
                    bounds
                };
                ctx.areas.push(MonitorArea {
                    bounds,
                    work,
                    scale: sanitize_ppp((dpi_x as f32 / 96.0) * ctx.zoom),
                    primary: (info.dwFlags & 1) != 0,
                });
            }
        }
        BOOL(1)
    }

    let mut collect = CollectCtx {
        zoom: sanitize_ppp(zoom_factor),
        areas: Vec::new(),
    };
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(visit),
            LPARAM(&mut collect as *mut CollectCtx as isize),
        );
    }
    collect.areas
}

#[cfg(not(windows))]
pub(super) fn enumerate_monitor_areas_win32(_zoom_factor: f32) -> Vec<MonitorArea> {
    Vec::new()
}

#[cfg(windows)]
pub(super) fn primary_work_area_phys() -> Rect {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };
    let mut r = RECT::default();
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut r as *mut RECT as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_ok() && r.right > r.left && r.bottom > r.top {
        Rect::from_min_max(
            Pos2::new(r.left as f32, r.top as f32),
            Pos2::new(r.right as f32, r.bottom as f32),
        )
    } else {
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1920.0, 1040.0))
    }
}

#[cfg(not(windows))]
pub(super) fn primary_work_area_phys() -> Rect {
    Rect::from_min_max(Pos2::ZERO, Pos2::new(1920.0, 1040.0))
}
