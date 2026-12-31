//! 桌宠窗口调度 + 岛仔设置窗内「桌宠 / 代理 / AI 对话」三页原生 egui 界面。

mod proxy_page;
mod pet_settings;
mod proxy_settings;
mod chat_settings;

use eframe::egui::{self, Color32};

use crate::app::App;
use crate::desktop_pet::PetAction;

impl App {
    /// 渲染独立透明置顶桌宠窗口，并处理点击/双击/右键动作。
    pub fn desktop_pet_ui(&mut self, ctx: &egui::Context) {
        self.pet_chat.dsh.ensure_loaded();
        self.desktop_pet.set_dialogue_mode(&self.pet_chat.dsh.dialogue_mode);
        let proxy_on = self.clash.snapshot().connected;
        // 使用灵动岛实际可见实体区域（换算到物理虚拟屏坐标，与多屏/混 DPI 桌宠坐标系一致）
        let root_ppp = ctx.pixels_per_point();
        let root_ppp = if root_ppp.is_finite() && root_ppp > 0.1 { root_ppp } else { 1.0 };
        let island_rect = ctx.input(|i| i.viewport().outer_rect).map(|outer| {
            let win = if self.dock().is_side() {
                outer
            } else {
                egui::Rect::from_min_size(
                    outer.min,
                    egui::Vec2::new(crate::app::WIN_W.min(outer.width()), outer.height()),
                )
            };
            let r = self.island_rect(win, self.w.pos.max(1.0), self.h.pos.max(1.0));
            egui::Rect::from_min_max(
                egui::pos2(r.min.x * root_ppp, r.min.y * root_ppp),
                egui::pos2(r.max.x * root_ppp, r.max.y * root_ppp),
            )
        });
        let action = self.desktop_pet.show(
            ctx,
            &mut self.settings,
            proxy_on,
            island_rect,
            &self.displays,
        );
        match action {
            PetAction::None => {}
            PetAction::OpenChat => {
                self.pet_chat.open_window();
                ctx.request_repaint();
            }
            PetAction::OpenSettings => {
                self.settings_open = true;
                self.settings_focus_requested = true;
                self.settings_tab = crate::extras::SETTINGS_TAB_DESKTOP_PET;
                ctx.request_repaint();
            }
            PetAction::ToggleProxy => {
                self.clash.toggle(ctx.clone());
                let next_msg = if proxy_on { "正在断开代理…" } else { "正在连接代理…" };
                self.desktop_pet.say(next_msg, 3);
            }
            PetAction::HidePet => {
                self.settings.desktop_pet_enabled = false;
                self.settings.save();
            }
        }
    }

    /// 渲染独立 AI 对话窗口；对话中与收到回复时同步触发桌宠 AI 换装与气泡摘要。
    pub fn pet_chat_ui(&mut self, ctx: &egui::Context) {
        let reply = self.pet_chat.show(ctx, &self.settings);
        let busy = self.pet_chat.is_busy();
        let active_model = self.pet_chat.active_model_label();
        self.desktop_pet.sync_chat_activity(
            busy,
            &active_model,
            reply.as_deref(),
            self.settings.desktop_pet_ai_costume,
        );
        if let Some(reply) = reply {
            let preview: String = reply.chars().take(28).collect();
            let shown = if reply.chars().count() > 28 {
                format!("{preview}…")
            } else {
                preview
            };
            self.desktop_pet.say(shown, 6);
        }
    }

    /// 每帧同步全局快捷键配置并响应来自任意窗口的快捷键唤起（打开设置 / 打开 AI 对话）。
    pub fn poll_global_hotkeys(&mut self, ctx: &egui::Context) {
        if !self.settings_open || self.settings_tab != crate::extras::SETTINGS_TAB_HOTKEYS {
            self.hotkeys.recording = None;
        }
        let actions = self.hotkeys.sync_and_poll(
            ctx,
            self.settings.hotkey_enabled,
            &self.settings.hotkey_open_settings,
            &self.settings.hotkey_open_chat,
        );
        for act in actions {
            match act {
                crate::global_hotkeys::HotkeyAction::OpenSettings => {
                    self.settings_open = true;
                    self.settings_focus_requested = true;
                    ctx.request_repaint();
                }
                crate::global_hotkeys::HotkeyAction::OpenChat => {
                    self.pet_chat.open_window();
                    ctx.request_repaint();
                }
            }
        }
    }

    /// 设置页「快捷键」：全局快捷键开关、点按录键卡片（打开设置 / 打开 AI 对话）、实时占用状态与推荐预设。
    pub(crate) fn hotkeys_settings_ui(&mut self, ui: &mut egui::Ui) {
        use crate::global_hotkeys::{
            capture_egui_hotkey, split_hotkey_tokens, CaptureResult, HotkeyAction,
            DEFAULT_HOTKEY_CHAT, DEFAULT_HOTKEY_SETTINGS,
        };

        let th = SettingsUiTheme::from_ui(ui);
        let full_w = ui.available_width().max(360.0);
        let inner_w = (full_w - 34.0).max(320.0);
        let mut changed = false;

        // 正在录键时直接从当前设置窗口捕获按键组合
        if let Some(target) = self.hotkeys.recording {
            match capture_egui_hotkey(ui.ctx()) {
                CaptureResult::Cancelled => {
                    self.hotkeys.recording = None;
                }
                CaptureResult::Captured(spec) => {
                    match target {
                        HotkeyAction::OpenSettings => self.settings.hotkey_open_settings = spec,
                        HotkeyAction::OpenChat => self.settings.hotkey_open_chat = spec,
                    }
                    self.hotkeys.recording = None;
                    changed = true;
                }
                CaptureResult::None => {}
            }
        }

        let hk_status = self.hotkeys.status();
        ui.add_space(4.0);

        // 1. 顶部总览与总开关卡片
        th.card_frame().show(ui, |ui| {
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                let (bg, fg, txt) = if self.settings.hotkey_enabled {
                    (th.green_soft, th.green, "● 全局热键已启用")
                } else {
                    (th.sub_bg, th.text_muted, "○ 已停用")
                };
                th.pill(ui, bg, fg, txt);
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("全局快捷键")
                        .size(13.5)
                        .strong()
                        .color(th.text_primary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(th.secondary_btn("恢复默认")).clicked() {
                        self.settings.hotkey_enabled = true;
                        self.settings.hotkey_open_settings = DEFAULT_HOTKEY_SETTINGS.into();
                        self.settings.hotkey_open_chat = DEFAULT_HOTKEY_CHAT.into();
                        self.hotkeys.recording = None;
                        changed = true;
                    }
                    ui.add_space(6.0);
                    if ui.checkbox(&mut self.settings.hotkey_enabled, "启用").changed() {
                        if !self.settings.hotkey_enabled {
                            self.hotkeys.recording = None;
                        }
                        changed = true;
                    }
                });
            });
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new("在系统任意窗口按下快捷键，即可立即唤起并置前「岛仔设置」或「AI 对话」窗口。点击键帽区域后直接按下新组合键即可修改（按 Esc 取消）。")
                    .size(12.0)
                    .color(th.text_muted),
            );
        });

        // 2. 快捷键绑定卡片（打开设置 / 打开 AI 对话）
        ui.add_space(10.0);
        th.card_frame().show(ui, |ui| {
            ui.set_width(inner_w);
            ui.label(egui::RichText::new("快捷唤起绑定").size(13.5).strong().color(th.text_primary));
            ui.add_space(10.0);

            let rows: [(HotkeyAction, &str, &str, Option<bool>, String); 2] = [
                (
                    HotkeyAction::OpenSettings,
                    "快速打开设置",
                    "从任意桌面或应用窗口一键打开并置前「岛仔设置」",
                    hk_status.settings_ok,
                    hk_status.settings_err,
                ),
                (
                    HotkeyAction::OpenChat,
                    "快速打开 AI 对话",
                    "一键唤起并置前桌宠 AI 对话窗口，随时提问",
                    hk_status.chat_ok,
                    hk_status.chat_err,
                ),
            ];

            for (idx, (act, title, desc, ok_opt, err_msg)) in rows.into_iter().enumerate() {
                if idx > 0 {
                    ui.add_space(8.0);
                }
                let is_rec = self.hotkeys.recording == Some(act);
                let cur_spec = match act {
                    HotkeyAction::OpenSettings => self.settings.hotkey_open_settings.clone(),
                    HotkeyAction::OpenChat => self.settings.hotkey_open_chat.clone(),
                };
                th.sub_row_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(title).size(13.0).strong().color(th.text_primary));
                                if self.settings.hotkey_enabled && !cur_spec.trim().is_empty() && !is_rec {
                                    match ok_opt {
                                        Some(true) => th.pill(ui, th.green_soft, th.green, "已生效"),
                                        Some(false) => th.pill(
                                            ui,
                                            th.red_soft,
                                            th.red,
                                            if err_msg.is_empty() { "注册失败" } else { &err_msg },
                                        ),
                                        None => {}
                                    }
                                }
                            });
                            ui.label(egui::RichText::new(desc).size(11.5).color(th.text_muted));
                        });

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let test_lbl = match act {
                                HotkeyAction::OpenSettings => "测试",
                                HotkeyAction::OpenChat => "打开",
                            };
                            if ui.add(th.secondary_btn(test_lbl)).clicked() {
                                match act {
                                    HotkeyAction::OpenSettings => {
                                        self.settings_open = true;
                                        self.settings_focus_requested = true;
                                    }
                                    HotkeyAction::OpenChat => {
                                        self.pet_chat.open_window();
                                    }
                                }
                            }
                            if !cur_spec.trim().is_empty() && !is_rec {
                                ui.add_space(4.0);
                                let clr = egui::Button::new(egui::RichText::new("清空").size(11.5).color(th.text_muted))
                                    .fill(Color32::TRANSPARENT)
                                    .frame(false);
                                if ui.add(clr).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    match act {
                                        HotkeyAction::OpenSettings => self.settings.hotkey_open_settings.clear(),
                                        HotkeyAction::OpenChat => self.settings.hotkey_open_chat.clear(),
                                    }
                                    changed = true;
                                }
                            }
                            ui.add_space(6.0);

                            // 交互录键键帽按钮
                            let rec_bg = if is_rec { th.accent_soft } else { th.card_bg };
                            let rec_stroke = if is_rec {
                                egui::Stroke::new(1.4_f32, th.accent)
                            } else {
                                egui::Stroke::new(1.0_f32, th.card_border)
                            };
                            let cap_resp = egui::Frame::new()
                                .fill(rec_bg)
                                .stroke(rec_stroke)
                                .corner_radius(8.0)
                                .inner_margin(egui::Margin::symmetric(10, 5))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        if is_rec {
                                            ui.label(
                                                egui::RichText::new("请按下组合键… (Esc 取消)")
                                                    .size(12.0)
                                                    .strong()
                                                    .color(th.accent),
                                            );
                                        } else if cur_spec.trim().is_empty() {
                                            ui.label(
                                                egui::RichText::new("点击设置快捷键")
                                                    .size(12.0)
                                                    .color(th.text_muted),
                                            );
                                        } else {
                                            let tokens = split_hotkey_tokens(&cur_spec);
                                            for (ti, tok) in tokens.iter().enumerate() {
                                                if ti > 0 {
                                                    ui.label(
                                                        egui::RichText::new("+")
                                                            .size(11.0)
                                                            .color(th.text_muted),
                                                    );
                                                }
                                                egui::Frame::new()
                                                    .fill(th.sub_bg)
                                                    .stroke(egui::Stroke::new(1.0_f32, th.sub_border))
                                                    .corner_radius(5.0)
                                                    .inner_margin(egui::Margin::symmetric(6, 1))
                                                    .show(ui, |ui| {
                                                        ui.label(
                                                            egui::RichText::new(tok)
                                                                .size(11.5)
                                                                .strong()
                                                                .color(th.text_primary),
                                                        );
                                                    });
                                            }
                                        }
                                    });
                                })
                                .response
                                .interact(egui::Sense::click())
                                .on_hover_text("点击后按下组合键进行录制（需包含 Ctrl/Alt/Shift/Win 或使用 F1-F12）")
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if cap_resp.clicked() {
                                self.hotkeys.recording = if is_rec { None } else { Some(act) };
                            }
                        });
                    });
                });
            }
        });

        // 3. 推荐组合一键应用卡片
        ui.add_space(10.0);
        th.card_frame().show(ui, |ui| {
            ui.set_width(inner_w);
            ui.label(egui::RichText::new("推荐快捷键方案").size(13.5).strong().color(th.text_primary));
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                for (name, set_hk, chat_hk) in [
                    ("默认方案 (Alt+Shift+S / A)", "Alt+Shift+S", "Alt+Shift+A"),
                    ("Ctrl+Alt 方案 (Ctrl+Alt+S / A)", "Ctrl+Alt+S", "Ctrl+Alt+A"),
                    ("快捷空格 (Alt+Shift+, / Alt+Space)", "Alt+Shift+,", "Alt+Space"),
                ] {
                    let active = self.settings.hotkey_open_settings.eq_ignore_ascii_case(set_hk)
                        && self.settings.hotkey_open_chat.eq_ignore_ascii_case(chat_hk);
                    let chip = egui::Button::new(
                        egui::RichText::new(name)
                            .size(12.0)
                            .color(if active { th.accent } else { th.text_primary }),
                    )
                    .fill(if active { th.accent_soft } else { th.sub_bg })
                    .stroke(egui::Stroke::new(
                        if active { 1.2_f32 } else { 1.0_f32 },
                        if active { th.accent } else { th.sub_border },
                    ))
                    .corner_radius(999.0)
                    .min_size(egui::vec2(0.0, 28.0));
                    if ui.add(chip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.settings.hotkey_enabled = true;
                        self.settings.hotkey_open_settings = set_hk.into();
                        self.settings.hotkey_open_chat = chat_hk.into();
                        self.hotkeys.recording = None;
                        changed = true;
                    }
                }
            });
        });

        if changed {
            self.settings.save();
        }
    }
}

/// 统一设置页视觉主题（与「代理」页保持一致的现代卡片、圆角输入框与分段控制器风格）。
struct SettingsUiTheme {
    card_bg: Color32,
    card_border: Color32,
    sub_bg: Color32,
    sub_border: Color32,
    text_primary: Color32,
    text_muted: Color32,
    accent: Color32,
    accent_soft: Color32,
    green: Color32,
    green_soft: Color32,
    red: Color32,
    red_soft: Color32,
    amber: Color32,
    amber_soft: Color32,
}

impl SettingsUiTheme {
    fn from_ui(ui: &egui::Ui) -> Self {
        let dark = ui.visuals().dark_mode;
        Self {
            card_bg: if dark { Color32::from_rgb(30, 32, 40) } else { Color32::WHITE },
            card_border: if dark { Color32::from_rgb(50, 54, 68) } else { Color32::from_rgb(228, 232, 240) },
            sub_bg: if dark { Color32::from_rgb(38, 41, 52) } else { Color32::from_rgb(245, 247, 251) },
            sub_border: if dark { Color32::from_rgb(56, 61, 76) } else { Color32::from_rgb(229, 233, 242) },
            text_primary: if dark { Color32::from_rgb(238, 242, 248) } else { Color32::from_rgb(24, 30, 44) },
            text_muted: if dark { Color32::from_rgb(148, 160, 180) } else { Color32::from_rgb(104, 114, 132) },
            accent: Color32::from_rgb(37, 99, 235),
            accent_soft: if dark { Color32::from_rgb(30, 50, 88) } else { Color32::from_rgb(236, 243, 255) },
            green: Color32::from_rgb(22, 163, 74),
            green_soft: if dark { Color32::from_rgb(20, 54, 36) } else { Color32::from_rgb(234, 250, 240) },
            red: Color32::from_rgb(220, 38, 38),
            red_soft: if dark { Color32::from_rgb(64, 28, 30) } else { Color32::from_rgb(254, 240, 240) },
            amber: Color32::from_rgb(217, 119, 6),
            amber_soft: if dark { Color32::from_rgb(64, 46, 20) } else { Color32::from_rgb(254, 245, 230) },
        }
    }

    fn card_frame(&self) -> egui::Frame {
        egui::Frame::new()
            .fill(self.card_bg)
            .stroke(egui::Stroke::new(1.0_f32, self.card_border))
            .corner_radius(12.0)
            .inner_margin(egui::Margin::symmetric(16, 14))
    }

    fn sub_row_frame(&self) -> egui::Frame {
        egui::Frame::new()
            .fill(self.sub_bg)
            .stroke(egui::Stroke::new(1.0_f32, self.sub_border))
            .corner_radius(9.0)
            .inner_margin(egui::Margin::symmetric(12, 9))
    }

    fn input_frame(&self) -> egui::Frame {
        egui::Frame::new()
            .fill(self.sub_bg)
            .stroke(egui::Stroke::new(1.0_f32, self.sub_border))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::symmetric(9, 5))
    }

    fn segment_track(&self) -> egui::Frame {
        egui::Frame::new()
            .fill(self.sub_bg)
            .stroke(egui::Stroke::new(1.0_f32, self.sub_border))
            .corner_radius(9.0)
            .inner_margin(egui::Margin::same(3))
    }

    fn segment_btn(&self, ui: &mut egui::Ui, selected: bool, label: &str) -> egui::Response {
        let btn = egui::Button::new(
            egui::RichText::new(label)
                .size(12.0)
                .color(if selected { self.accent } else { self.text_muted }),
        )
        .fill(if selected { self.card_bg } else { Color32::TRANSPARENT })
        .stroke(if selected {
            egui::Stroke::new(1.0_f32, self.sub_border)
        } else {
            egui::Stroke::NONE
        })
        .corner_radius(6.5)
        .min_size(egui::vec2(0.0, 24.0));
        ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand)
    }

    fn primary_btn<'a>(&self, label: &'a str) -> egui::Button<'a> {
        egui::Button::new(egui::RichText::new(label).size(12.0).strong().color(Color32::WHITE))
            .fill(self.accent)
            .corner_radius(8.0)
            .min_size(egui::vec2(0.0, 28.0))
    }

    fn secondary_btn<'a>(&self, label: &'a str) -> egui::Button<'a> {
        egui::Button::new(egui::RichText::new(label).size(12.0).color(self.text_primary))
            .fill(self.sub_bg)
            .stroke(egui::Stroke::new(1.0_f32, self.sub_border))
            .corner_radius(8.0)
            .min_size(egui::vec2(0.0, 28.0))
    }

    fn danger_btn<'a>(&self, label: &'a str) -> egui::Button<'a> {
        egui::Button::new(egui::RichText::new(label).size(12.0).color(self.red))
            .fill(self.red_soft)
            .stroke(egui::Stroke::new(
                1.0_f32,
                Color32::from_rgba_unmultiplied(self.red.r(), self.red.g(), self.red.b(), 80),
            ))
            .corner_radius(8.0)
            .min_size(egui::vec2(0.0, 28.0))
    }

    fn pill(&self, ui: &mut egui::Ui, bg: Color32, fg: Color32, text: &str) {
        egui::Frame::new()
            .fill(bg)
            .corner_radius(999.0)
            .inner_margin(egui::Margin::symmetric(9, 3))
            .show(ui, |ui| {
                ui.label(egui::RichText::new(text).size(11.0).strong().color(fg));
            });
    }
}
