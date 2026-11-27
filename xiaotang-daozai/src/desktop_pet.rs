//! 原生 Rust 桌宠窗口（透明置顶独立 Viewport + 角色加载 + 拖拽/弹跳 + CrossPet AI 联动）。
//!
//! 直接复用 `dsh_codex/characters/<id>/` 中的 `.webp` 形象与 `character.json` 台词，
//! 无需 Python 即可在岛仔进程内提供流畅、极低内存的桌面宠物体验。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Pos2, Rect, TextureHandle, Vec2};

#[derive(Clone, Debug)]
pub struct CharacterMeta {
    pub id: String,
    pub name: String,
    pub outfit: String,
    pub greeting: String,
    pub lines: HashMap<String, Vec<String>>,
    pub dir: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PetAction {
    None,
    OpenChat,
    OpenSettings,
    ToggleProxy,
    HidePet,
}

pub struct DesktopPet {
    pub characters: Vec<CharacterMeta>,
    pub chars_dir: Option<PathBuf>,
    textures: HashMap<(String, String), TextureHandle>,
    pose: String,
    bubble_text: String,
    bubble_until: Option<Instant>,
    bounce_v: f32,
    bounce_y: f32,
    last_frame: Instant,
    last_state_poll: Instant,
    last_ai_state: String,
    line_cursor: usize,
    placed: bool,
    pub observed_pos: Option<[f32; 2]>,
}

impl Default for DesktopPet {
    fn default() -> Self {
        Self::new("")
    }
}

impl DesktopPet {
    pub fn new(custom_dir: &str) -> Self {
        let dir = find_characters_dir(custom_dir);
        let characters = dir.as_deref().map(scan_characters).unwrap_or_default();
        Self {
            characters,
            chars_dir: dir,
            textures: HashMap::new(),
            pose: "avatar".into(),
            bubble_text: String::new(),
            bubble_until: None,
            bounce_v: 0.0,
            bounce_y: 0.0,
            last_frame: Instant::now(),
            last_state_poll: Instant::now() - Duration::from_secs(5),
            last_ai_state: String::new(),
            line_cursor: 0,
            placed: false,
            observed_pos: None,
        }
    }

    pub fn reload_dir(&mut self, custom_dir: &str) {
        let dir = find_characters_dir(custom_dir);
        if dir != self.chars_dir {
            self.chars_dir = dir;
            self.characters = self.chars_dir.as_deref().map(scan_characters).unwrap_or_default();
            self.textures.clear();
        }
    }

    pub fn say(&mut self, text: impl Into<String>, secs: u64) {
        let t = text.into().trim().to_string();
        if t.is_empty() {
            return;
        }
        self.bubble_text = t;
        self.bubble_until = Some(Instant::now() + Duration::from_secs(secs.max(2)));
        self.bounce_v = -160.0;
    }

    fn current_character<'a>(&'a self, id: &str) -> Option<&'a CharacterMeta> {
        self.characters
            .iter()
            .find(|c| c.id == id)
            .or_else(|| self.characters.iter().find(|c| c.id == "deepseek"))
            .or_else(|| self.characters.first())
    }

    fn next_line(&mut self, char_id: &str, category: &str) -> String {
        let Some(meta) = self.current_character(char_id).cloned() else {
            return "你好呀～".into();
        };
        let pool = meta
            .lines
            .get(category)
            .filter(|v| !v.is_empty())
            .or_else(|| meta.lines.get("pat"))
            .or_else(|| meta.lines.get("idle"));
        if let Some(lines) = pool {
            let idx = self.line_cursor % lines.len();
            self.line_cursor = self.line_cursor.wrapping_add(1);
            return lines[idx].clone();
        }
        if !meta.greeting.is_empty() {
            meta.greeting
        } else {
            format!("{} 在这里陪你～", meta.name)
        }
    }

    fn poll_ai_state(&mut self, char_id: &str) {
        if self.last_state_poll.elapsed() < Duration::from_millis(1500) {
            return;
        }
        self.last_state_poll = Instant::now();
        let Some((state, msg)) = read_live_ai_state() else {
            return;
        };
        if state != self.last_ai_state {
            self.last_ai_state = state.clone();
            match state.as_str() {
                "working" | "thinking" | "writing" | "running" | "reading" => {
                    self.pose = if self.line_cursor % 2 == 0 {
                        "busy_left".into()
                    } else {
                        "busy_right".into()
                    };
                    let text = if msg.is_empty() {
                        self.next_line(char_id, "thinking")
                    } else {
                        msg
                    };
                    self.say(text, 4);
                }
                "asking" | "waiting" => {
                    self.pose = "asking".into();
                    let text = if msg.is_empty() { "等你回复哦～".into() } else { msg };
                    self.say(text, 5);
                }
                "done" | "happy" => {
                    self.pose = "coaxed".into();
                    let text = if msg.is_empty() {
                        self.next_line(char_id, "happy")
                    } else {
                        msg
                    };
                    self.say(text, 5);
                }
                _ => {
                    self.pose = "avatar".into();
                }
            }
        }
    }

    fn sprite_texture(&mut self, ctx: &egui::Context, char_id: &str, pose: &str) -> Option<TextureHandle> {
        let key = (char_id.to_string(), pose.to_string());
        if let Some(tex) = self.textures.get(&key) {
            return Some(tex.clone());
        }
        let meta = self.current_character(char_id)?.clone();
        let mut candidates = vec![
            meta.dir.join(format!("{pose}.webp")),
            meta.dir.join(format!("{pose}.png")),
            meta.dir.join("avatar.webp"),
            meta.dir.join("avatar.png"),
        ];
        if let Ok(rd) = std::fs::read_dir(&meta.dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if matches!(p.extension().and_then(|e| e.to_str()), Some("webp" | "png")) {
                    candidates.push(p);
                    break;
                }
            }
        }
        for path in candidates {
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let Ok(img) = image::load_from_memory(&bytes) else { continue };
            let rgba = img.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            let tex = ctx.load_texture(
                format!("desktop-pet-{}-{}", meta.id, pose),
                color_img,
                egui::TextureOptions::LINEAR,
            );
            self.textures.insert(key, tex.clone());
            return Some(tex);
        }
        None
    }

    /// 渲染独立透明置顶桌宠窗口，返回用户触发的交互动作。
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        settings: &mut crate::model::Settings,
        proxy_connected: bool,
    ) -> PetAction {
        if !settings.desktop_pet_enabled {
            self.placed = false;
            return PetAction::None;
        }
        let char_id = settings.desktop_pet_character.clone();
        self.poll_ai_state(&char_id);

        // 弹簧物理步进
        let dt = self.last_frame.elapsed().as_secs_f32().clamp(0.001, 0.05);
        self.last_frame = Instant::now();
        if self.bounce_y.abs() > 0.2 || self.bounce_v.abs() > 1.0 {
            let k = 220.0;
            let damp = 14.0;
            let acc = -k * self.bounce_y - damp * self.bounce_v;
            self.bounce_v += acc * dt;
            self.bounce_y += self.bounce_v * dt;
        } else {
            self.bounce_y = 0.0;
            self.bounce_v = 0.0;
        }

        if self.bubble_until.is_some_and(|u| Instant::now() >= u) {
            self.bubble_until = None;
            self.bubble_text.clear();
            if self.last_ai_state.is_empty() || self.last_ai_state == "idle" {
                self.pose = "avatar".into();
            }
        }

        let scale = (settings.desktop_pet_scale.clamp(50, 200) as f32) / 100.0;
        let sprite_size = 148.0 * scale;
        let win_w = (sprite_size + 64.0).max(210.0);
        let win_h = sprite_size + 78.0;
        let mut action = PetAction::None;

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

        ctx.show_viewport_immediate(vp_id, builder, |vp_ctx, _| {
            if !self.placed {
                self.placed = true;
                let pos = Pos2::new(settings.desktop_pet_x, settings.desktop_pet_y);
                vp_ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            }
            if let Some(outer) = vp_ctx.input(|i| i.viewport().outer_rect) {
                let p = [outer.min.x, outer.min.y];
                if self.observed_pos != Some(p) {
                    self.observed_pos = Some(p);
                    settings.desktop_pet_x = p[0];
                    settings.desktop_pet_y = p[1];
                }
            }
            let pose = self.pose.clone();
            let tex = self.sprite_texture(vp_ctx, &char_id, &pose);

            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(Color32::TRANSPARENT))
                .show(vp_ctx, |ui| {
                    let full = ui.max_rect();

                    // 1. 顶部对话气泡
                    if !self.bubble_text.is_empty() {
                        let b_rect = Rect::from_center_size(
                            Pos2::new(full.center().x, full.top() + 28.0),
                            Vec2::new(win_w - 16.0, 40.0),
                        );
                        ui.painter().rect_filled(
                            b_rect,
                            12.0,
                            Color32::from_rgba_unmultiplied(24, 26, 34, 232),
                        );
                        ui.painter().rect_stroke(
                            b_rect,
                            12.0,
                            egui::Stroke::new(1.0_f32, Color32::from_white_alpha(45)),
                            egui::StrokeKind::Inside,
                        );
                        ui.painter().text(
                            b_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            &self.bubble_text,
                            egui::FontId::proportional(12.5),
                            Color32::WHITE,
                        );
                    }

                    // 2. 桌宠形象区域
                    let pet_center = Pos2::new(
                        full.center().x,
                        full.bottom() - sprite_size * 0.5 - 10.0 + self.bounce_y,
                    );
                    let pet_rect = Rect::from_center_size(pet_center, Vec2::splat(sprite_size));
                    let resp = ui.allocate_rect(pet_rect, egui::Sense::click_and_drag());

                    if let Some(tex) = tex {
                        ui.painter().image(
                            tex.id(),
                            pet_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        // 无素材时绘制可爱的占位小鲸鱼
                        ui.painter().circle_filled(pet_center, sprite_size * 0.36, Color32::from_rgb(62, 172, 248));
                        ui.painter().text(
                            pet_center,
                            egui::Align2::CENTER_CENTER,
                            "🐳",
                            egui::FontId::proportional(36.0),
                            Color32::WHITE,
                        );
                    }

                    if resp.drag_started_by(egui::PointerButton::Primary) {
                        vp_ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                    if resp.double_clicked() {
                        action = PetAction::OpenChat;
                    } else if resp.clicked() {
                        let line = self.next_line(&char_id, "pat");
                        self.say(line, 4);
                    }

                    // 3. 右键快捷菜单
                    resp.context_menu(|ui| {
                        if ui.button("💬 打开 AI 对话").clicked() {
                            action = PetAction::OpenChat;
                            ui.close_menu();
                        }
                        let proxy_label = if proxy_connected { "🌐 断开代理" } else { "🌐 连接代理" };
                        if ui.button(proxy_label).clicked() {
                            action = PetAction::ToggleProxy;
                            ui.close_menu();
                        }
                        if !self.characters.is_empty() {
                            ui.menu_button("🐾 切换角色", |ui| {
                                for ch in &self.characters {
                                    let selected = ch.id == settings.desktop_pet_character;
                                    let label = if ch.outfit.is_empty() {
                                        ch.name.clone()
                                    } else {
                                        format!("{} · {}", ch.name, ch.outfit)
                                    };
                                    if ui.selectable_label(selected, label).clicked() {
                                        settings.desktop_pet_character = ch.id.clone();
                                        settings.save();
                                        self.pose = "avatar".into();
                                        let greet = ch.greeting.clone();
                                        if !greet.is_empty() {
                                            self.bubble_text = greet;
                                            self.bubble_until = Some(Instant::now() + Duration::from_secs(4));
                                        }
                                        ui.close_menu();
                                    }
                                }
                            });
                        }
                        ui.separator();
                        if ui.button("⚙ 桌宠与岛仔设置…").clicked() {
                            action = PetAction::OpenSettings;
                            ui.close_menu();
                        }
                        if ui.button("🙈 隐藏桌宠").clicked() {
                            action = PetAction::HidePet;
                            ui.close_menu();
                        }
                    });
                });

            if self.bounce_y.abs() > 0.2 || self.bubble_until.is_some() {
                vp_ctx.request_repaint_after(Duration::from_millis(16));
            } else {
                vp_ctx.request_repaint_after(Duration::from_millis(500));
            }
        });

        action
    }
}

pub fn find_characters_dir(custom: &str) -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    let trimmed = custom.trim();
    if !trimmed.is_empty() {
        cands.push(PathBuf::from(trimmed));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join("characters"));
            if let Some(p2) = dir.parent().and_then(|p| p.parent()) {
                cands.push(p2.join("dsh_codex").join("characters"));
                if let Some(p3) = p2.parent() {
                    cands.push(p3.join("dsh_codex").join("characters"));
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        cands.push(cwd.join("characters"));
        if let Some(parent) = cwd.parent() {
            cands.push(parent.join("dsh_codex").join("characters"));
        }
    }
    cands.push(PathBuf::from(r"G:\dsh_codex\dsh_codex\characters"));
    cands.into_iter().find(|p| p.is_dir())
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
        let mut name = id.clone();
        let mut outfit = String::new();
        let mut greeting = String::new();
        let mut lines: HashMap<String, Vec<String>> = HashMap::new();
        if let Ok(raw) = std::fs::read_to_string(path.join("character.json")) {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(n) = val.get("name").and_then(|v| v.as_str()) {
                    name = n.to_string();
                }
                if let Some(o) = val.get("outfit").and_then(|v| v.as_str()) {
                    outfit = o.to_string();
                }
                if let Some(g) = val.get("greeting").and_then(|v| v.as_str()) {
                    greeting = g.to_string();
                }
                if let Some(obj) = val.get("lines").and_then(|v| v.as_object()) {
                    for (k, arr) in obj {
                        if let Some(list) = arr.as_array() {
                            let v: Vec<String> = list
                                .iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect();
                            if !v.is_empty() {
                                lines.insert(k.clone(), v);
                            }
                        }
                    }
                }
            }
        }
        out.push(CharacterMeta { id, name, outfit, greeting, lines, dir: path });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

fn read_live_ai_state() -> Option<(String, String)> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let dirs = [
        PathBuf::from(&local).join("dsh_codex").join("state"),
        PathBuf::from(&local).join("CrossPet").join("state"),
    ];
    let mut best_ts: u64 = 0;
    let mut best: Option<(String, String)> = None;
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().to_string();
            if !name.ends_with("-state.json") {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(ent.path()) else { continue };
            let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else { continue };
            let ts = val.get("ts").or_else(|| val.get("at")).and_then(|v| v.as_u64()).unwrap_or(0);
            if ts >= best_ts {
                best_ts = ts;
                let st = val.get("state").and_then(|v| v.as_str()).unwrap_or("idle").to_string();
                let txt = val.get("text").or_else(|| val.get("message")).and_then(|v| v.as_str()).unwrap_or("").to_string();
                best = Some((st, txt));
            }
        }
    }
    best
}
