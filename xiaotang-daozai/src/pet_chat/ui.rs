use std::path::PathBuf;
use std::time::Duration;
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};

use super::attachments::{is_os_ctrl_v_down, try_paste_clipboard_attachments};
use super::PetChatWindow;
use super::sessions::ChatMsg;
use super::tool_status::compact_tool_result_for_voice;
use super::widgets::{draw_sidebar_toggle_icon, VecIcon, draw_vec_icon_btn};

impl PetChatWindow {
    fn ensure_peek_avatar(&mut self, ctx: &egui::Context) {
        if self.peek_avatar_tried {
            return;
        }
        self.peek_avatar_tried = true;
        let mut cands: Vec<PathBuf> = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                cands.push(dir.join("characters").join("deepseek").join("avatar.webp"));
                if let Some(p2) = dir.parent().and_then(|p| p.parent()) {
                    cands.push(p2.join("dsh_codex").join("characters").join("deepseek").join("avatar.webp"));
                    if let Some(p3) = p2.parent() {
                        cands.push(p3.join("dsh_codex").join("characters").join("deepseek").join("avatar.webp"));
                    }
                }
            }
        }
        cands.push(PathBuf::from(r"G:\dsh_codex\dsh_codex\characters\deepseek\avatar.webp"));
        for p in cands {
            if let Ok(bytes) = std::fs::read(&p) {
                if let Ok(img) = image::load_from_memory(&bytes) {
                    let rgba = img.to_rgba8();
                    let size = [rgba.width() as usize, rgba.height() as usize];
                    let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                    self.peek_avatar = Some(ctx.load_texture(
                        "pet-chat-peek-avatar",
                        color_img,
                        egui::TextureOptions::LINEAR,
                    ));
                    break;
                }
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, settings: &crate::model::Settings) -> Option<String> {
        self.ensure_loaded();
        self.poll_antigravity_models();
        if self.dsh.active().is_some_and(|p| p.backend == "antigravity") {
            self.ensure_antigravity_models_loaded(ctx.clone());
        }
        self.poll_vision();
        let reply = self.poll_stream();
        if let Some(ref finished_text) = reply {
            if let Some(call_id) = self.pending_duplex_tool_call.take() {
                // Agent 的完整回复气泡已经在聊天窗口展示了，豆包接下来的语音转述仅播报声音、不再重复刷出第二条气泡
                self.suppress_next_duplex_ai_bubble = true;
                let compact = compact_tool_result_for_voice(finished_text);
                self.voice.send_tool_result(&call_id, &compact);
            } else if self.voice.is_duplex() {
                // 仅在没有更新的排队工具任务时才自动朗读上一轮手动发送的回复，避免新旧两轮播报打架
                let compact = compact_tool_result_for_voice(finished_text);
                self.voice.send_duplex_context(&format!(
                    "【本机 Agent 刚刚为用户完成了图片/消息分析，结果如下】\n{compact}"
                ));
                if self.queued_duplex_tool_call.is_none() {
                    self.voice.send_duplex_say(&compact);
                }
            } else if self.voice.is_active() {
                self.voice.finish_stream_reply(finished_text);
            }
        }
        // 若上一轮 Agent 刚结束且有排队等待的语音工具任务，立刻无缝接力执行，不丢用户指令！
        if self.stream_rx.is_none() {
            if let Some((queued_call_id, queued_task)) = self.queued_duplex_tool_call.take() {
                self.pending_duplex_tool_call = Some(queued_call_id);
                self.input = queued_task;
                self.send_with_options(ctx.clone(), settings, true);
            }
        }
        if !self.open {
            if self.voice.is_active() {
                self.voice.stop();
            }
            return reply;
        }
        let id = egui::ViewportId::from_hash_of("daozai-pet-chat");
        let focus = std::mem::take(&mut self.focus_requested);
        if focus {
            self.prewarm_active_worker(settings, self.voice.is_active());
        }
        let pet_name = settings.resolved_pet_name();
        let win_title = format!("{pet_name} · AI 对话");
        let mut builder = egui::ViewportBuilder::default()
            .with_title(win_title.clone())
            .with_icon(crate::theme::app_icon())
            .with_inner_size([920.0, 640.0])
            .with_min_inner_size([600.0, 460.0])
            .with_visible(true);
        if self.always_on_top {
            builder = builder.with_always_on_top();
        }

        ctx.show_viewport_immediate(id, builder, |vp_ctx, _| {
            self.ensure_peek_avatar(vp_ctx);
            let dark = settings.settings_theme.dark(crate::settings_theme::system_dark(vp_ctx));
            vp_ctx.set_visuals(if dark { egui::Visuals::dark() } else { egui::Visuals::light() });
            vp_ctx.send_viewport_cmd(egui::ViewportCommand::Title(win_title.clone()));
            if focus {
                vp_ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                vp_ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                vp_ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            if vp_ctx.input(|i| i.viewport().close_requested()) {
                self.open = false;
                self.voice.stop();
            }
            // 接收文件选择器与拖拽到窗口上的附件
            let mut newly_attached = false;
            if let Some(rx) = &self.pick_rx {
                if let Ok(files) = rx.try_recv() {
                    for f in files {
                        if !self.attachments.contains(&f) {
                            self.attachments.push(f);
                            newly_attached = true;
                        }
                    }
                    self.pick_rx = None;
                }
            }
            let dropped: Vec<PathBuf> = vp_ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|df| df.path.clone())
                    .collect()
            });
            for f in dropped {
                if !self.attachments.contains(&f) {
                    self.attachments.push(f);
                    newly_attached = true;
                }
            }
            // 支持 Ctrl+V 直接粘贴剪贴板截图（PixPin / Win+Shift+S / 微信 / PNG / BMP）或复制的文件/图片作为附件。
            // 注意：egui-winit 在剪贴板无纯文本时会吞掉 Ctrl+V（既不发 Key::V 也不发 Event::Paste），
            // 因此窗口获焦时同时通过 Win32 GetAsyncKeyState 检测 Ctrl+V 上升沿，保证光标在输入框内外都能 100% 触发贴图。
            let win_focused = vp_ctx.input(|i| i.focused);
            let os_ctrl_v_down = win_focused && is_os_ctrl_v_down();
            let os_ctrl_v_edge = os_ctrl_v_down && !self.ctrl_v_was_down;
            self.ctrl_v_was_down = os_ctrl_v_down;
            let egui_paste_edge = vp_ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::V));
            if os_ctrl_v_edge || egui_paste_edge {
                let pasted = try_paste_clipboard_attachments();
                if !pasted.is_empty() {
                    for p in pasted {
                        if !self.attachments.contains(&p) {
                            self.attachments.push(p);
                            newly_attached = true;
                        }
                    }
                    // 若 PixPin 等同时向输入框注入了 file:/// 路径文本，顺手清理掉
                    if self.input.trim().starts_with("file:///") {
                        self.input.clear();
                    }
                }
            }
            if newly_attached && self.voice.is_duplex() {
                self.voice.send_duplex_context(
                    "【系统提示】用户刚刚上传了图片或文件附件。如果用户接下来询问图片、截图或文件内容，请立刻调用 run_desktop_agent 工具分析。",
                );
            }

            let main_bg = if dark { Color32::from_rgb(20, 23, 30) } else { Color32::WHITE };
            let side_bg = if dark { Color32::from_rgb(24, 27, 36) } else { Color32::from_rgb(248, 249, 251) };
            let border_c = if dark { Color32::from_rgb(44, 50, 64) } else { Color32::from_rgb(233, 236, 242) };
            let hairline_c = if dark { Color32::from_rgb(36, 41, 54) } else { Color32::from_rgb(241, 243, 247) };
            let card_bg = if dark { Color32::from_rgb(29, 34, 46) } else { Color32::WHITE };
            let pill_bg = if dark { Color32::from_rgb(36, 42, 56) } else { Color32::from_rgb(237, 239, 244) };
            let hover_bg = if dark { Color32::from_rgb(33, 38, 50) } else { Color32::from_rgb(242, 244, 248) };
            let accent = Color32::from_rgb(59, 130, 246);
            let accent_soft = if dark { Color32::from_rgb(30, 48, 84) } else { Color32::from_rgb(235, 243, 254) };
            // 仿 Codex 柔和淡蓝用户气泡（无生硬边框，柔和深蓝字）
            let user_bg = if dark { Color32::from_rgb(30, 48, 80) } else { Color32::from_rgb(232, 241, 253) };
            let user_fg = if dark { Color32::from_rgb(214, 228, 252) } else { Color32::from_rgb(38, 66, 118) };
            // 仿 Codex 柔和炭灰正文色（不刺眼、不发黑）
            let text_primary = if dark { Color32::from_rgb(218, 224, 236) } else { Color32::from_rgb(55, 62, 74) };
            let text_secondary = if dark { Color32::from_rgb(150, 160, 178) } else { Color32::from_rgb(112, 120, 136) };
            let text_muted = if dark { Color32::from_rgb(110, 118, 136) } else { Color32::from_rgb(156, 163, 175) };
            let mut busy = self.stream_rx.is_some();
            for vev in self.voice.poll_events(busy) {
                match vev {
                    crate::voice_call::VoiceEvent::Recognized(spoken_text) => {
                        let spoken = spoken_text.trim();
                        if !busy && !spoken.is_empty() {
                            if self.input.trim().is_empty() {
                                self.input = spoken.to_string();
                            } else {
                                self.input.push(' ');
                                self.input.push_str(spoken);
                            }
                            self.send(vp_ctx.clone(), settings);
                            busy = self.stream_rx.is_some();
                        }
                    }
                    crate::voice_call::VoiceEvent::DuplexUserMessage(text) => {
                        self.duplex_ai_msg_idx = None;
                        self.suppress_next_duplex_ai_bubble = false;
                        if !self.attachments.is_empty() {
                            // 用户已附图片并开口提问：立刻压制纯语音模型盲猜，直接交由视觉 Agent 看图并语音播报
                            self.voice.send_duplex_silence_turn();
                            self.send_attached_images_now(vp_ctx.clone(), settings, Some(text));
                            busy = self.stream_rx.is_some();
                        } else {
                            let now_dt = chrono::Local::now();
                            let now_lbl = now_dt.format("%m月%d日").to_string();
                            let msg_ts = now_dt.format("%m月%d日 %H:%M").to_string();
                            if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                                if sess.messages.is_empty() {
                                    let short: String = text.chars().take(16).collect();
                                    sess.title = if short.is_empty() { "语音对话".into() } else { short };
                                }
                                sess.updated_label = now_lbl;
                                sess.messages.push(ChatMsg {
                                    role: "user".into(),
                                    content: text,
                                    images: Vec::new(),
                                    created_at: msg_ts,
                                });
                            }
                            self.save_sessions();
                        }
                    }
                    crate::voice_call::VoiceEvent::DuplexAiDelta(delta) => {
                        if self.suppress_next_duplex_ai_bubble {
                            continue;
                        }
                        let msg_ts = chrono::Local::now().format("%m月%d日 %H:%M").to_string();
                        if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                            let target_idx = self.duplex_ai_msg_idx.filter(|&i| {
                                sess.messages.get(i).is_some_and(|m| m.role == "assistant")
                            });
                            if let Some(idx) = target_idx {
                                sess.messages[idx].content.push_str(&delta);
                            } else {
                                sess.messages.push(ChatMsg {
                                    role: "assistant".into(),
                                    content: delta,
                                    images: Vec::new(),
                                    created_at: msg_ts,
                                });
                                self.duplex_ai_msg_idx = Some(sess.messages.len() - 1);
                            }
                        }
                    }
                    crate::voice_call::VoiceEvent::DuplexAiDone(full_text) => {
                        if self.suppress_next_duplex_ai_bubble {
                            self.suppress_next_duplex_ai_bubble = false;
                            self.duplex_ai_msg_idx = None;
                            continue;
                        }
                        let msg_ts = chrono::Local::now().format("%m月%d日 %H:%M").to_string();
                        if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                            let target_idx = self.duplex_ai_msg_idx.filter(|&i| {
                                sess.messages.get(i).is_some_and(|m| m.role == "assistant")
                            });
                            if let Some(idx) = target_idx {
                                sess.messages[idx].content = full_text;
                            } else {
                                sess.messages.push(ChatMsg {
                                    role: "assistant".into(),
                                    content: full_text,
                                    images: Vec::new(),
                                    created_at: msg_ts,
                                });
                            }
                        }
                        self.duplex_ai_msg_idx = None;
                        self.save_sessions();
                    }
                    crate::voice_call::VoiceEvent::DuplexToolCall { call_id, task } => {
                        self.duplex_ai_msg_idx = None;
                        if !self.attachments.is_empty() && busy {
                            self.suppress_next_duplex_ai_bubble = true;
                            self.voice.send_tool_result(
                                &call_id,
                                "已启动独立并行看图通道为你查看图片，稍后直接向你汇报。",
                            );
                            self.send_attached_images_now(vp_ctx.clone(), settings, Some(task));
                        } else if busy {
                            // 上一个 Agent 任务尚未结束：排队接力执行，绝不丢弃用户刚说的指令！
                            if let Some((old_cid, _)) = self.queued_duplex_tool_call.replace((call_id, task)) {
                                self.voice.send_tool_result(&old_cid, "已替换为用户的最新任务。");
                            }
                        } else {
                            self.pending_duplex_tool_call = Some(call_id);
                            self.input = task;
                            self.send_with_options(vp_ctx.clone(), settings, true);
                            busy = self.stream_rx.is_some();
                        }
                    }
                    crate::voice_call::VoiceEvent::DuplexExitRequested => {
                        self.pending_duplex_tool_call = None;
                        self.queued_duplex_tool_call = None;
                        self.duplex_ai_msg_idx = None;
                        self.suppress_next_duplex_ai_bubble = false;
                        self.voice.stop();
                    }
                }
            }

            // 覆盖局部视觉样式：去掉生硬边框、配置仿 Codex 清透微软雅黑字体族与柔和选中色
            let chat_family = egui::FontFamily::Name("chat".into());
            vp_ctx.style_mut(|st| {
                st.text_styles.insert(egui::TextStyle::Body, egui::FontId::new(14.0, chat_family.clone()));
                st.text_styles.insert(egui::TextStyle::Button, egui::FontId::new(13.0, chat_family.clone()));
                st.text_styles.insert(egui::TextStyle::Small, egui::FontId::new(11.5, chat_family.clone()));
                st.visuals.selection.bg_fill = if dark {
                    Color32::from_rgba_unmultiplied(96, 165, 250, 56)
                } else {
                    Color32::from_rgba_unmultiplied(59, 130, 246, 36)
                };
                st.visuals.selection.stroke = egui::Stroke::new(
                    1.0_f32,
                    if dark { Color32::from_rgb(147, 197, 253) } else { Color32::from_rgb(59, 130, 246) },
                );
                st.visuals.window_stroke = egui::Stroke::new(1.0_f32, border_c);
                st.visuals.window_corner_radius = egui::CornerRadius::same(12);
                st.visuals.popup_shadow = egui::epaint::Shadow {
                    offset: [0, 4],
                    blur: 16,
                    spread: 0,
                    color: if dark {
                        Color32::from_black_alpha(110)
                    } else {
                        Color32::from_black_alpha(22)
                    },
                };
            });

            let active_prof = self.dsh.active().cloned().unwrap_or_default();
            let model_lbl = active_prof.effective_model().to_string();
            let is_workbuddy = active_prof.backend == "workbuddy";

            // ---- 1. 左侧极简会话栏（无生硬黑线，参考 Codex / DeepSeek Harness / WorkBuddy） ----
            if self.sidebar_open {
                egui::SidePanel::left("pet-chat-sidebar")
                    .resizable(false)
                    .show_separator_line(false)
                    .exact_width(244.0)
                    .frame(
                        egui::Frame::new()
                            .fill(side_bg)
                            .inner_margin(egui::Margin::symmetric(12, 14)),
                    )
                    .show(vp_ctx, |ui| {
                        ui.horizontal(|ui| {
                            if let Some(tex) = &self.peek_avatar {
                                let (r, _) = ui.allocate_exact_size(Vec2::new(22.0, 22.0), egui::Sense::hover());
                                ui.painter().image(
                                    tex.id(),
                                    r,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            }
                            ui.label(
                                egui::RichText::new(&pet_name)
                                    .size(15.0)
                                    .strong()
                                    .color(text_primary),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if draw_sidebar_toggle_icon(ui, text_secondary, hover_bg)
                                    .on_hover_text("收起侧栏")
                                    .clicked()
                                {
                                    self.sidebar_open = false;
                                }
                            });
                        });
                        ui.add_space(12.0);

                        let new_btn = egui::Button::new(
                            egui::RichText::new("+  新会话")
                                .size(13.0)
                                .color(text_primary),
                        )
                        .fill(card_bg)
                        .stroke(egui::Stroke::new(1.0_f32, border_c))
                        .corner_radius(10.0);
                        if ui
                            .add_sized([ui.available_width(), 34.0], new_btn)
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.stop_stream();
                            self.new_session();
                        }

                        ui.add_space(16.0);
                        ui.label(egui::RichText::new("最近").size(11.5).color(text_muted));
                        ui.add_space(6.0);

                        let mut select_idx: Option<usize> = None;
                        let mut delete_idx: Option<usize> = None;
                        egui::ScrollArea::vertical()
                            .max_height((ui.available_height() - 48.0).max(80.0))
                            .show(ui, |ui| {
                                for (idx, sess) in self.sessions.iter().enumerate() {
                                    let selected = idx == self.active_idx;
                                    let row_w = ui.available_width();
                                    let row_h = 32.0_f32;
                                    let (rect, resp) = ui.allocate_exact_size(
                                        Vec2::new(row_w, row_h),
                                        egui::Sense::click(),
                                    );
                                    let hovered = resp.hovered() || ui.rect_contains_pointer(rect);
                                    if selected {
                                        ui.painter().rect_filled(rect, 8.0, pill_bg);
                                    } else if hovered {
                                        ui.painter().rect_filled(rect, 8.0, hover_bg);
                                    }

                                    // 右侧预留日期 / 悬停删除按钮宽度，彻底防止标题与日期重叠
                                    let right_reserve = if hovered && self.sessions.len() > 1 {
                                        24.0
                                    } else if !sess.updated_label.is_empty() {
                                        48.0
                                    } else {
                                        8.0
                                    };
                                    let title_rect = Rect::from_min_max(
                                        Pos2::new(rect.left() + 10.0, rect.top()),
                                        Pos2::new((rect.right() - right_reserve - 6.0).max(rect.left() + 40.0), rect.bottom()),
                                    );
                                    ui.scope_builder(egui::UiBuilder::new().max_rect(title_rect), |ui| {
                                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(&sess.title)
                                                        .size(12.5)
                                                        .color(if selected { text_primary } else { text_secondary }),
                                                )
                                                .truncate()
                                                .selectable(false),
                                            );
                                        });
                                    });

                                    let right_rect = Rect::from_min_max(
                                        Pos2::new(rect.right() - right_reserve - 4.0, rect.top()),
                                        Pos2::new(rect.right() - 6.0, rect.bottom()),
                                    );
                                    ui.scope_builder(egui::UiBuilder::new().max_rect(right_rect), |ui| {
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if hovered && self.sessions.len() > 1 {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            egui::RichText::new("×")
                                                                .size(13.0)
                                                                .color(text_muted),
                                                        )
                                                        .frame(false),
                                                    )
                                                    .on_hover_text("删除会话")
                                                    .clicked()
                                                {
                                                    delete_idx = Some(idx);
                                                }
                                            } else if !sess.updated_label.is_empty() {
                                                ui.label(
                                                    egui::RichText::new(&sess.updated_label)
                                                        .size(10.5)
                                                        .color(text_muted),
                                                );
                                            }
                                        });
                                    });

                                    if resp
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                        && delete_idx != Some(idx)
                                    {
                                        select_idx = Some(idx);
                                    }
                                    ui.add_space(2.0);
                                }
                            });
                        if let Some(i) = select_idx {
                            self.stop_stream();
                            self.active_idx = i;
                        }
                        if let Some(i) = delete_idx {
                            self.stop_stream();
                            self.sessions.remove(i);
                            if self.active_idx >= self.sessions.len() {
                                self.active_idx = self.sessions.len().saturating_sub(1);
                            }
                            self.save_sessions();
                        }

                        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                            let y = ui.cursor().bottom() - 36.0;
                            ui.painter().hline(
                                ui.max_rect().x_range(),
                                y,
                                egui::Stroke::new(1.0_f32, hairline_c),
                            );
                            self.draw_sidebar_provider_picker(
                                ui,
                                busy,
                                dark,
                                text_primary,
                                text_secondary,
                                hover_bg,
                            );
                        });
                    });
            }

            // ---- 2. 右侧对话主区（柔和极细分割线 + 留白呼吸感） ----
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(main_bg)
                        .inner_margin(egui::Margin::symmetric(22, 12)),
                )
                .show(vp_ctx, |ui| {
                    // 在侧栏展开时绘制一条极浅的 1px 柔和分割线（替代 egui 默认粗黑线）
                    if self.sidebar_open {
                        let panel_rect = ui.clip_rect();
                        ui.painter().vline(
                            panel_rect.left(),
                            panel_rect.y_range(),
                            egui::Stroke::new(1.0_f32, hairline_c),
                        );
                    }

                    let is_empty_chat = self
                        .sessions
                        .get(self.active_idx)
                        .is_none_or(|s| s.messages.is_empty());

                    // 顶部极简导航栏
                    ui.horizontal(|ui| {
                        if !self.sidebar_open {
                            if draw_sidebar_toggle_icon(ui, text_secondary, hover_bg)
                                .on_hover_text("展开侧栏")
                                .clicked()
                            {
                                self.sidebar_open = true;
                            }
                            ui.add_space(6.0);
                        }
                        if !is_empty_chat {
                            let header_title = self
                                .sessions
                                .get(self.active_idx)
                                .map(|s| s.title.as_str())
                                .unwrap_or("新会话");
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(header_title)
                                        .size(14.0)
                                        .strong()
                                        .color(text_primary),
                                )
                                .truncate(),
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let pin_lbl = if self.always_on_top { "📌 已置顶" } else { "📌 置顶" };
                            let pin_btn = egui::Button::new(
                                egui::RichText::new(pin_lbl)
                                    .size(11.5)
                                    .color(if self.always_on_top { accent } else { text_secondary }),
                            )
                            .fill(if self.always_on_top { accent_soft } else { Color32::TRANSPARENT })
                            .stroke(egui::Stroke::NONE)
                            .corner_radius(7.0);
                            if ui
                                .add(pin_btn)
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.always_on_top = !self.always_on_top;
                                vp_ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                                    if self.always_on_top {
                                        egui::WindowLevel::AlwaysOnTop
                                    } else {
                                        egui::WindowLevel::Normal
                                    },
                                ));
                            }
                            if !is_empty_chat {
                                ui.add_space(2.0);
                                let clr_btn = egui::Button::new(
                                    egui::RichText::new("清空").size(11.5).color(text_secondary),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(egui::Stroke::NONE)
                                .corner_radius(7.0);
                                if ui
                                    .add(clr_btn)
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    self.stop_stream();
                                    if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                                        sess.messages.clear();
                                        sess.dsh_session_id.clear();
                                        sess.workbuddy_session_id.clear();
                                        sess.antigravity_session_id.clear();
                                        sess.title = "新会话".into();
                                    }
                                    self.save_sessions();
                                }
                            }
                        });
                    });

                    let content_w = (ui.available_width() - 32.0).clamp(380.0, 720.0);
                    let side_pad = ((ui.available_width() - content_w) * 0.5).max(0.0);

                    if is_empty_chat {
                        let hero_total_h = 260.0;
                        let top_space = ((ui.available_height() - hero_total_h) * 0.40).max(32.0);
                        ui.add_space(top_space);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{pet_name}，有什么可以帮你？"))
                                    .size(25.0)
                                    .strong()
                                    .color(text_primary),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new("支持拖拽文件或 Ctrl+V 粘贴截图，按 Enter 直接发送")
                                    .size(12.0)
                                    .color(text_muted),
                            );
                            if !is_workbuddy
                                && active_prof.backend != "dsh"
                                && active_prof.backend != "antigravity"
                                && active_prof.api_key.trim().is_empty()
                                && active_prof.api_key_ref.trim().is_empty()
                                && !active_prof.base_url.contains("127.0.0.1")
                                && !active_prof.base_url.contains("localhost")
                            {
                                ui.add_space(8.0);
                                egui::Frame::new()
                                    .fill(if dark {
                                        Color32::from_rgb(60, 44, 20)
                                    } else {
                                        Color32::from_rgb(254, 245, 230)
                                    })
                                    .corner_radius(8.0)
                                    .inner_margin(egui::Margin::symmetric(12, 5))
                                    .show(ui, |ui| {
                                        ui.label(
                                            egui::RichText::new(
                                                "提示：先到「岛仔设置 → AI 对话」填写 API Key 或切换为 WorkBuddy / DSH / Antigravity 后端",
                                            )
                                            .size(11.5)
                                            .color(Color32::from_rgb(217, 119, 6)),
                                        );
                                    });
                            }
                        });
                        ui.add_space(26.0);

                        let mut quick_prompt: Option<&str> = None;
                        ui.horizontal(|ui| {
                            ui.add_space(side_pad);
                            ui.vertical(|ui| {
                                ui.set_width(content_w);
                                if self.voice.is_active() {
                                    self.draw_voice_call_bar(
                                        ui,
                                        vp_ctx,
                                        settings,
                                        dark,
                                        border_c,
                                        text_primary,
                                        text_secondary,
                                    );
                                    ui.add_space(8.0);
                                }
                                let card_resp = self.draw_composer_card(
                                    ui,
                                    vp_ctx,
                                    settings,
                                    &pet_name,
                                    &model_lbl,
                                    busy,
                                    dark,
                                    card_bg,
                                    border_c,
                                    text_primary,
                                    text_secondary,
                                    true,
                                );
                                if let Some(tex) = &self.peek_avatar {
                                    let sz = tex.size_vec2();
                                    let aspect = (sz.x / sz.y.max(1.0)).clamp(0.6, 2.0);
                                    let ph = 50.0;
                                    let pw = ph * aspect;
                                    let p_rect = Rect::from_min_size(
                                        Pos2::new(
                                            card_resp.right() - pw - 16.0,
                                            card_resp.top() - ph + 9.0,
                                        ),
                                        Vec2::new(pw, ph),
                                    );
                                    ui.painter().image(
                                        tex.id(),
                                        p_rect,
                                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                        Color32::WHITE,
                                    );
                                }
                                ui.add_space(14.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                                    for (lbl, prompt) in [
                                        ("整理桌面文件", "帮我看看桌面上有哪些文件，给个整理建议"),
                                        ("写段代码", "帮我写一个实用的小脚本，我来告诉你需求"),
                                        ("翻译润色", "帮我把下面这段话润色得更自然流畅："),
                                        ("聊聊天", "你好呀，今天过得怎么样？"),
                                    ] {
                                        let chip = egui::Button::new(
                                            egui::RichText::new(lbl).size(12.0).color(text_secondary),
                                        )
                                        .fill(card_bg)
                                        .stroke(egui::Stroke::new(1.0_f32, border_c))
                                        .corner_radius(999.0)
                                        .min_size(egui::vec2(0.0, 28.0));
                                        if ui
                                            .add(chip)
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            quick_prompt = Some(prompt);
                                        }
                                    }
                                });
                            });
                        });
                        if let Some(p) = quick_prompt {
                            self.input = p.to_string();
                            if !busy {
                                self.send(vp_ctx.clone(), settings);
                            }
                        }
                    } else {
                        ui.add_space(6.0);
                        let sep_y = ui.cursor().top();
                        ui.painter().hline(
                            ui.max_rect().x_range(),
                            sep_y,
                            egui::Stroke::new(1.0_f32, hairline_c),
                        );
                        ui.add_space(6.0);

                        // 先用底部固定面板精确占用输入框（及语音通话条/附件区）真实高度，
                        // 彻底避免长对话或窗口缩放时把输入框挤出窗口底边。
                        egui::TopBottomPanel::bottom("pet-chat-composer-bottom")
                            .resizable(false)
                            .show_separator_line(false)
                            .frame(
                                egui::Frame::new()
                                    .fill(main_bg)
                                    .inner_margin(egui::Margin {
                                        left: 0,
                                        right: 0,
                                        top: 8,
                                        bottom: 4,
                                    }),
                            )
                            .show_inside(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add_space(side_pad);
                                    ui.vertical(|ui| {
                                        ui.set_width(content_w);
                                        if self.voice.is_active() {
                                            self.draw_voice_call_bar(
                                                ui,
                                                vp_ctx,
                                                settings,
                                                dark,
                                                border_c,
                                                text_primary,
                                                text_secondary,
                                            );
                                            ui.add_space(8.0);
                                        }
                                        self.draw_composer_card(
                                            ui,
                                            vp_ctx,
                                            settings,
                                            &pet_name,
                                            &model_lbl,
                                            busy,
                                            dark,
                                            card_bg,
                                            border_c,
                                            text_primary,
                                            text_secondary,
                                            false,
                                        );
                                    });
                                });
                            });

                        egui::CentralPanel::default()
                            .frame(
                                egui::Frame::new()
                                    .fill(main_bg)
                                    .inner_margin(egui::Margin {
                                        left: 0,
                                        right: 0,
                                        top: 4,
                                        bottom: 0,
                                    }),
                            )
                            .show_inside(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .id_salt("pet-chat-messages-scroll")
                                    .auto_shrink([false, false])
                                    .stick_to_bottom(true)
                                    .show(ui, |ui| {
                                        let scroll_w = (ui.available_width() - 8.0).max(240.0);
                                        let msg_content_w = content_w.min(scroll_w);
                                        let msg_side_pad = ((scroll_w - msg_content_w) * 0.5).max(0.0);
                                        ui.horizontal(|ui| {
                                            ui.add_space(msg_side_pad);
                                            ui.vertical(|ui| {
                                                ui.set_width(msg_content_w);
                                                ui.set_max_width(msg_content_w);
                                                let content_w = msg_content_w;
                                        let msgs = self
                                            .sessions
                                            .get(self.active_idx)
                                            .map(|s| s.messages.clone())
                                            .unwrap_or_default();
                                        let total_msgs = msgs.len();
                                        let mut resend_idx: Option<usize> = None;
                                        let mut edit_idx: Option<usize> = None;
                                        let mut regen_idx: Option<usize> = None;
                                        let mut next_hovered: Option<usize> = None;
                                        for (msg_idx, msg) in msgs.iter().enumerate() {
                                            let is_user = msg.role == "user";
                                            let is_err = msg.role == "error";
                                            let is_last = msg_idx + 1 == total_msgs;
                                            let row_left = ui.cursor().left();
                                            let mut bubble_rect: Option<Rect> = None;
                                            if is_user {
                                                // 若附带图片，在用户文字气泡上方右对齐显示圆角缩略图
                                                if !msg.images.is_empty() {
                                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                                                        for img_p in &msg.images {
                                                            if let Some(tex) = self.get_or_load_thumb(vp_ctx, img_p) {
                                                                let sz = tex.size_vec2();
                                                                let max_edge = 148.0_f32;
                                                                let scale = (max_edge / sz.x.max(sz.y).max(1.0)).min(1.0);
                                                                let draw_sz = sz * scale;
                                                                let (r, _) = ui.allocate_exact_size(draw_sz, egui::Sense::hover());
                                                                bubble_rect = Some(bubble_rect.map_or(r, |b| b.union(r)));
                                                                ui.painter().rect_stroke(
                                                                    r,
                                                                    10.0,
                                                                    egui::Stroke::new(1.0_f32, border_c),
                                                                    egui::StrokeKind::Outside,
                                                                );
                                                                ui.painter().image(
                                                                    tex.id(),
                                                                    r,
                                                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                                                    Color32::WHITE,
                                                                );
                                                            }
                                                        }
                                                    });
                                                    ui.add_space(4.0);
                                                }
                                                if !msg.content.trim().is_empty() {
                                                    // 精确测算气泡内容宽度并用左侧留白将气泡紧贴右侧：
                                                    // 短句紧凑贴右，长句在 78% 宽度内自动多行折行且始终右对齐（仿 Codex）。
                                                    let pad_x = 15.0_f32;
                                                    let max_bubble_inner_w = (content_w * 0.78 - pad_x * 2.0).max(160.0);
                                                    let font_id = egui::FontId::new(14.0, chat_family.clone());
                                                    let measured_w = ui.fonts(|f| {
                                                        let mut job = egui::text::LayoutJob::simple(
                                                            msg.content.clone(),
                                                            font_id.clone(),
                                                            user_fg,
                                                            max_bubble_inner_w,
                                                        );
                                                        job.first_row_min_height = 22.0;
                                                        f.layout_job(job).size().x
                                                    });
                                                    let bubble_inner_w = (measured_w + 4.0).clamp(16.0, max_bubble_inner_w);
                                                    let bubble_total_w = bubble_inner_w + pad_x * 2.0;
                                                    let left_gap = (content_w - bubble_total_w).max(0.0);
                                                    let fr = ui
                                                        .horizontal(|ui| {
                                                            ui.spacing_mut().item_spacing.x = 0.0;
                                                            if left_gap > 0.0 {
                                                                ui.add_space(left_gap);
                                                            }
                                                            egui::Frame::new()
                                                                .fill(user_bg)
                                                                .stroke(egui::Stroke::NONE)
                                                                .corner_radius(18.0)
                                                                .inner_margin(egui::Margin::symmetric(pad_x as i8, 9))
                                                                .show(ui, |ui| {
                                                                    ui.allocate_ui_with_layout(
                                                                        Vec2::new(bubble_inner_w, 0.0),
                                                                        egui::Layout::top_down(egui::Align::LEFT),
                                                                        |ui| {
                                                                            ui.set_width(bubble_inner_w);
                                                                            ui.set_max_width(bubble_inner_w);
                                                                            ui.add(
                                                                                egui::Label::new(
                                                                                    egui::RichText::new(&msg.content)
                                                                                        .font(font_id)
                                                                                        .line_height(Some(22.0))
                                                                                        .color(user_fg),
                                                                                )
                                                                                .wrap(),
                                                                            );
                                                                        },
                                                                    );
                                                                })
                                                                .response
                                                                .rect
                                                        })
                                                        .inner;
                                                    bubble_rect = Some(bubble_rect.map_or(fr, |b| b.union(fr)));
                                                }
                                            } else {
                                                let bg = if is_err {
                                                    if dark {
                                                        Color32::from_rgb(58, 30, 30)
                                                    } else {
                                                        Color32::from_rgb(254, 242, 242)
                                                    }
                                                } else {
                                                    Color32::TRANSPARENT
                                                };
                                                let stroke = if is_err {
                                                    egui::Stroke::new(
                                                        1.0_f32,
                                                        if dark {
                                                            Color32::from_rgb(120, 52, 52)
                                                        } else {
                                                            Color32::from_rgb(252, 202, 202)
                                                        },
                                                    )
                                                } else {
                                                    egui::Stroke::NONE
                                                };
                                                let fg = if is_err {
                                                    if dark {
                                                        Color32::from_rgb(255, 180, 172)
                                                    } else {
                                                        Color32::from_rgb(153, 27, 27)
                                                    }
                                                } else {
                                                    text_primary
                                                };
                                                let fr = egui::Frame::new()
                                                    .fill(bg)
                                                    .stroke(stroke)
                                                    .corner_radius(12.0)
                                                    .inner_margin(egui::Margin::symmetric(6, 6))
                                                    .show(ui, |ui| {
                                                        ui.horizontal_top(|ui| {
                                                            if let Some(tex) = &self.peek_avatar {
                                                                let (r, _) = ui.allocate_exact_size(
                                                                    Vec2::new(26.0, 26.0),
                                                                    egui::Sense::hover(),
                                                                );
                                                                ui.painter().image(
                                                                    tex.id(),
                                                                    r,
                                                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                                                    Color32::WHITE,
                                                                );
                                                            } else {
                                                                ui.label(egui::RichText::new("🐳").size(16.0));
                                                            }
                                                            ui.add_space(6.0);
                                                            ui.vertical(|ui| {
                                                                let text_w = (content_w - 50.0).max(180.0);
                                                                ui.set_width(text_w);
                                                                ui.set_max_width(text_w);
                                                                if msg.content.trim().is_empty() {
                                                                    let placeholder = if busy && is_last {
                                                                        ui.ctx().request_repaint_after(Duration::from_millis(200));
                                                                        let step = if self.agent_status.trim().is_empty() {
                                                                            "人家正在思考中…"
                                                                        } else {
                                                                            self.agent_status.as_str()
                                                                        };
                                                                        if let Some(t0) = self.agent_started_at {
                                                                            format!("{step}（{:.1}s）", t0.elapsed().as_secs_f32())
                                                                        } else {
                                                                            step.to_string()
                                                                        }
                                                                    } else {
                                                                        "（无回复内容）".to_string()
                                                                    };
                                                                    ui.label(
                                                                        egui::RichText::new(placeholder)
                                                                            .size(13.0)
                                                                            .color(text_muted),
                                                                    );
                                                                } else {
                                                                    ui.add(
                                                                        egui::Label::new(
                                                                            egui::RichText::new(&msg.content)
                                                                                .font(egui::FontId::new(14.0, chat_family.clone()))
                                                                                .line_height(Some(23.0))
                                                                                .color(fg),
                                                                        )
                                                                        .wrap(),
                                                                    );
                                                                }
                                                            });
                                                        });
                                                    });
                                                bubble_rect = Some(fr.response.rect);
                                            }

                                            // 仅当鼠标悬停在消息气泡本体上时激活工具条；激活后允许平滑移入下方按钮区；
                                            // 工具条区域恒定占位 22px，彻底避免出现/隐藏时对话上下跳动。
                                            let bar_h = 24.0_f32;
                                            let bar_top = ui.cursor().top();
                                            let bar_rect = if let Some(br) = bubble_rect {
                                                if is_user {
                                                    let left = br.left().min(br.right() - 220.0).max(row_left);
                                                    Rect::from_min_max(
                                                        Pos2::new(left, br.bottom()),
                                                        Pos2::new(br.right(), bar_top + bar_h + 2.0),
                                                    )
                                                } else {
                                                    let right = (br.left() + 220.0).max(br.right()).min(row_left + content_w);
                                                    Rect::from_min_max(
                                                        Pos2::new(br.left(), br.bottom()),
                                                        Pos2::new(right, bar_top + bar_h + 2.0),
                                                    )
                                                }
                                            } else {
                                                Rect::NOTHING
                                            };
                                            let over_bubble = bubble_rect.map_or(false, |r| ui.rect_contains_pointer(r));
                                            let over_bar = ui.rect_contains_pointer(bar_rect);
                                            let show_bar = over_bubble
                                                || (self.hovered_msg_idx == Some(msg_idx) && over_bar);
                                            if show_bar {
                                                next_hovered = Some(msg_idx);
                                            }

                                            let bar_layout = if is_user {
                                                egui::Layout::right_to_left(egui::Align::Center)
                                            } else {
                                                egui::Layout::left_to_right(egui::Align::Center)
                                            };
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(content_w, bar_h),
                                                bar_layout,
                                                |ui| {
                                                    ui.set_min_height(bar_h);
                                                    ui.set_max_height(bar_h);
                                                    ui.spacing_mut().item_spacing.x = 3.0;
                                                    if show_bar {
                                                        // 仿 Codex 悬停操作栏：柔和时间戳 + 矢量复制/编辑/重发图标（零缺字）
                                                        let icon_fg = text_muted;
                                                        let icon_fg_hover = text_primary;
                                                        if is_user {
                                                            if !busy
                                                                && draw_vec_icon_btn(
                                                                    ui,
                                                                    VecIcon::Edit,
                                                                    icon_fg,
                                                                    icon_fg_hover,
                                                                    hover_bg,
                                                                    "编辑消息",
                                                                )
                                                            {
                                                                edit_idx = Some(msg_idx);
                                                            }
                                                            if !busy
                                                                && draw_vec_icon_btn(
                                                                    ui,
                                                                    VecIcon::Resend,
                                                                    icon_fg,
                                                                    icon_fg_hover,
                                                                    hover_bg,
                                                                    "撤回并重新发送",
                                                                )
                                                            {
                                                                resend_idx = Some(msg_idx);
                                                            }
                                                            if draw_vec_icon_btn(
                                                                ui,
                                                                VecIcon::Copy,
                                                                icon_fg,
                                                                icon_fg_hover,
                                                                hover_bg,
                                                                "复制内容",
                                                            ) {
                                                                ui.ctx().copy_text(msg.content.clone());
                                                            }
                                                            if !msg.created_at.is_empty() {
                                                                ui.add_space(5.0);
                                                                ui.label(
                                                                    egui::RichText::new(&msg.created_at)
                                                                        .size(11.0)
                                                                        .color(text_muted),
                                                                );
                                                            }
                                                        } else if !is_err {
                                                            ui.add_space(32.0);
                                                            if draw_vec_icon_btn(
                                                                ui,
                                                                VecIcon::Copy,
                                                                icon_fg,
                                                                icon_fg_hover,
                                                                hover_bg,
                                                                "复制内容",
                                                            ) {
                                                                ui.ctx().copy_text(msg.content.clone());
                                                            }
                                                            if !busy
                                                                && draw_vec_icon_btn(
                                                                    ui,
                                                                    VecIcon::Regen,
                                                                    icon_fg,
                                                                    icon_fg_hover,
                                                                    hover_bg,
                                                                    "重新生成",
                                                                )
                                                            {
                                                                regen_idx = Some(msg_idx);
                                                            }
                                                            if !msg.created_at.is_empty() {
                                                                ui.add_space(5.0);
                                                                ui.label(
                                                                    egui::RichText::new(&msg.created_at)
                                                                        .size(11.0)
                                                                        .color(text_muted),
                                                                );
                                                            }
                                                        }
                                                    }
                                                },
                                            );
                                            ui.add_space(4.0);
                                        }
                                        self.hovered_msg_idx = next_hovered;

                                        // 处理悬停工具栏动作：编辑 / 撤回重发 / 重新生成
                                        if let Some(i) = edit_idx {
                                            if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                                                if i < sess.messages.len() {
                                                    self.input = sess.messages[i].content.clone();
                                                    sess.messages.truncate(i);
                                                }
                                            }
                                            self.save_sessions();
                                        } else if let Some(i) = resend_idx {
                                            let mut text_to_send = String::new();
                                            let mut imgs_to_send: Vec<PathBuf> = Vec::new();
                                            if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                                                if i < sess.messages.len() {
                                                    text_to_send = sess.messages[i].content.clone();
                                                    imgs_to_send = sess.messages[i].images.iter().map(PathBuf::from).collect();
                                                    sess.messages.truncate(i);
                                                }
                                            }
                                            if !text_to_send.is_empty() || !imgs_to_send.is_empty() {
                                                self.input = text_to_send;
                                                self.attachments = imgs_to_send;
                                                self.send(vp_ctx.clone(), settings);
                                            }
                                        } else if let Some(i) = regen_idx {
                                            let mut prev_user_idx: Option<usize> = None;
                                            let mut text_to_send = String::new();
                                            let mut imgs_to_send: Vec<PathBuf> = Vec::new();
                                            if let Some(sess) = self.sessions.get_mut(self.active_idx) {
                                                for k in (0..i).rev() {
                                                    if sess.messages[k].role == "user" {
                                                        prev_user_idx = Some(k);
                                                        text_to_send = sess.messages[k].content.clone();
                                                        imgs_to_send = sess.messages[k].images.iter().map(PathBuf::from).collect();
                                                        break;
                                                    }
                                                }
                                                if let Some(k) = prev_user_idx {
                                                    sess.messages.truncate(k);
                                                }
                                            }
                                            if prev_user_idx.is_some() {
                                                self.input = text_to_send;
                                                self.attachments = imgs_to_send;
                                                self.send(vp_ctx.clone(), settings);
                                            }
                                        }
                                            });
                                        });
                                    });
                            });
                    }
                });

            if busy || self.voice.is_active() {
                vp_ctx.request_repaint_after(Duration::from_millis(if busy { 30 } else { 55 }));
            }
        });

        reply
    }
}
