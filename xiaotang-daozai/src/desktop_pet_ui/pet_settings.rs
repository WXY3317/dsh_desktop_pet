use super::*;

impl App {
    /// 设置页「桌宠」：现代化全宽卡片布局（开关、AI 换装胶囊、角色与缩放、人格风格）。
    pub(crate) fn desktop_pet_settings_ui(&mut self, ui: &mut egui::Ui) {
        let th = SettingsUiTheme::from_ui(ui);
        let full_w = ui.available_width().max(360.0);
        let inner_w = (full_w - 34.0).max(320.0);
        ui.add_space(4.0);

        // 1. 顶部总览与快捷控制卡片
        th.card_frame().show(ui, |ui| {
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                let (badge_bg, badge_fg, badge_txt) = if self.settings.desktop_pet_enabled {
                    (th.green_soft, th.green, "● 运行中")
                } else {
                    (th.sub_bg, th.text_muted, "● 已关闭")
                };
                th.pill(ui, badge_bg, badge_fg, badge_txt);
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(format!("桌宠 · {}", self.settings.resolved_pet_name()))
                        .size(13.5)
                        .strong()
                        .color(th.text_primary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(th.primary_btn("💬 打开 AI 对话")).clicked() {
                        self.pet_chat.open_window();
                    }
                    ui.add_space(4.0);
                    if ui.add(th.secondary_btn("🎉 打招呼")).clicked() {
                        self.desktop_pet.say("你好呀！我已经在 Rust 岛仔里运行啦～", 4);
                    }
                });
            });

            ui.add_space(12.0);
            // 开关行 1：启用桌面宠物
            th.sub_row_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new("启用桌面宠物").size(13.0).strong().color(th.text_primary));
                        ui.label(
                            egui::RichText::new("透明置顶独立桌宠窗口，支持左键拖拽甩飞、单击冒泡互动、双击打开 AI 对话。")
                                .size(11.5)
                                .color(th.text_muted),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.checkbox(&mut self.settings.desktop_pet_enabled, "");
                    });
                });
            });

            ui.add_space(8.0);
            // 开关行 2：CrossPet 自动换装
            th.sub_row_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new("根据 AI 对话自动换装 (CrossPet)")
                                .size(13.0)
                                .strong()
                                .color(th.text_primary),
                        );
                        ui.label(
                            egui::RichText::new("与 Claude / Gemini / GPT / DeepSeek / Qwen 对话时自动切换立绘与姿态，空闲恢复默认。")
                                .size(11.5)
                                .color(th.text_muted),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.checkbox(&mut self.settings.desktop_pet_ai_costume, "");
                    });
                });
            });
        });

        // 2. AI 换装 / 试穿卡片
        if !self.desktop_pet.costumes.is_empty() {
            ui.add_space(10.0);
            let cur_manual = self.desktop_pet.manual_costume_id().map(str::to_string);
            let is_auto = self.settings.desktop_pet_ai_costume && cur_manual.is_none();
            let costumes_snap: Vec<(String, String)> = self
                .desktop_pet
                .costumes
                .iter()
                .map(|c| (c.id.clone(), c.name.clone()))
                .collect();

            th.card_frame().show(ui, |ui| {
                ui.set_width(inner_w);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("👗 AI 换装 / 试穿").size(13.5).strong().color(th.text_primary));
                    let status_lbl = if let Some(ref cid) = cur_manual {
                        format!("试穿中 · {cid}")
                    } else if is_auto {
                        "自动跟随 AI".into()
                    } else {
                        "默认装扮".into()
                    };
                    th.pill(
                        ui,
                        if cur_manual.is_some() || is_auto { th.accent_soft } else { th.sub_bg },
                        if cur_manual.is_some() || is_auto { th.accent } else { th.text_muted },
                        &status_lbl,
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(th.secondary_btn("🐟 恢复默认")).clicked() {
                            self.desktop_pet.clear_costume();
                            self.desktop_pet.say("肥鱼回来啦～", 3);
                        }
                        ui.add_space(4.0);
                        let auto_btn = if is_auto {
                            egui::Button::new(egui::RichText::new("✨ 自动跟随 AI").size(12.0).strong().color(th.accent))
                                .fill(th.accent_soft)
                                .stroke(egui::Stroke::new(1.0_f32, th.accent))
                                .corner_radius(8.0)
                        } else {
                            th.secondary_btn("✨ 自动跟随 AI")
                        };
                        if ui.add(auto_btn).clicked() {
                            self.settings.desktop_pet_ai_costume = true;
                            self.settings.save();
                            self.desktop_pet.clear_costume();
                            self.desktop_pet.say("已开启 AI 对话自动换装～", 3);
                        }
                    });
                });

                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(7.0, 7.0);
                    for (cid, cname) in costumes_snap {
                        let sel = cur_manual.as_deref() == Some(cid.as_str());
                        let label = if cname.eq_ignore_ascii_case(&cid) {
                            cname
                        } else if let Some(suffix) = cid.strip_prefix(&format!("{}-", cname.to_lowercase())) {
                            format!("{cname} · {suffix}")
                        } else {
                            format!("{cname} · {cid}")
                        };
                        let chip = egui::Button::new(
                            egui::RichText::new(label)
                                .size(12.0)
                                .color(if sel { th.accent } else { th.text_primary }),
                        )
                        .fill(if sel { th.accent_soft } else { th.sub_bg })
                        .stroke(egui::Stroke::new(
                            if sel { 1.2_f32 } else { 1.0_f32 },
                            if sel { th.accent } else { th.sub_border },
                        ))
                        .corner_radius(999.0)
                        .min_size(egui::vec2(0.0, 28.0));
                        if ui.add(chip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            self.desktop_pet.try_costume(&cid);
                        }
                    }
                });
            });
        }

        // 3. 角色与外观卡片
        ui.add_space(10.0);
        th.card_frame().show(ui, |ui| {
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("角色与外观").size(13.5).strong().color(th.text_primary));
                if let Some(dir) = &self.desktop_pet.chars_dir {
                    th.pill(
                        ui,
                        th.sub_bg,
                        th.text_muted,
                        &format!("已加载 {} 个角色", self.desktop_pet.characters.len()),
                    );
                    let _ = dir;
                }
            });
            ui.add_space(10.0);

            egui::Grid::new("desktop-pet-appearance-grid")
                .num_columns(2)
                .spacing([14.0, 10.0])
                .min_col_width(84.0)
                .show(ui, |ui| {
                    ui.label(egui::RichText::new("当前角色").size(12.5).color(th.text_muted));
                    ui.horizontal(|ui| {
                        let cur_display = self.settings.resolved_pet_name();
                        if self.desktop_pet.characters.len() > 1 {
                            egui::ComboBox::from_id_salt("desktop-pet-char-combo")
                                .width(110.0)
                                .selected_text(cur_display)
                                .show_ui(ui, |ui| {
                                    for ch in &self.desktop_pet.characters {
                                        let label = if ch.id == self.settings.desktop_pet_character {
                                            self.settings.resolved_pet_name()
                                        } else {
                                            ch.name.clone()
                                        };
                                        ui.selectable_value(
                                            &mut self.settings.desktop_pet_character,
                                            ch.id.clone(),
                                            label,
                                        );
                                    }
                                });
                        }
                        th.input_frame().show(ui, |ui| {
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut self.settings.desktop_pet_name)
                                    .frame(false)
                                    .desired_width(180.0)
                                    .hint_text("输入自定义角色名"),
                            );
                            if resp.lost_focus() {
                                self.settings.desktop_pet_name = self
                                    .settings
                                    .desktop_pet_name
                                    .trim()
                                    .chars()
                                    .take(32)
                                    .collect();
                                self.settings.save();
                            }
                        });
                        if ui.add(th.secondary_btn("恢复默认")).clicked() {
                            self.settings.desktop_pet_name = "深深".into();
                            self.settings.save();
                        }
                    });
                    ui.end_row();

                    ui.label(egui::RichText::new("大小缩放").size(12.5).color(th.text_muted));
                    ui.horizontal(|ui| {
                        ui.add(egui::Slider::new(&mut self.settings.desktop_pet_scale, 50..=200).suffix("%"));
                        ui.add_space(6.0);
                        for pct in [75u32, 100, 125, 150] {
                            let active = self.settings.desktop_pet_scale == pct;
                            let btn = egui::Button::new(
                                egui::RichText::new(format!("{pct}%"))
                                    .size(11.0)
                                    .color(if active { th.accent } else { th.text_muted }),
                            )
                            .fill(if active { th.accent_soft } else { th.sub_bg })
                            .stroke(egui::Stroke::new(
                                1.0_f32,
                                if active { th.accent } else { th.sub_border },
                            ))
                            .corner_radius(999.0);
                            if ui.add(btn).clicked() {
                                self.settings.desktop_pet_scale = pct;
                            }
                        }
                    });
                    ui.end_row();
                });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(4.0);
            let dir_missing = self.desktop_pet.chars_dir.is_none();
            egui::CollapsingHeader::new(
                egui::RichText::new("高级：角色素材目录").size(12.0).color(th.text_muted),
            )
            .default_open(dir_missing)
            .show(ui, |ui| {
                ui.add_space(4.0);
                th.input_frame().show(ui, |ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.settings.desktop_pet_chars_dir)
                            .frame(false)
                            .desired_width(ui.available_width())
                            .hint_text("留空自动识别 dsh_codex/characters"),
                    );
                    if resp.lost_focus() {
                        self.desktop_pet.reload_dir(&self.settings.desktop_pet_chars_dir);
                    }
                });
                ui.add_space(4.0);
                if let Some(dir) = &self.desktop_pet.chars_dir {
                    ui.label(
                        egui::RichText::new(format!("当前路径：{}", dir.display()))
                            .color(th.text_muted)
                            .size(11.0),
                    );
                } else {
                    ui.label(
                        egui::RichText::new("未检测到角色目录，请填写 dsh_codex/characters 路径")
                            .color(th.amber)
                            .size(11.5),
                    );
                }
            });
        });

        // 4. 人格特征与表达风格卡片
        ui.add_space(10.0);
        self.pet_chat.dsh.ensure_loaded();
        th.card_frame().show(ui, |ui| {
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("人格特征与表达风格").size(13.5).strong().color(th.text_primary));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    th.segment_track().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            for (mode_key, mode_lbl) in [
                                ("whale_maid", "鲸鱼娘女仆模式"),
                                ("legacy", "默认模式"),
                            ] {
                                let sel = self.pet_chat.dsh.dialogue_mode == mode_key;
                                if th.segment_btn(ui, sel, mode_lbl).clicked() && !sel {
                                    self.pet_chat.dsh.dialogue_mode = mode_key.to_string();
                                    self.desktop_pet.set_dialogue_mode(mode_key);
                                    let _ = self.pet_chat.dsh.save();
                                }
                            }
                        });
                    });
                });
            });
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new("鲸鱼娘女仆模式：傲娇又贴心的深海小鲸鱼女仆（称呼「主人」、爱吃白米饭、夸聪明可以不许说胖），同步作用于桌宠气泡台词与 AI 对话人格。")
                    .color(th.text_muted)
                    .size(12.0),
            );
            ui.add_space(10.0);
            let persona_btn = egui::Button::new(
                egui::RichText::new("✨ 一键写入鲸鱼娘女仆完整 AI 对话人设")
                    .size(12.5)
                    .strong()
                    .color(th.accent),
            )
            .fill(th.accent_soft)
            .stroke(egui::Stroke::new(1.0_f32, th.accent))
            .corner_radius(8.0)
            .min_size(egui::vec2(0.0, 30.0));
            if ui.add(persona_btn).clicked() {
                let pet_name = self.settings.resolved_pet_name();
                self.pet_chat.dsh.dialogue_mode = "whale_maid".into();
                self.pet_chat.dsh.default_system_prompt = format!(
                    "你的名字叫「{pet_name}」。\n{}",
                    crate::pet_chat::WHALE_MAID_PERSONA_PROMPT
                );
                self.desktop_pet.set_dialogue_mode("whale_maid");
                let _ = self.pet_chat.dsh.save();
                self.desktop_pet.say("哼，人家的新人设已经生效啦～主人快找我聊天嘛！", 4);
            }
        });
    }
}
