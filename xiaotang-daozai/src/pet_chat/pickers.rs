use eframe::egui::{self, Color32, Pos2, Vec2};

use super::config::{
    WORKBUDDY_MODEL_PRESETS, DSH_MODEL_PRESETS, ANTIGRAVITY_MODEL_PRESETS,
    antigravity_model_display_label, dsh_model_display_label,
};
use super::dsh_worker::normalize_dsh_sdk_model;
use super::PetChatWindow;
use super::tool_status::truncate_single_line;
use super::widgets::{draw_ghost_dropdown_trigger, draw_popup_option, draw_workbuddy_model_option};
use super::workbuddy_models::read_cached_workbuddy_models;

impl PetChatWindow {
    /// 左侧栏底部：点击直接切换已保存的 API / Agent 配置。
    pub(super) fn draw_sidebar_provider_picker(
        &mut self,
        ui: &mut egui::Ui,
        busy: bool,
        dark: bool,
        text_primary: Color32,
        text_secondary: Color32,
        hover_bg: Color32,
    ) {
        let popup_id = ui.make_persistent_id("pet-chat-sidebar-provider-popup");
        let is_open = ui.memory(|m| m.is_popup_open(popup_id));
        let active_id = self.dsh.active_provider_id.clone();
        let active_prof = self.dsh.active().cloned().unwrap_or_default();
        let model_lbl = if active_prof.backend == "dsh" {
            dsh_model_display_label(active_prof.effective_model())
        } else if active_prof.backend == "antigravity" {
            antigravity_model_display_label(
                active_prof.effective_model(),
                &self.dsh.antigravity_models,
            )
        } else {
            active_prof.effective_model().to_string()
        };
        let name_trimmed = active_prof.name.trim();
        let name_lower = name_trimmed.to_ascii_lowercase();
        let backend_mismatch = (active_prof.backend == "workbuddy"
            && (name_lower.contains("dsh") || name_lower.contains("antigravity")))
            || (active_prof.backend == "dsh"
                && (name_lower.contains("workbuddy") || name_lower.contains("antigravity")))
            || (active_prof.backend == "antigravity"
                && (name_lower.contains("workbuddy") || name_lower.contains("dsh")));
        let status_txt = if !name_trimmed.is_empty() && name_trimmed != active_prof.backend_label() {
            if backend_mismatch {
                format!("{} ({}) · {}", name_trimmed, active_prof.backend_label(), model_lbl)
            } else {
                format!("{} · {}", name_trimmed, model_lbl)
            }
        } else {
            format!("{} · {}", active_prof.backend_label(), model_lbl)
        };

        let dot = if busy {
            Color32::from_rgb(245, 158, 11)
        } else {
            Color32::from_rgb(34, 197, 94)
        };
        let avail_w = ui.available_width().max(120.0);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(avail_w, 28.0), egui::Sense::click());
        let resp = resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("点击切换已保存的 API / Agent 配置");
        if resp.hovered() || is_open {
            ui.painter().rect_filled(rect, 7.0, hover_bg);
        }
        let painter = ui.painter();
        painter.circle_filled(Pos2::new(rect.left() + 9.0, rect.center().y), 3.2, dot);
        let text_left = rect.left() + 19.0;
        let chevron_x = rect.right() - 10.0;
        let max_text_w = (chevron_x - text_left - 8.0).max(20.0);
        let mut job = egui::text::LayoutJob::single_section(
            status_txt,
            egui::TextFormat {
                font_id: egui::FontId::proportional(11.5),
                color: if resp.hovered() || is_open {
                    text_primary
                } else {
                    text_secondary
                },
                ..Default::default()
            },
        );
        job.wrap = egui::text::TextWrapping {
            max_width: max_text_w,
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('…'),
        };
        let galley = painter.layout_job(job);
        painter.galley(
            Pos2::new(text_left, rect.center().y - galley.size().y * 0.5),
            galley,
            text_secondary,
        );
        // 右侧小上下箭头指示可切换
        let arrow_col = if resp.hovered() || is_open {
            text_primary
        } else {
            text_secondary
        };
        let cy = rect.center().y;
        painter.line_segment(
            [Pos2::new(chevron_x - 3.0, cy + 1.2), Pos2::new(chevron_x, cy - 1.8)],
            egui::Stroke::new(1.2_f32, arrow_col),
        );
        painter.line_segment(
            [Pos2::new(chevron_x, cy - 1.8), Pos2::new(chevron_x + 3.0, cy + 1.2)],
            egui::Stroke::new(1.2_f32, arrow_col),
        );

        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup_id));
        }

        let providers: Vec<(String, String, String)> = self
            .dsh
            .providers
            .iter()
            .map(|p| {
                let title = if p.name.trim().is_empty() {
                    p.id.clone()
                } else {
                    p.name.trim().to_string()
                };
                let model_disp = if p.backend == "antigravity" {
                    antigravity_model_display_label(
                        p.effective_model(),
                        &self.dsh.antigravity_models,
                    )
                } else if p.backend == "dsh" {
                    dsh_model_display_label(p.effective_model())
                } else {
                    p.effective_model().to_string()
                };
                let subtitle = format!("{} · {}", p.backend_label(), model_disp);
                (p.id.clone(), title, subtitle)
            })
            .collect();

        let mut chosen: Option<String> = None;
        egui::popup_above_or_below_widget(
            ui,
            popup_id,
            &resp,
            egui::AboveOrBelow::Above,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.set_min_width(210.0);
                ui.label(egui::RichText::new("切换已保存的 API").size(11.0).weak());
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    for (pid, title, subtitle) in &providers {
                        let sel = active_id == *pid;
                        let item_bg = if sel {
                            if dark {
                                Color32::from_rgb(36, 46, 68)
                            } else {
                                Color32::from_rgb(238, 244, 255)
                            }
                        } else {
                            Color32::TRANSPARENT
                        };
                        let item_resp = egui::Frame::new()
                            .fill(item_bg)
                            .corner_radius(7.0)
                            .inner_margin(egui::Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(title)
                                                .size(12.0)
                                                .strong()
                                                .color(text_primary),
                                        );
                                        if sel {
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        egui::RichText::new("✓")
                                                            .size(12.0)
                                                            .strong()
                                                            .color(Color32::from_rgb(59, 130, 246)),
                                                    );
                                                },
                                            );
                                        }
                                    });
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(subtitle)
                                                .size(10.5)
                                                .color(text_secondary),
                                        )
                                        .truncate(),
                                    );
                                });
                            })
                            .response
                            .interact(egui::Sense::click())
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if item_resp.clicked() {
                            chosen = Some(pid.clone());
                            ui.memory_mut(|m| m.close_popup());
                        }
                        ui.add_space(2.0);
                    }
                });
            },
        );

        if let Some(pid) = chosen {
            if self.dsh.active_provider_id != pid {
                self.dsh.active_provider_id = pid;
                self.test_status.clear();
                self.test_ok = None;
                let _ = self.dsh.save();
            }
        }
    }

    /// 输入框左下角内联权限切换菜单（参考 Codex / DeepSeek Harness / WorkBuddy）。
    pub(super) fn draw_inline_permission_picker(
        &mut self,
        ui: &mut egui::Ui,
        dark: bool,
        text_primary: Color32,
        text_secondary: Color32,
    ) {
        let cur_mode = self
            .dsh
            .active()
            .map(|p| p.dsh_permission_mode.as_str())
            .unwrap_or("workspace-write")
            .to_string();

        let (label, fg) = match cur_mode.as_str() {
            "read-only" => ("仅可查看", text_secondary),
            "danger-full-access" => (
                "完全访问",
                if dark {
                    Color32::from_rgb(245, 166, 72)
                } else {
                    Color32::from_rgb(194, 106, 26)
                },
            ),
            _ => ("工作区内修改", text_secondary),
        };

        let popup_id = ui.make_persistent_id("pet-chat-inline-perm-popup");
        let hover_bg = if dark {
            Color32::from_rgb(38, 44, 58)
        } else {
            Color32::from_rgb(242, 244, 248)
        };
        let resp = draw_ghost_dropdown_trigger(ui, label, fg, hover_bg, "切换 Agent 执行权限模式");
        if resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup_id));
        }

        let mut chosen: Option<&str> = None;
        egui::popup_above_or_below_widget(
            ui,
            popup_id,
            &resp,
            egui::AboveOrBelow::Above,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.set_min_width(210.0);
                ui.label(egui::RichText::new("执行权限").size(11.0).weak());
                ui.add_space(4.0);
                for (pm, title, desc) in [
                    ("read-only", "仅可查看 (plan)", "只读规划与分析，不修改文件"),
                    ("workspace-write", "工作区内修改", "允许读写当前工作区文件与命令"),
                    ("danger-full-access", "完全访问", "允许访问本机任意目录与命令"),
                ] {
                    let sel = cur_mode == pm;
                    let item_bg = if sel {
                        if dark {
                            Color32::from_rgb(36, 46, 68)
                        } else {
                            Color32::from_rgb(238, 244, 255)
                        }
                    } else {
                        Color32::TRANSPARENT
                    };
                    let item_resp = egui::Frame::new()
                        .fill(item_bg)
                        .corner_radius(7.0)
                        .inner_margin(egui::Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    let title_col = if pm == "danger-full-access" {
                                        if dark {
                                            Color32::from_rgb(245, 166, 72)
                                        } else {
                                            Color32::from_rgb(194, 106, 26)
                                        }
                                    } else {
                                        text_primary
                                    };
                                    ui.label(egui::RichText::new(title).size(12.0).strong().color(title_col));
                                    if sel {
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.label(
                                                egui::RichText::new("✓")
                                                    .size(12.0)
                                                    .strong()
                                                    .color(Color32::from_rgb(59, 130, 246)),
                                            );
                                        });
                                    }
                                });
                                ui.label(egui::RichText::new(desc).size(10.5).color(text_secondary));
                            });
                        })
                        .response
                        .interact(egui::Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if item_resp.clicked() {
                        chosen = Some(pm);
                        ui.memory_mut(|m| m.close_popup());
                    }
                    ui.add_space(2.0);
                }
            },
        );

        if let Some(pm) = chosen {
            if let Some(p) = self.dsh.active_mut() {
                p.dsh_permission_mode = pm.to_string();
            }
            let _ = self.dsh.save();
        }
    }

    /// 输入框右下角无边框轻量模型选择菜单（支持滚动、消耗速率与优惠徽章展示）。
    pub(super) fn draw_inline_model_picker(
        &mut self,
        ui: &mut egui::Ui,
        current_model: &str,
        dark: bool,
        text_primary: Color32,
        text_secondary: Color32,
    ) {
        let active_backend = self
            .dsh
            .active()
            .map(|p| p.backend.as_str())
            .unwrap_or("openai")
            .to_string();
        let is_wb = active_backend == "workbuddy";
        let is_dsh = active_backend == "dsh";
        let is_agy = active_backend == "antigravity";
        let mut chosen_model: Option<String> = None;
        let mut refresh_agy_now = false;

        let popup_id = ui.make_persistent_id("pet-chat-inline-model-popup");
        let hover_bg = if dark {
            Color32::from_rgb(38, 44, 58)
        } else {
            Color32::from_rgb(242, 244, 248)
        };
        let trigger_label = if is_wb {
            if let Some(m) = self.dsh.workbuddy_models.iter().find(|m| m.id == current_model) {
                if m.credits.is_empty() {
                    m.name.clone()
                } else {
                    format!("{} · {}", m.name, m.credits)
                }
            } else {
                current_model.to_string()
            }
        } else if is_dsh {
            dsh_model_display_label(current_model)
        } else if is_agy {
            antigravity_model_display_label(current_model, &self.dsh.antigravity_models)
        } else {
            current_model.to_string()
        };
        let resp =
            draw_ghost_dropdown_trigger(ui, &trigger_label, text_secondary, hover_bg, "切换当前模型");
        if resp.clicked() {
            let opening = !ui.memory(|m| m.is_popup_open(popup_id));
            if is_wb && opening {
                let refreshed = read_cached_workbuddy_models();
                if !refreshed.is_empty() {
                    self.dsh.workbuddy_models = refreshed;
                }
            } else if is_agy && opening && self.dsh.antigravity_models.is_empty() && !self.agy_models_loading {
                refresh_agy_now = true;
            }
            ui.memory_mut(|m| m.toggle_popup(popup_id));
        }

        let wb_models = self.dsh.workbuddy_models.clone();
        let agy_models = self.dsh.antigravity_models.clone();
        let agy_loading = self.agy_models_loading;
        let agy_err = self.agy_models_error.clone();
        let max_popup_h = (ui.ctx().screen_rect().height() * 0.56).clamp(180.0, 340.0);

        egui::popup_above_or_below_widget(
            ui,
            popup_id,
            &resp,
            egui::AboveOrBelow::Above,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                if is_wb {
                    ui.set_min_width(304.0);
                    ui.set_max_width(336.0);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("WorkBuddy 模型").weak().size(11.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(22.0);
                            ui.label(egui::RichText::new("消耗速率").weak().size(11.0));
                        });
                    });
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("pet-chat-inline-model-scroll")
                        .max_height(max_popup_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            if !wb_models.is_empty() {
                                let mut prev_smart = false;
                                for (idx, m) in wb_models.iter().enumerate() {
                                    if idx > 0 && prev_smart && !m.is_smart_tier {
                                        ui.add_space(3.0);
                                        ui.separator();
                                        ui.add_space(3.0);
                                    }
                                    prev_smart = m.is_smart_tier;
                                    let sel = current_model == m.id;
                                    if draw_workbuddy_model_option(
                                        ui,
                                        m,
                                        sel,
                                        dark,
                                        text_primary,
                                        text_secondary,
                                    ) {
                                        chosen_model = Some(m.id.clone());
                                        ui.memory_mut(|mem| mem.close_popup());
                                    }
                                }
                            } else {
                                for &m in WORKBUDDY_MODEL_PRESETS {
                                    if draw_popup_option(
                                        ui,
                                        m,
                                        current_model == m,
                                        dark,
                                        text_primary,
                                    ) {
                                        chosen_model = Some(m.to_string());
                                        ui.memory_mut(|mem| mem.close_popup());
                                    }
                                }
                            }
                        });
                } else if is_dsh {
                    ui.set_min_width(240.0);
                    ui.label(egui::RichText::new("DSH 模型（DeepSeek Harness）").weak().size(11.0));
                    ui.add_space(4.0);
                    let cur_norm = normalize_dsh_sdk_model(current_model);
                    for &(id, label) in DSH_MODEL_PRESETS {
                        if draw_popup_option(ui, label, cur_norm == id, dark, text_primary) {
                            chosen_model = Some(id.to_string());
                            ui.memory_mut(|mem| mem.close_popup());
                        }
                    }
                } else if is_agy {
                    ui.set_min_width(260.0);
                    ui.set_max_width(310.0);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Antigravity 模型").weak().size(11.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let lbl = if agy_loading { "刷新中…" } else { "↻ 刷新" };
                            let btn = egui::Button::new(
                                egui::RichText::new(lbl).size(10.5).color(text_secondary),
                            )
                            .fill(Color32::TRANSPARENT)
                            .stroke(egui::Stroke::NONE);
                            if ui
                                .add_enabled(!agy_loading, btn)
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                refresh_agy_now = true;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("pet-chat-inline-agy-model-scroll")
                        .max_height(max_popup_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            let auto_sel = current_model.trim().is_empty()
                                || current_model.eq_ignore_ascii_case("auto");
                            if draw_popup_option(
                                ui,
                                "跟随 CLI 默认 (auto)",
                                auto_sel,
                                dark,
                                text_primary,
                            ) {
                                chosen_model = Some("auto".into());
                                ui.memory_mut(|mem| mem.close_popup());
                            }
                            if !agy_models.is_empty() {
                                ui.add_space(3.0);
                                ui.separator();
                                ui.add_space(3.0);
                                for m in &agy_models {
                                    if draw_popup_option(
                                        ui,
                                        &m.name,
                                        current_model == m.id,
                                        dark,
                                        text_primary,
                                    ) {
                                        chosen_model = Some(m.id.clone());
                                        ui.memory_mut(|mem| mem.close_popup());
                                    }
                                }
                            } else {
                                ui.add_space(3.0);
                                ui.separator();
                                ui.add_space(3.0);
                                for &(id, label) in ANTIGRAVITY_MODEL_PRESETS.iter().skip(1) {
                                    if draw_popup_option(
                                        ui,
                                        label,
                                        current_model == id,
                                        dark,
                                        text_primary,
                                    ) {
                                        chosen_model = Some(id.to_string());
                                        ui.memory_mut(|mem| mem.close_popup());
                                    }
                                }
                            }
                        });
                    if let Some(ref err) = agy_err {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(truncate_single_line(err, 42))
                                .size(10.5)
                                .color(Color32::from_rgb(217, 119, 6)),
                        );
                    }
                } else {
                    ui.set_min_width(210.0);
                    ui.label(egui::RichText::new("OpenAI 兼容模型").weak().size(11.0));
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("pet-chat-inline-model-scroll")
                        .max_height(max_popup_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for m in [
                                "deepseek-chat",
                                "deepseek-reasoner",
                                "gpt-4o-mini",
                                "claude-sonnet-4-20250514",
                                "gemini-2.5-flash",
                            ] {
                                if draw_popup_option(
                                    ui,
                                    m,
                                    current_model == m,
                                    dark,
                                    text_primary,
                                ) {
                                    chosen_model = Some(m.to_string());
                                    ui.memory_mut(|mem| mem.close_popup());
                                }
                            }
                        });
                }
            },
        );

        if refresh_agy_now {
            self.refresh_antigravity_models(ui.ctx().clone());
        }
        if let Some(m) = chosen_model {
            if let Some(p) = self.dsh.active_mut() {
                if p.backend == "workbuddy" {
                    p.workbuddy_model = m;
                } else if p.backend == "antigravity" {
                    p.antigravity_model = m;
                } else {
                    p.model = m;
                }
            }
            let _ = self.dsh.save();
        }
    }
}
