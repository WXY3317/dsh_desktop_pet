use super::*;

pub(super) fn sanitize_ppp(ppp: f32) -> f32 {
    if ppp.is_finite() && ppp > 0.1 {
        ppp
    } else {
        1.0
    }
}

pub(super) fn physical_pos_to_logical(pos: Pos2, ppp: f32) -> Pos2 {
    let scale = sanitize_ppp(ppp);
    Pos2::new(pos.x / scale, pos.y / scale)
}

#[cfg(test)]
pub(super) fn physical_rect_to_logical(rect: Rect, ppp: f32) -> Rect {
    let scale = sanitize_ppp(ppp);
    Rect::from_min_max(
        Pos2::new(rect.min.x / scale, rect.min.y / scale),
        Pos2::new(rect.max.x / scale, rect.max.y / scale),
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MonitorArea {
    pub(super) bounds: Rect,
    pub(super) work: Rect,
    pub(super) scale: f32,
    pub(super) primary: bool,
}

const MONITOR_SEAM_EPS: f32 = 4.0;

fn default_monitor_area(fallback_ppp: f32) -> MonitorArea {
    let work = primary_work_area_phys();
    MonitorArea {
        bounds: work,
        work,
        scale: sanitize_ppp(fallback_ppp),
        primary: true,
    }
}

pub(super) fn build_monitor_areas(
    displays: &[crate::display_layout::Display],
    zoom_factor: f32,
    fallback_ppp: f32,
) -> Vec<MonitorArea> {
    let zoom = sanitize_ppp(zoom_factor);
    let mut out: Vec<MonitorArea> = displays
        .iter()
        .filter(|d| d.bounds.right > d.bounds.left && d.bounds.bottom > d.bounds.top)
        .map(|d| {
            let bounds = Rect::from_min_max(
                Pos2::new(d.bounds.left as f32, d.bounds.top as f32),
                Pos2::new(d.bounds.right as f32, d.bounds.bottom as f32),
            );
            let work = if d.work.right > d.work.left && d.work.bottom > d.work.top {
                Rect::from_min_max(
                    Pos2::new(d.work.left as f32, d.work.top as f32),
                    Pos2::new(d.work.right as f32, d.work.bottom as f32),
                )
            } else {
                bounds
            };
            let dpi_scale = if d.dpi > 0 { d.dpi as f32 / 96.0 } else { 1.0 };
            MonitorArea {
                bounds,
                work,
                scale: sanitize_ppp(dpi_scale * zoom),
                primary: d.primary,
            }
        })
        .collect();
    if out.is_empty() {
        out = enumerate_monitor_areas_win32(zoom);
    }
    if out.is_empty() {
        out.push(default_monitor_area(fallback_ppp));
    }
    out
}

pub(super) fn body_rect_phys(pos: Pos2, body_box: [f32; 4], phys_scale: f32) -> Rect {
    Rect::from_min_max(
        Pos2::new(pos.x + body_box[0] * phys_scale, pos.y + body_box[1] * phys_scale),
        Pos2::new(pos.x + body_box[2] * phys_scale, pos.y + body_box[3] * phys_scale),
    )
}

fn bounds_contains_half_open(rect: Rect, pt: Pos2) -> bool {
    pt.x.is_finite()
        && pt.y.is_finite()
        && pt.x >= rect.min.x
        && pt.x < rect.max.x
        && pt.y >= rect.min.y
        && pt.y < rect.max.y
}

fn rect_dist_sq(rect: Rect, pt: Pos2) -> f32 {
    let cx = pt.x.clamp(rect.min.x, rect.max.x);
    let cy = pt.y.clamp(rect.min.y, rect.max.y);
    let dx = pt.x - cx;
    let dy = pt.y - cy;
    dx * dx + dy * dy
}

pub(super) fn monitor_containing_point(monitors: &[MonitorArea], pt: Pos2) -> Option<MonitorArea> {
    monitors
        .iter()
        .copied()
        .find(|m| bounds_contains_half_open(m.bounds, pt))
}

pub(super) fn monitor_for_point(monitors: &[MonitorArea], pt: Pos2) -> MonitorArea {
    if let Some(m) = monitor_containing_point(monitors, pt) {
        return m;
    }
    if !pt.x.is_finite() || !pt.y.is_finite() {
        return monitors
            .iter()
            .copied()
            .find(|m| m.primary)
            .or_else(|| monitors.first().copied())
            .unwrap_or_else(|| default_monitor_area(1.0));
    }
    monitors
        .iter()
        .copied()
        .min_by(|a, b| {
            let da = rect_dist_sq(a.bounds, pt);
            let db = rect_dist_sq(b.bounds, pt);
            da.total_cmp(&db).then_with(|| b.primary.cmp(&a.primary))
        })
        .unwrap_or_else(|| default_monitor_area(1.0))
}

/// 抛掷飞行时，判断当前显示器某条边在 `pt` 处是否与相邻显示器连通（连通则允许直接飞越跨屏）。
pub(super) fn has_open_passage(
    monitors: &[MonitorArea],
    cur: &MonitorArea,
    edge: DockedEdge,
    pt: Pos2,
) -> bool {
    monitors.iter().any(|m| {
        if m.bounds == cur.bounds {
            return false;
        }
        match edge {
            DockedEdge::Left => {
                (m.bounds.max.x - cur.bounds.min.x).abs() <= MONITOR_SEAM_EPS
                    && m.bounds.min.x < cur.bounds.min.x
                    && pt.y >= m.work.min.y
                    && pt.y <= m.work.max.y
            }
            DockedEdge::Right => {
                (m.bounds.min.x - cur.bounds.max.x).abs() <= MONITOR_SEAM_EPS
                    && m.bounds.max.x > cur.bounds.max.x
                    && pt.y >= m.work.min.y
                    && pt.y <= m.work.max.y
            }
            DockedEdge::Top => {
                (m.bounds.max.y - cur.bounds.min.y).abs() <= MONITOR_SEAM_EPS
                    && m.bounds.min.y < cur.bounds.min.y
                    && pt.x >= m.work.min.x
                    && pt.x <= m.work.max.x
            }
            DockedEdge::Bottom => false,
        }
    })
}

/// 自动贴边藏边时，判断某条边在桌宠身体范围内是否属于两块显示器的内部拼接边。
/// 内部拼接边不做藏边吸附，避免桌宠被误吸在双屏中缝、半个身子探进副屏。
pub(super) fn edge_is_shared_for_dock(
    monitors: &[MonitorArea],
    cur: &MonitorArea,
    edge: DockedEdge,
    body: Rect,
) -> bool {
    monitors.iter().any(|m| {
        if m.bounds == cur.bounds {
            return false;
        }
        match edge {
            DockedEdge::Left => {
                (m.bounds.max.x - cur.bounds.min.x).abs() <= MONITOR_SEAM_EPS
                    && m.bounds.min.x < cur.bounds.min.x
                    && m.bounds.min.y < body.max.y
                    && m.bounds.max.y > body.min.y
            }
            DockedEdge::Right => {
                (m.bounds.min.x - cur.bounds.max.x).abs() <= MONITOR_SEAM_EPS
                    && m.bounds.max.x > cur.bounds.max.x
                    && m.bounds.min.y < body.max.y
                    && m.bounds.max.y > body.min.y
            }
            DockedEdge::Top => {
                (m.bounds.max.y - cur.bounds.min.y).abs() <= MONITOR_SEAM_EPS
                    && m.bounds.min.y < cur.bounds.min.y
                    && m.bounds.min.x < body.max.x
                    && m.bounds.max.x > body.min.x
            }
            DockedEdge::Bottom => false,
        }
    })
}

/// 跨混 DPI 显示器拖拽触发 DPI 切换时，确保窗口中心留在光标所在显示器内，
/// 防止偏心抓点导致窗口在两屏之间反复触发 WM_DPICHANGED 震荡。
pub(super) fn stabilize_drag_across_dpi(
    cur_phys: Pos2,
    new_pos: Pos2,
    offset_logical: Vec2,
    win_size: Vec2,
    vp_ppp: f32,
    monitors: &[MonitorArea],
) -> (Pos2, Vec2) {
    let scale = sanitize_ppp(vp_ppp);
    let cur_mon = monitor_for_point(monitors, cur_phys);
    let win_phys = win_size * scale;
    let new_center = new_pos + win_phys * 0.5;
    if monitor_for_point(monitors, new_center).bounds == cur_mon.bounds {
        return (new_pos, offset_logical);
    }
    let pad = 24.0 * scale;
    let min_cx = (cur_mon.bounds.min.x + pad).min(cur_mon.bounds.center().x);
    let max_cx = (cur_mon.bounds.max.x - pad).max(cur_mon.bounds.center().x);
    let min_cy = (cur_mon.bounds.min.y + pad).min(cur_mon.bounds.center().y);
    let max_cy = (cur_mon.bounds.max.y - pad).max(cur_mon.bounds.center().y);
    let cx = new_center.x.clamp(min_cx, max_cx);
    let cy = new_center.y.clamp(min_cy, max_cy);
    let adjusted_pos = Pos2::new(cx - win_phys.x * 0.5, cy - win_phys.y * 0.5);
    let adjusted_offset = (cur_phys - adjusted_pos) / scale;
    (adjusted_pos, adjusted_offset)
}

pub(super) fn clamp_initial_pos(pos: Pos2, area: Rect, body_box: [f32; 4], phys_scale: f32) -> Pos2 {
    let min_x = area.min.x - body_box[0] * phys_scale;
    let max_x = (area.max.x - body_box[2] * phys_scale).max(min_x);
    let min_y = area.min.y - body_box[1] * phys_scale;
    let max_y = (area.max.y - body_box[3] * phys_scale).max(min_y);
    let x = if pos.x.is_finite() {
        pos.x.clamp(min_x, max_x)
    } else {
        max_x
    };
    let y = if pos.y.is_finite() {
        pos.y.clamp(min_y, max_y)
    } else {
        max_y
    };
    Pos2::new(x, y)
}

/// 仅对非共享外边界与任务栏底边做安全约束，允许桌宠自然停留在双屏拼接处而不被弹走。
pub(super) fn clamp_outer_edges(
    pos: Pos2,
    cur: &MonitorArea,
    monitors: &[MonitorArea],
    body_box: [f32; 4],
    eff_scale: f32,
) -> Pos2 {
    let phys_scale = eff_scale * sanitize_ppp(cur.scale);
    let body = body_rect_phys(pos, body_box, phys_scale);
    let min_x = cur.work.min.x - body_box[0] * phys_scale;
    let max_x = (cur.work.max.x - body_box[2] * phys_scale).max(min_x);
    let min_y = cur.work.min.y - body_box[1] * phys_scale;
    let max_y = (cur.work.max.y - body_box[3] * phys_scale).max(min_y);

    let mut x = if pos.x.is_finite() { pos.x } else { max_x };
    let mut y = if pos.y.is_finite() { pos.y } else { max_y };
    if !edge_is_shared_for_dock(monitors, cur, DockedEdge::Left, body) && x < min_x {
        x = min_x;
    }
    if !edge_is_shared_for_dock(monitors, cur, DockedEdge::Right, body) && x > max_x {
        x = max_x;
    }
    if !edge_is_shared_for_dock(monitors, cur, DockedEdge::Top, body) && y < min_y {
        y = min_y;
    }
    if y > max_y {
        y = max_y;
    }
    Pos2::new(x, y)
}

pub(super) fn snap_target_pos_with_tuck(
    edge: DockedEdge,
    pos: Pos2,
    area: Rect,
    body_box: [f32; 4],
    eff_scale: f32,
    dpi_scale: f32,
    tucked: bool,
) -> Pos2 {
    let scale = sanitize_ppp(dpi_scale);
    let phys_scale = eff_scale * scale;
    let win_h = (CANVAS_H * eff_scale).round() * scale;
    let body_l = body_box[0] * phys_scale;
    let body_t = body_box[1] * phys_scale;
    let body_r = body_box[2] * phys_scale;
    let body_b = body_box[3] * phys_scale;
    let body_w = (body_r - body_l).max(1.0);
    let body_h = (body_b - body_t).max(1.0);
    let wall_inset = WALL_EDGE_INSET * phys_scale;

    let min_x = area.min.x - (body_l + wall_inset);
    let max_x = (area.max.x - (body_r - wall_inset)).max(min_x);
    let min_y = area.min.y - body_t;
    let max_y = (area.max.y - body_b).max(min_y);

    match edge {
        DockedEdge::Top => {
            // 旋转 180° 后脚底位于画布顶部 (win_h - body_b)；贴边隐藏时藏入顶边只露倒挂头部
            let tuck = if tucked { body_h * EDGE_TOP_TUCK_RATIO } else { 0.0 };
            let top_y = area.min.y - (win_h - body_b) - tuck;
            Pos2::new(pos.x.clamp(min_x, max_x), top_y)
        }
        DockedEdge::Bottom => Pos2::new(pos.x.clamp(min_x, max_x), max_y),
        DockedEdge::Left => {
            let tuck = if tucked {
                body_w * EDGE_PEEK_TUCK_RATIO
            } else {
                body_w * 0.08
            };
            let left_x = area.min.x - body_l - tuck;
            Pos2::new(left_x, pos.y.clamp(min_y, max_y))
        }
        DockedEdge::Right => {
            let tuck = if tucked {
                body_w * EDGE_PEEK_TUCK_RATIO
            } else {
                body_w * 0.08
            };
            let right_x = area.max.x - body_r + tuck;
            Pos2::new(right_x, pos.y.clamp(min_y, max_y))
        }
    }
}

pub(super) fn detect_edge_snap_multi(
    pos: Pos2,
    cur: &MonitorArea,
    monitors: &[MonitorArea],
    body_box: [f32; 4],
    eff_scale: f32,
    margin: f32,
) -> Option<DockedEdge> {
    if !pos.x.is_finite() || !pos.y.is_finite() {
        return None;
    }
    let phys_scale = eff_scale * sanitize_ppp(cur.scale);
    let body = body_rect_phys(pos, body_box, phys_scale);
    let area = cur.work;

    let mut best: Option<(DockedEdge, f32)> = None;
    let mut consider = |edge: DockedEdge, dist: f32| {
        if dist <= margin && best.is_none_or(|(_, best_d)| dist < best_d) {
            best = Some((edge, dist));
        }
    };

    if body.min.y <= area.min.y + margin
        && !edge_is_shared_for_dock(monitors, cur, DockedEdge::Top, body)
    {
        consider(DockedEdge::Top, (body.min.y - area.min.y).max(0.0));
    }
    if body.min.x <= area.min.x + margin
        && !edge_is_shared_for_dock(monitors, cur, DockedEdge::Left, body)
    {
        consider(DockedEdge::Left, (body.min.x - area.min.x).max(0.0));
    }
    if body.max.x >= area.max.x - margin
        && !edge_is_shared_for_dock(monitors, cur, DockedEdge::Right, body)
    {
        consider(DockedEdge::Right, (area.max.x - body.max.x).max(0.0));
    }
    if body.max.y >= area.max.y - margin {
        consider(DockedEdge::Bottom, (area.max.y - body.max.y).max(0.0));
    }
    best.map(|(e, _)| e)
}

pub(super) fn detect_restored_edge_on_monitor(
    saved_pos: Pos2,
    mon: &MonitorArea,
    monitors: &[MonitorArea],
    body_box: [f32; 4],
    eff_scale: f32,
) -> Option<DockedEdge> {
    if !saved_pos.x.is_finite() || !saved_pos.y.is_finite() {
        return None;
    }
    let scale = sanitize_ppp(mon.scale);
    let phys_scale = eff_scale * scale;
    let tol = 6.0 * scale;
    let area = mon.work;
    let body = body_rect_phys(saved_pos, body_box, phys_scale);
    let body_l = body_box[0] * phys_scale;
    let body_t = body_box[1] * phys_scale;
    let body_r = body_box[2] * phys_scale;
    let body_b = body_box[3] * phys_scale;
    let wall_inset = WALL_EDGE_INSET * phys_scale;
    let min_x = area.min.x - (body_l + wall_inset);
    let max_x = (area.max.x - (body_r - wall_inset)).max(min_x);
    let min_y = area.min.y - body_t;
    let max_y = (area.max.y - body_b).max(min_y);

    let top_target =
        snap_target_pos_with_tuck(DockedEdge::Top, saved_pos, area, body_box, eff_scale, scale, true);
    if (saved_pos.y - top_target.y).abs() <= tol
        && saved_pos.x >= min_x - 60.0 * scale
        && saved_pos.x <= max_x + 60.0 * scale
        && !edge_is_shared_for_dock(monitors, mon, DockedEdge::Top, body)
    {
        return Some(DockedEdge::Top);
    }
    let left_target = snap_target_pos_with_tuck(
        DockedEdge::Left,
        saved_pos,
        area,
        body_box,
        eff_scale,
        scale,
        true,
    );
    if (saved_pos.x - left_target.x).abs() <= tol
        && saved_pos.y >= min_y - 20.0 * scale
        && saved_pos.y <= max_y + 20.0 * scale
        && !edge_is_shared_for_dock(monitors, mon, DockedEdge::Left, body)
    {
        return Some(DockedEdge::Left);
    }
    let right_target = snap_target_pos_with_tuck(
        DockedEdge::Right,
        saved_pos,
        area,
        body_box,
        eff_scale,
        scale,
        true,
    );
    if (saved_pos.x - right_target.x).abs() <= tol
        && saved_pos.y >= min_y - 20.0 * scale
        && saved_pos.y <= max_y + 20.0 * scale
        && !edge_is_shared_for_dock(monitors, mon, DockedEdge::Right, body)
    {
        return Some(DockedEdge::Right);
    }
    None
}

/// 启动首次落位：优先恢复任意已连接显示器上的贴边态或原屏站位；若原副屏已断开则回收到最近可用屏。
pub(super) fn restore_initial_pos(
    saved_pos: Pos2,
    monitors: &[MonitorArea],
    body_box: [f32; 4],
    eff_scale: f32,
) -> (Pos2, Option<DockedEdge>, MonitorArea) {
    if saved_pos.x.is_finite() && saved_pos.y.is_finite() {
        for &mon in monitors {
            if let Some(edge) =
                detect_restored_edge_on_monitor(saved_pos, &mon, monitors, body_box, eff_scale)
            {
                let pos = snap_target_pos_with_tuck(
                    edge,
                    saved_pos,
                    mon.work,
                    body_box,
                    eff_scale,
                    mon.scale,
                    true,
                );
                return (pos, Some(edge), mon);
            }
        }
        for &mon in monitors {
            let center = body_rect_phys(saved_pos, body_box, eff_scale * mon.scale).center();
            if bounds_contains_half_open(mon.bounds, center) {
                let pos = clamp_outer_edges(saved_pos, &mon, monitors, body_box, eff_scale);
                return (pos, None, mon);
            }
        }
    }
    let fallback_mon = monitors
        .iter()
        .copied()
        .find(|m| m.primary)
        .or_else(|| monitors.first().copied())
        .unwrap_or_else(|| default_monitor_area(1.0));
    let target_mon = if saved_pos.x.is_finite() && saved_pos.y.is_finite() {
        let approx_center =
            body_rect_phys(saved_pos, body_box, eff_scale * fallback_mon.scale).center();
        monitor_for_point(monitors, approx_center)
    } else {
        fallback_mon
    };
    let pos = clamp_initial_pos(
        saved_pos,
        target_mon.work,
        body_box,
        eff_scale * target_mon.scale,
    );
    (pos, None, target_mon)
}
