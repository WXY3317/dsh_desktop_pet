use super::*;

// ---- 1:1 物理与弹弓数学纯函数（对齐 pet/physics.py & sprite_slingshot.py） ----

pub(super) fn soft_clamp_speed(speed: f32, cap: f32) -> f32 {
    if speed <= 0.0 || cap <= 0.0 {
        return 0.0;
    }
    cap * (1.0 - (-speed / cap).exp())
}

pub(super) fn slingshot_speed_scaled(
    distance: f32,
    minimum: f32,
    maximum: f32,
    base_speed: f32,
    cap: f32,
) -> f32 {
    if distance < minimum || maximum <= minimum || cap <= 0.0 {
        return 0.0;
    }
    let u = ((distance - minimum) / (maximum - minimum)).clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - u) * (1.0 - u);
    let raw = base_speed + (3.0 * cap - base_speed) * eased;
    soft_clamp_speed(raw, cap)
}

pub(super) fn slingshot_deformation(pull: Vec2, progress: f32) -> (f32, f32) {
    let p = progress.clamp(0.0, 1.0);
    let dist = pull.length();
    if dist <= 1e-6 || p <= 0.0 {
        return (1.0, 1.0);
    }
    let ux = pull.x / dist;
    let uy = pull.y / dist;
    let stretch = 1.0 + (SLINGSHOT_MAX_DEFORMATION - 1.0) * p;
    let squeeze = 1.0 - (1.0 - 1.0 / SLINGSHOT_MAX_DEFORMATION) * p;
    (
        (stretch * ux).hypot(squeeze * uy),
        (stretch * uy).hypot(squeeze * ux),
    )
}

pub(super) fn trajectory_anchor(character_rect: Rect, launch: Vec2) -> Pos2 {
    let len = launch.length();
    if len <= 1e-6 {
        return character_rect.center();
    }
    let ux = launch.x / len;
    let uy = launch.y / len;
    let hw = character_rect.width() * 0.5;
    let hh = character_rect.height() * 0.5;
    let mut dist = f32::INFINITY;
    if ux.abs() > 1e-6 {
        dist = dist.min(hw / ux.abs());
    }
    if uy.abs() > 1e-6 {
        dist = dist.min(hh / uy.abs());
    }
    if !dist.is_finite() {
        return character_rect.center();
    }
    let c = character_rect.center();
    Pos2::new(c.x + ux * dist, c.y + uy * dist)
}
