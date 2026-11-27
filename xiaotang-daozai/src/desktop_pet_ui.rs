//! 桌宠窗口调度 + 岛仔设置窗内「桌宠 / 代理 / AI 对话」三页原生 egui 界面。

use eframe::egui::{self, Color32};

use crate::app::App;
use crate::desktop_pet::PetAction;

impl App {
    /// 渲染独立透明置顶桌宠窗口，并处理点击/双击/右键动作。
    pub fn desktop_pet_ui(&mut self, ctx: &egui::Context) {
        let proxy_on = self.clash.snapshot().connected;
        let action = self.desktop_pet.show(ctx, &mut self.settings, proxy_on);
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

    /// 渲染独立 AI 对话窗口；收到回复时同步在桌宠气泡展示摘要。
    pub fn pet_chat_ui(&mut self, ctx: &egui::Context) {
        if let Some(reply) = self.pet_chat.show(ctx, &self.settings) {
            let preview: String = reply.chars().take(28).collect();
            let shown = if reply.chars().count() > 28 {
                format!("{preview}…")
            } else {
                preview
            };
            self.desktop_pet.say(shown, 6);
        }
    }

    /// 设置页「桌宠」：开关、角色选择、缩放比例、素材目录与 AI 联动状态。
    pub(crate) fn desktop_pet_settings_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        egui::Frame::group(ui.style())
            .corner_radius(10.0)
            .inner_margin(egui::Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("启用桌面宠物").strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.checkbox(&mut self.settings.desktop_pet_enabled, "");
                    });
                });
                ui.label(egui::RichText::new("透明置顶独立桌宠窗口，支持左键拖拽、单击冒泡互动、双击打开 AI 对话、右键快捷菜单与 CrossPet AI 工作状态自动联动。").weak().size(11.5));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("💬 打开 AI 对话").clicked() {
                        self.pet_chat.open_window();
                    }
                    if ui.button("🎉 让桌宠打招呼").clicked() {
                        self.desktop_pet.say("你好呀！我已经在 Rust 岛仔里运行啦～", 4);
                    }
                });
            });

        ui.add_space(10.0);
        egui::Frame::group(ui.style())
            .corner_radius(10.0)
            .inner_margin(egui::Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.label(egui::RichText::new("角色与缩放").strong());
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("当前角色：");
                    egui::ComboBox::from_id_salt("desktop-pet-char-combo")
                        .selected_text(&self.settings.desktop_pet_character)
                        .show_ui(ui, |ui| {
                            for ch in &self.desktop_pet.characters {
                                let label = if ch.outfit.is_empty() {
                                    format!("{} ({})", ch.name, ch.id)
                                } else {
                                    format!("{} · {} ({})", ch.name, ch.outfit, ch.id)
                                };
                                ui.selectable_value(
                                    &mut self.settings.desktop_pet_character,
                                    ch.id.clone(),
                                    label,
                                );
                            }
                        });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("大小缩放：");
                    ui.add(egui::Slider::new(&mut self.settings.desktop_pet_scale, 50..=200).suffix("%"));
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("角色素材目录：");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.settings.desktop_pet_chars_dir)
                            .hint_text("留空自动识别 dsh_codex/characters"),
                    );
                    if resp.lost_focus() {
                        self.desktop_pet.reload_dir(&self.settings.desktop_pet_chars_dir);
                    }
                });
                if let Some(dir) = &self.desktop_pet.chars_dir {
                    ui.label(
                        egui::RichText::new(format!(
                            "已加载 {} 个角色（{}）",
                            self.desktop_pet.characters.len(),
                            dir.display()
                        ))
                        .weak()
                        .size(11.0),
                    );
                } else {
                    ui.label(
                        egui::RichText::new("未检测到角色目录，请填写 dsh_codex/characters 路径")
                            .color(Color32::from_rgb(240, 140, 60))
                            .size(11.0),
                    );
                }
            });
    }

    /// 设置页「代理」：内置 Clash / mihomo 代理一键开关与节点切换。
    pub(crate) fn clash_proxy_settings_ui(&mut self, ui: &mut egui::Ui) {
        let snap = self.clash.snapshot();
        ui.add_space(4.0);
        egui::Frame::group(ui.style())
            .corner_radius(10.0)
            .inner_margin(egui::Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let dot_color = if snap.connected {
                        Color32::from_rgb(48, 209, 88)
                    } else {
                        Color32::from_rgb(242, 119, 122)
                    };
                    ui.colored_label(dot_color, "●");
                    ui.label(egui::RichText::new(&snap.status_text).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let btn_text = if snap.busy {
                            "处理中…"
                        } else if snap.connected {
                            "断开代理"
                        } else {
                            "连接代理"
                        };
                        if ui.add_enabled(!snap.busy, egui::Button::new(btn_text)).clicked() {
                            self.clash.toggle(ui.ctx().clone());
                        }
                        if ui.button("刷新节点").clicked() {
                            self.clash.refresh_nodes(ui.ctx().clone());
                        }
                    });
                });
                if !snap.current_node.is_empty() {
                    let delay = snap
                        .delay_ms
                        .map(|d| format!("{d} ms"))
                        .unwrap_or_else(|| "待测".into());
                    ui.label(
                        egui::RichText::new(format!("当前线路：{} · 延迟 {}", snap.current_node, delay))
                            .weak()
                            .size(12.0),
                    );
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("clash_engine 目录：");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.settings.clash_engine_dir)
                            .hint_text("留空自动识别 dsh_codex/clash_engine"),
                    );
                    if resp.lost_focus() {
                        self.clash.set_custom_dir(&self.settings.clash_engine_dir);
                    }
                });
                if let Some(dir) = &snap.engine_dir {
                    ui.label(egui::RichText::new(format!("内核路径：{}", dir.display())).weak().size(11.0));
                }
            });

        if !snap.nodes.is_empty() {
            ui.add_space(10.0);
            egui::Frame::group(ui.style())
                .corner_radius(10.0)
                .inner_margin(egui::Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(format!("代理节点（{}）", snap.group)).strong());
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        for node in &snap.nodes {
                            let selected = *node == snap.current_node;
                            if ui.selectable_label(selected, node).clicked() && !selected {
                                self.clash.select_node(snap.group.clone(), node.clone(), ui.ctx().clone());
                            }
                        }
                    });
                });
        }
    }

    /// 设置页「AI 对话」：配置 OpenAI 兼容 / DeepSeek 接口并一键从 dsh_codex 导入。
    pub(crate) fn pet_chat_settings_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        egui::Frame::group(ui.style())
            .corner_radius(10.0)
            .inner_margin(egui::Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("桌宠 AI 对话接口").strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("💬 打开对话窗口").clicked() {
                            self.pet_chat.open_window();
                        }
                        if ui.button("从 dsh_codex 导入").clicked() {
                            if let Some((url, model, key)) = crate::pet_chat::import_from_dsh_codex() {
                                if !url.is_empty() {
                                    self.settings.pet_chat_api_url = url;
                                }
                                if !model.is_empty() {
                                    self.settings.pet_chat_model = model;
                                }
                                if !key.is_empty() {
                                    self.settings.pet_chat_api_key = key;
                                }
                                self.settings.save();
                            }
                        }
                    });
                });
                ui.add_space(8.0);
                egui::Grid::new("pet-chat-cfg-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label("API 地址：");
                    ui.add_sized([300.0, 26.0], egui::TextEdit::singleline(&mut self.settings.pet_chat_api_url));
                    ui.end_row();
                    ui.label("模型名称：");
                    ui.add_sized([300.0, 26.0], egui::TextEdit::singleline(&mut self.settings.pet_chat_model));
                    ui.end_row();
                    ui.label("API Key：");
                    ui.add_sized(
                        [300.0, 26.0],
                        egui::TextEdit::singleline(&mut self.settings.pet_chat_api_key).password(true),
                    );
                    ui.end_row();
                    ui.label("人设提示词：");
                    ui.add_sized([300.0, 56.0], egui::TextEdit::multiline(&mut self.settings.pet_chat_system_prompt));
                    ui.end_row();
                });
            });
    }
}
