use std::sync::mpsc;
use eframe::egui::{self, Color32, Rect, TextureHandle};

use super::attachments::{is_image_path, pick_files_native, try_paste_clipboard_attachments};
use super::PetChatWindow;
use super::widgets::draw_voice_call_btn;

impl PetChatWindow {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_composer_card(
        &mut self,
        ui: &mut egui::Ui,
        vp_ctx: &egui::Context,
        settings: &crate::model::Settings,
        pet_name: &str,
        model_lbl: &str,
        busy: bool,
        dark: bool,
        card_bg: Color32,
        border_c: Color32,
        text_primary: Color32,
        text_secondary: Color32,
        tall: bool,
    ) -> Rect {
        let shadow = egui::epaint::Shadow {
            offset: [0, 4],
            blur: 14,
            spread: 0,
            color: if dark {
                Color32::from_black_alpha(90)
            } else {
                Color32::from_black_alpha(18)
            },
        };
        let frame_resp = egui::Frame::new()
            .fill(card_bg)
            .stroke(egui::Stroke::new(1.0_f32, border_c))
            .corner_radius(18.0)
            .shadow(shadow)
            .inner_margin(egui::Margin::symmetric(16, 12))
            .show(ui, |ui| {
                // 已添加的附件胶囊列表（支持点击 × 移除）
                if !self.attachments.is_empty() {
                    let mut remove_idx: Option<usize> = None;
                    ui.horizontal_wrapped(|ui| {
                        for (idx, path) in self.attachments.iter().enumerate() {
                            let fname = path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("附件");
                            let icon = if is_image_path(path) { "🖼" } else { "📎" };
                            let chip_bg = if dark {
                                Color32::from_rgb(42, 49, 64)
                            } else {
                                Color32::from_rgb(240, 243, 248)
                            };
                            egui::Frame::new()
                                .fill(chip_bg)
                                .stroke(egui::Stroke::new(1.0_f32, border_c))
                                .corner_radius(10.0)
                                .inner_margin(egui::Margin::symmetric(8, 3))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(format!("{icon} {fname}"))
                                                .size(11.5)
                                                .color(text_primary),
                                        );
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    egui::RichText::new("×").size(12.0).color(text_secondary),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            remove_idx = Some(idx);
                                        }
                                    });
                                });
                        }
                    });
                    if let Some(i) = remove_idx {
                        self.attachments.remove(i);
                    }
                    ui.add_space(6.0);
                }

                let edit_h = if tall { 56.0 } else { 42.0 };
                let edit_max_h = if tall { 120.0 } else { 108.0 };
                let hint = if tall {
                    format!("今天让{pet_name}帮你做些什么？（可拖拽或点 + 上传附件，Enter 发送）")
                } else {
                    format!("给{pet_name}发消息…（可拖拽或点 + 上传附件，Enter 发送）")
                };
                let edit = egui::ScrollArea::vertical()
                    .id_salt(if tall {
                        "pet-chat-input-scroll-tall"
                    } else {
                        "pet-chat-input-scroll"
                    })
                    .max_height(edit_max_h)
                    .show(ui, |ui| {
                        ui.add_sized(
                            [ui.available_width(), edit_h],
                            egui::TextEdit::multiline(&mut self.input)
                                .frame(false)
                                .hint_text(hint),
                        )
                    })
                    .inner;
                let enter = (edit.has_focus()
                    || (!self.attachments.is_empty() && self.voice.is_active()))
                    && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
                if enter {
                    if self.input.ends_with('\n') {
                        self.input.pop();
                    }
                    if !self.attachments.is_empty() {
                        self.send_attached_images_now(vp_ctx.clone(), settings, None);
                    } else if !busy && !self.input.trim().is_empty() {
                        self.send(vp_ctx.clone(), settings);
                    }
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let plus_hover = if dark {
                        Color32::from_rgb(42, 48, 64)
                    } else {
                        Color32::from_rgb(242, 244, 248)
                    };
                    let plus_btn = egui::Button::new(
                        egui::RichText::new("+").size(16.0).color(text_secondary),
                    )
                    .fill(plus_hover)
                    .stroke(egui::Stroke::NONE)
                    .corner_radius(14.0);
                    if ui
                        .add_sized([28.0, 28.0], plus_btn)
                        .on_hover_text("上传文件 / 图片作为对话附件")
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.open_file_picker(vp_ctx.clone());
                    }

                    ui.add_space(4.0);
                    let paste_btn = egui::Button::new(
                        egui::RichText::new("贴图").size(11.5).color(text_secondary),
                    )
                    .fill(plus_hover)
                    .stroke(egui::Stroke::NONE)
                    .corner_radius(11.0);
                    if ui
                        .add_sized([42.0, 28.0], paste_btn)
                        .on_hover_text("粘贴剪贴板里的截图或图片（同样支持直接 Ctrl+V）")
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        let pasted = try_paste_clipboard_attachments();
                        let mut added = false;
                        for p in pasted {
                            if !self.attachments.contains(&p) {
                                self.attachments.push(p);
                                added = true;
                            }
                        }
                        if added && self.voice.is_duplex() {
                            self.voice.send_duplex_context(
                                "【系统提示】用户刚刚上传了图片或文件附件。如果用户接下来询问图片、截图或文件内容，请立刻调用 run_desktop_agent 工具分析。",
                            );
                        }
                    }

                    // 紧贴 + 右侧的权限模式快捷切换（参考 Codex / DeepSeek Harness / WorkBuddy）
                    ui.add_space(4.0);
                    self.draw_inline_permission_picker(ui, dark, text_primary, text_secondary);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if busy {
                            let stop_btn = egui::Button::new(
                                egui::RichText::new("■").size(11.5).color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(220, 38, 38))
                            .corner_radius(16.0);
                            if ui
                                .add_sized([32.0, 32.0], stop_btn)
                                .on_hover_text("停止生成")
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.stop_stream();
                            }
                        } else {
                            let can_send = !self.input.trim().is_empty() || !self.attachments.is_empty();
                            let send_bg = if can_send {
                                Color32::from_rgb(59, 130, 246)
                            } else if dark {
                                Color32::from_rgb(46, 54, 72)
                            } else {
                                Color32::from_rgb(191, 211, 252)
                            };
                            let send_btn = egui::Button::new(
                                egui::RichText::new("↑").size(15.0).strong().color(Color32::WHITE),
                            )
                            .fill(send_bg)
                            .corner_radius(16.0);
                            let clicked = ui
                                .add_enabled_ui(can_send, |ui| {
                                    ui.add_sized([32.0, 32.0], send_btn)
                                        .on_hover_text("发送 (Enter)")
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                })
                                .inner;
                            if clicked {
                                self.send(vp_ctx.clone(), settings);
                            }
                        }
                        ui.add_space(6.0);
                        // 语音通话圆形声波按钮（仿 Codex 底部右侧声波按钮）
                        let voice_active = self.voice.is_active();
                        let voice_level = self.voice.audio_level();
                        let voice_speaking = matches!(
                            self.voice.phase(),
                            crate::voice_call::VoiceCallPhase::Speaking
                        );
                        let input_empty = self.input.trim().is_empty() && self.attachments.is_empty();
                        if draw_voice_call_btn(
                            ui,
                            voice_active,
                            voice_speaking,
                            voice_level,
                            input_empty && !busy,
                            dark,
                        ) {
                            if voice_active {
                                self.pending_duplex_tool_call = None;
                                self.queued_duplex_tool_call = None;
                                self.duplex_ai_msg_idx = None;
                                self.suppress_next_duplex_ai_bubble = false;
                                self.voice.stop();
                            } else {
                                let instructions = self.build_duplex_instructions(settings);
                                self.voice.start(
                                    vp_ctx.clone(),
                                    &settings.voice_engine,
                                    &settings.doubao_tts_speaker,
                                    &instructions,
                                );
                                self.prewarm_active_worker(settings, true);
                            }
                        }
                        ui.add_space(8.0);
                        // 底部右侧无边框轻量模型选择菜单（参考 DeepSeek Harness / Codex / WorkBuddy）
                        self.draw_inline_model_picker(ui, model_lbl, dark, text_primary, text_secondary);
                    });
                });
            });
        frame_resp.response.rect
    }

    pub(super) fn get_or_load_thumb(&mut self, ctx: &egui::Context, path: &str) -> Option<TextureHandle> {
        if let Some(tex) = self.thumb_cache.get(path) {
            return Some(tex.clone());
        }
        let bytes = std::fs::read(path).ok()?;
        let img = image::load_from_memory(&bytes).ok()?;
        let thumb = img.thumbnail(320, 320);
        let rgba = thumb.to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
        let tex = ctx.load_texture(
            format!("pet-chat-thumb-{path}"),
            color_img,
            egui::TextureOptions::LINEAR,
        );
        self.thumb_cache.insert(path.to_string(), tex.clone());
        Some(tex)
    }

    pub(super) fn open_file_picker(&mut self, ctx: egui::Context) {
        if self.pick_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pick_rx = Some(rx);
        std::thread::Builder::new()
            .name("daozai-pet-file-picker".into())
            .spawn(move || {
                let files = pick_files_native();
                let _ = tx.send(files);
                ctx.request_repaint();
            })
            .ok();
    }
}
