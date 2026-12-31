use super::*;

impl App {
    /// 设置页「AI 对话」：现代化全宽卡片布局，1:1 直连原版 dsh_codex AI 设置（共享 %APPDATA%\dsh-pet-standalone\config.json）。
    pub(crate) fn pet_chat_settings_ui(&mut self, ui: &mut egui::Ui) {
        self.pet_chat.dsh.ensure_loaded();
        self.pet_chat.poll_test_connection();
        self.pet_chat.poll_antigravity_models();
        if self
            .pet_chat
            .dsh
            .active()
            .is_some_and(|p| p.backend == "antigravity")
        {
            self.pet_chat
                .ensure_antigravity_models_loaded(ui.ctx().clone());
        }
        let mut refresh_agy_models_now = false;
        let th = SettingsUiTheme::from_ui(ui);
        let full_w = ui.available_width().max(360.0);
        let inner_w = (full_w - 34.0).max(320.0);
        ui.add_space(4.0);

        // 1. API 配置列表卡片（高亮选中行卡片 + 后端/模型胶囊）
        th.card_frame().show(ui, |ui| {
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("API 配置").size(13.5).strong().color(th.text_primary));
                ui.label(egui::RichText::new("同步原版桌宠配置").size(11.5).color(th.text_muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(th.primary_btn("💬 打开对话窗口")).clicked() {
                        self.pet_chat.open_window();
                    }
                    ui.add_space(4.0);
                    if ui.add(th.secondary_btn("+ 添加 API")).clicked() {
                        self.pet_chat.dsh.add_provider();
                    }
                    ui.add_space(4.0);
                    if ui.add(th.secondary_btn("↻ 刷新")).clicked() {
                        self.pet_chat.dsh.reload();
                        if self
                            .pet_chat
                            .dsh
                            .active()
                            .is_some_and(|p| p.backend == "antigravity")
                        {
                            refresh_agy_models_now = true;
                        }
                        self.pet_chat.test_ok = Some(true);
                        self.pet_chat.test_status = "已重新同步 dsh-pet-standalone/config.json".into();
                    }
                    if self.pet_chat.dsh.providers.len() > 1 {
                        ui.add_space(4.0);
                        if ui.add(th.danger_btn("删除当前")).clicked() {
                            self.pet_chat.dsh.delete_active();
                        }
                    }
                });
            });

            ui.add_space(10.0);
            let active_id = self.pet_chat.dsh.active_provider_id.clone();
            let mut switch_to: Option<String> = None;
            for p in &self.pet_chat.dsh.providers {
                let is_act = p.id == active_id;
                let row_bg = if is_act { th.accent_soft } else { th.sub_bg };
                let row_stroke = if is_act {
                    egui::Stroke::new(1.2_f32, th.accent)
                } else {
                    egui::Stroke::new(1.0_f32, th.sub_border)
                };
                let resp = egui::Frame::new()
                    .fill(row_bg)
                    .stroke(row_stroke)
                    .corner_radius(9.0)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            if ui.radio(is_act, "").clicked() && !is_act {
                                switch_to = Some(p.id.clone());
                            }
                            ui.label(
                                egui::RichText::new(&p.name)
                                    .size(13.0)
                                    .strong()
                                    .color(if is_act { th.accent } else { th.text_primary }),
                            );
                            th.pill(
                                ui,
                                if is_act { th.card_bg } else { th.card_bg },
                                if is_act { th.accent } else { th.text_muted },
                                p.backend_label(),
                            );
                            let model_disp = if p.backend == "antigravity" {
                                crate::pet_chat::antigravity_model_display_label(
                                    p.effective_model(),
                                    &self.pet_chat.dsh.antigravity_models,
                                )
                            } else {
                                p.effective_model().to_string()
                            };
                            ui.label(
                                egui::RichText::new(model_disp)
                                    .size(11.5)
                                    .color(th.text_muted),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if is_act {
                                    th.pill(ui, th.green_soft, th.green, "当前使用");
                                }
                            });
                        });
                    })
                    .response
                    .interact(egui::Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.clicked() && !is_act {
                    switch_to = Some(p.id.clone());
                }
                ui.add_space(6.0);
            }
            if let Some(id) = switch_to {
                self.pet_chat.dsh.active_provider_id = id;
                let _ = self.pet_chat.dsh.save();
            }
        });

        // 2. 模型与连接卡片（分段控制器 + 清晰带边框输入框 + 预设胶囊）
        ui.add_space(10.0);
        let wb_user = self.pet_chat.dsh.workbuddy_login_user.clone();
        let wb_models_snap = self.pet_chat.dsh.workbuddy_models.clone();
        let agy_models_snap = self.pet_chat.dsh.antigravity_models.clone();
        let agy_cli_present = self.pet_chat.dsh.antigravity_cli_path.is_some();
        let agy_loading = self.pet_chat.agy_models_loading;
        let agy_err = self.pet_chat.agy_models_error.clone();
        let is_wb_active = self.pet_chat.dsh.active().is_some_and(|p| p.backend == "workbuddy");
        let is_agy_active = self
            .pet_chat
            .dsh
            .active()
            .is_some_and(|p| p.backend == "antigravity");
        let mut changed = false;
        let field_w = (inner_w - 132.0).clamp(240.0, 520.0);

        th.card_frame().show(ui, |ui| {
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("模型与连接").size(13.5).strong().color(th.text_primary));
                if is_wb_active {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(u) = &wb_user {
                            th.pill(ui, th.green_soft, th.green, &format!("● 已登录（{u}）"));
                        } else {
                            th.pill(ui, th.amber_soft, th.amber, "● 未检测到登录文件");
                        }
                    });
                } else if is_agy_active {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !agy_models_snap.is_empty() {
                            th.pill(
                                ui,
                                th.green_soft,
                                th.green,
                                &format!("● CLI 已就绪（{} 个模型）", agy_models_snap.len()),
                            );
                        } else if agy_loading {
                            th.pill(ui, th.sub_bg, th.text_muted, "● 正在读取模型…");
                        } else if agy_err.is_some() {
                            th.pill(ui, th.amber_soft, th.amber, "● 请在终端运行 agy 登录");
                        } else if agy_cli_present {
                            th.pill(ui, th.green_soft, th.green, "● 已检测到 agy CLI");
                        } else {
                            th.pill(ui, th.amber_soft, th.amber, "● 未检测到 agy.exe");
                        }
                    });
                }
            });
            ui.add_space(10.0);

            if let Some(p) = self.pet_chat.dsh.active_mut() {
                egui::Grid::new("pet-chat-dsh-grid")
                    .num_columns(2)
                    .spacing([14.0, 10.0])
                    .min_col_width(96.0)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("后端类型").size(12.5).color(th.text_muted));
                        th.segment_track().show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                for (bk, lbl) in [
                                    ("workbuddy", "WorkBuddy"),
                                    ("dsh", "DSH Agent"),
                                    ("antigravity", "Antigravity"),
                                    ("openai", "OpenAI 兼容 API"),
                                ] {
                                    let sel = p.backend == bk;
                                    if th.segment_btn(ui, sel, lbl).clicked() && !sel {
                                        p.backend = bk.to_string();
                                        if bk == "antigravity" && agy_models_snap.is_empty() {
                                            refresh_agy_models_now = true;
                                        }
                                        changed = true;
                                    }
                                }
                            });
                        });
                        ui.end_row();

                        ui.label(egui::RichText::new("配置名称").size(12.5).color(th.text_muted));
                        th.input_frame().show(ui, |ui| {
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut p.name)
                                        .frame(false)
                                        .desired_width(field_w),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                        });
                        ui.end_row();

                        if p.backend == "workbuddy" {
                            ui.label(egui::RichText::new("WorkBuddy 模型").size(12.5).color(th.text_muted));
                            ui.vertical(|ui| {
                                th.input_frame().show(ui, |ui| {
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut p.workbuddy_model)
                                                .frame(false)
                                                .desired_width(field_w),
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                });
                                ui.add_space(5.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
                                    if !wb_models_snap.is_empty() {
                                        for m in &wb_models_snap {
                                            let sel = p.workbuddy_model == m.id;
                                            let lbl = if m.credits.is_empty() {
                                                m.name.clone()
                                            } else {
                                                format!("{} · {}", m.name, m.credits)
                                            };
                                            let chip = egui::Button::new(
                                                egui::RichText::new(lbl)
                                                    .size(11.0)
                                                    .color(if sel { th.accent } else { th.text_muted }),
                                            )
                                            .fill(if sel { th.accent_soft } else { th.sub_bg })
                                            .stroke(egui::Stroke::new(
                                                1.0_f32,
                                                if sel { th.accent } else { th.sub_border },
                                            ))
                                            .corner_radius(999.0);
                                            let resp = ui.add(chip).on_hover_cursor(egui::CursorIcon::PointingHand);
                                            let resp = if m.tooltip.is_empty() {
                                                resp
                                            } else {
                                                resp.on_hover_text(&m.tooltip)
                                            };
                                            if resp.clicked() {
                                                p.workbuddy_model = m.id.clone();
                                                changed = true;
                                            }
                                        }
                                    } else {
                                        for &m in crate::pet_chat::WORKBUDDY_MODEL_PRESETS {
                                            let sel = p.workbuddy_model == m;
                                            let chip = egui::Button::new(
                                                egui::RichText::new(m)
                                                    .size(11.0)
                                                    .color(if sel { th.accent } else { th.text_muted }),
                                            )
                                            .fill(if sel { th.accent_soft } else { th.sub_bg })
                                            .stroke(egui::Stroke::new(
                                                1.0_f32,
                                                if sel { th.accent } else { th.sub_border },
                                            ))
                                            .corner_radius(999.0);
                                            if ui.add(chip).clicked() {
                                                p.workbuddy_model = m.to_string();
                                                changed = true;
                                            }
                                        }
                                    }
                                });
                            });
                            ui.end_row();

                            ui.label(egui::RichText::new("权限模式").size(12.5).color(th.text_muted));
                            th.segment_track().show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    for (pm, lbl) in [
                                        ("read-only", "仅可查看 (plan)"),
                                        ("workspace-write", "工作区内修改"),
                                        ("danger-full-access", "完全权限"),
                                    ] {
                                        let sel = p.dsh_permission_mode == pm;
                                        if th.segment_btn(ui, sel, lbl).clicked() && !sel {
                                            p.dsh_permission_mode = pm.to_string();
                                            changed = true;
                                        }
                                    }
                                });
                            });
                            ui.end_row();

                            ui.label(egui::RichText::new("工作区目录").size(12.5).color(th.text_muted));
                            th.input_frame().show(ui, |ui| {
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut p.workbuddy_workspace)
                                            .frame(false)
                                            .desired_width(field_w)
                                            .hint_text("留空为用户主目录"),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            });
                            ui.end_row();

                            ui.label(egui::RichText::new("CLI 路径").size(12.5).color(th.text_muted));
                            th.input_frame().show(ui, |ui| {
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut p.workbuddy_bin)
                                            .frame(false)
                                            .desired_width(field_w)
                                            .hint_text("留空自动探测本机 WorkBuddy / CodeBuddy CLI"),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            });
                            ui.end_row();
                        } else if p.backend == "antigravity" {
                            ui.label(egui::RichText::new("Antigravity 模型").size(12.5).color(th.text_muted));
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    th.input_frame().show(ui, |ui| {
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(&mut p.antigravity_model)
                                                    .frame(false)
                                                    .desired_width((field_w - 92.0).max(160.0))
                                                    .hint_text("auto（跟随 CLI 默认）或模型 slug"),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    });
                                    let btn_lbl = if agy_loading { "读取中…" } else { "↻ 刷新模型" };
                                    if ui
                                        .add_enabled(!agy_loading, th.secondary_btn(btn_lbl))
                                        .clicked()
                                    {
                                        refresh_agy_models_now = true;
                                    }
                                });
                                ui.add_space(5.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
                                    let auto_sel = p.antigravity_model.trim().is_empty()
                                        || p.antigravity_model.eq_ignore_ascii_case("auto");
                                    let auto_chip = egui::Button::new(
                                        egui::RichText::new("跟随 CLI 默认")
                                            .size(11.0)
                                            .color(if auto_sel { th.accent } else { th.text_muted }),
                                    )
                                    .fill(if auto_sel { th.accent_soft } else { th.sub_bg })
                                    .stroke(egui::Stroke::new(
                                        1.0_f32,
                                        if auto_sel { th.accent } else { th.sub_border },
                                    ))
                                    .corner_radius(999.0);
                                    if ui
                                        .add(auto_chip)
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text("不传 --model，直接使用本机 agy 默认模型")
                                        .clicked()
                                    {
                                        p.antigravity_model = "auto".into();
                                        changed = true;
                                    }
                                    if !agy_models_snap.is_empty() {
                                        for m in &agy_models_snap {
                                            let sel = p.antigravity_model == m.id;
                                            let chip = egui::Button::new(
                                                egui::RichText::new(&m.name)
                                                    .size(11.0)
                                                    .color(if sel { th.accent } else { th.text_muted }),
                                            )
                                            .fill(if sel { th.accent_soft } else { th.sub_bg })
                                            .stroke(egui::Stroke::new(
                                                1.0_f32,
                                                if sel { th.accent } else { th.sub_border },
                                            ))
                                            .corner_radius(999.0);
                                            if ui
                                                .add(chip)
                                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                                .on_hover_text(&m.id)
                                                .clicked()
                                            {
                                                p.antigravity_model = m.id.clone();
                                                changed = true;
                                            }
                                        }
                                    } else {
                                        for &(id, label) in
                                            crate::pet_chat::ANTIGRAVITY_MODEL_PRESETS.iter().skip(1)
                                        {
                                            let sel = p.antigravity_model == id;
                                            let chip = egui::Button::new(
                                                egui::RichText::new(label)
                                                    .size(11.0)
                                                    .color(if sel { th.accent } else { th.text_muted }),
                                            )
                                            .fill(if sel { th.accent_soft } else { th.sub_bg })
                                            .stroke(egui::Stroke::new(
                                                1.0_f32,
                                                if sel { th.accent } else { th.sub_border },
                                            ))
                                            .corner_radius(999.0);
                                            if ui
                                                .add(chip)
                                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                                .on_hover_text(id)
                                                .clicked()
                                            {
                                                p.antigravity_model = id.to_string();
                                                changed = true;
                                            }
                                        }
                                    }
                                });
                                if let Some(ref err) = agy_err {
                                    ui.add_space(4.0);
                                    ui.label(egui::RichText::new(err).size(11.0).color(th.amber));
                                }
                            });
                            ui.end_row();

                            ui.label(egui::RichText::new("权限模式").size(12.5).color(th.text_muted));
                            th.segment_track().show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    for (pm, lbl) in [
                                        ("read-only", "仅可查看 (plan)"),
                                        ("workspace-write", "工作区内修改"),
                                        ("danger-full-access", "完全权限"),
                                    ] {
                                        let sel = p.dsh_permission_mode == pm;
                                        if th.segment_btn(ui, sel, lbl).clicked() && !sel {
                                            p.dsh_permission_mode = pm.to_string();
                                            changed = true;
                                        }
                                    }
                                });
                            });
                            ui.end_row();

                            ui.label(egui::RichText::new("工作区目录").size(12.5).color(th.text_muted));
                            th.input_frame().show(ui, |ui| {
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut p.antigravity_workspace)
                                            .frame(false)
                                            .desired_width(field_w)
                                            .hint_text("留空为用户主目录"),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            });
                            ui.end_row();

                            ui.label(egui::RichText::new("CLI 路径").size(12.5).color(th.text_muted));
                            th.input_frame().show(ui, |ui| {
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut p.antigravity_bin)
                                            .frame(false)
                                            .desired_width(field_w)
                                            .hint_text("留空自动探测本机 Antigravity CLI (agy.exe)"),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            });
                            ui.end_row();
                        } else {
                            ui.label(egui::RichText::new("API 地址").size(12.5).color(th.text_muted));
                            th.input_frame().show(ui, |ui| {
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut p.base_url)
                                            .frame(false)
                                            .desired_width(field_w)
                                            .hint_text("https://api.example.com/v1"),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            });
                            ui.end_row();

                            ui.label(egui::RichText::new("模型名称").size(12.5).color(th.text_muted));
                            th.input_frame().show(ui, |ui| {
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut p.model)
                                            .frame(false)
                                            .desired_width(field_w)
                                            .hint_text("deepseek-chat / gpt-4o / ..."),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            });
                            ui.end_row();

                            ui.label(egui::RichText::new("API Key").size(12.5).color(th.text_muted));
                            ui.horizontal(|ui| {
                                let hint = if p.backend == "dsh" {
                                    "留空自动使用 DeepSeek Harness 本机凭据（或填 sk-... 覆盖）"
                                } else if !p.api_key_ref.is_empty() && p.api_key.is_empty() {
                                    "原版密钥已存于系统凭据库；可留空或输入覆盖"
                                } else {
                                    "sk-..."
                                };
                                th.input_frame().show(ui, |ui| {
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut p.api_key)
                                                .frame(false)
                                                .desired_width((field_w - 64.0).max(160.0))
                                                .password(!self.pet_chat.show_api_key)
                                                .hint_text(hint),
                                        )
                                        .changed()
                                    {
                                        if p.api_key.trim().is_empty() {
                                            p.api_key_ref.clear();
                                        }
                                        changed = true;
                                    }
                                });
                                let eye = if self.pet_chat.show_api_key { "隐藏" } else { "显示" };
                                if ui.add(th.secondary_btn(eye)).clicked() {
                                    self.pet_chat.show_api_key = !self.pet_chat.show_api_key;
                                }
                            });
                            ui.end_row();

                            if p.backend == "dsh" {
                                ui.label(egui::RichText::new("DSH 工作区").size(12.5).color(th.text_muted));
                                th.input_frame().show(ui, |ui| {
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut p.dsh_workspace)
                                                .frame(false)
                                                .desired_width(field_w)
                                                .hint_text("留空为用户主目录"),
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                });
                                ui.end_row();

                                ui.label(egui::RichText::new("权限模式").size(12.5).color(th.text_muted));
                                th.segment_track().show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 3.0;
                                        for (pm, lbl) in [
                                            ("read-only", "仅可查看"),
                                            ("workspace-write", "工作区内修改"),
                                            ("danger-full-access", "完全权限"),
                                        ] {
                                            let sel = p.dsh_permission_mode == pm;
                                            if th.segment_btn(ui, sel, lbl).clicked() && !sel {
                                                p.dsh_permission_mode = pm.to_string();
                                                changed = true;
                                            }
                                        }
                                    });
                                });
                                ui.end_row();
                            }
                        }
                    });
            }

            ui.add_space(12.0);
            ui.label(egui::RichText::new("默认系统提示词（人设）").size(12.5).strong().color(th.text_primary));
            ui.add_space(6.0);
            th.input_frame().show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("pet-chat-sys-prompt-scroll")
                    .max_height(110.0)
                    .show(ui, |ui| {
                        if ui
                            .add_sized(
                                [ui.available_width(), 88.0],
                                egui::TextEdit::multiline(&mut self.pet_chat.dsh.default_system_prompt)
                                    .frame(false)
                                    .hint_text("输入桌宠 AI 对话的默认系统人设提示词…"),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                    });
            });

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.add(th.primary_btn("💾 保存到原版配置")).clicked() {
                    match self.pet_chat.dsh.save() {
                        Ok(()) => {
                            self.pet_chat.test_ok = Some(true);
                            self.pet_chat.test_status = "已保存到 dsh-pet-standalone/config.json".into();
                        }
                        Err(e) => {
                            self.pet_chat.test_ok = Some(false);
                            self.pet_chat.test_status = e;
                        }
                    }
                }
                ui.add_space(4.0);
                let testing = self.pet_chat.is_testing();
                let btn_txt = if testing { "测试中…" } else { "⚡ 测试连接" };
                if ui.add_enabled(!testing, th.secondary_btn(btn_txt)).clicked() {
                    let _ = self.pet_chat.dsh.save();
                    self.pet_chat.start_test_connection(ui.ctx().clone(), &self.settings);
                }
                if !self.pet_chat.test_status.is_empty() {
                    ui.add_space(6.0);
                    let (bg, fg) = match self.pet_chat.test_ok {
                        Some(true) => (th.green_soft, th.green),
                        Some(false) => (th.red_soft, th.red),
                        None => (th.sub_bg, th.text_muted),
                    };
                    th.pill(ui, bg, fg, &self.pet_chat.test_status);
                }
            });
        });

        // 3. 深度思考、联网与场景扮演卡片
        ui.add_space(10.0);
        th.card_frame().show(ui, |ui| {
            ui.set_width(inner_w);
            ui.label(egui::RichText::new("深度思考与场景扮演").size(13.5).strong().color(th.text_primary));
            ui.add_space(10.0);

            if let Some(p) = self.pet_chat.dsh.active_mut() {
                egui::Grid::new("pet-chat-thinking-grid")
                    .num_columns(2)
                    .spacing([14.0, 10.0])
                    .min_col_width(96.0)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("深度思考").size(12.5).color(th.text_muted));
                        th.segment_track().show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                for (k, lbl) in [
                                    ("auto", "跟随模型默认"),
                                    ("enabled", "开启深度思考"),
                                    ("disabled", "关闭深度思考"),
                                ] {
                                    let sel = p.thinking == k;
                                    if th.segment_btn(ui, sel, lbl).clicked() && !sel {
                                        p.thinking = k.to_string();
                                        changed = true;
                                    }
                                }
                            });
                        });
                        ui.end_row();

                        ui.label(egui::RichText::new("思考强度").size(12.5).color(th.text_muted));
                        th.segment_track().show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                for (k, lbl) in [("low", "低"), ("high", "高（默认）"), ("max", "最大")] {
                                    let sel = p.reasoning_effort == k;
                                    if th.segment_btn(ui, sel, lbl).clicked() && !sel {
                                        p.reasoning_effort = k.to_string();
                                        changed = true;
                                    }
                                }
                            });
                        });
                        ui.end_row();
                    });
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .checkbox(&mut self.pet_chat.dsh.web_search_enabled, "启用联网搜索")
                    .changed()
                {
                    changed = true;
                }
                ui.add_space(16.0);
                ui.checkbox(&mut self.settings.pet_chat_roleplay_enabled, "启用场景扮演");
            });
            if self.settings.pet_chat_roleplay_enabled {
                ui.add_space(8.0);
                th.input_frame().show(ui, |ui| {
                    ui.add_sized(
                        [ui.available_width(), 54.0],
                        egui::TextEdit::multiline(&mut self.settings.pet_chat_roleplay_scene)
                            .frame(false)
                            .hint_text("输入场景设定…"),
                    );
                });
            }
        });

        // 3.5 语音通话引擎（豆包流式 2.0 / 本地 SenseVoice）卡片
        ui.add_space(10.0);
        if !self.pet_chat.doubao_key_loaded {
            self.pet_chat.doubao_key_loaded = true;
            if let Some(k) = crate::voice_call::load_doubao_api_key() {
                self.pet_chat.doubao_key_present = true;
                self.pet_chat.doubao_key_draft = k;
            }
        }
        th.card_frame().show(ui, |ui| {
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("语音通话引擎").size(13.5).strong().color(th.text_primary));
                ui.add_space(6.0);
                if self.settings.voice_engine == "doubao_duplex" && self.pet_chat.doubao_key_present {
                    th.pill(ui, th.green_soft, th.green, "端到端全双工已就绪");
                } else if self.settings.voice_engine == "doubao" && self.pet_chat.doubao_key_present {
                    th.pill(ui, th.green_soft, th.green, "豆包 2.0 级联已就绪");
                } else if self.settings.voice_engine != "local" {
                    th.pill(ui, th.sub_bg, th.text_muted, "未填 Key（将自动回退本地）");
                } else {
                    th.pill(ui, th.sub_bg, th.text_muted, "本地离线模式");
                }
            });
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(
                    "端到端模式：全双工 ~440ms 自然回应、可随时插话，遇到查文件/写代码/看图自动委托 WorkBuddy / DSH / Antigravity 执行并语音汇报。"
                )
                .size(11.5)
                .color(th.text_muted),
            );
            ui.add_space(10.0);

            egui::Grid::new("pet-chat-voice-engine-grid")
                .num_columns(2)
                .spacing([14.0, 10.0])
                .min_col_width(96.0)
                .show(ui, |ui| {
                    ui.label(egui::RichText::new("语音引擎").size(12.5).color(th.text_muted));
                    th.segment_track().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            for (k, lbl) in [
                                ("doubao_duplex", "豆包端到端实时（推荐）"),
                                ("doubao", "豆包 ASR+TTS 2.0"),
                                ("local", "本地 SenseVoice"),
                            ] {
                                let sel = self.settings.voice_engine == k;
                                if th.segment_btn(ui, sel, lbl).clicked() && !sel {
                                    self.settings.voice_engine = k.to_string();
                                    self.settings.save();
                                }
                            }
                        });
                    });
                    ui.end_row();

                    if self.settings.voice_engine != "local" {
                        ui.label(egui::RichText::new("豆包音色").size(12.5).color(th.text_muted));
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                            for (spk_id, spk_lbl) in crate::voice_call::DOUBAO_SPEAKERS {
                                let sel = self.settings.doubao_tts_speaker == *spk_id;
                                if th.segment_btn(ui, sel, spk_lbl).clicked() && !sel {
                                    self.settings.doubao_tts_speaker = (*spk_id).to_string();
                                    self.settings.save();
                                }
                            }
                        });
                        ui.end_row();

                        ui.label(egui::RichText::new("API Key").size(12.5).color(th.text_muted));
                        ui.horizontal(|ui| {
                            let key_w = (ui.available_width() - 140.0).max(160.0);
                            th.input_frame().show(ui, |ui| {
                                ui.add_sized(
                                    [key_w, 24.0],
                                    egui::TextEdit::singleline(&mut self.pet_chat.doubao_key_draft)
                                        .password(!self.pet_chat.show_doubao_key)
                                        .frame(false)
                                        .hint_text("填入火山引擎豆包语音 API Key（加密存于系统凭据库）"),
                                );
                            });
                            let eye_lbl = if self.pet_chat.show_doubao_key { "隐藏" } else { "显示" };
                            if ui.add(th.secondary_btn(eye_lbl)).clicked() {
                                self.pet_chat.show_doubao_key = !self.pet_chat.show_doubao_key;
                            }
                            if ui.add(th.primary_btn("保存 Key")).clicked() {
                                match crate::voice_call::save_doubao_api_key(&self.pet_chat.doubao_key_draft) {
                                    Ok(()) => {
                                        let has = !self.pet_chat.doubao_key_draft.trim().is_empty();
                                        self.pet_chat.doubao_key_present = has;
                                        self.pet_chat.doubao_key_status = if has {
                                            "已安全保存到 Windows 凭据管理器（下次通话生效）".into()
                                        } else {
                                            "已清除豆包 API Key".into()
                                        };
                                    }
                                    Err(e) => {
                                        self.pet_chat.doubao_key_status = e;
                                    }
                                }
                            }
                        });
                        ui.end_row();
                    }
                });

            if !self.pet_chat.doubao_key_status.is_empty() {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(&self.pet_chat.doubao_key_status)
                        .size(11.5)
                        .color(th.text_muted),
                );
            }
        });

        // 4. 生成参数（高级）卡片
        ui.add_space(10.0);
        th.card_frame().show(ui, |ui| {
            ui.set_width(inner_w);
            egui::CollapsingHeader::new(
                egui::RichText::new("生成参数（高级）").size(13.5).strong().color(th.text_primary),
            )
            .default_open(false)
            .show(ui, |ui| {
                ui.add_space(8.0);
                if let Some(p) = self.pet_chat.dsh.active_mut() {
                    egui::Grid::new("pet-chat-gen-params-grid")
                        .num_columns(2)
                        .spacing([14.0, 8.0])
                        .min_col_width(96.0)
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new("采样温度").size(12.5).color(th.text_muted));
                            if ui.add(egui::Slider::new(&mut p.temperature, 0.0..=2.0).fixed_decimals(2)).changed() {
                                changed = true;
                            }
                            ui.end_row();

                            ui.label(egui::RichText::new("最大长度").size(12.5).color(th.text_muted));
                            if ui.add(egui::Slider::new(&mut p.max_tokens, 256..=16384)).changed() {
                                changed = true;
                            }
                            ui.end_row();

                            ui.label(egui::RichText::new("请求超时").size(12.5).color(th.text_muted));
                            if ui.add(egui::Slider::new(&mut p.timeout, 10..=300).suffix(" 秒")).changed() {
                                changed = true;
                            }
                            ui.end_row();
                        });
                    ui.add_space(6.0);
                    let mut skip_ssl = !p.verify_ssl;
                    if ui.checkbox(&mut skip_ssl, "跳过 SSL 证书验证").changed() {
                        p.verify_ssl = !skip_ssl;
                        changed = true;
                    }
                }
            });
        });

        if changed {
            let _ = self.pet_chat.dsh.save();
        }
        if refresh_agy_models_now {
            self.pet_chat.refresh_antigravity_models(ui.ctx().clone());
        }
    }
}
