use eframe::egui::{self, Color32, Pos2, Rect, Vec2};

use super::config::WorkBuddyModel;

/// 自绘侧栏折叠图标（避免 Windows 字体缺失 `◧` 渲染成空白方块 `□`）。
pub(super) fn draw_sidebar_toggle_icon(ui: &mut egui::Ui, fg: Color32, hover_bg: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(24.0, 24.0), egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, hover_bg);
    }
    let icon = Rect::from_center_size(rect.center(), Vec2::new(14.0, 12.0));
    let stroke = egui::Stroke::new(1.3_f32, fg);
    ui.painter()
        .rect_stroke(icon, 2.5, stroke, egui::StrokeKind::Inside);
    let split_x = icon.left() + 4.8;
    ui.painter().vline(split_x, icon.y_range(), stroke);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 无边框下拉触发器（文本 + 矢量下拉箭头 `v`，避免 Windows 缺失 `▾` 显示成方块 `□`）。
pub(super) fn draw_ghost_dropdown_trigger(
    ui: &mut egui::Ui,
    label: &str,
    fg: Color32,
    hover_bg: Color32,
    tooltip: &str,
) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        egui::FontId::new(12.5, egui::FontFamily::Name("chat".into())),
        fg,
    );
    let pad_x = 7.0_f32;
    let chevron_space = 13.0_f32;
    let total_w = galley.size().x + pad_x * 2.0 + chevron_space;
    let total_h = 24.0_f32;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(total_w, total_h), egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 7.0, hover_bg);
    }
    let text_pos = Pos2::new(
        rect.left() + pad_x,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, fg);
    // 矢量向下小箭头 (v)
    let cx = rect.right() - pad_x - 3.5;
    let cy = rect.center().y + 0.5;
    let stroke = egui::Stroke::new(1.3_f32, fg);
    ui.painter().add(egui::Shape::line(
        vec![
            Pos2::new(cx - 3.2, cy - 1.6),
            Pos2::new(cx, cy + 1.8),
            Pos2::new(cx + 3.2, cy - 1.6),
        ],
        stroke,
    ));
    resp.on_hover_text(tooltip)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[derive(Clone, Copy)]
pub(super) enum VecIcon {
    Copy,
    Edit,
    Resend,
    Regen,
}

/// 仿 Codex 悬停操作栏 13px 矢量图标按钮（复制 / 编辑 / 撤回重发 / 重新生成）。
pub(super) fn draw_vec_icon_btn(
    ui: &mut egui::Ui,
    kind: VecIcon,
    fg: Color32,
    fg_hover: Color32,
    hover_bg: Color32,
    tooltip: &str,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(22.0, 22.0), egui::Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.painter().rect_filled(rect, 6.0, hover_bg);
    }
    let col = if hovered { fg_hover } else { fg };
    let st = egui::Stroke::new(1.25_f32, col);
    let c = rect.center();
    let p = ui.painter();

    match kind {
        VecIcon::Copy => {
            // 双重叠圆角方框（Codex 复制图标）
            let front = Rect::from_min_size(Pos2::new(c.x - 4.8, c.y - 2.6), Vec2::new(7.2, 8.0));
            p.rect_stroke(front, 1.8, st, egui::StrokeKind::Inside);
            p.add(egui::Shape::line(
                vec![
                    Pos2::new(c.x - 2.2, c.y - 2.8),
                    Pos2::new(c.x - 2.2, c.y - 5.0),
                    Pos2::new(c.x + 4.8, c.y - 5.0),
                    Pos2::new(c.x + 4.8, c.y + 2.8),
                    Pos2::new(c.x + 2.6, c.y + 2.8),
                ],
                st,
            ));
        }
        VecIcon::Edit => {
            // 斜向铅笔（Codex 编辑图标）
            let tip = Pos2::new(c.x - 4.6, c.y + 4.6);
            let p1 = Pos2::new(c.x - 4.2, c.y + 1.8);
            let p2 = Pos2::new(c.x + 2.2, c.y - 4.6);
            let p3 = Pos2::new(c.x + 4.6, c.y - 2.2);
            let p4 = Pos2::new(c.x - 1.8, c.y + 4.2);
            p.add(egui::Shape::closed_line(vec![tip, p1, p2, p3, p4], st));
            p.line_segment(
                [Pos2::new(c.x + 0.6, c.y - 3.0), Pos2::new(c.x + 3.0, c.y - 0.6)],
                st,
            );
        }
        VecIcon::Resend => {
            // 撤回重发回弯箭头
            p.add(egui::Shape::line(
                vec![
                    Pos2::new(c.x - 4.5, c.y - 1.2),
                    Pos2::new(c.x + 1.8, c.y - 1.2),
                    Pos2::new(c.x + 4.0, c.y + 0.6),
                    Pos2::new(c.x + 4.0, c.y + 3.2),
                    Pos2::new(c.x + 1.6, c.y + 4.5),
                    Pos2::new(c.x - 2.0, c.y + 4.5),
                ],
                st,
            ));
            p.add(egui::Shape::line(
                vec![
                    Pos2::new(c.x - 1.8, c.y - 3.8),
                    Pos2::new(c.x - 4.6, c.y - 1.2),
                    Pos2::new(c.x - 1.8, c.y + 1.4),
                ],
                st,
            ));
        }
        VecIcon::Regen => {
            // 环形刷新箭头
            let r = 4.6_f32;
            let mut pts = Vec::with_capacity(14);
            for i in 0..=12 {
                let ang = -0.35_f32 + (i as f32 / 12.0) * 5.0_f32;
                pts.push(Pos2::new(c.x + r * ang.cos(), c.y + r * ang.sin()));
            }
            p.add(egui::Shape::line(pts, st));
            let tip = Pos2::new(c.x + r * (-0.35_f32).cos(), c.y + r * (-0.35_f32).sin());
            p.add(egui::Shape::line(
                vec![
                    Pos2::new(tip.x - 3.0, tip.y - 1.4),
                    tip,
                    Pos2::new(tip.x + 0.8, tip.y - 3.2),
                ],
                st,
            ));
        }
    }

    resp.on_hover_text(tooltip)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// 无边框下拉弹出菜单中的统一选项行。
pub(super) fn draw_popup_option(
    ui: &mut egui::Ui,
    label: &str,
    selected: bool,
    dark: bool,
    text_primary: Color32,
) -> bool {
    let width = ui.available_width().max(120.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 28.0), egui::Sense::click());
    let bg = if selected {
        if dark {
            Color32::from_rgb(36, 46, 68)
        } else {
            Color32::from_rgb(238, 244, 255)
        }
    } else if resp.hovered() {
        if dark {
            Color32::from_rgb(38, 43, 54)
        } else {
            Color32::from_rgb(243, 245, 250)
        }
    } else {
        Color32::TRANSPARENT
    };
    let p = ui.painter();
    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, 7.0, bg);
    }
    let text_g = p.layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(12.0),
        text_primary,
    );
    let cy = rect.center().y;
    p.galley(
        Pos2::new(rect.left() + 8.0, cy - text_g.size().y * 0.5),
        text_g,
        text_primary,
    );
    if selected {
        let chk_col = Color32::from_rgb(59, 130, 246);
        let chk = p.layout_no_wrap("✓".to_string(), egui::FontId::proportional(12.0), chk_col);
        p.galley(
            Pos2::new(rect.right() - 8.0 - chk.size().x, cy - chk.size().y * 0.5),
            chk,
            chk_col,
        );
    }
    ui.add_space(2.0);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// WorkBuddy 模型下拉选项行：左侧名称 + 优惠/等级徽章，右侧固定对齐消耗速率（如 `0.11x`）与选中勾选。
pub(super) fn draw_workbuddy_model_option(
    ui: &mut egui::Ui,
    model: &WorkBuddyModel,
    selected: bool,
    dark: bool,
    text_primary: Color32,
    text_secondary: Color32,
) -> bool {
    let width = ui.available_width().max(240.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 30.0), egui::Sense::click());
    let hovered = resp.hovered();
    let bg = if selected {
        if dark {
            Color32::from_rgb(44, 49, 60)
        } else {
            Color32::from_rgb(236, 242, 255)
        }
    } else if hovered {
        if dark {
            Color32::from_rgb(38, 42, 52)
        } else {
            Color32::from_rgb(243, 245, 250)
        }
    } else {
        Color32::TRANSPARENT
    };
    let p = ui.painter();
    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, 7.5, bg);
    }

    let cy = rect.center().y;

    // 右侧固定对齐列：最右 18px 留给勾选符号 ✓，紧邻左侧为消耗速率（如 0.15x / 0.00x / 0.69x）
    let check_right = rect.right() - 8.0;
    let rate_right = rect.right() - 26.0;
    if selected {
        let chk_col = Color32::from_rgb(16, 185, 129);
        let chk = p.layout_no_wrap("✓".to_string(), egui::FontId::proportional(12.5), chk_col);
        p.galley(
            Pos2::new(check_right - chk.size().x, cy - chk.size().y * 0.5),
            chk,
            chk_col,
        );
    }

    let mut left_max_x = rate_right - 8.0;
    if !model.credits.is_empty() {
        let is_free = model.credits == "0.00x";
        let rate_col = if is_free {
            Color32::from_rgb(16, 185, 129)
        } else if selected {
            text_primary
        } else {
            text_secondary
        };
        let rate_g = p.layout_no_wrap(
            model.credits.clone(),
            egui::FontId::monospace(11.5),
            rate_col,
        );
        let rate_x = rate_right - rate_g.size().x;
        p.galley(
            Pos2::new(rate_x, cy - rate_g.size().y * 0.5),
            rate_g,
            rate_col,
        );
        left_max_x = (rate_x - 8.0).max(rect.left() + 60.0);
    }

    // 左侧：模型名称 + 可选徽章胶囊（限时免费 / 夜间折扣 / 订阅优先）
    let mut cursor_x = rect.left() + 9.0;
    let badge_reserve = if let Some(lbl) = &model.badge_label {
        let g = p.layout_no_wrap(lbl.clone(), egui::FontId::proportional(10.0), Color32::WHITE);
        g.size().x + 18.0
    } else {
        0.0
    };
    let name_max_w = (left_max_x - cursor_x - badge_reserve).max(48.0);
    let name_g = p.layout_no_wrap(
        model.name.clone(),
        egui::FontId::proportional(12.5),
        text_primary,
    );
    let name_w = name_g.size().x;
    let name_h = name_g.size().y;
    let name_clip = Rect::from_min_max(
        Pos2::new(cursor_x, rect.top()),
        Pos2::new((cursor_x + name_max_w).min(left_max_x), rect.bottom()),
    );
    p.with_clip_rect(name_clip).galley(
        Pos2::new(cursor_x, cy - name_h * 0.5),
        name_g,
        text_primary,
    );
    cursor_x += name_w.min(name_max_w) + 6.0;

    if let Some(lbl) = &model.badge_label {
        let accent = model
            .badge_color
            .unwrap_or(Color32::from_rgb(16, 185, 129));
        let badge_g = p.layout_no_wrap(lbl.clone(), egui::FontId::proportional(10.0), accent);
        let bw = badge_g.size().x + 10.0;
        let bh = 17.0;
        if cursor_x + bw <= left_max_x + 2.0 {
            let b_rect = Rect::from_min_size(Pos2::new(cursor_x, cy - bh * 0.5), Vec2::new(bw, bh));
            let fill = Color32::from_rgba_unmultiplied(
                accent.r(),
                accent.g(),
                accent.b(),
                if dark { 34 } else { 26 },
            );
            let stroke = Color32::from_rgba_unmultiplied(
                accent.r(),
                accent.g(),
                accent.b(),
                if dark { 125 } else { 140 },
            );
            p.rect_filled(b_rect, 8.5, fill);
            p.rect_stroke(
                b_rect,
                8.5,
                egui::Stroke::new(0.9_f32, stroke),
                egui::StrokeKind::Inside,
            );
            p.galley(
                Pos2::new(
                    b_rect.center().x - badge_g.size().x * 0.5,
                    b_rect.center().y - badge_g.size().y * 0.5,
                ),
                badge_g,
                accent,
            );
        }
    }

    ui.add_space(2.0);
    let resp = if model.tooltip.is_empty() {
        resp
    } else {
        resp.on_hover_text(&model.tooltip)
    };
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// 仿 Codex 输入框右下角圆形声波语音通话按钮（全矢量绘制，无缺字方块风险）。
pub(super) fn draw_voice_call_btn(
    ui: &mut egui::Ui,
    active: bool,
    speaking: bool,
    audio_level: f32,
    prominent: bool,
    dark: bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(32.0, 32.0), egui::Sense::click());
    let hovered = resp.hovered();
    let t = ui.input(|i| i.time) as f32;

    let (bg, fg) = if active {
        if speaking {
            (
                if hovered { Color32::from_rgb(37, 99, 235) } else { Color32::from_rgb(59, 130, 246) },
                Color32::WHITE,
            )
        } else {
            (
                if hovered { Color32::from_rgb(5, 150, 105) } else { Color32::from_rgb(16, 185, 129) },
                Color32::WHITE,
            )
        }
    } else if prominent {
        (
            if hovered { Color32::from_rgb(29, 78, 216) } else { Color32::from_rgb(37, 99, 235) },
            Color32::WHITE,
        )
    } else if dark {
        (
            if hovered { Color32::from_rgb(50, 62, 86) } else { Color32::from_rgb(38, 46, 64) },
            Color32::from_rgb(147, 197, 253),
        )
    } else {
        (
            if hovered { Color32::from_rgb(219, 234, 254) } else { Color32::from_rgb(235, 243, 254) },
            Color32::from_rgb(37, 99, 235),
        )
    };

    let center = rect.center();
    let radius = rect.width() * 0.5;
    if active {
        // 通话中柔和外圈呼吸光晕
        let pulse = 0.5 + 0.5 * (t * 4.2).sin();
        let ring_alpha = (38.0 + 36.0 * pulse) as u8;
        ui.painter().circle_filled(
            center,
            radius + 2.5 + 1.5 * pulse,
            Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), ring_alpha),
        );
    }
    ui.painter().circle_filled(center, radius, bg);

    let energy = if active {
        if speaking {
            0.78
        } else {
            (0.32 + audio_level * 1.4).clamp(0.32, 1.0)
        }
    } else {
        0.0
    };
    draw_voice_wave_bars(ui.painter(), center, 15.0, 13.0, fg, energy, t, active);

    let tip = if active {
        "语音通话中（点击挂断）"
    } else {
        "开启语音通话（直接说话提问，AI 语音朗读回复）"
    };
    resp.on_hover_text(tip)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// 5 柱圆角矢量声波图标（静态呈现对称音浪，通话中按实时音频能量脉动）。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_voice_wave_bars(
    painter: &egui::Painter,
    center: Pos2,
    width: f32,
    max_height: f32,
    color: Color32,
    energy: f32,
    time_secs: f32,
    animate: bool,
) {
    const BASE: [f32; 5] = [0.34, 0.68, 1.0, 0.68, 0.34];
    const PHASE: [f32; 5] = [0.0, 1.3, 2.5, 3.8, 5.0];
    let bar_w = 2.0_f32;
    let step = (width - bar_w) / 4.0;
    let start_x = center.x - width * 0.5 + bar_w * 0.5;

    for i in 0..5 {
        let ratio = if animate {
            let wave = 0.5 + 0.5 * (time_secs * 7.2 + PHASE[i]).sin();
            (BASE[i] * 0.38 + (0.22 + 0.78 * wave) * energy * (0.65 + 0.35 * BASE[i])).clamp(0.22, 1.0)
        } else {
            BASE[i]
        };
        let h = (max_height * ratio).max(2.6);
        let x = start_x + i as f32 * step;
        let rect = Rect::from_center_size(Pos2::new(x, center.y), Vec2::new(bar_w, h));
        painter.rect_filled(rect, bar_w * 0.5, color);
    }
}
