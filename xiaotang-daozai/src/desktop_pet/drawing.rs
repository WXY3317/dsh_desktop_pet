use super::*;

pub(super) fn rotate_point_around(p: Pos2, pivot: Pos2, angle_rad: f32) -> Pos2 {
    let (sin_a, cos_a) = angle_rad.sin_cos();
    let d = p - pivot;
    Pos2::new(
        pivot.x + d.x * cos_a - d.y * sin_a,
        pivot.y + d.x * sin_a + d.y * cos_a,
    )
}

pub(super) fn costume_draw_rect(
    tex_size: Vec2,
    full: Rect,
    body_box: [f32; 4],
    eff_scale: f32,
    feet_anchor_y: f32,
    squish_x: f32,
    squish_y: f32,
) -> Rect {
    let aspect = (tex_size.x / tex_size.y.max(1.0)).clamp(0.4, 2.5);
    let base_h = (body_box[3] - body_box[1]) * eff_scale * 1.06;
    let draw_ch = base_h * squish_y;
    let draw_cw = base_h * aspect * squish_x;
    let body_cx = full.left() + (body_box[0] + body_box[2]) * 0.5 * eff_scale;
    Rect::from_min_size(
        Pos2::new(body_cx - draw_cw * 0.5, feet_anchor_y - draw_ch),
        Vec2::new(draw_cw, draw_ch),
    )
}

/// 无纹理兜底命中：按未外扩的真实 `body_box` 反旋转判定，避免扩大透明边缘。
pub(super) fn body_box_hit_test(
    local_pos: Pos2,
    full: Rect,
    body_box: [f32; 4],
    eff_scale: f32,
    rot_pivot: Pos2,
    angle_rad: f32,
) -> bool {
    let unrotated = if angle_rad.abs() > 1e-4 {
        rotate_point_around(local_pos, rot_pivot, -angle_rad)
    } else {
        local_pos
    };
    let rect = Rect::from_min_max(
        Pos2::new(
            full.left() + body_box[0] * eff_scale,
            full.top() + body_box[1] * eff_scale,
        ),
        Pos2::new(
            full.left() + body_box[2] * eff_scale,
            full.top() + body_box[3] * eff_scale,
        ),
    );
    rect.contains(unrotated)
}

/// 决定桌宠窗口当前帧是否应开启鼠标穿透：
/// - 拖拽/弹弓蓄力或右键菜单打开期间：保持可交互（不穿透）；
/// - 鼠标是在穿透状态或窗外按下（正在操作下层窗口）：松开前全程保持穿透；
/// - 鼠标是在桌宠实体上按下且尚未松开：保持可交互，防止轻点边缘抖动丢点击；
/// - 其余悬停状态：仅当命中角色非透明像素时接收输入，透明空白区与对话气泡全部穿透。
pub(super) fn should_passthrough_mouse(
    pixel_hit: bool,
    mode: PetMode,
    context_menu_open: bool,
    any_btn_down: bool,
    foreign_pointer_down: bool,
) -> bool {
    if matches!(mode, PetMode::Dragging | PetMode::SlingshotAim) || context_menu_open {
        return false;
    }
    if foreign_pointer_down {
        return true;
    }
    if any_btn_down {
        return false;
    }
    !pixel_hit
}

pub(super) fn paint_rotated_image(
    painter: &egui::Painter,
    tex_id: egui::TextureId,
    rect: Rect,
    uv: Rect,
    pivot: Pos2,
    angle_rad: f32,
    tint: Color32,
) {
    let mut mesh = egui::Mesh::with_texture(tex_id);
    let corners = [
        (rect.left_top(), Pos2::new(uv.min.x, uv.min.y)),
        (rect.right_top(), Pos2::new(uv.max.x, uv.min.y)),
        (rect.right_bottom(), Pos2::new(uv.max.x, uv.max.y)),
        (rect.left_bottom(), Pos2::new(uv.min.x, uv.max.y)),
    ];
    for (p, uv_pt) in corners {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: rotate_point_around(p, pivot, angle_rad),
            uv: uv_pt,
            color: tint,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}
