//! 原生 Rust 1:1 桌宠引擎：
//! - 直接加载 `dsh_codex/assets/characters/<id>/frameseq/` 的透明 `.webp` 帧序列动画（待机/点击/拖拽/奔跑/89个随机动作）；
//! - 1:1 还原原版 640×360（16:9）画布比例、DEFAULT_SCALE=0.72 原始显示尺寸与 `manifest.json` body_box 精准贴边碰撞；
//! - 1:1 移植 `pet/physics.py` 2D 物理引擎与 `pet/sprite_slingshot.py` 弹弓蓄力拉拽发射（橡皮带 + 12 点抛物线预测轨迹 + 各向异性拉伸形变）；
//! - 自主巡游与随机动作行为机 + CrossPet / dsh_codex AI 工作状态实时联动。

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Pos2, Rect, TextureHandle, Vec2};

// ---- 1:1 对齐 pet/catalog.py 画布与默认尺寸 ----
const CANVAS_W: f32 = 640.0;
const CANVAS_H: f32 = 360.0;
const DEFAULT_SCALE: f32 = 0.72; // 640 * 0.72 = 460.8px, 360 * 0.72 = 259.2px
const DEFAULT_BODY_BOX: [f32; 4] = [212.0, 60.0, 428.0, 330.0];
// 像素级命中阈值：过滤纯透明背景与 WebP 压缩边缘噪点，仅对真实可见角色像素响应交互
const ALPHA_HIT_THRESHOLD: u8 = 24;
// 左右屏边碰撞内收（逻辑 640×360 画布像素），让衣摆/发梢真正贴到屏边再反弹
const WALL_EDGE_INSET: f32 = 16.0;
// 自动贴边吸附阈值（逻辑 640×360 画布像素）与贴边隐藏/探头比例
const EDGE_SNAP_MARGIN: f32 = 56.0;
const EDGE_PEEK_ANGLE_DEG: f32 = 45.0;
const EDGE_PEEK_TUCK_RATIO: f32 = 0.48;
const EDGE_TOP_TUCK_RATIO: f32 = 0.50;
const EDGE_PEEK_HOLD_SECS: f32 = 2.0;

// ---- 1:1 对齐 pet/physics.py 物理常量 ----
const GRAVITY: f32 = 1400.0;
const RESTITUTION: f32 = 0.68;
const GROUND_FRICTION: f32 = 2.5;
const GROUND_BOUNCE_STOP_VY: f32 = 120.0;
const WALL_BOUNCE_STOP_VX: f32 = 60.0;
const REST_VX: f32 = 15.0;
const DEAD_ZONE_SPEED: f32 = 500.0;
const MAX_THROW_SPEED: f32 = 4800.0;
const TRAIL_KEEP_SEC: f32 = 0.15;
const RELEASE_STALE_SEC: f32 = 0.15;
const BASE_FPS: f32 = 24.0;

// ---- 1:1 对齐 pet/physics.py & sprite_slingshot.py 弹弓常量 ----
const SLINGSHOT_MIN_DISTANCE: f32 = 24.0;
const SLINGSHOT_MAX_DISTANCE: f32 = 160.0;
const SLINGSHOT_BASE_SPEED: f32 = 900.0;
const SLINGSHOT_MAX_DEFORMATION: f32 = 1.3;
const SLINGSHOT_TRAJ_DURATION: f32 = 0.8;
const SLINGSHOT_TRAJ_POINTS: usize = 12;
const TRAJECTORY_RADIUS: f32 = 3.0;
const TRAJECTORY_RADIUS_MIN: f32 = 1.5;

#[derive(Clone, Debug)]
pub struct ClipEntry {
    pub name: String,
    pub frames: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct CharacterMeta {
    pub id: String,
    pub name: String,
    pub outfit: String,
    pub greeting: String,
    pub lines: HashMap<String, Vec<String>>,
    pub dir: PathBuf,
    pub body_box: [f32; 4], // 逻辑 640×360 坐标下的 [x1, y1, x2, y2]
    pub clips: HashMap<String, Vec<ClipEntry>>, // idle / click / drag / move / turn / random / events
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PetAction {
    None,
    OpenChat,
    OpenSettings,
    ToggleProxy,
    HidePet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PetMode {
    Idle,
    ClickReact,
    Dragging,
    SlingshotAim,
    Thrown,
    RandomAct,
    Wandering,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DockedEdge {
    Left,
    Right,
    Top,
    Bottom,
}

impl DockedEdge {
    fn target_angle_deg(self) -> f32 {
        match self {
            DockedEdge::Left => EDGE_PEEK_ANGLE_DEG,
            DockedEdge::Right => -EDGE_PEEK_ANGLE_DEG,
            DockedEdge::Top => 180.0,
            DockedEdge::Bottom => 0.0,
        }
    }
}

/// 位压缩的逐像素不透明掩码（1 bit / pixel），用于桌宠透明区域精准穿透与实体命中判定。
#[derive(Clone, Debug)]
struct AlphaMask {
    width: u32,
    height: u32,
    bits: Vec<u8>,
}

impl AlphaMask {
    fn from_rgba(rgba: &image::RgbaImage, threshold: u8) -> Self {
        let width = rgba.width();
        let height = rgba.height();
        let total = (width as usize).saturating_mul(height as usize);
        let mut bits = vec![0u8; total.div_ceil(8)];
        for (idx, px) in rgba.pixels().enumerate() {
            if px[3] >= threshold {
                bits[idx >> 3] |= 1u8 << (idx & 7);
            }
        }
        Self {
            width,
            height,
            bits,
        }
    }

    fn is_opaque(&self, x: u32, y: u32) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let idx = (y as usize) * (self.width as usize) + (x as usize);
        (self.bits[idx >> 3] & (1u8 << (idx & 7))) != 0
    }

    /// 将窗口局部逻辑坐标 `local_pos` 按旋转、缩放与水平翻转反算回原图像素，判断是否落在可见角色像素上。
    fn hit_test(
        &self,
        local_pos: Pos2,
        draw_rect: Rect,
        rot_pivot: Pos2,
        angle_rad: f32,
        flip_x: bool,
    ) -> bool {
        if self.width == 0
            || self.height == 0
            || draw_rect.width() <= 0.0
            || draw_rect.height() <= 0.0
            || !local_pos.x.is_finite()
            || !local_pos.y.is_finite()
        {
            return false;
        }
        let unrotated = if angle_rad.abs() > 1e-4 {
            rotate_point_around(local_pos, rot_pivot, -angle_rad)
        } else {
            local_pos
        };
        if !draw_rect.contains(unrotated) {
            return false;
        }
        let mut u = ((unrotated.x - draw_rect.left()) / draw_rect.width()).clamp(0.0, 1.0);
        let v = ((unrotated.y - draw_rect.top()) / draw_rect.height()).clamp(0.0, 1.0);
        if flip_x {
            u = 1.0 - u;
        }
        let px = ((u * self.width as f32).floor() as i32).clamp(0, self.width as i32 - 1) as u32;
        let py = ((v * self.height as f32).floor() as i32).clamp(0, self.height as i32 - 1) as u32;
        self.is_opaque(px, py)
    }
}

#[derive(Clone)]
struct FrameAsset {
    tex: TextureHandle,
    alpha: Arc<AlphaMask>,
}

struct ActiveClip {
    category: String,
    frames: Vec<PathBuf>,
    frame_idx: usize,
    frame_acc: f32,
    looping: bool,
    cache: HashMap<usize, FrameAsset>,
}

impl ActiveClip {
    fn from_entry(category: &str, entry: &ClipEntry, looping: bool) -> Self {
        Self {
            category: category.to_string(),
            frames: entry.frames.clone(),
            frame_idx: 0,
            frame_acc: 0.0,
            looping,
            cache: HashMap::new(),
        }
    }

    fn current_asset(&mut self, ctx: &egui::Context, char_id: &str) -> Option<FrameAsset> {
        if self.frames.is_empty() {
            return None;
        }
        let idx = self.frame_idx % self.frames.len();
        if let Some(asset) = self.cache.get(&idx) {
            return Some(asset.clone());
        }
        let path = &self.frames[idx];
        let bytes = std::fs::read(path).ok()?;
        let img = image::load_from_memory(&bytes).ok()?;
        let rgba = img.to_rgba8();
        let alpha = Arc::new(AlphaMask::from_rgba(&rgba, ALPHA_HIT_THRESHOLD));
        let size = [rgba.width() as usize, rgba.height() as usize];
        let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
        let tex = ctx.load_texture(
            format!("pet-fseq-{}-{}-{}", char_id, self.category, idx),
            color_img,
            egui::TextureOptions::LINEAR,
        );
        let asset = FrameAsset { tex, alpha };
        // 仅保留当前帧前后少量滑窗纹理（最多 8 帧），避免 200+ 帧全量常驻导致 200MB+ 显存飙升与批量释放卡顿
        if self.cache.len() >= 8 {
            let total = self.frames.len();
            self.cache.retain(|&k, _| {
                let dist = k.abs_diff(idx).min(total.saturating_sub(k.abs_diff(idx)));
                dist <= 3
            });
            if self.cache.len() >= 8 {
                self.cache.clear();
            }
        }
        self.cache.insert(idx, asset.clone());
        Some(asset)
    }

    /// 推进帧动画；非循环动画播完返回 true。
    fn advance(&mut self, dt: f32, speed_mult: f32) -> bool {
        if self.frames.len() <= 1 {
            return !self.looping;
        }
        let step = 1.0 / (BASE_FPS * speed_mult.clamp(0.5, 2.5));
        self.frame_acc += dt;
        while self.frame_acc >= step {
            self.frame_acc -= step;
            if self.frame_idx + 1 >= self.frames.len() {
                if self.looping {
                    self.frame_idx = 0;
                } else {
                    return true;
                }
            } else {
                self.frame_idx += 1;
            }
        }
        false
    }
}

#[derive(Clone, Debug)]
pub struct CostumeMeta {
    pub id: String,
    pub name: String,
    pub accent: Color32,
    pub greeting: String,
    pub dir: PathBuf,
    pub lines: HashMap<String, Vec<String>>,
}

#[derive(Clone, Debug)]
struct ActiveCostume {
    char_id: String,
    pose: String,
    until: Option<Instant>,
    manual: bool,
}

pub struct DesktopPet {
    pub characters: Vec<CharacterMeta>,
    pub chars_dir: Option<PathBuf>,
    pub costumes: Vec<CostumeMeta>,
    costume_tex_cache: HashMap<(String, String), FrameAsset>,
    active_costume: Option<ActiveCostume>,
    chat_was_busy: bool,
    dialogue_mode: String, // "whale_maid" | "legacy"
    active_char_id: String,
    clip: Option<ActiveClip>,
    mode: PetMode,
    // 2D 物理状态（物理虚拟屏坐标：窗口左上角，多屏与混 DPI 统一连续坐标）
    pos: Pos2,
    vel: Vec2,
    dragging_offset_logical: Vec2,
    drag_trail: VecDeque<(Instant, Pos2)>,
    // 弹弓蓄力状态（物理虚拟屏坐标，1:1 对齐 sprite_slingshot.py）
    sling_anchor_pos: Pos2,
    sling_anchor_cursor: Pos2,
    sling_cursor: Pos2,
    sling_pull: Vec2,
    lbtn_was_down: bool,
    rbtn_was_down: bool,
    esc_was_down: bool,
    // 透明区动态鼠标穿透状态
    mouse_passthrough: bool,
    last_cmd_passthrough: Option<bool>,
    foreign_pointer_down: bool,
    pointer_pressed_on_pet: bool,
    context_menu_open: bool,
    pet_hwnd: Option<isize>,
    // 行为机
    wander_dir: f32,
    wander_until: Option<Instant>,
    next_behavior_at: Instant,
    // 碰撞 / 弹弓挤压形变
    squish_x: f32,
    squish_y: f32,
    // 自动贴边状态（贴上边旋转 180° 藏入顶边，贴左右边 ±45° 藏边探头，悬停/点击滑出）
    docked_edge: Option<DockedEdge>,
    dock_angle_deg: f32,
    dock_target_pos: Option<Pos2>,
    dock_peek_out_until: Option<Instant>,
    dock_save_pending: bool,
    // 气泡与状态联动
    bubble_text: String,
    bubble_until: Option<Instant>,
    last_frame: Instant,
    last_state_poll: Instant,
    last_ai_state: String,
    rng_counter: usize,
    placed: bool,
    last_win_size: Vec2,
    last_vp_ppp: f32,
    overlay_last_bounds: Option<Rect>,
    overlay_last_ppp: f32,
    pub observed_pos: Option<[f32; 2]>,
}

impl Default for DesktopPet {
    fn default() -> Self {
        Self::new("")
    }
}

impl DesktopPet {
    pub fn new(custom_dir: &str) -> Self {
        let dir = find_assets_characters_dir(custom_dir);
        let characters = dir.as_deref().map(scan_characters).unwrap_or_default();
        let costumes = find_crosspet_characters_dir()
            .as_deref()
            .map(scan_costumes)
            .unwrap_or_default();
        let now = Instant::now();
        Self {
            characters,
            chars_dir: dir,
            costumes,
            costume_tex_cache: HashMap::new(),
            active_costume: None,
            chat_was_busy: false,
            dialogue_mode: "whale_maid".into(),
            active_char_id: String::new(),
            clip: None,
            mode: PetMode::Idle,
            pos: Pos2::new(1120.0, 520.0),
            vel: Vec2::ZERO,
            dragging_offset_logical: Vec2::ZERO,
            drag_trail: VecDeque::with_capacity(32),
            sling_anchor_pos: Pos2::ZERO,
            sling_anchor_cursor: Pos2::ZERO,
            sling_cursor: Pos2::ZERO,
            sling_pull: Vec2::ZERO,
            lbtn_was_down: false,
            rbtn_was_down: false,
            esc_was_down: false,
            mouse_passthrough: true,
            last_cmd_passthrough: None,
            foreign_pointer_down: false,
            pointer_pressed_on_pet: false,
            context_menu_open: false,
            pet_hwnd: None,
            wander_dir: 1.0,
            wander_until: None,
            next_behavior_at: now + Duration::from_secs(12),
            squish_x: 1.0,
            squish_y: 1.0,
            docked_edge: None,
            dock_angle_deg: 0.0,
            dock_target_pos: None,
            dock_peek_out_until: None,
            dock_save_pending: false,
            bubble_text: String::new(),
            bubble_until: None,
            last_frame: now,
            last_state_poll: now - Duration::from_secs(5),
            last_ai_state: String::new(),
            rng_counter: 0,
            placed: false,
            last_win_size: Vec2::ZERO,
            last_vp_ppp: 0.0,
            overlay_last_bounds: None,
            overlay_last_ppp: 0.0,
            observed_pos: None,
        }
    }

    pub fn reload_dir(&mut self, custom_dir: &str) {
        let dir = find_assets_characters_dir(custom_dir);
        if dir != self.chars_dir {
            self.chars_dir = dir;
            self.characters = self.chars_dir.as_deref().map(scan_characters).unwrap_or_default();
            self.clip = None;
            self.active_char_id.clear();
        }
    }

    pub fn set_dialogue_mode(&mut self, mode: &str) {
        if matches!(mode, "whale_maid" | "legacy") && self.dialogue_mode != mode {
            self.dialogue_mode = mode.to_string();
        }
    }

    pub fn say(&mut self, text: impl Into<String>, secs: u64) {
        let t = text.into().trim().to_string();
        if t.is_empty() {
            return;
        }
        self.bubble_text = t;
        self.bubble_until = Some(Instant::now() + Duration::from_secs(secs.max(2)));
    }

    fn current_character<'a>(&'a self, id: &str) -> Option<&'a CharacterMeta> {
        self.characters
            .iter()
            .find(|c| c.id == id)
            .or_else(|| self.characters.iter().find(|c| c.id == "shenshen"))
            .or_else(|| self.characters.first())
    }

    fn current_body_box(&self, id: &str) -> [f32; 4] {
        self.current_character(id)
            .map(|c| c.body_box)
            .unwrap_or(DEFAULT_BODY_BOX)
    }

    fn pick_clip(&mut self, char_id: &str, category: &str, looping: bool) {
        let Some(meta) = self.current_character(char_id).cloned() else {
            return;
        };
        let list = meta
            .clips
            .get(category)
            .filter(|v| !v.is_empty())
            .or_else(|| meta.clips.get("idle").filter(|v| !v.is_empty()))
            .or_else(|| meta.clips.values().find(|v| !v.is_empty()));
        if let Some(entries) = list {
            let idx = self.rng_counter % entries.len();
            self.rng_counter = self.rng_counter.wrapping_add(1);
            self.clip = Some(ActiveClip::from_entry(category, &entries[idx], looping));
        }
    }

    fn ensure_clip(&mut self, char_id: &str) {
        let resolved_id = self
            .current_character(char_id)
            .map(|c| c.id.clone())
            .unwrap_or_default();
        if resolved_id != self.active_char_id || self.clip.is_none() {
            self.active_char_id = resolved_id.clone();
            self.mode = PetMode::Idle;
            self.pick_clip(&resolved_id, "idle", true);
        }
    }

    fn next_line(&mut self, char_id: &str, category: &str) -> String {
        let whale_maid = self.dialogue_mode == "whale_maid";
        if whale_maid {
            const MAID_PAT: [&str; 8] = [
                "主人～别老戳人家头顶嘛，会被摸扁的！",
                "哼，夸人家聪明可以，绝对不许说胖哦！",
                "呜～主人又来逗人家了……奖励一碗白米饭也不是不可以啦。",
                "人家可是很可靠的深海小鲸鱼女仆哦～",
                "（尾巴啪嗒啪嗒）主人今天也辛苦啦～",
                "再摸下去人家就要去吃米饭然后趴一会儿啦！",
                "哼，这次就破例让主人多摸一下好了～",
                "欧鲸鲸……人家才没有在摸鱼呢！",
            ];
            const MAID_THROW: [&str; 3] = [
                "呜哇——主人轻点甩人家啦！",
                "起飞啦～人家可是会飞的鲸鱼！",
                "呀——要撞到墙啦，主人快接住！",
            ];
            const MAID_SLING: [&str; 3] = [
                "哼，要发射了哦！主人看好了～🚀",
                "深海鲸鱼火箭——发射！🚀",
                "呜哇，拉这么满人家要飞出屏幕啦！🚀",
            ];
            let pool: &[&str] = match category {
                "throw" => &MAID_THROW,
                "slingshot" => &MAID_SLING,
                _ => &MAID_PAT,
            };
            let idx = self.rng_counter % pool.len();
            self.rng_counter = self.rng_counter.wrapping_add(1);
            return pool[idx].into();
        }
        if let Some(meta) = self.current_character(char_id).cloned() {
            if let Some(lines) = meta.lines.get(category).filter(|v| !v.is_empty()) {
                let idx = self.rng_counter % lines.len();
                self.rng_counter = self.rng_counter.wrapping_add(1);
                return lines[idx].clone();
            }
        }
        const FALLBACK: [&str; 6] = [
            "欧鲸鲸……",
            "今天也要认真工作呀。",
            "再陪你一会儿。",
            "咕噜咕噜～",
            "（尾巴啪嗒啪嗒）",
            "开饭啦！白饭最好吃～",
        ];
        let idx = self.rng_counter % FALLBACK.len();
        self.rng_counter = self.rng_counter.wrapping_add(1);
        FALLBACK[idx].into()
    }

    /// 返回当前手动试穿的 CrossPet 服装 ID（若处于自动/默认状态则为 None）。
    pub fn manual_costume_id(&self) -> Option<&str> {
        self.active_costume
            .as_ref()
            .filter(|c| c.manual)
            .map(|c| c.char_id.as_str())
    }

    /// 清除当前手动试穿/换装，恢复默认桌宠立绘。
    pub fn clear_costume(&mut self) {
        self.active_costume = None;
    }

    /// 手动试穿指定 CrossPet AI 服装。
    pub fn try_costume(&mut self, char_id: &str) {
        self.apply_ai_costume(char_id, "idle", None, true);
    }

    /// 内置 AI 对话窗口联动：发送中切对应模型角色立绘（思考姿态），回复完成切庆祝姿态 6 秒后回深深。
    pub fn sync_chat_activity(
        &mut self,
        busy: bool,
        model: &str,
        finished_reply: Option<&str>,
        enabled: bool,
    ) {
        if !enabled {
            self.chat_was_busy = busy;
            return;
        }
        if self.active_costume.as_ref().is_some_and(|c| c.manual) {
            self.chat_was_busy = busy;
            return;
        }
        let cid = character_for_model(model);
        if busy && !self.chat_was_busy {
            self.apply_ai_costume(cid, "thinking", None, false);
        } else if finished_reply.is_some() || (self.chat_was_busy && !busy) {
            self.apply_ai_costume(
                cid,
                "happy",
                Some(Instant::now() + Duration::from_secs(6)),
                false,
            );
        }
        self.chat_was_busy = busy;
    }

    fn apply_ai_costume(
        &mut self,
        char_id: &str,
        pose: &str,
        until: Option<Instant>,
        manual: bool,
    ) {
        let resolved = self
            .costumes
            .iter()
            .find(|c| c.id == char_id)
            .or_else(|| self.costumes.iter().find(|c| c.id == "deepseek"))
            .or_else(|| self.costumes.first())
            .cloned();
        let Some(meta) = resolved else {
            return;
        };
        let changed = self
            .active_costume
            .as_ref()
            .is_none_or(|cur| cur.char_id != meta.id || cur.pose != pose);
        self.active_costume = Some(ActiveCostume {
            char_id: meta.id.clone(),
            pose: pose.to_string(),
            until,
            manual,
        });
        if changed {
            if let Some(line) = self.costume_line(&meta, pose) {
                self.say(line, 4);
            } else if manual && !meta.greeting.is_empty() {
                self.say(meta.greeting.clone(), 4);
            }
        }
    }

    fn costume_line(&mut self, meta: &CostumeMeta, pose: &str) -> Option<String> {
        let lines = meta
            .lines
            .get(pose)
            .filter(|v| !v.is_empty())
            .or_else(|| meta.lines.get("thinking").filter(|v| !v.is_empty()))
            .or_else(|| meta.lines.get("idle").filter(|v| !v.is_empty()))?;
        let idx = self.rng_counter % lines.len();
        self.rng_counter = self.rng_counter.wrapping_add(1);
        Some(lines[idx].clone())
    }

    fn load_costume_asset(
        &mut self,
        ctx: &egui::Context,
        char_id: &str,
        pose: &str,
    ) -> Option<FrameAsset> {
        let key = (char_id.to_string(), pose.to_string());
        if let Some(asset) = self.costume_tex_cache.get(&key) {
            return Some(asset.clone());
        }
        let meta = self.costumes.iter().find(|c| c.id == char_id)?;
        let mut chain: Vec<String> = vec![pose.to_string()];
        if let Some(side) = pose.strip_prefix("swamped_") {
            chain.push(format!("busy_{side}"));
            chain.push("thinking".into());
        } else if pose.starts_with("busy_") {
            chain.push("thinking".into());
        } else if !matches!(pose, "idle" | "sleeping" | "thinking") {
            chain.push("thinking".into());
        }
        if !chain.iter().any(|p| p == "idle") {
            chain.push("idle".into());
        }
        chain.push("avatar".into());

        for name in chain {
            for candidate in [
                format!("{name}.webp"),
                format!("{name}-2.webp"),
                format!("{name}.png"),
            ] {
                let path = meta.dir.join(&candidate);
                if !path.is_file() {
                    continue;
                }
                let Ok(bytes) = std::fs::read(&path) else {
                    continue;
                };
                let Ok(img) = image::load_from_memory(&bytes) else {
                    continue;
                };
                let rgba = img.to_rgba8();
                let alpha = Arc::new(AlphaMask::from_rgba(&rgba, ALPHA_HIT_THRESHOLD));
                let size = [rgba.width() as usize, rgba.height() as usize];
                let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                let tex = ctx.load_texture(
                    format!("crosspet-{}-{}", char_id, name),
                    color_img,
                    egui::TextureOptions::LINEAR,
                );
                let asset = FrameAsset { tex, alpha };
                self.costume_tex_cache.insert(key, asset.clone());
                return Some(asset);
            }
        }
        None
    }

    fn poll_ai_state(&mut self, char_id: &str, ai_costume_enabled: bool) {
        let poll_ms = if self.active_costume.is_some() { 450 } else { 1100 };
        if self.last_state_poll.elapsed() < Duration::from_millis(poll_ms) {
            return;
        }
        self.last_state_poll = Instant::now();
        let Some(snap) = read_live_ai_state() else {
            if !self.chat_was_busy
                && self
                    .active_costume
                    .as_ref()
                    .is_some_and(|c| !c.manual && c.until.is_none())
            {
                self.active_costume = None;
            }
            return;
        };
        let key = format!("{}:{}:{}", snap.character, snap.pose, snap.message);
        let manual = self.active_costume.as_ref().is_some_and(|c| c.manual);
        if ai_costume_enabled && !manual {
            if matches!(snap.pose.as_str(), "idle" | "sleeping" | "tired" | "") {
                if !self.chat_was_busy
                    && self.active_costume.as_ref().is_some_and(|c| c.until.is_none())
                {
                    self.active_costume = None;
                }
            } else if let Some(dur) = transient_pose_secs(&snap.pose) {
                if key != self.last_ai_state {
                    self.apply_ai_costume(
                        &snap.character,
                        &snap.pose,
                        Some(Instant::now() + Duration::from_secs(dur)),
                        false,
                    );
                }
            } else {
                self.apply_ai_costume(&snap.character, &snap.pose, None, false);
            }
        }
        if key != self.last_ai_state {
            self.last_ai_state = key;
            if !ai_costume_enabled {
                match snap.pose.as_str() {
                    "thinking" | "writing" | "running" | "reading" | "searching" | "delegating" => {
                        if self.mode == PetMode::Idle {
                            self.mode = PetMode::RandomAct;
                            self.pick_clip(char_id, "random", false);
                        }
                        let text = if snap.message.is_empty() {
                            "深度思考中…".into()
                        } else {
                            snap.message
                        };
                        self.say(text, 4);
                    }
                    "happy" | "proud" => {
                        if !matches!(self.mode, PetMode::Dragging | PetMode::SlingshotAim) {
                            self.mode = PetMode::ClickReact;
                            self.pick_clip(char_id, "click", false);
                        }
                        let text = if snap.message.is_empty() {
                            "搞定啦！".into()
                        } else {
                            snap.message
                        };
                        self.say(text, 5);
                    }
                    _ => {}
                }
            } else if !snap.message.is_empty() {
                self.say(snap.message, 4);
            }
        }
    }

    fn estimate_release_velocity(&self, dpi_scale: f32) -> Vec2 {
        let now = Instant::now();
        let Some((last_t, last_p)) = self.drag_trail.back().copied() else {
            return Vec2::ZERO;
        };
        if now.duration_since(last_t).as_secs_f32() > RELEASE_STALE_SEC {
            return Vec2::ZERO;
        }
        let mut first_p = last_p;
        let mut first_t = last_t;
        for &(t, p) in self.drag_trail.iter() {
            if now.duration_since(t).as_secs_f32() <= TRAIL_KEEP_SEC {
                first_t = t;
                first_p = p;
                break;
            }
        }
        let dt = last_t.duration_since(first_t).as_secs_f32();
        if dt < 0.015 {
            return Vec2::ZERO;
        }
        let scale = sanitize_ppp(dpi_scale);
        let raw = (last_p - first_p) / dt;
        let speed = raw.length();
        if speed < DEAD_ZONE_SPEED * scale {
            return Vec2::ZERO;
        }
        let clamped = soft_clamp_speed(speed, MAX_THROW_SPEED * scale);
        raw * (clamped / speed)
    }

    // ---- 弹弓蓄力会话控制（1:1 对齐 sprite_slingshot.py，统一物理虚拟屏坐标） ----
    fn enter_slingshot(&mut self, cursor_phys: Pos2) {
        self.mode = PetMode::SlingshotAim;
        self.vel = Vec2::ZERO;
        self.docked_edge = None;
        self.dock_target_pos = None;
        self.dock_peek_out_until = None;
        self.sling_anchor_pos = self.pos;
        self.sling_anchor_cursor = cursor_phys;
        self.sling_cursor = cursor_phys;
        self.sling_pull = Vec2::ZERO;
        self.drag_trail.clear();
        self.say("弹弓蓄力中… 松左键发射 / 右键或Esc取消", 3);
    }

    fn update_slingshot(&mut self, cursor_phys: Pos2, eff_scale: f32, dpi_scale: f32) {
        self.sling_cursor = cursor_phys;
        let mut pull = self.sling_anchor_cursor - cursor_phys;
        let max_d = SLINGSHOT_MAX_DISTANCE * eff_scale * sanitize_ppp(dpi_scale);
        let len = pull.length();
        if len > max_d && len > 1e-6 {
            pull *= max_d / len;
        }
        self.sling_pull = pull;
        let progress = (self.sling_pull.length() / max_d.max(1.0)).clamp(0.0, 1.0);
        let (sx, sy) = slingshot_deformation(self.sling_pull, progress);
        self.squish_x = sx;
        self.squish_y = sy;
        self.pos = self.sling_anchor_pos;
    }

    fn cancel_slingshot(&mut self, resume_drag: bool, cursor_phys: Pos2, vp_ppp: f32) {
        let had_pull = self.sling_pull.length() > 2.0;
        self.pos = self.sling_anchor_pos;
        self.vel = Vec2::ZERO;
        self.sling_pull = Vec2::ZERO;
        if resume_drag {
            self.mode = PetMode::Dragging;
            self.dragging_offset_logical = (cursor_phys - self.pos) / sanitize_ppp(vp_ppp);
            self.drag_trail.clear();
            self.drag_trail.push_back((Instant::now(), self.pos));
            self.say("取消蓄力，继续拖拽", 2);
        } else {
            self.mode = PetMode::Idle;
            let id = self.active_char_id.clone();
            self.pick_clip(&id, "idle", true);
        }
        if had_pull {
            self.squish_x = 1.18;
            self.squish_y = 0.84;
        }
    }

    fn fire_slingshot(&mut self, eff_scale: f32, dpi_scale: f32) -> bool {
        let scale = sanitize_ppp(dpi_scale);
        let dist = self.sling_pull.length();
        let min_d = SLINGSHOT_MIN_DISTANCE * eff_scale * scale;
        let max_d = SLINGSHOT_MAX_DISTANCE * eff_scale * scale;
        if dist < min_d {
            self.cancel_slingshot(false, self.sling_cursor, scale);
            return false;
        }
        let speed = slingshot_speed_scaled(
            dist,
            min_d,
            max_d,
            SLINGSHOT_BASE_SPEED * scale,
            MAX_THROW_SPEED * scale,
        );
        let dir = self.sling_pull / dist.max(1e-6);
        self.pos = self.sling_anchor_pos;
        self.vel = dir * speed;
        self.sling_pull = Vec2::ZERO;
        self.mode = PetMode::Thrown;
        self.squish_x = 1.24;
        self.squish_y = 0.78;
        let id = self.active_char_id.clone();
        self.pick_clip(&id, "drag", true);
        let line = self.next_line(&id, "slingshot");
        self.say(line, 2);
        true
    }

    fn step_physics(
        &mut self,
        dt: f32,
        eff_scale: f32,
        body_box: [f32; 4],
        island_rect: Option<Rect>,
        monitors: &[MonitorArea],
        vp_ppp: f32,
    ) {
        // 非弹弓蓄力期：挤压形变弹性回弹
        if self.mode != PetMode::SlingshotAim {
            self.squish_x += (1.0 - self.squish_x) * (12.0 * dt).min(1.0);
            self.squish_y += (1.0 - self.squish_y) * (12.0 * dt).min(1.0);
        }

        let vp_scale = sanitize_ppp(vp_ppp);
        let approx_body = body_rect_phys(self.pos, body_box, eff_scale * vp_scale);
        let cur_mon = monitor_for_point(monitors, approx_body.center());
        let dock_peeking_out = self
            .dock_peek_out_until
            .is_some_and(|u| Instant::now() < u);
        if !dock_peeking_out {
            self.dock_peek_out_until = None;
        }

        // 自动贴边姿态角平滑过渡（贴上边旋转 180°，贴左右边藏边 ±45° / 悬停滑出回 0°，脱边回 0°）
        let target_angle = match self.docked_edge {
            Some(DockedEdge::Left | DockedEdge::Right) if dock_peeking_out => 0.0,
            Some(e) => e.target_angle_deg(),
            None => 0.0,
        };
        let angle_diff = target_angle - self.dock_angle_deg;
        if angle_diff.abs() < 0.25 {
            self.dock_angle_deg = target_angle;
        } else {
            self.dock_angle_deg += angle_diff * (14.0 * dt).min(1.0);
        }

        // 自动贴边磁吸与贴边隐藏/悬停滑出平滑过渡（按当前所在显示器工作区与 DPI 计算）
        if matches!(
            self.mode,
            PetMode::Idle | PetMode::ClickReact | PetMode::RandomAct
        ) {
            if let Some(edge @ (DockedEdge::Top | DockedEdge::Left | DockedEdge::Right)) =
                self.docked_edge
            {
                let mon_body = body_rect_phys(self.pos, body_box, eff_scale * cur_mon.scale);
                if edge_is_shared_for_dock(monitors, &cur_mon, edge, mon_body) {
                    // 若新接入了相邻显示器导致该边变为屏幕拼接共享边，自动脱边以免卡在屏缝里
                    self.docked_edge = None;
                    self.dock_target_pos = None;
                    self.dock_peek_out_until = None;
                } else {
                    let tucked = !dock_peeking_out;
                    let desired = snap_target_pos_with_tuck(
                        edge,
                        self.pos,
                        cur_mon.work,
                        body_box,
                        eff_scale,
                        cur_mon.scale,
                        tucked,
                    );
                    if (desired - self.pos).length_sq() > 1.0 {
                        self.dock_target_pos = Some(desired);
                    }
                }
            }
            if let Some(target) = self.dock_target_pos {
                let delta = target - self.pos;
                if delta.length_sq() <= 1.0 {
                    self.pos = target;
                    self.dock_target_pos = None;
                    if !dock_peeking_out {
                        self.dock_save_pending = true;
                    }
                } else {
                    self.pos += delta * (14.0 * dt).min(1.0);
                }
            } else if self.docked_edge.is_none()
                && monitor_containing_point(monitors, approx_body.center()).is_none()
            {
                // 若所在外接显示器被拔掉，自动拉回最近可用显示器的可见工作区内
                self.pos = clamp_initial_pos(
                    self.pos,
                    cur_mon.work,
                    body_box,
                    eff_scale * cur_mon.scale,
                );
                self.dock_save_pending = true;
            }
        } else {
            self.dock_target_pos = None;
        }

        match self.mode {
            PetMode::Thrown => {
                let phys_scale = eff_scale * vp_scale;
                let body_l = body_box[0] * phys_scale;
                let body_t = body_box[1] * phys_scale;
                let body_r = body_box[2] * phys_scale;
                let body_b = body_box[3] * phys_scale;
                let wall_inset = WALL_EDGE_INSET * phys_scale;

                let prev_center = body_rect_phys(self.pos, body_box, phys_scale).center();
                let prev_mon = monitor_for_point(monitors, prev_center);

                self.vel.y += GRAVITY * vp_scale * dt;
                self.pos += self.vel * dt;

                let new_center = body_rect_phys(self.pos, body_box, phys_scale).center();
                // 只有真正进入某块显示器范围才切屏；飞出外屏边或进入异形屏空白死区时按原屏反弹
                let active_mon = monitor_containing_point(monitors, new_center).unwrap_or(prev_mon);
                let area = active_mon.work;
                let min_x = area.min.x - (body_l + wall_inset);
                let max_x = (area.max.x - (body_r - wall_inset)).max(min_x);
                let min_y = area.min.y - body_t;
                let max_y = (area.max.y - body_b).max(min_y);

                let open_left = has_open_passage(monitors, &active_mon, DockedEdge::Left, new_center);
                let open_right =
                    has_open_passage(monitors, &active_mon, DockedEdge::Right, new_center);
                let open_top = has_open_passage(monitors, &active_mon, DockedEdge::Top, new_center);

                // 左右屏边碰撞反弹（与相邻显示器相通的共享边允许直接飞越跨屏）
                if !open_left && self.pos.x <= min_x {
                    self.pos.x = min_x;
                    if self.vel.x.abs() < WALL_BOUNCE_STOP_VX * vp_scale {
                        self.vel.x = 0.0;
                    } else {
                        self.vel.x = self.vel.x.abs() * RESTITUTION;
                        self.squish_x = 0.80;
                        self.squish_y = 1.22;
                    }
                } else if !open_right && self.pos.x >= max_x {
                    self.pos.x = max_x;
                    if self.vel.x.abs() < WALL_BOUNCE_STOP_VX * vp_scale {
                        self.vel.x = 0.0;
                    } else {
                        self.vel.x = -self.vel.x.abs() * RESTITUTION;
                        self.squish_x = 0.80;
                        self.squish_y = 1.22;
                    }
                }

                // 顶部屏边碰撞反弹（上方拼接显示器时允许向上飞越）
                if !open_top && self.pos.y <= min_y {
                    self.pos.y = min_y;
                    self.vel.y = self.vel.y.abs() * RESTITUTION;
                    self.squish_x = 1.22;
                    self.squish_y = 0.80;
                }

                // 岛仔灵动岛果冻墙碰撞（按物理 body_box 实体框判定）
                if let Some(isl) = island_rect {
                    let pet_body = Rect::from_min_max(
                        Pos2::new(self.pos.x + body_l, self.pos.y + body_t),
                        Pos2::new(self.pos.x + body_r, self.pos.y + body_b),
                    );
                    if pet_body.intersects(isl) {
                        if self.vel.y < 0.0 && pet_body.top() < isl.bottom() {
                            self.pos.y = isl.bottom() - body_t;
                            self.vel.y = self.vel.y.abs() * RESTITUTION;
                            self.squish_x = 1.24;
                            self.squish_y = 0.78;
                        }
                    }
                }

                // 底部地面碰撞与摩擦减速（仅在下落/水平移动时触发，允许从下方屏向上飞入上方屏）
                if self.vel.y >= 0.0 && self.pos.y >= max_y {
                    self.pos.y = max_y;
                    if self.vel.y.abs() < GROUND_BOUNCE_STOP_VY * vp_scale {
                        self.vel.y = 0.0;
                        let damp = (-GROUND_FRICTION * dt).exp();
                        self.vel.x *= damp;
                        if self.vel.x.abs() < REST_VX * vp_scale {
                            self.vel = Vec2::ZERO;
                            self.mode = PetMode::Idle;
                            self.docked_edge = Some(DockedEdge::Bottom);
                            self.dock_save_pending = true;
                            let id = self.active_char_id.clone();
                            self.pick_clip(&id, "idle", true);
                        }
                    } else {
                        self.vel.y = -self.vel.y.abs() * RESTITUTION;
                        self.vel.x *= 0.88;
                        self.squish_x = 1.25;
                        self.squish_y = 0.78;
                    }
                }
            }
            PetMode::Wandering => {
                // 自主巡游保持在当前所在显示器内，避免自动走到别的屏幕或从异形屏底边踩空
                let phys_scale = eff_scale * cur_mon.scale;
                let body_l = body_box[0] * phys_scale;
                let body_r = body_box[2] * phys_scale;
                let wall_inset = WALL_EDGE_INSET * phys_scale;
                let min_x = cur_mon.work.min.x - (body_l + wall_inset);
                let max_x = (cur_mon.work.max.x - (body_r - wall_inset)).max(min_x);

                self.pos.x += self.wander_dir * 78.0 * cur_mon.scale * dt;
                if self.pos.x <= min_x {
                    self.pos.x = min_x;
                    self.wander_dir = 1.0;
                } else if self.pos.x >= max_x {
                    self.pos.x = max_x;
                    self.wander_dir = -1.0;
                }
                if self.wander_until.is_some_and(|u| Instant::now() >= u) {
                    self.wander_until = None;
                    self.mode = PetMode::Idle;
                    let id = self.active_char_id.clone();
                    self.pick_clip(&id, "idle", true);
                    self.next_behavior_at = Instant::now() + Duration::from_secs(14);
                }
            }
            PetMode::Idle => {
                if Instant::now() >= self.next_behavior_at {
                    let id = self.active_char_id.clone();
                    self.rng_counter = self.rng_counter.wrapping_add(1);
                    let edge_locked = matches!(
                        self.docked_edge,
                        Some(DockedEdge::Top | DockedEdge::Left | DockedEdge::Right)
                    );
                    if !edge_locked && self.rng_counter % 3 == 0 {
                        self.mode = PetMode::Wandering;
                        self.wander_dir = if self.rng_counter % 2 == 0 { 1.0 } else { -1.0 };
                        self.wander_until = Some(Instant::now() + Duration::from_secs(4));
                        self.pick_clip(&id, "move", true);
                    } else {
                        self.mode = PetMode::RandomAct;
                        self.pick_clip(&id, "random", false);
                    }
                    self.next_behavior_at = Instant::now() + Duration::from_secs(16);
                }
            }
            _ => {}
        }
    }

    /// 渲染独立透明置顶桌宠窗口，返回用户触发的交互动作。
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        settings: &mut crate::model::Settings,
        proxy_connected: bool,
        island_rect: Option<Rect>,
        displays: &[crate::display_layout::Display],
    ) -> PetAction {
        if !settings.desktop_pet_enabled {
            self.placed = false;
            self.last_vp_ppp = 0.0;
            self.overlay_last_bounds = None;
            self.overlay_last_ppp = 0.0;
            self.mouse_passthrough = true;
            self.last_cmd_passthrough = None;
            self.foreign_pointer_down = false;
            self.pointer_pressed_on_pet = false;
            self.context_menu_open = false;
            self.pet_hwnd = None;
            return PetAction::None;
        }
        let char_id = settings.desktop_pet_character.clone();
        self.ensure_clip(&char_id);
        if self
            .active_costume
            .as_ref()
            .and_then(|c| c.until)
            .is_some_and(|u| Instant::now() >= u)
        {
            self.active_costume = None;
        }
        self.poll_ai_state(&char_id, settings.desktop_pet_ai_costume);

        let dt = self.last_frame.elapsed().as_secs_f32().clamp(0.001, 0.05);
        self.last_frame = Instant::now();

        // 1:1 原始尺寸：640×360 × DEFAULT_SCALE(0.72) × 用户缩放百分比
        let user_mult = (settings.desktop_pet_scale.clamp(50, 200) as f32) / 100.0;
        let eff_scale = DEFAULT_SCALE * user_mult;
        let win_w = (CANVAS_W * eff_scale).round();
        let win_h = (CANVAS_H * eff_scale).round();
        let win_size = Vec2::new(win_w, win_h);
        let body_box = self.current_body_box(&char_id);

        // 全局鼠标按键轮询：支撑跨屏/跨窗拖拽、弹弓蓄力以及透明区穿透与外部拖拽保护
        let lbtn_down = is_vk_down(0x01); // VK_LBUTTON
        let rbtn_down = is_vk_down(0x02); // VK_RBUTTON
        let esc_down = is_vk_down(0x1B); // VK_ESCAPE
        let lbtn_just_pressed = lbtn_down && !self.lbtn_was_down;
        let rbtn_just_pressed = rbtn_down && !self.rbtn_was_down;
        let esc_just_pressed = esc_down && !self.esc_was_down;
        self.lbtn_was_down = lbtn_down;
        self.rbtn_was_down = rbtn_down;
        self.esc_was_down = esc_down;

        if self.bubble_until.is_some_and(|u| Instant::now() >= u) {
            self.bubble_until = None;
            self.bubble_text.clear();
        }

        let mut action = PetAction::None;
        let mut cursor_in_pet_window = false;
        let mut overlay_monitors: Vec<MonitorArea> = Vec::new();
        let vp_id = egui::ViewportId::from_hash_of("daozai-desktop-pet");
        let builder = egui::ViewportBuilder::default()
            .with_title("桌宠")
            .with_inner_size([win_w, win_h])
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_taskbar(false)
            .with_always_on_top()
            .with_visible(true);

        let size_changed = (self.last_win_size - win_size).length_sq() > 0.5;
        if size_changed {
            self.last_win_size = win_size;
        }

        ctx.show_viewport_immediate(vp_id, builder, |vp_ctx, _| {
            let vp_ppp = sanitize_ppp(vp_ctx.pixels_per_point());
            let prev_vp_ppp = if self.last_vp_ppp > 0.0 {
                self.last_vp_ppp
            } else {
                vp_ppp
            };
            let dpi_changed = self.placed && (vp_ppp - prev_vp_ppp).abs() > 1e-3;
            let monitors = build_monitor_areas(displays, vp_ctx.zoom_factor(), vp_ppp);

            let was_unplaced = !self.placed;
            let mut initial_target_scale = vp_ppp;
            if was_unplaced {
                let saved_pos = Pos2::new(settings.desktop_pet_x, settings.desktop_pet_y);
                let (restored_pos, restored_edge, target_mon) =
                    restore_initial_pos(saved_pos, &monitors, body_box, eff_scale);
                self.pos = restored_pos;
                self.docked_edge = restored_edge;
                self.dock_angle_deg = restored_edge.map_or(0.0, DockedEdge::target_angle_deg);
                initial_target_scale = target_mon.scale;
                if (self.pos - saved_pos).length_sq() > 0.25 {
                    settings.desktop_pet_x = self.pos.x;
                    settings.desktop_pet_y = self.pos.y;
                    settings.save();
                }
            }

            if dpi_changed && self.mode == PetMode::Thrown {
                // 飞行中跨越不同 DPI 显示器时，围绕身体中心缩放，保证视觉轨迹连续不跳变
                let body_center_logical = Vec2::new(
                    (body_box[0] + body_box[2]) * 0.5 * eff_scale,
                    (body_box[1] + body_box[3]) * 0.5 * eff_scale,
                );
                self.pos += body_center_logical * (prev_vp_ppp - vp_ppp);
            }

            let mut released_this_frame = false;
            if self.mode == PetMode::Dragging {
                if let Some(cur_phys) = global_cursor_pos_phys() {
                    let cur_mon = monitor_for_point(&monitors, cur_phys);
                    if rbtn_just_pressed {
                        // 拖拽中按下右键 -> 进入弹弓蓄力瞄准（1:1 原版手势）
                        self.enter_slingshot(cur_phys);
                    } else if !lbtn_down {
                        released_this_frame = true;
                        // 左键松开 -> 达到阈值触发物理抛掷，否则按当前屏外边缘自动贴边吸附
                        let release_v = self.estimate_release_velocity(cur_mon.scale);
                        if release_v.length() >= DEAD_ZONE_SPEED * cur_mon.scale {
                            self.vel = release_v;
                            self.mode = PetMode::Thrown;
                            let id = self.active_char_id.clone();
                            let line = self.next_line(&id, "throw");
                            self.say(line, 2);
                        } else {
                            self.mode = PetMode::Idle;
                            let id = self.active_char_id.clone();
                            self.pick_clip(&id, "idle", true);
                            let pet_mon = monitor_for_point(
                                &monitors,
                                body_rect_phys(self.pos, body_box, eff_scale * vp_ppp).center(),
                            );
                            if (pet_mon.scale - vp_ppp).abs() > 1e-3 {
                                // 若松手瞬间刚跨过混 DPI 屏缝尚未收到 WM_DPICHANGED，先按新屏倍率保持身体中心对齐
                                let body_center_logical = Vec2::new(
                                    (body_box[0] + body_box[2]) * 0.5 * eff_scale,
                                    (body_box[1] + body_box[3]) * 0.5 * eff_scale,
                                );
                                self.pos += body_center_logical * (vp_ppp - pet_mon.scale);
                            }
                            if let Some(edge) = detect_edge_snap_multi(
                                self.pos,
                                &pet_mon,
                                &monitors,
                                body_box,
                                eff_scale,
                                EDGE_SNAP_MARGIN * eff_scale * pet_mon.scale,
                            ) {
                                self.docked_edge = Some(edge);
                                self.dock_peek_out_until = None;
                                self.dock_target_pos = Some(snap_target_pos_with_tuck(
                                    edge,
                                    self.pos,
                                    pet_mon.work,
                                    body_box,
                                    eff_scale,
                                    pet_mon.scale,
                                    true,
                                ));
                                if edge == DockedEdge::Top {
                                    self.say("倒挂藏在屏幕顶边啦～", 2);
                                }
                            } else {
                                self.docked_edge = None;
                                self.dock_target_pos = None;
                                self.dock_peek_out_until = None;
                                self.pos = clamp_outer_edges(
                                    self.pos,
                                    &pet_mon,
                                    &monitors,
                                    body_box,
                                    eff_scale,
                                );
                                settings.desktop_pet_x = self.pos.x;
                                settings.desktop_pet_y = self.pos.y;
                                settings.save();
                            }
                        }
                    } else {
                        let mut new_pos = cur_phys - self.dragging_offset_logical * vp_ppp;
                        if dpi_changed {
                            // 跨混 DPI 屏缝时清掉旧轨迹防止误触发高速抛掷，并避免偏心抓点导致 DPI 往返抖动
                            self.drag_trail.clear();
                            let (stabilized_pos, stabilized_offset) =
                                stabilize_drag_across_dpi(
                                    cur_phys,
                                    new_pos,
                                    self.dragging_offset_logical,
                                    win_size,
                                    vp_ppp,
                                    &monitors,
                                );
                            new_pos = stabilized_pos;
                            self.dragging_offset_logical = stabilized_offset;
                        }
                        self.pos = new_pos;
                        self.drag_trail.push_back((Instant::now(), self.pos));
                        while self.drag_trail.len() > 24 {
                            self.drag_trail.pop_front();
                        }
                    }
                }
            } else if self.mode == PetMode::SlingshotAim {
                let cur_phys = global_cursor_pos_phys().unwrap_or(self.sling_cursor);
                let anchor_mon = monitor_for_point(
                    &monitors,
                    body_rect_phys(self.sling_anchor_pos, body_box, eff_scale * vp_ppp).center(),
                );
                if esc_just_pressed {
                    self.cancel_slingshot(false, cur_phys, vp_ppp);
                } else if rbtn_just_pressed {
                    // 蓄力中再点右键 -> 取消蓄力并无缝恢复拖拽
                    self.cancel_slingshot(true, cur_phys, vp_ppp);
                } else if !lbtn_down {
                    // 松开左键 -> 发射！
                    self.fire_slingshot(eff_scale, anchor_mon.scale);
                } else {
                    self.update_slingshot(cur_phys, eff_scale, anchor_mon.scale);
                }
            }

            // 推进 2D 物理与多屏碰撞（首帧恢复阶段直接使用目标屏 DPI，避免搬屏前旧 DPI 误判）
            let prev_pos = self.pos;
            if !was_unplaced {
                self.step_physics(dt, eff_scale, body_box, island_rect, &monitors, vp_ppp);
            }
            let moved_by_physics = (self.pos - prev_pos).length_sq() > 0.05;
            if self.dock_save_pending {
                self.dock_save_pending = false;
                settings.desktop_pet_x = self.pos.x;
                settings.desktop_pet_y = self.pos.y;
                settings.save();
            }

            // 推进帧序列动画（抛掷飞行期按速度加速播放）
            let speed_mult = if self.mode == PetMode::Thrown {
                1.0 + (self.vel.length() / (1400.0 * vp_ppp)).min(1.0) * 0.75
            } else {
                1.0
            };
            if let Some(clip) = self.clip.as_mut() {
                let done = clip.advance(dt, speed_mult);
                if done && matches!(self.mode, PetMode::ClickReact | PetMode::RandomAct) {
                    self.mode = PetMode::Idle;
                    let id = self.active_char_id.clone();
                    self.pick_clip(&id, "idle", true);
                }
            }

            if was_unplaced {
                let ratio = (initial_target_scale / vp_ppp).clamp(0.25, 4.0);
                vp_ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(win_size * ratio));
            } else if size_changed || dpi_changed {
                vp_ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(win_size));
            }
            if was_unplaced
                || dpi_changed
                || moved_by_physics
                || released_this_frame
                || matches!(self.mode, PetMode::Dragging | PetMode::SlingshotAim)
            {
                self.placed = true;
                vp_ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(
                    physical_pos_to_logical(self.pos, vp_ppp),
                ));
                settings.desktop_pet_x = self.pos.x;
                settings.desktop_pet_y = self.pos.y;
                self.observed_pos = Some([self.pos.x, self.pos.y]);
            }
            self.last_vp_ppp = vp_ppp;

            let active_costume_info = self.active_costume.as_ref().and_then(|ac| {
                if !settings.desktop_pet_ai_costume && !ac.manual {
                    return None;
                }
                let meta = self.costumes.iter().find(|c| c.id == ac.char_id)?;
                Some((
                    ac.char_id.clone(),
                    ac.pose.clone(),
                    meta.name.clone(),
                    meta.accent,
                ))
            });
            let costume_asset = active_costume_info
                .as_ref()
                .and_then(|(cid, pose, _, _)| self.load_costume_asset(vp_ctx, cid, pose));
            let sprite_asset = if costume_asset.is_some() {
                None
            } else {
                self.clip
                    .as_mut()
                    .and_then(|c| c.current_asset(vp_ctx, &self.active_char_id))
            };

            if self.pet_hwnd.is_none_or(|h| !is_valid_window(h)) {
                self.pet_hwnd = find_pet_window_hwnd();
            }
            let cur_phys = global_cursor_pos_phys();
            let win_rect_phys = self
                .pet_hwnd
                .and_then(window_rect_phys)
                .unwrap_or_else(|| Rect::from_min_size(self.pos, win_size * vp_ppp));
            let cursor_in_window_phys = cur_phys.is_some_and(|p| win_rect_phys.contains(p));
            let cursor_local_global = cur_phys.map(|p| {
                Pos2::new(
                    (p.x - win_rect_phys.min.x) / vp_ppp,
                    (p.y - win_rect_phys.min.y) / vp_ppp,
                )
            });

            let mut pixel_hit = false;
            let mut cursor_in_window = cursor_in_window_phys;
            let mut context_menu_open = false;

            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(Color32::TRANSPARENT))
                .show(vp_ctx, |ui| {
                    let full = ui.max_rect();

                    // 1. 全身帧序列动画几何（严格保持原始 16:9 纵横比 + 围绕脚底中心做弹性形变 + 贴边旋转）
                    let draw_w = win_w * self.squish_x;
                    let draw_h = win_h * self.squish_y;
                    let feet_anchor_y = full.top() + body_box[3] * eff_scale;
                    let sprite_center_x = full.center().x;
                    let sprite_top = feet_anchor_y - (body_box[3] / CANVAS_H) * draw_h;
                    let sprite_rect = Rect::from_min_size(
                        Pos2::new(sprite_center_x - draw_w * 0.5, sprite_top),
                        Vec2::new(draw_w, draw_h),
                    );
                    let dock_angle_rad = self.dock_angle_deg.to_radians();
                    let upside_down = self.dock_angle_deg.abs() > 90.0;
                    let rot_pivot = full.center();
                    let flip_x = self.mode == PetMode::Wandering && self.wander_dir > 0.0;
                    let costume_rect = costume_asset.as_ref().map(|asset| {
                        costume_draw_rect(
                            asset.tex.size_vec2(),
                            full,
                            body_box,
                            eff_scale,
                            feet_anchor_y,
                            self.squish_x,
                            self.squish_y,
                        )
                    });

                    // 像素级透明命中测试：按当前旋转角/缩放/水平翻转反算原图 Alpha 通道，透明空白区与对话气泡全部让出点击
                    let cursor_local =
                        cursor_local_global.or_else(|| vp_ctx.input(|i| i.pointer.hover_pos()));
                    if cur_phys.is_none() {
                        cursor_in_window = cursor_local.is_some_and(|p| full.contains(p));
                    }
                    pixel_hit = cursor_local.is_some_and(|pt| {
                        if !full.contains(pt) {
                            return false;
                        }
                        if let (Some(asset), Some(c_rect)) = (&costume_asset, costume_rect) {
                            asset
                                .alpha
                                .hit_test(pt, c_rect, rot_pivot, dock_angle_rad, flip_x)
                        } else if let Some(asset) = &sprite_asset {
                            asset
                                .alpha
                                .hit_test(pt, sprite_rect, rot_pivot, dock_angle_rad, flip_x)
                        } else {
                            body_box_hit_test(
                                pt,
                                full,
                                body_box,
                                eff_scale,
                                rot_pivot,
                                dock_angle_rad,
                            )
                        }
                    });

                    let menu_open_before = self.context_menu_open;
                    let any_btn_down = lbtn_down || rbtn_down;
                    let any_btn_just_pressed = lbtn_just_pressed || rbtn_just_pressed;
                    let was_pressed_on_pet = self.pointer_pressed_on_pet;
                    if !any_btn_down {
                        self.foreign_pointer_down = false;
                        self.pointer_pressed_on_pet = false;
                    } else if any_btn_just_pressed {
                        if self.mouse_passthrough || !cursor_in_window {
                            // 鼠标在穿透状态或窗外按下（操作下层文件/窗口），松开前全程保持穿透
                            self.foreign_pointer_down = true;
                            self.pointer_pressed_on_pet = false;
                        } else if pixel_hit && !menu_open_before {
                            self.pointer_pressed_on_pet = true;
                        }
                    }

                    let surface_interactive = !self.foreign_pointer_down
                        && (pixel_hit
                            || self.pointer_pressed_on_pet
                            || was_pressed_on_pet
                            || matches!(self.mode, PetMode::Dragging | PetMode::SlingshotAim));
                    let resp = ui.interact(
                        full,
                        egui::Id::new("daozai-pet-surface"),
                        if surface_interactive {
                            egui::Sense::click_and_drag()
                        } else {
                            egui::Sense::hover()
                        },
                    );

                    if let (Some(asset), Some(c_rect)) = (&costume_asset, costume_rect) {
                        // CrossPet AI 换装立绘：严格按原图宽高比等比缩放，脚底与 body_box 对齐，保留弹性形变与贴边旋转
                        let body_cx = full.left() + (body_box[0] + body_box[2]) * 0.5 * eff_scale;
                        let uv = if flip_x {
                            Rect::from_min_max(Pos2::new(1.0, 0.0), Pos2::new(0.0, 1.0))
                        } else {
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))
                        };
                        if self.dock_angle_deg.abs() > 0.1 {
                            paint_rotated_image(
                                ui.painter(),
                                asset.tex.id(),
                                c_rect,
                                uv,
                                rot_pivot,
                                dock_angle_rad,
                                Color32::WHITE,
                            );
                        } else {
                            ui.painter().image(asset.tex.id(), c_rect, uv, Color32::WHITE);
                        }

                        // 脚下精致 AI 换装名牌（● Claude · 思考中）
                        if let Some((_, pose, cname, accent)) = &active_costume_info {
                            let tag = format!("● {} · {}", cname, pose_label_zh(pose));
                            let galley = ui.painter().layout_no_wrap(
                                tag,
                                egui::FontId::proportional(11.0),
                                Color32::WHITE,
                            );
                            let tw = galley.size().x + 14.0;
                            let pill_y = if upside_down {
                                (full.top() + (CANVAS_H - body_box[1]) * eff_scale + 10.0)
                                    .min(full.bottom() - 10.0)
                            } else {
                                (feet_anchor_y + 10.0).min(full.bottom() - 10.0)
                            };
                            let pill = Rect::from_center_size(
                                Pos2::new(body_cx, pill_y),
                                Vec2::new(tw, 19.0),
                            );
                            ui.painter().rect_filled(
                                pill,
                                9.5,
                                Color32::from_rgba_unmultiplied(18, 22, 30, 220),
                            );
                            ui.painter().rect_stroke(
                                pill,
                                9.5,
                                egui::Stroke::new(1.2_f32, *accent),
                                egui::StrokeKind::Inside,
                            );
                            let tpos = Pos2::new(
                                pill.center().x - galley.size().x * 0.5,
                                pill.center().y - galley.size().y * 0.5,
                            );
                            ui.painter().galley(tpos, galley, Color32::WHITE);
                        }
                    } else if let Some(asset) = &sprite_asset {
                        let uv = if flip_x {
                            Rect::from_min_max(Pos2::new(1.0, 0.0), Pos2::new(0.0, 1.0))
                        } else {
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))
                        };
                        if self.dock_angle_deg.abs() > 0.1 {
                            paint_rotated_image(
                                ui.painter(),
                                asset.tex.id(),
                                sprite_rect,
                                uv,
                                rot_pivot,
                                dock_angle_rad,
                                Color32::WHITE,
                            );
                        } else {
                            ui.painter().image(asset.tex.id(), sprite_rect, uv, Color32::WHITE);
                        }
                    }

                    // 2. 圆角对话气泡（正常在头顶上方，顶部倒挂贴边时放到下方避免被屏幕顶边裁切）
                    if !self.bubble_text.is_empty() {
                        let painter = ui.painter();
                        let fg = Color32::from_rgb(64, 55, 37); // #403725
                        let bg = Color32::from_rgba_unmultiplied(255, 250, 240, 248); // #fffaf0
                        let border = Color32::from_rgb(239, 194, 97); // #efc261
                        let shadow = Color32::from_rgba_unmultiplied(107, 84, 43, 64); // #6b542b

                        let max_text_w = (win_w * 0.52).clamp(130.0, 220.0);
                        let galley = painter.layout(
                            self.bubble_text.clone(),
                            egui::FontId::proportional(13.0),
                            fg,
                            max_text_w,
                        );
                        let text_size = galley.size();
                        let pad_x = 13.0;
                        let pad_y = 6.0;
                        let bw = (text_size.x + pad_x * 2.0).clamp(56.0, win_w - 20.0);
                        let bh = (text_size.y + pad_y * 2.0).clamp(26.0, 62.0);

                        let body_cx = full.left() + (body_box[0] + body_box[2]) * 0.5 * eff_scale;
                        let tail_h = 6.0;
                        let b_top = if upside_down {
                            let head_bottom = full.top() + (CANVAS_H - body_box[1]) * eff_scale;
                            (head_bottom + tail_h + 2.0)
                                .min(full.bottom() - bh - 2.0)
                                .max(full.top() + tail_h + 2.0)
                        } else {
                            let head_top = full.top() + body_box[1] * eff_scale;
                            let b_bottom = (head_top - tail_h - 2.0).max(full.top() + bh + 2.0);
                            (b_bottom - bh).max(full.top() + 2.0)
                        };
                        let b_rect = Rect::from_min_size(
                            Pos2::new(
                                (body_cx - bw * 0.5).clamp(full.left() + 8.0, full.right() - bw - 8.0),
                                b_top,
                            ),
                            Vec2::new(bw, bh),
                        );

                        // 柔和投影
                        painter.rect_filled(
                            b_rect.translate(Vec2::new(0.0, 2.0)),
                            13.0,
                            shadow,
                        );
                        // 气泡主体
                        painter.rect_filled(b_rect, 13.0, bg);
                        painter.rect_stroke(
                            b_rect,
                            13.0,
                            egui::Stroke::new(1.6_f32, border),
                            egui::StrokeKind::Inside,
                        );
                        // 指向角色头部的小尖角（倒挂时朝上，正常时朝下）
                        let tip_x = body_cx.clamp(b_rect.left() + 14.0, b_rect.right() - 14.0);
                        let tri = if upside_down {
                            vec![
                                Pos2::new(tip_x - 5.5, b_rect.top() + 1.5),
                                Pos2::new(tip_x + 5.5, b_rect.top() + 1.5),
                                Pos2::new(tip_x, b_rect.top() - tail_h),
                            ]
                        } else {
                            vec![
                                Pos2::new(tip_x - 5.5, b_rect.bottom() - 1.5),
                                Pos2::new(tip_x + 5.5, b_rect.bottom() - 1.5),
                                Pos2::new(tip_x, b_rect.bottom() + tail_h),
                            ]
                        };
                        painter.add(egui::Shape::convex_polygon(
                            tri.clone(),
                            bg,
                            egui::Stroke::NONE,
                        ));
                        painter.line_segment(
                            [tri[0], tri[2]],
                            egui::Stroke::new(1.5_f32, border),
                        );
                        painter.line_segment(
                            [tri[2], tri[1]],
                            egui::Stroke::new(1.5_f32, border),
                        );

                        // 居中绘制文字
                        let text_pos = Pos2::new(
                            b_rect.center().x - text_size.x * 0.5,
                            b_rect.center().y - text_size.y * 0.5,
                        );
                        painter.galley(text_pos, galley, fg);
                    }

                    // 贴边隐藏状态下，仅当鼠标真正落到可见角色像素上时平滑探出，透明区划过不误触探头
                    let hover_opaque = pixel_hit && !self.foreign_pointer_down;
                    if matches!(
                        self.docked_edge,
                        Some(DockedEdge::Top | DockedEdge::Left | DockedEdge::Right)
                    ) && !matches!(self.mode, PetMode::Dragging | PetMode::SlingshotAim)
                        && (hover_opaque || ((pixel_hit || was_pressed_on_pet) && resp.clicked()))
                    {
                        self.dock_peek_out_until =
                            Some(Instant::now() + Duration::from_secs_f32(EDGE_PEEK_HOLD_SECS));
                    }

                    // 3. 左键拖拽起点（Shift+左键拖直接进弹弓；普通左键拖可按右键切入弹弓）
                    let can_interact_pet =
                        !self.foreign_pointer_down && (pixel_hit || self.pointer_pressed_on_pet || was_pressed_on_pet);
                    if can_interact_pet && resp.drag_started_by(egui::PointerButton::Primary) {
                        if let Some(cur_phys) = cur_phys {
                            let shift = vp_ctx.input(|i| i.modifiers.shift);
                            if shift {
                                let id = self.active_char_id.clone();
                                self.pick_clip(&id, "drag", true);
                                self.enter_slingshot(cur_phys);
                            } else {
                                self.mode = PetMode::Dragging;
                                self.vel = Vec2::ZERO;
                                self.docked_edge = None;
                                self.dock_target_pos = None;
                                self.dock_peek_out_until = None;
                                self.drag_trail.clear();
                                self.dragging_offset_logical = (cur_phys - self.pos) / vp_ppp;
                                self.drag_trail.push_back((Instant::now(), self.pos));
                                let id = self.active_char_id.clone();
                                self.pick_clip(&id, "drag", true);
                            }
                        }
                    }

                    if can_interact_pet && resp.double_clicked() && self.mode != PetMode::SlingshotAim {
                        action = PetAction::OpenChat;
                    } else if can_interact_pet
                        && !menu_open_before
                        && resp.clicked()
                        && !matches!(self.mode, PetMode::Dragging | PetMode::SlingshotAim)
                    {
                        self.mode = PetMode::ClickReact;
                        let id = self.active_char_id.clone();
                        self.pick_clip(&id, "click", false);
                        self.squish_x = 1.14;
                        self.squish_y = 0.88;
                        let line = self.next_line(&id, "pat");
                        self.say(line, 4);
                    }

                    // 4. 右键菜单（拖拽或弹弓蓄力时不弹出菜单；点到桌宠窗外或按 Esc 时自动收起）
                    if !matches!(self.mode, PetMode::Dragging | PetMode::SlingshotAim) {
                        resp.context_menu(|ui| {
                            if (any_btn_just_pressed && !cursor_in_window) || esc_just_pressed {
                                ui.close_menu();
                            }
                            if ui.button("💬 打开 AI 对话").clicked() {
                                action = PetAction::OpenChat;
                                ui.close_menu();
                            }
                            let proxy_label =
                                if proxy_connected { "🌐 断开代理" } else { "🌐 连接代理" };
                            if ui.button(proxy_label).clicked() {
                                action = PetAction::ToggleProxy;
                                ui.close_menu();
                            }
                            if ui.button("🎲 播一个随机动作").clicked() {
                                self.mode = PetMode::RandomAct;
                                let id = self.active_char_id.clone();
                                self.pick_clip(&id, "random", false);
                                ui.close_menu();
                            }
                            ui.separator();
                            if ui.button("⚙ 桌宠与岛仔设置").clicked() {
                                action = PetAction::OpenSettings;
                                ui.close_menu();
                            }
                            if ui.button("🙈 隐藏桌宠").clicked() {
                                action = PetAction::HidePet;
                                ui.close_menu();
                            }
                        });
                        context_menu_open = resp.context_menu_opened();
                    }
                });

            self.context_menu_open = context_menu_open;
            cursor_in_pet_window = cursor_in_window;

            // 透明区域动态鼠标穿透：只有光标命中可见角色像素、或正在拖拽/蓄力/右键菜单打开时才接收输入
            let want_passthrough = should_passthrough_mouse(
                pixel_hit,
                self.mode,
                context_menu_open,
                lbtn_down || rbtn_down,
                self.foreign_pointer_down,
            );
            self.mouse_passthrough = want_passthrough;
            let applied_native = self
                .pet_hwnd
                .is_some_and(|h| apply_pet_window_passthrough(h, want_passthrough));
            if !applied_native && self.last_cmd_passthrough != Some(want_passthrough) {
                vp_ctx.send_viewport_cmd(egui::ViewportCommand::MousePassthrough(want_passthrough));
                self.last_cmd_passthrough = Some(want_passthrough);
            }

            let dock_peeking = self
                .dock_peek_out_until
                .is_some_and(|u| Instant::now() < u);
            let target_angle = match self.docked_edge {
                Some(DockedEdge::Left | DockedEdge::Right) if dock_peeking => 0.0,
                Some(e) => e.target_angle_deg(),
                None => 0.0,
            };
            let dock_animating =
                self.dock_target_pos.is_some() || (self.dock_angle_deg - target_angle).abs() > 0.25;
            let delay = if dock_animating
                || cursor_in_window
                || matches!(
                    self.mode,
                    PetMode::Thrown | PetMode::Dragging | PetMode::SlingshotAim | PetMode::Wandering
                ) {
                Duration::from_millis(16)
            } else {
                Duration::from_millis(33)
            };
            if self.mode == PetMode::SlingshotAim {
                overlay_monitors = monitors;
            }
            vp_ctx.request_repaint_after(delay);
        });

        // 驱动主上下文在飞行/拖拽/蓄力/巡游/贴边动画以及光标经过桌宠窗时保持 60 FPS，确保像素穿透切换无延迟
        let dock_peeking = self
            .dock_peek_out_until
            .is_some_and(|u| Instant::now() < u);
        let target_angle = match self.docked_edge {
            Some(DockedEdge::Left | DockedEdge::Right) if dock_peeking => 0.0,
            Some(e) => e.target_angle_deg(),
            None => 0.0,
        };
        let dock_animating =
            self.dock_target_pos.is_some() || (self.dock_angle_deg - target_angle).abs() > 0.25;
        let root_delay = if dock_animating
            || cursor_in_pet_window
            || matches!(
                self.mode,
                PetMode::Thrown | PetMode::Dragging | PetMode::SlingshotAim | PetMode::Wandering
            ) {
            Duration::from_millis(16)
        } else {
            Duration::from_millis(33)
        };
        ctx.request_repaint_after(root_delay);

        // 5. 弹弓蓄力全屏透明穿透叠加层：按桌宠当前所在显示器定位，绘制橡皮带 + 12 点抛物线预测轨迹
        if self.mode == PetMode::SlingshotAim {
            self.show_slingshot_overlay(ctx, eff_scale, body_box, &overlay_monitors);
        } else {
            self.overlay_last_bounds = None;
            self.overlay_last_ppp = 0.0;
        }

        action
    }

    /// 弹弓蓄力期间的全屏鼠标穿透绘制层（按当前所在显示器覆盖，兼容多屏与混 DPI）。
    fn show_slingshot_overlay(
        &mut self,
        ctx: &egui::Context,
        eff_scale: f32,
        body_box: [f32; 4],
        monitors: &[MonitorArea],
    ) {
        let pet_ppp = if self.last_vp_ppp > 0.0 {
            self.last_vp_ppp
        } else {
            1.0
        };
        let anchor_center =
            body_rect_phys(self.sling_anchor_pos, body_box, eff_scale * pet_ppp).center();
        let mon = monitor_for_point(monitors, anchor_center);
        let area_phys = mon.bounds;
        let init_scale = sanitize_ppp(mon.scale);
        let vp_id = egui::ViewportId::from_hash_of("daozai-pet-slingshot-overlay");
        let builder = egui::ViewportBuilder::default()
            .with_title("弹弓瞄准")
            .with_position(physical_pos_to_logical(area_phys.min, init_scale))
            .with_inner_size(area_phys.size() / init_scale)
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_taskbar(false)
            .with_always_on_top()
            .with_mouse_passthrough(true)
            .with_visible(true);

        let phys_scale = eff_scale * init_scale;
        let body_screen = body_rect_phys(self.sling_anchor_pos, body_box, phys_scale);

        ctx.show_viewport_immediate(vp_id, builder, |vp_ctx, _| {
            let ov_ppp = sanitize_ppp(vp_ctx.pixels_per_point());
            let bounds_changed = self.overlay_last_bounds != Some(area_phys)
                || (self.overlay_last_ppp - ov_ppp).abs() > 1e-3;
            if bounds_changed {
                self.overlay_last_bounds = Some(area_phys);
                self.overlay_last_ppp = ov_ppp;
                vp_ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(
                    physical_pos_to_logical(area_phys.min, ov_ppp),
                ));
                vp_ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
                    area_phys.size() / ov_ppp,
                ));
            }
            let to_local = |p: Pos2| {
                Pos2::new(
                    (p.x - area_phys.min.x) / ov_ppp,
                    (p.y - area_phys.min.y) / ov_ppp,
                )
            };

            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(Color32::TRANSPARENT))
                .show(vp_ctx, |ui| {
                    let painter = ui.painter();
                    let center = body_screen.center();
                    let band_dir = self.sling_cursor - center;
                    let band_start = trajectory_anchor(
                        body_screen,
                        if band_dir.length_sq() > 1e-4 {
                            band_dir
                        } else {
                            -self.sling_pull
                        },
                    );
                    let max_d = SLINGSHOT_MAX_DISTANCE * phys_scale;
                    let min_d = SLINGSHOT_MIN_DISTANCE * phys_scale;
                    let pull_len = self.sling_pull.length();
                    let progress = (pull_len / max_d.max(1.0)).clamp(0.0, 1.0);

                    // 橡皮带（宽随蓄力轻微增粗，青蓝色半透明）
                    let band_w = (1.6_f32 + progress * 1.8) * eff_scale.max(0.75);
                    let band_col = Color32::from_rgba_unmultiplied(104, 174, 196, 145);
                    painter.line_segment(
                        [to_local(band_start), to_local(self.sling_cursor)],
                        egui::Stroke::new(band_w, band_col),
                    );
                    painter.circle_stroke(
                        to_local(self.sling_cursor),
                        5.0 * eff_scale.max(0.8),
                        egui::Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(104, 174, 196, 200)),
                    );

                    // 12 点抛物线预测轨迹
                    if pull_len >= min_d {
                        let speed = slingshot_speed_scaled(
                            pull_len,
                            min_d,
                            max_d,
                            SLINGSHOT_BASE_SPEED * init_scale,
                            MAX_THROW_SPEED * init_scale,
                        );
                        let dir = self.sling_pull / pull_len.max(1e-6);
                        let vx = dir.x * speed;
                        let vy = dir.y * speed;
                        let gravity = GRAVITY * init_scale;
                        let anchor = trajectory_anchor(body_screen, self.sling_pull);
                        let step = SLINGSHOT_TRAJ_DURATION / ((SLINGSHOT_TRAJ_POINTS - 1) as f32);
                        let last = (SLINGSHOT_TRAJ_POINTS - 1).max(1) as f32;
                        for i in 0..SLINGSHOT_TRAJ_POINTS {
                            let t = (i as f32) * step;
                            let pt = Pos2::new(
                                anchor.x + vx * t,
                                anchor.y + vy * t + 0.5 * gravity * t * t,
                            );
                            let fade = 1.0 - (i as f32) / last;
                            let radius = (TRAJECTORY_RADIUS
                                - (TRAJECTORY_RADIUS - TRAJECTORY_RADIUS_MIN) * (1.0 - fade))
                                * eff_scale.max(0.8);
                            let alpha = (185.0 * fade).clamp(24.0, 220.0) as u8;
                            painter.circle_filled(
                                to_local(pt),
                                radius,
                                Color32::from_rgba_unmultiplied(104, 174, 196, alpha),
                            );
                        }

                        // 蓄力百分比胶囊提示
                        let pct = (progress * 100.0).round() as i32;
                        let badge_pos = to_local(Pos2::new(
                            self.sling_cursor.x,
                            self.sling_cursor.y + 22.0 * ov_ppp,
                        ));
                        let badge_rect = Rect::from_center_size(badge_pos, Vec2::new(72.0, 22.0));
                        painter.rect_filled(
                            badge_rect,
                            10.0,
                            Color32::from_rgba_unmultiplied(20, 26, 36, 210),
                        );
                        painter.text(
                            badge_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            format!("🎯 {}%", pct),
                            egui::FontId::proportional(11.5),
                            Color32::from_rgb(138, 212, 232),
                        );
                    }
                });
            vp_ctx.request_repaint_after(Duration::from_millis(16));
        });
    }
}

// ---- 1:1 物理与弹弓数学纯函数（对齐 pet/physics.py & sprite_slingshot.py） ----

fn soft_clamp_speed(speed: f32, cap: f32) -> f32 {
    if speed <= 0.0 || cap <= 0.0 {
        return 0.0;
    }
    cap * (1.0 - (-speed / cap).exp())
}

fn slingshot_speed_scaled(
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

fn slingshot_deformation(pull: Vec2, progress: f32) -> (f32, f32) {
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

fn trajectory_anchor(character_rect: Rect, launch: Vec2) -> Pos2 {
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

// ---- 素材扫描与系统状态读取 ----

pub fn find_assets_characters_dir(custom: &str) -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    let trimmed = custom.trim();
    if !trimmed.is_empty() {
        cands.push(PathBuf::from(trimmed));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join("assets").join("characters"));
            if let Some(p1) = dir.parent() {
                cands.push(p1.join("assets").join("characters"));
                if let Some(p2) = p1.parent() {
                    cands.push(p2.join("assets").join("characters"));
                    cands.push(p2.join("dsh_codex").join("assets").join("characters"));
                    if let Some(p3) = p2.parent() {
                        cands.push(p3.join("assets").join("characters"));
                        cands.push(p3.join("dsh_codex").join("assets").join("characters"));
                    }
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        cands.push(cwd.join("assets").join("characters"));
        if let Some(parent) = cwd.parent() {
            cands.push(parent.join("assets").join("characters"));
            cands.push(parent.join("dsh_codex").join("assets").join("characters"));
        }
    }
    #[cfg(windows)]
    {
        cands.push(PathBuf::from(r"G:\dsh_codex\xiaotang-daozai\assets\characters"));
        cands.push(PathBuf::from(r"G:\dsh_codex\dsh_codex\assets\characters"));
    }
    #[cfg(not(windows))]
    {
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home);
            cands.push(h.join(".local/share/daozai/assets/characters"));
            cands.push(h.join(".config/daozai/assets/characters"));
        }
    }
    cands.into_iter().find(|p| p.is_dir())
}

fn read_body_box(char_dir: &Path) -> [f32; 4] {
    for rel in ["videos/manifest.json", "manifest.json"] {
        let p = char_dir.join(rel);
        if let Ok(raw) = std::fs::read_to_string(&p) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(arr) = v.get("body_box").and_then(|x| x.as_array()) {
                    if arr.len() == 4 {
                        let vals: Vec<f32> = arr.iter().filter_map(|n| n.as_f64().map(|f| f as f32)).collect();
                        if vals.len() == 4 && vals[0] < vals[2] && vals[1] < vals[3] {
                            return [vals[0], vals[1], vals[2], vals[3]];
                        }
                    }
                }
            }
        }
    }
    DEFAULT_BODY_BOX
}

fn scan_characters(dir: &Path) -> Vec<CharacterMeta> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for ent in rd.flatten() {
        let path = ent.path();
        if !path.is_dir() {
            continue;
        }
        let id = ent.file_name().to_string_lossy().to_string();
        let fseq_dir = path.join("frameseq");
        let mut clips: HashMap<String, Vec<ClipEntry>> = HashMap::new();
        if fseq_dir.is_dir() {
            if let Ok(cats) = std::fs::read_dir(&fseq_dir) {
                for cat_ent in cats.flatten() {
                    let cat_path = cat_ent.path();
                    if !cat_path.is_dir() {
                        continue;
                    }
                    let cat_name = cat_ent.file_name().to_string_lossy().to_string();
                    let mut entries = Vec::new();
                    if let Ok(clip_dirs) = std::fs::read_dir(&cat_path) {
                        for c_ent in clip_dirs.flatten() {
                            let c_path = c_ent.path();
                            if !c_path.is_dir() {
                                continue;
                            }
                            let mut frames: Vec<PathBuf> = std::fs::read_dir(&c_path)
                                .ok()
                                .into_iter()
                                .flatten()
                                .flatten()
                                .map(|f| f.path())
                                .filter(|p| {
                                    matches!(p.extension().and_then(|e| e.to_str()), Some("webp" | "png"))
                                })
                                .collect();
                            frames.sort();
                            if !frames.is_empty() {
                                entries.push(ClipEntry {
                                    name: c_ent.file_name().to_string_lossy().to_string(),
                                    frames,
                                });
                            }
                        }
                    }
                    entries.sort_by(|a, b| a.name.cmp(&b.name));
                    if !entries.is_empty() {
                        clips.insert(cat_name, entries);
                    }
                }
            }
        }
        if clips.is_empty() {
            continue;
        }
        let body_box = read_body_box(&path);
        let name = if id == "shenshen" {
            "深深（大蓝肥鱼）".into()
        } else {
            id.clone()
        };
        out.push(CharacterMeta {
            id,
            name,
            outfit: String::new(),
            greeting: "深海肥鱼上线啦～".into(),
            lines: HashMap::new(),
            dir: path,
            body_box,
            clips,
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

#[cfg(windows)]
fn is_vk_down(vk: i32) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

#[cfg(target_os = "linux")]
fn is_vk_down(vk: i32) -> bool {
    crate::linux_x11::is_vk_down(vk)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn is_vk_down(_vk: i32) -> bool {
    false
}

fn sanitize_ppp(ppp: f32) -> f32 {
    if ppp.is_finite() && ppp > 0.1 {
        ppp
    } else {
        1.0
    }
}

fn physical_pos_to_logical(pos: Pos2, ppp: f32) -> Pos2 {
    let scale = sanitize_ppp(ppp);
    Pos2::new(pos.x / scale, pos.y / scale)
}

#[cfg(test)]
fn physical_rect_to_logical(rect: Rect, ppp: f32) -> Rect {
    let scale = sanitize_ppp(ppp);
    Rect::from_min_max(
        Pos2::new(rect.min.x / scale, rect.min.y / scale),
        Pos2::new(rect.max.x / scale, rect.max.y / scale),
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct MonitorArea {
    bounds: Rect,
    work: Rect,
    scale: f32,
    primary: bool,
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

fn build_monitor_areas(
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

fn body_rect_phys(pos: Pos2, body_box: [f32; 4], phys_scale: f32) -> Rect {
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

fn monitor_containing_point(monitors: &[MonitorArea], pt: Pos2) -> Option<MonitorArea> {
    monitors
        .iter()
        .copied()
        .find(|m| bounds_contains_half_open(m.bounds, pt))
}

fn monitor_for_point(monitors: &[MonitorArea], pt: Pos2) -> MonitorArea {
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
fn has_open_passage(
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
fn edge_is_shared_for_dock(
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
fn stabilize_drag_across_dpi(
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

fn clamp_initial_pos(pos: Pos2, area: Rect, body_box: [f32; 4], phys_scale: f32) -> Pos2 {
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
fn clamp_outer_edges(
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

fn snap_target_pos_with_tuck(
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

fn detect_edge_snap_multi(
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

fn detect_restored_edge_on_monitor(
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
fn restore_initial_pos(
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

fn rotate_point_around(p: Pos2, pivot: Pos2, angle_rad: f32) -> Pos2 {
    let (sin_a, cos_a) = angle_rad.sin_cos();
    let d = p - pivot;
    Pos2::new(
        pivot.x + d.x * cos_a - d.y * sin_a,
        pivot.y + d.x * sin_a + d.y * cos_a,
    )
}

fn costume_draw_rect(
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
fn body_box_hit_test(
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
fn should_passthrough_mouse(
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

fn paint_rotated_image(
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

#[cfg(windows)]
fn is_valid_window(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::IsWindow;
    hwnd != 0 && unsafe { IsWindow(HWND(hwnd as *mut _)).as_bool() }
}

#[cfg(target_os = "linux")]
fn is_valid_window(hwnd: isize) -> bool {
    hwnd > 0 && crate::linux_x11::is_valid_window(hwnd as u32)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn is_valid_window(_hwnd: isize) -> bool {
    false
}

#[cfg(windows)]
fn find_pet_window_hwnd() -> Option<isize> {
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

#[cfg(target_os = "linux")]
fn find_pet_window_hwnd() -> Option<isize> {
    let win = crate::linux_x11::find_own_window_by_title("桌宠")?;
    crate::linux_x11::configure_overlay_window(win, false, false);
    Some(win as isize)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn find_pet_window_hwnd() -> Option<isize> {
    None
}

#[cfg(windows)]
fn window_rect_phys(hwnd: isize) -> Option<Rect> {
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

#[cfg(target_os = "linux")]
fn window_rect_phys(hwnd: isize) -> Option<Rect> {
    if hwnd <= 0 {
        return None;
    }
    let (l, t, r, b) = crate::linux_x11::window_rect_phys(hwnd as u32)?;
    Some(Rect::from_min_max(
        Pos2::new(l as f32, t as f32),
        Pos2::new(r as f32, b as f32),
    ))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn window_rect_phys(_hwnd: isize) -> Option<Rect> {
    None
}

#[cfg(windows)]
fn apply_pet_window_passthrough(hwnd: isize, passthrough: bool) -> bool {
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

#[cfg(target_os = "linux")]
fn apply_pet_window_passthrough(hwnd: isize, passthrough: bool) -> bool {
    hwnd > 0 && crate::linux_x11::set_window_passthrough(hwnd as u32, passthrough)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn apply_pet_window_passthrough(_hwnd: isize, _passthrough: bool) -> bool {
    false
}

#[cfg(windows)]
fn global_cursor_pos_phys() -> Option<Pos2> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt) }.ok()?;
    Some(Pos2::new(pt.x as f32, pt.y as f32))
}

#[cfg(target_os = "linux")]
fn global_cursor_pos_phys() -> Option<Pos2> {
    let (x, y) = crate::linux_x11::desktop_cursor()?;
    Some(Pos2::new(x as f32, y as f32))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn global_cursor_pos_phys() -> Option<Pos2> {
    None
}

#[cfg(windows)]
fn enumerate_monitor_areas_win32(zoom_factor: f32) -> Vec<MonitorArea> {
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

#[cfg(target_os = "linux")]
fn enumerate_monitor_areas_win32(zoom_factor: f32) -> Vec<MonitorArea> {
    let zoom = sanitize_ppp(zoom_factor);
    crate::display_layout::connected()
        .into_iter()
        .map(|d| MonitorArea {
            bounds: Rect::from_min_max(
                Pos2::new(d.bounds.left as f32, d.bounds.top as f32),
                Pos2::new(d.bounds.right as f32, d.bounds.bottom as f32),
            ),
            work: Rect::from_min_max(
                Pos2::new(d.work.left as f32, d.work.top as f32),
                Pos2::new(d.work.right as f32, d.work.bottom as f32),
            ),
            scale: sanitize_ppp(d.scale(zoom)),
            primary: d.primary,
        })
        .collect()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn enumerate_monitor_areas_win32(_zoom_factor: f32) -> Vec<MonitorArea> {
    Vec::new()
}

#[cfg(windows)]
fn primary_work_area_phys() -> Rect {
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

#[cfg(target_os = "linux")]
fn primary_work_area_phys() -> Rect {
    let displays = crate::display_layout::connected();
    if let Some(d) = displays.iter().find(|d| d.primary).or_else(|| displays.first()) {
        if d.work.right > d.work.left && d.work.bottom > d.work.top {
            return Rect::from_min_max(
                Pos2::new(d.work.left as f32, d.work.top as f32),
                Pos2::new(d.work.right as f32, d.work.bottom as f32),
            );
        }
    }
    Rect::from_min_max(Pos2::ZERO, Pos2::new(1920.0, 1040.0))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn primary_work_area_phys() -> Rect {
    Rect::from_min_max(Pos2::ZERO, Pos2::new(1920.0, 1040.0))
}

struct LiveAiSnap {
    character: String,
    pose: String,
    message: String,
}

fn find_crosspet_characters_dir() -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join("characters"));
            if let Some(p1) = dir.parent() {
                cands.push(p1.join("characters"));
                if let Some(p2) = p1.parent() {
                    cands.push(p2.join("characters"));
                    cands.push(p2.join("dsh_codex").join("characters"));
                    if let Some(p3) = p2.parent() {
                        cands.push(p3.join("characters"));
                        cands.push(p3.join("dsh_codex").join("characters"));
                    }
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        cands.push(cwd.join("characters"));
        if let Some(parent) = cwd.parent() {
            cands.push(parent.join("characters"));
            cands.push(parent.join("dsh_codex").join("characters"));
        }
    }
    #[cfg(windows)]
    {
        cands.push(PathBuf::from(r"G:\dsh_codex\xiaotang-daozai\characters"));
        cands.push(PathBuf::from(r"G:\dsh_codex\dsh_codex\characters"));
    }
    #[cfg(not(windows))]
    {
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home);
            cands.push(h.join(".local/share/daozai/characters"));
            cands.push(h.join(".config/daozai/characters"));
        }
    }
    cands.into_iter().find(|p| p.is_dir())
}

fn parse_hex_color(hex: &str) -> Color32 {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&s[0..2], 16),
            u8::from_str_radix(&s[2..4], 16),
            u8::from_str_radix(&s[4..6], 16),
        ) {
            return Color32::from_rgb(r, g, b);
        }
    }
    Color32::from_rgb(104, 174, 196)
}

fn scan_costumes(dir: &Path) -> Vec<CostumeMeta> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for ent in rd.flatten() {
        let path = ent.path();
        if !path.is_dir() {
            continue;
        }
        let id = ent.file_name().to_string_lossy().to_string();
        if id.starts_with("egg-") {
            continue;
        }
        let meta_path = path.join("character.json");
        let mut name = id.clone();
        let mut accent = Color32::from_rgb(104, 174, 196);
        let mut greeting = String::new();
        let mut lines: HashMap<String, Vec<String>> = HashMap::new();
        if let Ok(raw) = std::fs::read_to_string(&meta_path) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(n) = v.get("name").and_then(|x| x.as_str()) {
                    if !n.trim().is_empty() {
                        name = n.trim().to_string();
                    }
                }
                if let Some(a) = v.get("accent").and_then(|x| x.as_str()) {
                    accent = parse_hex_color(a);
                }
                if let Some(g) = v.get("greeting").and_then(|x| x.as_str()) {
                    greeting = g.trim().to_string();
                }
                if let Some(obj) = v.get("lines").and_then(|x| x.as_object()) {
                    for (k, arr) in obj {
                        if let Some(items) = arr.as_array() {
                            let list: Vec<String> = items
                                .iter()
                                .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                                .filter(|s| !s.is_empty())
                                .collect();
                            if !list.is_empty() {
                                lines.insert(k.clone(), list);
                            }
                        }
                    }
                }
            }
        }
        out.push(CostumeMeta {
            id,
            name,
            accent,
            greeting,
            dir: path,
            lines,
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

fn character_for_model(model: &str) -> &'static str {
    let m = model.trim().to_ascii_lowercase();
    if m.contains("claude") || m.contains("sonnet") || m.contains("opus") || m.contains("haiku") {
        "claude"
    } else if m.contains("gemini") {
        "gemini"
    } else if m.contains("gpt") || m.contains("codex") || m.starts_with("o1") || m.starts_with("o3") || m.starts_with("o4") {
        "gpt"
    } else if m.contains("qwen") {
        "qwen"
    } else if m.contains("glm") {
        "glm"
    } else if m.contains("grok") {
        "grok"
    } else {
        "deepseek"
    }
}

fn transient_pose_secs(pose: &str) -> Option<u64> {
    match pose {
        "happy" => Some(5),
        "proud" => Some(6),
        "oops" => Some(4),
        "surprised" => Some(3),
        _ => None,
    }
}

fn pose_label_zh(pose: &str) -> &'static str {
    match pose {
        "thinking" => "思考中",
        "listening" => "倾听中",
        "reading" => "阅读中",
        "writing" => "编写中",
        "running" => "运行中",
        "searching" => "检索中",
        "delegating" => "协作中",
        "drawing" => "绘图中",
        "asking" => "等待确认",
        "happy" => "完成啦",
        "proud" => "大功告成",
        "oops" => "遇到异常",
        "surprised" => "已中断",
        "compact" => "整理上下文",
        "busy_left" | "busy_right" | "swamped_left" | "swamped_right" => "多线程忙碌",
        _ => "待机试穿",
    }
}

fn resolve_display_pose(pose: &str, tool: &str, event: &str) -> String {
    let p = pose.trim().to_ascii_lowercase();
    let t = tool.trim().to_ascii_lowercase();
    let e = event.trim().to_ascii_lowercase();
    let post_tool = e.contains("posttool") || e.contains("aftertool") || e.contains("subagentstop");
    if !t.is_empty() && !post_tool {
        let mapped = if t.contains("ask") || t.contains("clarify") {
            "asking"
        } else if t.contains("image_gen") || t.contains("draw") || t.contains("paint") {
            "drawing"
        } else if t.contains("read") || t.contains("grep") || t.contains("glob") || t.contains("view") || t.contains("list") {
            "reading"
        } else if t.contains("write") || t.contains("edit") || t.contains("patch") || t.contains("replace") || t.contains("create") {
            "writing"
        } else if t.contains("web") || t.contains("fetch") || t.contains("browse") || t.contains("search") {
            "searching"
        } else if t.contains("agent") || t.contains("subagent") || t.contains("delegate") {
            "delegating"
        } else {
            "running"
        };
        if matches!(p.as_str(), "" | "idle" | "thinking" | "listening" | "busy" | "working") {
            return mapped.into();
        }
    }
    match p.as_str() {
        "working" => "running".into(),
        "done" => "happy".into(),
        "error" => "oops".into(),
        "attention" => "asking".into(),
        "" => "idle".into(),
        _ => p,
    }
}

/// 轮询 CrossPet / dsh_codex / dsh-pet-standalone 实时 AI 状态文件（1:1 对齐 dsh_codex/paths.py & state_bus.py）。
fn read_live_ai_state() -> Option<LiveAiSnap> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(v) = std::env::var("CROSSPET_STATE_DIR") {
        if !v.trim().is_empty() {
            dirs.push(PathBuf::from(v));
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        dirs.push(PathBuf::from(&local).join("CrossPet").join("state"));
        dirs.push(PathBuf::from(&local).join("dsh_codex").join("state"));
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        dirs.push(PathBuf::from(&appdata).join("dsh-pet-standalone"));
    }
    if let Ok(home) = std::env::var("USERPROFILE") {
        dirs.push(PathBuf::from(home).join(".crosspet"));
    }
    if let Ok(xdg_state) = std::env::var("XDG_STATE_HOME") {
        if !xdg_state.trim().is_empty() {
            let p = PathBuf::from(xdg_state.trim());
            dirs.push(p.join("crosspet"));
            dirs.push(p.join("dsh_codex"));
        }
    }
    if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME") {
        if !xdg_data.trim().is_empty() {
            let p = PathBuf::from(xdg_data.trim());
            dirs.push(p.join("crosspet").join("state"));
            dirs.push(p.join("dsh_codex").join("state"));
        }
    }
    if let Ok(xdg_cfg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg_cfg.trim().is_empty() {
            dirs.push(PathBuf::from(xdg_cfg.trim()).join("dsh-pet-standalone"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            let h = PathBuf::from(home.trim());
            dirs.push(h.join(".crosspet"));
            dirs.push(h.join(".local/state/crosspet"));
            dirs.push(h.join(".local/share/crosspet/state"));
            dirs.push(h.join(".local/share/dsh_codex/state"));
            dirs.push(h.join(".config/dsh-pet-standalone"));
        }
    }

    let now_epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);

    let mut best: Option<(f64, String, PathBuf)> = None;
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for ent in rd.flatten() {
            let p = ent.path();
            let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let char_hint = if let Some(stem) = fname.strip_suffix("-state.json") {
                if stem.starts_with('.') {
                    continue;
                }
                if stem == "gpt-wsl" {
                    "gpt".to_string()
                } else {
                    stem.to_string()
                }
            } else if fname == "state.json" {
                "current".to_string()
            } else {
                continue;
            };
            let Ok(meta) = std::fs::metadata(&p) else {
                continue;
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            if now_epoch - mtime > 60.0 {
                continue;
            }
            if best.as_ref().is_none_or(|(t, _, _)| mtime > *t) {
                best = Some((mtime, char_hint, p));
            }
        }
    }
    let (_, char_hint, path) = best?;
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim_start_matches('\u{feff}');
    let val: serde_json::Value = serde_json::from_str(trimmed).ok()?;

    let raw_pose = val
        .get("pose")
        .or_else(|| val.get("state"))
        .or_else(|| val.get("status"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let tool = val.get("tool").and_then(|v| v.as_str()).unwrap_or("");
    let event = val.get("event").and_then(|v| v.as_str()).unwrap_or("");
    let model = val.get("model").and_then(|v| v.as_str()).unwrap_or("");
    let message = val
        .get("message")
        .or_else(|| val.get("summary"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let mut character = val
        .get("character")
        .and_then(|v| v.as_str())
        .unwrap_or(&char_hint)
        .trim()
        .to_ascii_lowercase();
    if character.is_empty() || character == "current" {
        character = character_for_model(model).to_string();
    }
    let pose = resolve_display_pose(raw_pose, tool, event);
    Some(LiveAiSnap {
        character,
        pose,
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(bounds: Rect, work: Rect, scale: f32, primary: bool) -> MonitorArea {
        MonitorArea {
            bounds,
            work,
            scale,
            primary,
        }
    }

    #[test]
    fn physical_work_area_and_cursor_convert_to_logical_points() {
        let phys_area = Rect::from_min_max(Pos2::ZERO, Pos2::new(2880.0, 1704.0));
        let logical_area = physical_rect_to_logical(phys_area, 2.0);
        assert_eq!(logical_area.min, Pos2::ZERO);
        assert_eq!(logical_area.max, Pos2::new(1440.0, 852.0));

        let logical_cursor = physical_pos_to_logical(Pos2::new(1200.0, 900.0), 1.5);
        assert!((logical_cursor.x - 800.0).abs() < 1e-3);
        assert!((logical_cursor.y - 600.0).abs() < 1e-3);

        // 非法或 0 缩放因子安全回退为 1.0
        assert_eq!(sanitize_ppp(0.0), 1.0);
        assert_eq!(sanitize_ppp(f32::NAN), 1.0);
    }

    #[test]
    fn clamp_initial_pos_recovers_offscreen_high_dpi_coordinates() {
        let logical_area = Rect::from_min_max(Pos2::ZERO, Pos2::new(1440.0, 852.0));
        let eff_scale = DEFAULT_SCALE;
        // 复现 200% DPI 下旧代码写入的越界 y=1466.4
        let clamped = clamp_initial_pos(
            Pos2::new(517.2, 1466.4),
            logical_area,
            DEFAULT_BODY_BOX,
            eff_scale,
        );
        let expected_max_y = logical_area.max.y - DEFAULT_BODY_BOX[3] * eff_scale;
        assert!((clamped.x - 517.2).abs() < 1e-3);
        assert!((clamped.y - expected_max_y).abs() < 1e-3);

        // 同时验证水平越界会被拉回可见工作区
        let clamped_x = clamp_initial_pos(
            Pos2::new(2400.0, -500.0),
            logical_area,
            DEFAULT_BODY_BOX,
            eff_scale,
        );
        let expected_max_x = logical_area.max.x - DEFAULT_BODY_BOX[2] * eff_scale;
        let expected_min_y = logical_area.min.y - DEFAULT_BODY_BOX[1] * eff_scale;
        assert!((clamped_x.x - expected_max_x).abs() < 1e-3);
        assert!((clamped_x.y - expected_min_y).abs() < 1e-3);
    }

    #[test]
    fn edge_snap_detects_all_four_edges_and_rotates_top_180_degrees() {
        let area = Rect::from_min_max(Pos2::ZERO, Pos2::new(1440.0, 852.0));
        let m = mon(area, area, 1.0, true);
        let monitors = [m];
        let eff_scale = DEFAULT_SCALE;
        let margin = EDGE_SNAP_MARGIN * eff_scale;
        let win_h = (CANVAS_H * eff_scale).round();

        // 拖近上边缘 -> 吸附 Top，目标角度 180°，藏边时隐藏上半身仅露倒挂头部，悬停探出时脚底贴齐 area.min.y
        let near_top = Pos2::new(500.0, area.min.y - DEFAULT_BODY_BOX[1] * eff_scale + 10.0);
        let top_edge =
            detect_edge_snap_multi(near_top, &m, &monitors, DEFAULT_BODY_BOX, eff_scale, margin);
        assert_eq!(top_edge, Some(DockedEdge::Top));
        assert_eq!(DockedEdge::Top.target_angle_deg(), 180.0);
        let body_h = (DEFAULT_BODY_BOX[3] - DEFAULT_BODY_BOX[1]) * eff_scale;
        let top_pos = snap_target_pos_with_tuck(
            DockedEdge::Top,
            near_top,
            area,
            DEFAULT_BODY_BOX,
            eff_scale,
            1.0,
            true,
        );
        let expected_top_y =
            area.min.y - (win_h - DEFAULT_BODY_BOX[3] * eff_scale) - body_h * EDGE_TOP_TUCK_RATIO;
        assert!((top_pos.y - expected_top_y).abs() < 1e-3);
        // 藏边后头部仍在屏幕可见范围内
        assert!(top_pos.y + (win_h - DEFAULT_BODY_BOX[1] * eff_scale) > area.min.y + 40.0);
        let top_peek_pos = snap_target_pos_with_tuck(
            DockedEdge::Top,
            near_top,
            area,
            DEFAULT_BODY_BOX,
            eff_scale,
            1.0,
            false,
        );
        assert!(
            (top_peek_pos.y - (area.min.y - (win_h - DEFAULT_BODY_BOX[3] * eff_scale))).abs()
                < 1e-3
        );
        assert_eq!(
            detect_restored_edge_on_monitor(top_pos, &m, &monitors, DEFAULT_BODY_BOX, eff_scale),
            Some(DockedEdge::Top)
        );

        // 拖近左边缘 -> 吸附 Left，+45° 探头
        let near_left = Pos2::new(area.min.x - DEFAULT_BODY_BOX[0] * eff_scale + 8.0, 300.0);
        assert_eq!(
            detect_edge_snap_multi(near_left, &m, &monitors, DEFAULT_BODY_BOX, eff_scale, margin),
            Some(DockedEdge::Left)
        );
        assert_eq!(DockedEdge::Left.target_angle_deg(), EDGE_PEEK_ANGLE_DEG);

        // 拖近右边缘 -> 吸附 Right，-45° 探头
        let near_right = Pos2::new(area.max.x - DEFAULT_BODY_BOX[2] * eff_scale - 8.0, 300.0);
        assert_eq!(
            detect_edge_snap_multi(
                near_right,
                &m,
                &monitors,
                DEFAULT_BODY_BOX,
                eff_scale,
                margin
            ),
            Some(DockedEdge::Right)
        );
        assert_eq!(DockedEdge::Right.target_angle_deg(), -EDGE_PEEK_ANGLE_DEG);

        // 拖近下边缘 -> 吸附 Bottom，0° 站立
        let near_bottom = Pos2::new(500.0, area.max.y - DEFAULT_BODY_BOX[3] * eff_scale - 10.0);
        assert_eq!(
            detect_edge_snap_multi(
                near_bottom,
                &m,
                &monitors,
                DEFAULT_BODY_BOX,
                eff_scale,
                margin
            ),
            Some(DockedEdge::Bottom)
        );
        assert_eq!(DockedEdge::Bottom.target_angle_deg(), 0.0);

        // 屏幕正中 -> 不吸附
        let center = Pos2::new(500.0, 300.0);
        assert_eq!(
            detect_edge_snap_multi(center, &m, &monitors, DEFAULT_BODY_BOX, eff_scale, margin),
            None
        );

        // 验证 180° 旋转数学：围绕中心点精确中心对称
        let pivot = Pos2::new(230.0, 130.0);
        let pt = Pos2::new(100.0, 40.0);
        let rot180 = rotate_point_around(pt, pivot, std::f32::consts::PI);
        assert!((rot180.x - (2.0 * pivot.x - pt.x)).abs() < 1e-3);
        assert!((rot180.y - (2.0 * pivot.y - pt.y)).abs() < 1e-3);
    }

    #[test]
    fn multi_monitor_shared_seam_does_not_trap_or_tuck_while_outer_edges_still_snap() {
        // 复现双屏异高混 DPI 布局：左屏 1920x1080@100%（主屏），右屏 3840x2160@200%（副屏）
        let left = mon(
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1920.0, 1080.0)),
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1920.0, 1040.0)),
            1.0,
            true,
        );
        let right = mon(
            Rect::from_min_max(Pos2::new(1920.0, 0.0), Pos2::new(5760.0, 2160.0)),
            Rect::from_min_max(Pos2::new(1920.0, 0.0), Pos2::new(5760.0, 2080.0)),
            2.0,
            false,
        );
        let monitors = [left, right];
        let eff_scale = DEFAULT_SCALE;

        // 1. 拖到左屏右边缘中上部（与右屏拼接共享边）-> 不触发右侧藏边吸附
        let near_left_seam = Pos2::new(
            left.work.max.x - DEFAULT_BODY_BOX[2] * eff_scale - 6.0,
            400.0,
        );
        assert_eq!(
            detect_edge_snap_multi(
                near_left_seam,
                &left,
                &monitors,
                DEFAULT_BODY_BOX,
                eff_scale,
                EDGE_SNAP_MARGIN * eff_scale * left.scale,
            ),
            None
        );

        // 2. 拖到右屏左边缘中上部（与左屏拼接共享边）-> 同样不触发左侧藏边吸附
        let near_right_upper_seam = Pos2::new(
            right.work.min.x - DEFAULT_BODY_BOX[0] * eff_scale * right.scale + 10.0,
            400.0,
        );
        assert_eq!(
            detect_edge_snap_multi(
                near_right_upper_seam,
                &right,
                &monitors,
                DEFAULT_BODY_BOX,
                eff_scale,
                EDGE_SNAP_MARGIN * eff_scale * right.scale,
            ),
            None
        );

        // 3. 拖到右屏左边缘下半区（高于左屏底部 1080 以下的外露边）-> 允许左侧吸附藏边
        let near_right_lower_outer = Pos2::new(
            right.work.min.x - DEFAULT_BODY_BOX[0] * eff_scale * right.scale + 10.0,
            1350.0,
        );
        assert_eq!(
            detect_edge_snap_multi(
                near_right_lower_outer,
                &right,
                &monitors,
                DEFAULT_BODY_BOX,
                eff_scale,
                EDGE_SNAP_MARGIN * eff_scale * right.scale,
            ),
            Some(DockedEdge::Left)
        );

        // 4. 拖到右屏最右外边缘 -> 允许右侧吸附藏边
        let near_right_outer = Pos2::new(
            right.work.max.x - DEFAULT_BODY_BOX[2] * eff_scale * right.scale - 10.0,
            900.0,
        );
        assert_eq!(
            detect_edge_snap_multi(
                near_right_outer,
                &right,
                &monitors,
                DEFAULT_BODY_BOX,
                eff_scale,
                EDGE_SNAP_MARGIN * eff_scale * right.scale,
            ),
            Some(DockedEdge::Right)
        );
    }

    #[test]
    fn thrown_pet_crosses_shared_seam_and_bounces_off_dead_zone_wall() {
        let left = mon(
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1920.0, 1080.0)),
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1920.0, 1040.0)),
            1.0,
            true,
        );
        let right = mon(
            Rect::from_min_max(Pos2::new(1920.0, 0.0), Pos2::new(5760.0, 2160.0)),
            Rect::from_min_max(Pos2::new(1920.0, 0.0), Pos2::new(5760.0, 2080.0)),
            2.0,
            false,
        );
        let monitors = [left, right];
        let eff_scale = DEFAULT_SCALE;

        // 1. 从左屏向右甩飞，应穿过 x=1920 进入右屏（不被左屏右边界挡住）
        let mut pet = DesktopPet::new("");
        pet.mode = PetMode::Thrown;
        pet.pos = Pos2::new(1650.0, 300.0);
        pet.vel = Vec2::new(1800.0, -50.0);
        for _ in 0..12 {
            pet.step_physics(0.016, eff_scale, DEFAULT_BODY_BOX, None, &monitors, 1.0);
        }
        let body = body_rect_phys(pet.pos, DEFAULT_BODY_BOX, eff_scale);
        assert!(
            body.center().x > 1920.0,
            "向右甩飞应直接跨进右屏，实际 center.x = {}",
            body.center().x
        );
        assert!(pet.vel.x > 0.0, "穿过拼接边不应反弹反向");

        // 2. 在右屏下半区（y=1500，左侧是左屏下方的无屏幕死区）向左甩飞，应在 x=1920 处反弹留在右屏内
        let mut pet2 = DesktopPet::new("");
        pet2.mode = PetMode::Thrown;
        pet2.pos = Pos2::new(1920.0 - DEFAULT_BODY_BOX[0] * eff_scale * 2.0 + 30.0, 1300.0);
        pet2.vel = Vec2::new(-1800.0, 0.0);
        for _ in 0..8 {
            pet2.step_physics(0.016, eff_scale, DEFAULT_BODY_BOX, None, &monitors, 2.0);
        }
        let body2 = body_rect_phys(pet2.pos, DEFAULT_BODY_BOX, eff_scale * 2.0);
        assert!(
            body2.center().x >= 1920.0,
            "左屏下方死区应拦截反弹，实际 center.x = {}",
            body2.center().x
        );
        assert!(pet2.vel.x > 0.0, "撞到死区外边界后应向右反弹");
    }

    #[test]
    fn restore_initial_pos_preserves_secondary_monitor_and_recovers_on_disconnect() {
        let left_neg = mon(
            Rect::from_min_max(Pos2::new(-1920.0, 0.0), Pos2::new(0.0, 1080.0)),
            Rect::from_min_max(Pos2::new(-1920.0, 0.0), Pos2::new(0.0, 1040.0)),
            1.0,
            false,
        );
        let right_primary = mon(
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(3840.0, 2160.0)),
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(3840.0, 2080.0)),
            2.0,
            true,
        );
        let both = [left_neg, right_primary];
        let eff_scale = DEFAULT_SCALE;

        // 1. 保存在负坐标左侧副屏上的站位应原样恢复
        let saved_on_left = Pos2::new(-1200.0, 420.0);
        let (pos, edge, chosen) =
            restore_initial_pos(saved_on_left, &both, DEFAULT_BODY_BOX, eff_scale);
        assert_eq!(edge, None);
        assert_eq!(chosen.bounds, left_neg.bounds);
        assert!((pos - saved_on_left).length() < 1e-3);

        // 2. 保存在主屏最右侧（200% DPI）贴边隐藏态应精准恢复贴边
        let docked_right = snap_target_pos_with_tuck(
            DockedEdge::Right,
            Pos2::new(3600.0, 900.0),
            right_primary.work,
            DEFAULT_BODY_BOX,
            eff_scale,
            right_primary.scale,
            true,
        );
        let (pos2, edge2, chosen2) =
            restore_initial_pos(docked_right, &both, DEFAULT_BODY_BOX, eff_scale);
        assert_eq!(edge2, Some(DockedEdge::Right));
        assert_eq!(chosen2.bounds, right_primary.bounds);
        assert!((pos2 - docked_right).length() < 1e-3);

        // 3. 左侧副屏拔掉后，原负坐标位置自动回收到主屏可见工作区内
        let (recovered, edge3, chosen3) =
            restore_initial_pos(saved_on_left, &[right_primary], DEFAULT_BODY_BOX, eff_scale);
        assert_eq!(edge3, None);
        assert_eq!(chosen3.bounds, right_primary.bounds);
        let body = body_rect_phys(recovered, DEFAULT_BODY_BOX, eff_scale * right_primary.scale);
        assert!(body.min.x >= right_primary.work.min.x - 1.0);
        assert!(body.max.x <= right_primary.work.max.x + 1.0);
    }

    #[test]
    fn mixed_dpi_drag_stabilization_prevents_boundary_oscillation() {
        let left = mon(
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1920.0, 1080.0)),
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1920.0, 1040.0)),
            1.0,
            true,
        );
        let right = mon(
            Rect::from_min_max(Pos2::new(1920.0, 0.0), Pos2::new(5760.0, 2160.0)),
            Rect::from_min_max(Pos2::new(1920.0, 0.0), Pos2::new(5760.0, 2080.0)),
            2.0,
            false,
        );
        let monitors = [left, right];
        let win_size = Vec2::new((CANVAS_W * DEFAULT_SCALE).round(), (CANVAS_H * DEFAULT_SCALE).round());
        // 复现偏右侧抓点 (310, 130) 刚跨进右屏 (x=2010) 且 DPI 从 1.0 翻倍到 2.0 的瞬间
        let cur_phys = Pos2::new(2010.0, 530.0);
        let offset_logical = Vec2::new(310.0, 130.0);
        let raw_pos = cur_phys - offset_logical * 2.0;
        let (stable_pos, stable_offset) = stabilize_drag_across_dpi(
            cur_phys,
            raw_pos,
            offset_logical,
            win_size,
            2.0,
            &monitors,
        );
        let stable_center = stable_pos + win_size * 2.0 * 0.5;
        assert!(
            stable_center.x > right.bounds.min.x,
            "稳定后窗口中心应留在右屏内防止 DPI 震荡，实际 center.x = {}",
            stable_center.x
        );
        assert!((cur_phys - (stable_pos + stable_offset * 2.0)).length() < 1e-3);
    }

    #[test]
    fn alpha_mask_hit_test_handles_rotation_flip_and_transparent_corners() {
        let mut rgba = image::RgbaImage::new(640, 360);
        // 在画布中上部绘制一块不对称实体（模拟头顶居中缩窄、右下角透明空白），并在空白角放 WebP 残余低 alpha 噪点
        for y in 80..220 {
            for x in 290..350 {
                rgba.put_pixel(x, y, image::Rgba([80, 120, 220, 255]));
            }
        }
        // 右侧伸出一小撮发梢，用于验证水平翻转镜像
        for y in 150..180 {
            for x in 360..400 {
                rgba.put_pixel(x, y, image::Rgba([80, 120, 220, 240]));
            }
        }
        // 低 alpha 噪点（低于 ALPHA_HIT_THRESHOLD）必须被忽略
        rgba.put_pixel(230, 90, image::Rgba([80, 120, 220, 12]));

        let mask = AlphaMask::from_rgba(&rgba, ALPHA_HIT_THRESHOLD);
        let eff_scale = DEFAULT_SCALE;
        let win_w = (CANVAS_W * eff_scale).round();
        let win_h = (CANVAS_H * eff_scale).round();
        let full = Rect::from_min_size(Pos2::ZERO, Vec2::new(win_w, win_h));
        let pivot = full.center();

        // 1. 正常 0°：命中实体中心，忽略低 alpha 噪点与 body_box 内透明角落
        assert!(mask.hit_test(
            Pos2::new(320.0 * eff_scale, 150.0 * eff_scale),
            full,
            pivot,
            0.0,
            false
        ));
        assert!(!mask.hit_test(
            Pos2::new(230.0 * eff_scale, 90.0 * eff_scale),
            full,
            pivot,
            0.0,
            false
        ));
        assert!(!mask.hit_test(
            Pos2::new(420.0 * eff_scale, 80.0 * eff_scale),
            full,
            pivot,
            0.0,
            false
        ));

        // 2. 水平翻转：原图右侧 x=380 的发梢翻转后应命中左侧 x=260，原右侧变为未命中
        assert!(mask.hit_test(
            Pos2::new(380.0 * eff_scale, 165.0 * eff_scale),
            full,
            pivot,
            0.0,
            false
        ));
        assert!(!mask.hit_test(
            Pos2::new(380.0 * eff_scale, 165.0 * eff_scale),
            full,
            pivot,
            0.0,
            true
        ));
        assert!(mask.hit_test(
            Pos2::new(260.0 * eff_scale, 165.0 * eff_scale),
            full,
            pivot,
            0.0,
            true
        ));

        // 3. 顶部倒挂 180°：实体中心 y=150 旋转到 y=210 应命中；倒挂后头顶右下透明角 (x=420, y=280) 必须穿透
        let pi = std::f32::consts::PI;
        assert!(mask.hit_test(
            Pos2::new(320.0 * eff_scale, 210.0 * eff_scale),
            full,
            pivot,
            pi,
            false
        ));
        assert!(!mask.hit_test(
            Pos2::new(420.0 * eff_scale, 280.0 * eff_scale),
            full,
            pivot,
            pi,
            false
        ));

        // 4. 贴左边 +45° 旋转：原实体点旋转 +45° 后命中，反方向对称点未命中
        let ang = EDGE_PEEK_ANGLE_DEG.to_radians();
        let rotated_hit = rotate_point_around(
            Pos2::new(320.0 * eff_scale, 110.0 * eff_scale),
            pivot,
            ang,
        );
        let unrotated_miss = Pos2::new(320.0 * eff_scale, 280.0 * eff_scale);
        assert!(mask.hit_test(rotated_hit, full, pivot, ang, false));
        assert!(!mask.hit_test(unrotated_miss, full, pivot, ang, false));
    }

    #[test]
    fn real_shenshen_idle_frame_rejects_upside_down_head_corner_transparent_area() {
        let Some(dir) = find_assets_characters_dir("") else {
            return;
        };
        let chars = scan_characters(&dir);
        let Some(shenshen) = chars.iter().find(|c| c.id == "shenshen") else {
            return;
        };
        let Some(first_frame) = shenshen
            .clips
            .get("idle")
            .and_then(|v| v.first())
            .and_then(|e| e.frames.first())
        else {
            return;
        };
        let bytes = std::fs::read(first_frame).expect("read shenshen idle frame");
        let rgba = image::load_from_memory(&bytes)
            .expect("decode shenshen idle frame")
            .to_rgba8();
        let mask = AlphaMask::from_rgba(&rgba, ALPHA_HIT_THRESHOLD);

        let eff_scale = DEFAULT_SCALE;
        let win_w = (CANVAS_W * eff_scale).round();
        let win_h = (CANVAS_H * eff_scale).round();
        let full = Rect::from_min_size(Pos2::ZERO, Vec2::new(win_w, win_h));
        let pivot = full.center();
        let pi = std::f32::consts::PI;

        // 倒挂状态下：角色头/躯干实体中心必须命中
        assert!(mask.hit_test(
            Pos2::new(320.0 * eff_scale, 200.0 * eff_scale),
            full,
            pivot,
            pi,
            false
        ));

        // 复现用户截图中的红框位置：旧版外扩矩形 hit_rect 右下角（约画布 x=428+14/0.72, y=300 附近透明空白区）
        // 像素级判定下必须为未命中，点击直接穿透给下层窗口
        let old_bug_corner = Pos2::new(
            (CANVAS_W - shenshen.body_box[0]) * eff_scale + 4.0,
            (CANVAS_H - shenshen.body_box[1]) * eff_scale - 6.0,
        );
        assert!(
            !mask.hit_test(old_bug_corner, full, pivot, pi, false),
            "倒挂头顶右下透明角不应再命中桌宠"
        );
        // 角色两侧宽大透明留白同样必须穿透
        assert!(!mask.hit_test(
            Pos2::new(80.0 * eff_scale, 180.0 * eff_scale),
            full,
            pivot,
            pi,
            false
        ));
    }

    #[test]
    fn passthrough_policy_protects_foreign_drag_and_context_menu() {
        // 透明区悬停 -> 穿透
        assert!(should_passthrough_mouse(false, PetMode::Idle, false, false, false));
        // 实体像素悬停 -> 接收鼠标
        assert!(!should_passthrough_mouse(true, PetMode::Idle, false, false, false));
        // 拖拽 / 弹弓蓄力期间即使光标短暂偏离像素 -> 不穿透
        assert!(!should_passthrough_mouse(false, PetMode::Dragging, false, true, false));
        assert!(!should_passthrough_mouse(false, PetMode::SlingshotAim, false, true, false));
        // 右键菜单打开期间，光标移到菜单项（透明底上方）-> 不穿透
        assert!(!should_passthrough_mouse(false, PetMode::Idle, true, false, false));
        // 外部窗口发起拖拽/框选划过桌宠实体 -> 全程保持穿透不截胡
        assert!(should_passthrough_mouse(true, PetMode::Idle, false, true, true));
        // 在桌宠实体上按下后未松手前轻微滑出边缘 -> 保持不穿透防止丢点击
        assert!(!should_passthrough_mouse(false, PetMode::Idle, false, true, false));
    }

    #[cfg(windows)]
    #[test]
    fn pet_window_passthrough_toggles_win32_hittest() {
        use windows::core::w;
        use windows::Win32::Foundation::{HWND, POINT};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetWindowLongPtrW, WindowFromPoint, GWL_EXSTYLE,
            WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
            WS_POPUP, WS_VISIBLE,
        };

        struct TempWin(HWND);
        impl Drop for TempWin {
            fn drop(&mut self) {
                unsafe {
                    let _ = DestroyWindow(self.0);
                }
            }
        }

        unsafe {
            let create = || {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                    w!("BUTTON"),
                    w!(""),
                    WS_POPUP | WS_VISIBLE,
                    220,
                    220,
                    90,
                    60,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap()
            };
            let under = TempWin(create());
            let pet = TempWin(create());
            let probe = || {
                std::thread::spawn(|| WindowFromPoint(POINT { x: 260, y: 250 }).0 as usize)
                    .join()
                    .unwrap()
            };

            // 开启穿透：应写入 WS_EX_TRANSPARENT | WS_EX_LAYERED，且跨线程 WindowFromPoint 命中下层窗口
            assert!(apply_pet_window_passthrough(pet.0 .0 as isize, true));
            let ex_on = GetWindowLongPtrW(pet.0, GWL_EXSTYLE);
            let mask = (WS_EX_TRANSPARENT | WS_EX_LAYERED).0 as isize;
            assert_eq!(ex_on & mask, mask);
            assert_eq!(probe(), under.0 .0 as usize, "透明区穿透时点击应落到下层窗口");

            // 关闭穿透：应清除 WS_EX_TRANSPARENT | WS_EX_LAYERED，恢复由桌宠窗口接收输入
            assert!(apply_pet_window_passthrough(pet.0 .0 as isize, false));
            let ex_off = GetWindowLongPtrW(pet.0, GWL_EXSTYLE);
            assert_eq!(ex_off & mask, 0);
            assert_eq!(probe(), pet.0 .0 as usize, "命中实体像素时桌宠应恢复接收点击");
        }
    }
}
