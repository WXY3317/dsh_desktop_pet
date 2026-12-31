use eframe::egui::{self, Color32, Vec2};

use super::PetChatWindow;
use super::widgets::draw_voice_wave_bars;

impl PetChatWindow {
    /// 语音通话实时状态栏（位于输入框正上方，仅通话期间显示）。
    pub(super) fn draw_voice_call_bar(
        &mut self,
        ui: &mut egui::Ui,
        vp_ctx: &egui::Context,
        settings: &crate::model::Settings,
        dark: bool,
        border_c: Color32,
        text_primary: Color32,
        text_secondary: Color32,
    ) {
        use crate::voice_call::{VoiceCallPhase, VoiceInputMode};

        let phase = self.voice.phase().clone();
        let audio_level = self.voice.audio_level();
        let live_text = self.voice.live_transcript().to_string();
        let engine_hint = self.voice.status_hint().to_string();
        let elapsed = self.voice.elapsed_label();
        let muted = self.voice.is_muted();
        let input_mode = self.voice.input_mode();
        let ptt_holding = self.voice.is_ptt_holding();

        let (accent_col, bar_bg, bar_stroke, title_text) = match &phase {
            VoiceCallPhase::Listening => (
                Color32::from_rgb(16, 185, 129),
                if dark { Color32::from_rgb(20, 38, 36) } else { Color32::from_rgb(238, 250, 244) },
                if dark { Color32::from_rgb(30, 82, 66) } else { Color32::from_rgb(187, 238, 212) },
                if input_mode == VoiceInputMode::PushToTalk {
                    if ptt_holding { "正在录音，松开立即发送…" } else { "按键模式：按住右侧按钮说话" }
                } else if self.voice.is_duplex() {
                    "全双工实时通话中（随时可插话）"
                } else {
                    "正在聆听，请直接说话…"
                },
            ),
            VoiceCallPhase::Thinking => (
                Color32::from_rgb(245, 158, 11),
                if dark { Color32::from_rgb(42, 34, 22) } else { Color32::from_rgb(254, 249, 235) },
                if dark { Color32::from_rgb(92, 70, 32) } else { Color32::from_rgb(248, 224, 168) },
                if !self.agent_status.trim().is_empty() {
                    self.agent_status.as_str()
                } else {
                    "已识别，AI 思考中…"
                },
            ),
            VoiceCallPhase::Speaking => (
                Color32::from_rgb(59, 130, 246),
                if dark { Color32::from_rgb(22, 34, 54) } else { Color32::from_rgb(236, 244, 254) },
                if dark { Color32::from_rgb(42, 72, 120) } else { Color32::from_rgb(191, 219, 254) },
                "正在语音朗读回复…",
            ),
            VoiceCallPhase::Starting => (
                Color32::from_rgb(59, 130, 246),
                if dark { Color32::from_rgb(26, 32, 46) } else { Color32::from_rgb(243, 246, 252) },
                border_c,
                "正在连接语音引擎…",
            ),
            VoiceCallPhase::Muted => (
                text_secondary,
                if dark { Color32::from_rgb(30, 34, 44) } else { Color32::from_rgb(244, 245, 248) },
                border_c,
                "麦克风已静音",
            ),
            VoiceCallPhase::Error(_) => (
                Color32::from_rgb(239, 68, 68),
                if dark { Color32::from_rgb(48, 24, 28) } else { Color32::from_rgb(254, 242, 242) },
                if dark { Color32::from_rgb(110, 42, 46) } else { Color32::from_rgb(252, 198, 198) },
                "语音通话异常",
            ),
            VoiceCallPhase::Off => return,
        };

        let mut action_hangup = false;
        let mut action_mute = false;
        let mut action_interrupt = false;
        let mut action_retry = false;
        let mut action_toggle_mode = false;
        let mut action_pick_image = false;
        let mut action_send_attached = false;
        let mut ptt_down_now: Option<bool> = None;
        let attached_count = self.attachments.len();
        let vision_busy = self.vision_rx.is_some();

        egui::Frame::new()
            .fill(bar_bg)
            .stroke(egui::Stroke::new(1.0_f32, bar_stroke))
            .corner_radius(14.0)
            .inner_margin(egui::Margin::symmetric(14, 9))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    // 动态 5 柱声波指示器
                    let (wave_rect, _) =
                        ui.allocate_exact_size(Vec2::new(22.0, 18.0), egui::Sense::hover());
                    let t = ui.input(|i| i.time) as f32;
                    let wave_energy = match &phase {
                        VoiceCallPhase::Listening => (0.28 + audio_level * 1.45).clamp(0.28, 1.0),
                        VoiceCallPhase::Speaking => 0.72,
                        VoiceCallPhase::Thinking | VoiceCallPhase::Starting => 0.42,
                        VoiceCallPhase::Muted | VoiceCallPhase::Error(_) | VoiceCallPhase::Off => 0.0,
                    };
                    draw_voice_wave_bars(
                        ui.painter(),
                        wave_rect.center(),
                        16.0,
                        14.0,
                        accent_col,
                        wave_energy,
                        t,
                        !matches!(phase, VoiceCallPhase::Muted | VoiceCallPhase::Error(_)),
                    );

                    ui.add_space(6.0);
                    let info_max_w = (ui.available_width() - 310.0).max(100.0);
                    ui.vertical(|ui| {
                        ui.set_max_width(info_max_w);
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(title_text)
                                    .size(12.5)
                                    .strong()
                                    .color(text_primary),
                            );
                            ui.label(
                                egui::RichText::new(format!("· {elapsed}"))
                                    .size(11.0)
                                    .color(text_secondary),
                            );
                            if !engine_hint.is_empty() && !matches!(phase, VoiceCallPhase::Starting) {
                                ui.label(
                                    egui::RichText::new(format!("· {engine_hint}"))
                                        .size(10.5)
                                        .color(text_secondary),
                                );
                            }
                        });
                        if let VoiceCallPhase::Error(err) = &phase {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(err)
                                        .size(11.0)
                                        .color(Color32::from_rgb(220, 38, 38)),
                                )
                                .truncate(),
                            );
                        } else if !live_text.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("“{live_text}”"))
                                        .size(11.5)
                                        .color(text_secondary),
                                )
                                .truncate(),
                            );
                        } else if attached_count > 0 {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!(
                                        "📎 已附 {attached_count} 个附件，直接说话或点右侧「发图」一并发送"
                                    ))
                                    .size(11.0)
                                    .color(Color32::from_rgb(59, 130, 246)),
                                )
                                .truncate(),
                            );
                        }
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let hangup_btn = egui::Button::new(
                            egui::RichText::new("挂断").size(11.5).strong().color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(239, 68, 68))
                        .stroke(egui::Stroke::NONE)
                        .corner_radius(11.0);
                        if ui
                            .add_sized([52.0, 24.0], hangup_btn)
                            .on_hover_text("结束语音通话")
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            action_hangup = true;
                        }

                        ui.add_space(6.0);
                        let sub_fill = if dark {
                            Color32::from_rgb(44, 52, 68)
                        } else {
                            Color32::WHITE
                        };

                        if matches!(phase, VoiceCallPhase::Error(_)) {
                            let retry_btn = egui::Button::new(
                                egui::RichText::new("重试").size(11.5).color(text_primary),
                            )
                            .fill(sub_fill)
                            .stroke(egui::Stroke::new(1.0_f32, border_c))
                            .corner_radius(11.0);
                            if ui
                                .add_sized([52.0, 24.0], retry_btn)
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                action_retry = true;
                            }
                        } else {
                            // 自由麦 / 按键说 模式切换
                            let mode_lbl = if input_mode == VoiceInputMode::PushToTalk { "按键说" } else { "自由麦" };
                            let mode_tip = if input_mode == VoiceInputMode::PushToTalk {
                                "当前为按住说话（抗噪音/防回声），点击切回自由麦自动拾音"
                            } else {
                                "当前为自由麦自动拾音，点击切换为按住说话（环境嘈杂时更稳）"
                            };
                            let mode_btn = egui::Button::new(
                                egui::RichText::new(mode_lbl).size(11.0).color(text_secondary),
                            )
                            .fill(sub_fill)
                            .stroke(egui::Stroke::new(1.0_f32, border_c))
                            .corner_radius(11.0);
                            if ui
                                .add_sized([54.0, 24.0], mode_btn)
                                .on_hover_text(mode_tip)
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                action_toggle_mode = true;
                            }

                            ui.add_space(5.0);
                            if input_mode == VoiceInputMode::PushToTalk {
                                let ptt_fill = if ptt_holding {
                                    Color32::from_rgb(16, 185, 129)
                                } else {
                                    Color32::from_rgb(37, 99, 235)
                                };
                                let ptt_lbl = if ptt_holding { "松开发送" } else { "按住说话" };
                                let ptt_btn = egui::Button::new(
                                    egui::RichText::new(ptt_lbl).size(11.5).strong().color(Color32::WHITE),
                                )
                                .fill(ptt_fill)
                                .stroke(egui::Stroke::NONE)
                                .corner_radius(11.0)
                                .sense(egui::Sense::click_and_drag());
                                let resp = ui
                                    .add_sized([72.0, 24.0], ptt_btn)
                                    .on_hover_text("按住不放说话，松开立刻识别并发送给 AI")
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                let holding = resp.is_pointer_button_down_on()
                                    || (ptt_holding && ui.input(|i| i.pointer.primary_down()));
                                ptt_down_now = Some(holding);
                            } else {
                                let mute_lbl = if muted { "取消静音" } else { "静音" };
                                let mute_btn = egui::Button::new(
                                    egui::RichText::new(mute_lbl).size(11.5).color(text_primary),
                                )
                                .fill(sub_fill)
                                .stroke(egui::Stroke::new(1.0_f32, border_c))
                                .corner_radius(11.0);
                                if ui
                                    .add_sized([if muted { 66.0 } else { 48.0 }, 24.0], mute_btn)
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    action_mute = true;
                                }
                            }

                            if matches!(phase, VoiceCallPhase::Speaking) {
                                ui.add_space(5.0);
                                let skip_btn = egui::Button::new(
                                    egui::RichText::new("打断").size(11.5).color(accent_col),
                                )
                                .fill(sub_fill)
                                .stroke(egui::Stroke::new(1.0_f32, bar_stroke))
                                .corner_radius(11.0);
                                if ui
                                    .add_sized([46.0, 24.0], skip_btn)
                                    .on_hover_text("停止当前朗读并继续说话")
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    action_interrupt = true;
                                }
                            }

                            // 语音通话中快捷传图 / 立即发送已附图片（即使主 Agent 正在跑后台长任务也能并行发图！）
                            ui.add_space(5.0);
                            if attached_count > 0 {
                                let lbl = if vision_busy {
                                    "看图中…".to_string()
                                } else {
                                    format!("发图({attached_count})")
                                };
                                let send_img_btn = egui::Button::new(
                                    egui::RichText::new(lbl)
                                        .size(11.0)
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(if vision_busy {
                                    Color32::from_rgb(100, 116, 139)
                                } else {
                                    Color32::from_rgb(59, 130, 246)
                                })
                                .stroke(egui::Stroke::NONE)
                                .corner_radius(11.0);
                                if ui
                                    .add_enabled(!vision_busy, egui::Button::from(send_img_btn))
                                    .on_hover_text("立即发送已附图片让 AI 看图分析并语音播报（即使后台任务仍在运行也能秒发）")
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    action_send_attached = true;
                                }
                            } else {
                                let pick_img_btn = egui::Button::new(
                                    egui::RichText::new("传图").size(11.0).color(text_primary),
                                )
                                .fill(sub_fill)
                                .stroke(egui::Stroke::new(1.0_f32, border_c))
                                .corner_radius(11.0);
                                if ui
                                    .add_sized([46.0, 24.0], pick_img_btn)
                                    .on_hover_text("选择图片或文件发送给 AI（也支持直接 Ctrl+V 粘贴截图或拖入窗口）")
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    action_pick_image = true;
                                }
                            }
                        }
                    });
                });
            });

        if action_hangup {
            self.pending_duplex_tool_call = None;
            self.queued_duplex_tool_call = None;
            self.duplex_ai_msg_idx = None;
            self.suppress_next_duplex_ai_bubble = false;
            self.voice.stop();
        } else if action_retry {
            let instructions = self.build_duplex_instructions(settings);
            self.voice.start(
                vp_ctx.clone(),
                &settings.voice_engine,
                &settings.doubao_tts_speaker,
                &instructions,
            );
            self.prewarm_active_worker(settings, true);
        } else if action_toggle_mode {
            self.voice.toggle_input_mode();
        } else if action_interrupt {
            self.voice.interrupt_speech();
        } else if action_mute {
            self.voice.toggle_mute();
        } else if action_pick_image {
            self.open_file_picker(vp_ctx.clone());
        } else if action_send_attached {
            self.send_attached_images_now(vp_ctx.clone(), settings, None);
        } else if let Some(holding) = ptt_down_now {
            self.voice.set_ptt_holding(holding);
        }
    }
}
