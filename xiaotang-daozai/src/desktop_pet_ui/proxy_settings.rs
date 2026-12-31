use super::*;

impl App {
    /// 设置页「代理」：现代化卡片网格布局，1:1 同步原版 dsh_codex 代理功能（连接/模式/测速/节点网格/订阅管理与余量/国内直连/国家优先级）。
    pub(crate) fn clash_proxy_settings_ui(&mut self, ui: &mut egui::Ui) {
        let snap = self.clash.snapshot();
        let dark = ui.visuals().dark_mode;

        let card_bg = if dark {
            Color32::from_rgb(30, 32, 40)
        } else {
            Color32::WHITE
        };
        let card_border = if dark {
            Color32::from_rgb(50, 54, 68)
        } else {
            Color32::from_rgb(228, 232, 240)
        };
        let sub_bg = if dark {
            Color32::from_rgb(38, 41, 52)
        } else {
            Color32::from_rgb(245, 247, 251)
        };
        let sub_border = if dark {
            Color32::from_rgb(56, 61, 76)
        } else {
            Color32::from_rgb(229, 233, 242)
        };
        let text_primary = if dark {
            Color32::from_rgb(238, 242, 248)
        } else {
            Color32::from_rgb(24, 30, 44)
        };
        let text_muted = if dark {
            Color32::from_rgb(148, 160, 180)
        } else {
            Color32::from_rgb(104, 114, 132)
        };
        let accent = Color32::from_rgb(37, 99, 235);
        let accent_soft = if dark {
            Color32::from_rgb(30, 50, 88)
        } else {
            Color32::from_rgb(236, 243, 255)
        };
        let green = Color32::from_rgb(22, 163, 74);
        let green_soft = if dark {
            Color32::from_rgb(20, 54, 36)
        } else {
            Color32::from_rgb(234, 250, 240)
        };
        let red = Color32::from_rgb(220, 38, 38);
        let red_soft = if dark {
            Color32::from_rgb(64, 28, 30)
        } else {
            Color32::from_rgb(254, 240, 240)
        };

        let card_frame = || {
            egui::Frame::new()
                .fill(card_bg)
                .stroke(egui::Stroke::new(1.0_f32, card_border))
                .corner_radius(12.0)
                .inner_margin(egui::Margin::symmetric(16, 14))
        };

        let full_w = ui.available_width().max(360.0);
        ui.add_space(4.0);

        // 1. 顶部状态总览卡片（状态徽章 + 核心指标三宫格 + 模式分段器 + 快速切国家）
        card_frame().show(ui, |ui| {
            ui.set_width((full_w - 34.0).max(320.0));
            ui.horizontal(|ui| {
                // 状态胶囊徽章
                let (badge_bg, badge_fg, badge_txt) = if snap.connected {
                    (green_soft, green, "● 已连接")
                } else {
                    (sub_bg, text_muted, "○ 未连接")
                };
                egui::Frame::new()
                    .fill(badge_bg)
                    .corner_radius(999.0)
                    .inner_margin(egui::Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(badge_txt).size(12.0).strong().color(badge_fg));
                    });
                ui.add_space(4.0);
                ui.label(egui::RichText::new(&snap.status_text).size(12.5).color(text_muted));

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (btn_text, btn_fill, btn_fg) = if snap.busy {
                        ("处理中…", sub_bg, text_muted)
                    } else if snap.connected {
                        ("断开代理", red_soft, red)
                    } else {
                        ("连接代理", accent, Color32::WHITE)
                    };
                    let main_btn = egui::Button::new(egui::RichText::new(btn_text).size(12.5).strong().color(btn_fg))
                        .fill(btn_fill)
                        .stroke(if snap.connected && !snap.busy {
                            egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(220, 38, 38, 70))
                        } else {
                            egui::Stroke::NONE
                        })
                        .corner_radius(8.0)
                        .min_size(egui::vec2(82.0, 28.0));
                    if ui.add_enabled(!snap.busy, main_btn).clicked() {
                        self.clash.toggle(ui.ctx().clone());
                    }

                    let test_lbl = if snap.testing_delays { "测速中…" } else { "⚡ 一键测速" };
                    let sec_btn = |label: &str| {
                        egui::Button::new(egui::RichText::new(label).size(12.0).color(text_primary))
                            .fill(sub_bg)
                            .stroke(egui::Stroke::new(1.0_f32, sub_border))
                            .corner_radius(8.0)
                            .min_size(egui::vec2(0.0, 28.0))
                    };
                    if ui
                        .add_enabled(!snap.testing_delays && !snap.nodes.is_empty(), sec_btn(test_lbl))
                        .clicked()
                    {
                        self.clash.ui.tip_msg.clear();
                        self.clash.test_all_delays(ui.ctx().clone());
                    }
                    let refresh_lbl = if snap.refreshing_nodes { "刷新中…" } else { "↻ 刷新" };
                    if ui.add_enabled(!snap.refreshing_nodes, sec_btn(refresh_lbl)).clicked() {
                        self.clash.ui.tip_msg.clear();
                        self.clash.refresh_nodes(ui.ctx().clone());
                    }
                });
            });

            // 核心指标三宫格（当前线路 / 实时延迟 / 本次流量）
            ui.add_space(12.0);
            let inner_w = ui.available_width();
            let gap = 10.0_f32;
            let tile_w = ((inner_w - gap * 2.0) / 3.0).max(96.0);
            let node_val = if snap.current_node.is_empty() {
                "未选择".to_string()
            } else {
                snap.current_node.clone()
            };
            let (delay_val, delay_col) = if snap.testing_delays {
                ("测速中…".into(), accent)
            } else {
                match snap.delay_ms {
                    Some(0) => ("超时".into(), red),
                    Some(d) if d < 200 => (format!("{d} ms"), green),
                    Some(d) if d < 400 => (format!("{d} ms"), accent),
                    Some(d) if d < 600 => (format!("{d} ms"), Color32::from_rgb(202, 138, 4)),
                    Some(d) => (format!("{d} ms"), red),
                    None => ("待测".into(), text_muted),
                }
            };
            let traffic_val = crate::clash_proxy::format_bytes(snap.session_bytes);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (title, val, col) in [
                    ("当前线路", node_val.as_str(), text_primary),
                    ("当前延迟", delay_val.as_str(), delay_col),
                    ("本次流量", traffic_val.as_str(), accent),
                ] {
                    egui::Frame::new()
                        .fill(sub_bg)
                        .stroke(egui::Stroke::new(1.0_f32, sub_border))
                        .corner_radius(10.0)
                        .inner_margin(egui::Margin::symmetric(12, 9))
                        .show(ui, |ui| {
                            ui.set_width((tile_w - 26.0).max(70.0));
                            ui.label(egui::RichText::new(title).size(11.0).color(text_muted));
                            ui.add_space(2.0);
                            ui.add(
                                egui::Label::new(egui::RichText::new(val).size(13.5).strong().color(col))
                                    .truncate(),
                            );
                        });
                }
            });

            // 代理模式分段器 + 虚拟网卡 TUN 开关
            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("代理模式").size(12.5).color(text_muted));
                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(sub_bg)
                    .stroke(egui::Stroke::new(1.0_f32, sub_border))
                    .corner_radius(9.0)
                    .inner_margin(egui::Margin::same(3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            for (m_key, m_lbl) in [
                                ("rule", "规则 Rule"),
                                ("global", "全局 Global"),
                                ("direct", "直连 Direct"),
                            ] {
                                let sel = snap.mode == m_key;
                                let btn = egui::Button::new(
                                    egui::RichText::new(m_lbl)
                                        .size(12.0)
                                        .strong()
                                        .color(if sel { accent } else { text_muted }),
                                )
                                .fill(if sel { card_bg } else { Color32::TRANSPARENT })
                                .stroke(if sel {
                                    egui::Stroke::new(1.0_f32, card_border)
                                } else {
                                    egui::Stroke::NONE
                                })
                                .corner_radius(7.0)
                                .min_size(egui::vec2(76.0, 24.0));
                                if ui.add(btn).clicked() && !sel {
                                    self.clash.set_mode(m_key, ui.ctx().clone());
                                }
                            }
                        });
                    });

                ui.add_space(10.0);
                let (tun_bg, tun_stroke, tun_fg, tun_txt) = if snap.tun_mode {
                    if snap.connected && snap.tun_active {
                        (
                            green_soft,
                            egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(22, 163, 74, 90)),
                            green,
                            "● 虚拟网卡 TUN 已开启",
                        )
                    } else if snap.connected {
                        (
                            red_soft,
                            egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(220, 38, 38, 90)),
                            red,
                            "○ 虚拟网卡 TUN 未激活 · 点击重试",
                        )
                    } else {
                        (
                            accent_soft,
                            egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(37, 99, 235, 90)),
                            accent,
                            "● 虚拟网卡 TUN（默认开）",
                        )
                    }
                } else {
                    (
                        sub_bg,
                        egui::Stroke::new(1.0_f32, sub_border),
                        text_muted,
                        "○ 虚拟网卡 TUN 已关闭",
                    )
                };
                let tun_btn = egui::Button::new(egui::RichText::new(tun_txt).size(12.0).strong().color(tun_fg))
                    .fill(tun_bg)
                    .stroke(tun_stroke)
                    .corner_radius(9.0)
                    .min_size(egui::vec2(0.0, 28.0));
                if ui
                    .add(tun_btn)
                    .on_hover_text("连接代理时默认开启规则模式与虚拟网卡 TUN 模式（接管终端与非系统代理应用流量；Windows 需管理员权限激活）")
                    .clicked()
                {
                    let retry_tun = snap.connected && snap.tun_mode && !snap.tun_active;
                    self.clash.set_tun_mode(retry_tun || !snap.tun_mode, ui.ctx().clone());
                }
            });

            // 快速切国家胶囊行
            if !snap.country_priority.is_empty() && !snap.nodes.is_empty() {
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("快速切国家").size(12.5).color(text_muted));
                    ui.add_space(2.0);
                    for code in &snap.country_priority {
                        let cname = crate::clash_proxy::country_name(code);
                        let chip = egui::Button::new(
                            egui::RichText::new(format!("{cname} · {code}")).size(11.5).color(text_primary),
                        )
                        .fill(sub_bg)
                        .stroke(egui::Stroke::new(1.0_f32, sub_border))
                        .corner_radius(999.0);
                        if ui.add(chip).clicked() {
                            if !self.clash.switch_country(code, ui.ctx().clone()) {
                                self.clash.ui.tip_msg = format!("当前订阅节点中未找到「{cname}」线路");
                            } else {
                                self.clash.ui.tip_msg.clear();
                            }
                        }
                    }
                });
            }

            let banner_msg = if !self.clash.ui.tip_msg.is_empty() {
                self.clash.ui.tip_msg.as_str()
            } else {
                snap.action_tip.as_str()
            };
            if !banner_msg.is_empty() {
                ui.add_space(8.0);
                egui::Frame::new()
                    .fill(if dark {
                        Color32::from_rgb(56, 42, 22)
                    } else {
                        Color32::from_rgb(255, 247, 235)
                    })
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(banner_msg)
                                .color(Color32::from_rgb(217, 119, 6))
                                .size(11.5),
                        );
                    });
            }
        });

        // 2. 代理节点多列卡片网格（全宽显示、一目了然、点击整张卡片即切换）
        if !snap.nodes.is_empty() {
            ui.add_space(10.0);
            card_frame().show(ui, |ui| {
                ui.set_width((full_w - 34.0).max(320.0));
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("代理节点").size(13.5).strong().color(text_primary));
                    egui::Frame::new()
                        .fill(sub_bg)
                        .corner_radius(999.0)
                        .inner_margin(egui::Margin::symmetric(8, 2))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(format!("{} · {} 个", snap.group, snap.nodes.len()))
                                    .size(11.0)
                                    .color(text_muted),
                            );
                        });
                });
                ui.add_space(8.0);

                let avail_w = ui.available_width();
                let cols: usize = if avail_w >= 540.0 { 3 } else { 2 };
                let col_gap = 8.0_f32;
                let cell_w = ((avail_w - 14.0 - col_gap * (cols as f32 - 1.0)) / cols as f32).max(140.0);

                egui::ScrollArea::vertical()
                    .id_salt("clash-nodes-grid-scroll")
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for row in snap.nodes.chunks(cols) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = col_gap;
                                for node in row {
                                    let selected = *node == snap.current_node;
                                    let delay = snap.node_delays.get(node).copied();
                                    let (bg, stroke) = if selected {
                                        (accent_soft, egui::Stroke::new(1.5_f32, accent))
                                    } else {
                                        (sub_bg, egui::Stroke::new(1.0_f32, sub_border))
                                    };
                                    let resp = egui::Frame::new()
                                        .fill(bg)
                                        .stroke(stroke)
                                        .corner_radius(9.0)
                                        .inner_margin(egui::Margin::symmetric(10, 7))
                                        .show(ui, |ui| {
                                            ui.set_width((cell_w - 22.0).max(110.0));
                                            ui.horizontal(|ui| {
                                                if selected {
                                                    ui.label(egui::RichText::new("●").size(10.0).color(accent));
                                                }
                                                let name_max_w = (cell_w - 86.0).max(60.0);
                                                ui.add_sized(
                                                    [name_max_w, 18.0],
                                                    egui::Label::new(
                                                        egui::RichText::new(node)
                                                            .size(12.0)
                                                            .color(if selected { accent } else { text_primary }),
                                                    )
                                                    .truncate(),
                                                );
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    if let Some(ms) = delay {
                                                        if ms == 0 {
                                                            ui.label(
                                                                egui::RichText::new("超时")
                                                                    .size(11.0)
                                                                    .strong()
                                                                    .color(red),
                                                            );
                                                        } else {
                                                            let col = if ms < 200 {
                                                                green
                                                            } else if ms < 400 {
                                                                accent
                                                            } else if ms < 600 {
                                                                Color32::from_rgb(202, 138, 4)
                                                            } else {
                                                                red
                                                            };
                                                            ui.label(
                                                                egui::RichText::new(format!("{ms}ms"))
                                                                    .size(11.0)
                                                                    .strong()
                                                                    .color(col),
                                                            );
                                                        }
                                                    } else {
                                                        ui.label(egui::RichText::new("--").size(11.0).color(text_muted));
                                                    }
                                                });
                                            });
                                        })
                                        .response
                                        .interact(egui::Sense::click())
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    if resp.clicked() && !selected {
                                        self.clash.select_node(snap.group.clone(), node.clone(), ui.ctx().clone());
                                    }
                                }
                            });
                            ui.add_space(6.0);
                        }
                    });
            });
        }

        // 3. 订阅管理卡片（独立订阅行卡片 + 清晰带边框的添加输入框）
        ui.add_space(10.0);
        card_frame().show(ui, |ui| {
            ui.set_width((full_w - 34.0).max(320.0));
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("订阅管理").size(13.5).strong().color(text_primary));
                ui.label(egui::RichText::new("同步 clash_engine/settings.json").size(11.5).color(text_muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let btn_txt = if snap.checking_allowance {
                        "刷新余量中…"
                    } else {
                        "↻ 刷新剩余流量"
                    };
                    let btn = egui::Button::new(egui::RichText::new(btn_txt).size(12.0).color(text_primary))
                        .fill(sub_bg)
                        .stroke(egui::Stroke::new(1.0_f32, sub_border))
                        .corner_radius(8.0);
                    if ui.add_enabled(!snap.checking_allowance, btn).clicked() {
                        self.clash.refresh_allowances(ui.ctx().clone());
                    }
                });
            });
            ui.add_space(8.0);

            if snap.sources.is_empty() {
                ui.label(egui::RichText::new("暂无订阅，请在下方添加订阅链接或本地 YAML。").color(text_muted).size(12.0));
            } else {
                for (idx, src) in snap.sources.iter().enumerate() {
                    let row_bg = if src.enabled { accent_soft } else { sub_bg };
                    let row_stroke = if src.enabled {
                        egui::Stroke::new(1.2_f32, accent)
                    } else {
                        egui::Stroke::new(1.0_f32, sub_border)
                    };
                    egui::Frame::new()
                        .fill(row_bg)
                        .stroke(row_stroke)
                        .corner_radius(9.0)
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                if ui.radio(src.enabled, "").clicked() && !src.enabled {
                                    self.clash.select_source(idx, ui.ctx().clone());
                                }
                                if self.clash.ui.rename_idx == Some(idx) {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.clash.ui.rename_buf)
                                            .desired_width(180.0),
                                    );
                                    if ui.small_button("确定").clicked() {
                                        let new_n = self.clash.ui.rename_buf.clone();
                                        self.clash.rename_source(idx, &new_n);
                                        self.clash.ui.rename_idx = None;
                                    }
                                    if ui.small_button("取消").clicked() {
                                        self.clash.ui.rename_idx = None;
                                    }
                                } else {
                                    let label = src.display_label();
                                    let lbl_resp = ui
                                        .add(
                                            egui::Label::new(
                                                egui::RichText::new(&label)
                                                    .size(13.0)
                                                    .strong()
                                                    .color(if src.enabled { accent } else { text_primary }),
                                            )
                                            .sense(egui::Sense::click()),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    if lbl_resp.clicked() && !src.enabled {
                                        self.clash.select_source(idx, ui.ctx().clone());
                                    }
                                    if let Some(rem) = snap.allowances.get(&src.url) {
                                        egui::Frame::new()
                                            .fill(green_soft)
                                            .corner_radius(999.0)
                                            .inner_margin(egui::Margin::symmetric(8, 2))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    egui::RichText::new(format!("剩余 {rem}"))
                                                        .size(11.0)
                                                        .strong()
                                                        .color(green),
                                                );
                                            });
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let rm_btn = egui::Button::new(egui::RichText::new("移除").size(11.5).color(red))
                                            .fill(Color32::TRANSPARENT)
                                            .frame(false);
                                        if ui.add(rm_btn).clicked() {
                                            self.clash.remove_source(idx);
                                        }
                                        ui.add_space(4.0);
                                        let rn_btn = egui::Button::new(egui::RichText::new("重命名").size(11.5).color(text_muted))
                                            .fill(Color32::TRANSPARENT)
                                            .frame(false);
                                        if ui.add(rn_btn).clicked() {
                                            self.clash.ui.rename_idx = Some(idx);
                                            self.clash.ui.rename_buf = label;
                                        }
                                    });
                                }
                            });
                        });
                    ui.add_space(6.0);
                }
            }

            // 带清晰边框的全宽输入行
            let input_w = (ui.available_width() - 96.0).max(180.0);
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                egui::Frame::new()
                    .fill(sub_bg)
                    .stroke(egui::Stroke::new(1.0_f32, sub_border))
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.clash.ui.url_input)
                                .frame(false)
                                .desired_width((input_w - 18.0).max(140.0))
                                .hint_text("粘贴 https:// 订阅地址…"),
                        );
                    });
                let add_btn = egui::Button::new(egui::RichText::new("添加链接").size(12.0).color(Color32::WHITE))
                    .fill(accent)
                    .corner_radius(8.0)
                    .min_size(egui::vec2(82.0, 26.0));
                if ui.add(add_btn).clicked() {
                    let u = self.clash.ui.url_input.clone();
                    match self.clash.add_url_source(u) {
                        Ok(()) => {
                            self.clash.ui.url_input.clear();
                            self.clash.ui.tip_msg = "已添加订阅并设为当前启用".into();
                        }
                        Err(e) => self.clash.ui.tip_msg = e,
                    }
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                egui::Frame::new()
                    .fill(sub_bg)
                    .stroke(egui::Stroke::new(1.0_f32, sub_border))
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.clash.ui.yaml_path_input)
                                .frame(false)
                                .desired_width((input_w - 18.0).max(140.0))
                                .hint_text("输入本地 Clash YAML 文件路径…"),
                        );
                    });
                let imp_btn = egui::Button::new(egui::RichText::new("导入 YAML").size(12.0).color(text_primary))
                    .fill(sub_bg)
                    .stroke(egui::Stroke::new(1.0_f32, sub_border))
                    .corner_radius(8.0)
                    .min_size(egui::vec2(82.0, 26.0));
                if ui.add(imp_btn).clicked() {
                    let p = self.clash.ui.yaml_path_input.clone();
                    match self.clash.add_file_source(p) {
                        Ok(()) => {
                            self.clash.ui.yaml_path_input.clear();
                            self.clash.ui.tip_msg = "已导入本地 YAML 订阅".into();
                        }
                        Err(e) => self.clash.ui.tip_msg = e,
                    }
                }
            });
        });

        // 4. 直连放行网段 / IP（绕过系统代理与 TUN 虚拟网卡，支持自定义增删并实时热生效）
        ui.add_space(10.0);
        card_frame().show(ui, |ui| {
            ui.set_width((full_w - 34.0).max(320.0));
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("直连放行网段 / IP").size(13.5).strong().color(text_primary));
                ui.label(
                    egui::RichText::new("绕过系统代理与 TUN 直连（增删实时生效）")
                        .size(11.5)
                        .color(text_muted),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (bg, fg) = if snap.bypass_rules.is_empty() {
                        (sub_bg, text_muted)
                    } else {
                        (green_soft, green)
                    };
                    egui::Frame::new()
                        .fill(bg)
                        .corner_radius(999.0)
                        .inner_margin(egui::Margin::symmetric(9, 2))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(format!("自定义 {} 条", snap.bypass_rules.len()))
                                    .size(11.0)
                                    .strong()
                                    .color(fg),
                            );
                        });
                });
            });
            ui.add_space(8.0);

            // 内置默认放行说明条
            egui::Frame::new()
                .fill(sub_bg)
                .stroke(egui::Stroke::new(1.0_f32, sub_border))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        egui::RichText::new(
                            "已内置放行：本机与常见局域网（127.0.0.0/8、10.0.0.0/8、172.16.0.0/12、192.168.0.0/16）· Tailscale / CGNAT（100.64.0.0/10、fd7a:115c:a1e0::/48、*.ts.net）",
                        )
                        .size(11.5)
                        .color(text_muted),
                    );
                });
            ui.add_space(8.0);

            if snap.bypass_rules.is_empty() {
                ui.label(
                    egui::RichText::new("暂无自定义放行规则，可在下方添加 NAS / 内网 / 异地组网 IP、网段或域名。")
                        .size(12.0)
                        .color(text_muted),
                );
            } else {
                let mut remove_idx: Option<usize> = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    for (idx, rule) in snap.bypass_rules.iter().enumerate() {
                        let kind = crate::clash_proxy::bypass_entry_kind(rule);
                        egui::Frame::new()
                            .fill(sub_bg)
                            .stroke(egui::Stroke::new(1.0_f32, sub_border))
                            .corner_radius(999.0)
                            .inner_margin(egui::Margin::symmetric(8, 4))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    egui::Frame::new()
                                        .fill(accent_soft)
                                        .corner_radius(999.0)
                                        .inner_margin(egui::Margin::symmetric(6, 1))
                                        .show(ui, |ui| {
                                            ui.label(
                                                egui::RichText::new(kind)
                                                    .size(10.0)
                                                    .strong()
                                                    .color(accent),
                                            );
                                        });
                                    ui.label(egui::RichText::new(rule).size(12.0).color(text_primary));
                                    if ui
                                        .add(
                                            egui::Button::new(egui::RichText::new("×").size(12.5).color(text_muted))
                                                .frame(false),
                                        )
                                        .on_hover_text("移除此直连放行规则")
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        remove_idx = Some(idx);
                                    }
                                });
                            });
                    }
                });
                if let Some(idx) = remove_idx {
                    if let Some(removed) = self.clash.remove_bypass_rule(idx, ui.ctx().clone()) {
                        self.clash.ui.bypass_tip = format!(
                            "已移除直连放行：{removed}{}",
                            if snap.connected { "（已实时更新）" } else { "" }
                        );
                        self.clash.ui.bypass_tip_err = false;
                    }
                }
            }

            ui.add_space(8.0);
            let bypass_input_w = (ui.available_width() - 96.0).max(180.0);
            let mut submit_bypass = false;
            ui.horizontal(|ui| {
                egui::Frame::new()
                    .fill(sub_bg)
                    .stroke(egui::Stroke::new(1.0_f32, sub_border))
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.clash.ui.bypass_input)
                                .frame(false)
                                .desired_width((bypass_input_w - 18.0).max(140.0))
                                .hint_text("输入 IP / 网段 / 域名，如 192.168.50.0/24、10.8.0.5、*.nas.local（支持直接粘贴网址）…"),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            submit_bypass = true;
                        }
                    });
                let add_bypass_btn = egui::Button::new(egui::RichText::new("添加放行").size(12.0).color(Color32::WHITE))
                    .fill(accent)
                    .corner_radius(8.0)
                    .min_size(egui::vec2(82.0, 26.0));
                if ui
                    .add(add_bypass_btn)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    submit_bypass = true;
                }
            });
            if submit_bypass {
                let raw = self.clash.ui.bypass_input.clone();
                match self.clash.add_bypass_rules(&raw, ui.ctx().clone()) {
                    Ok(added) => {
                        self.clash.ui.bypass_input.clear();
                        self.clash.ui.bypass_tip = format!(
                            "已添加直连放行：{}{}",
                            added.join("、"),
                            if snap.connected { "（已实时生效）" } else { "（连接代理后生效）" }
                        );
                        self.clash.ui.bypass_tip_err = false;
                    }
                    Err(err) => {
                        self.clash.ui.bypass_tip = err;
                        self.clash.ui.bypass_tip_err = true;
                    }
                }
            }
            if !self.clash.ui.bypass_tip.is_empty() {
                ui.add_space(6.0);
                let (bg, fg) = if self.clash.ui.bypass_tip_err {
                    (red_soft, red)
                } else {
                    (green_soft, green)
                };
                egui::Frame::new()
                    .fill(bg)
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(&self.clash.ui.bypass_tip).size(11.5).color(fg));
                    });
            }
        });

        // 5. 分流规则、紧凑国家优先级标签与可折叠高级路径
        ui.add_space(10.0);
        card_frame().show(ui, |ui| {
            ui.set_width((full_w - 34.0).max(320.0));
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("分流与国家优先级").size(13.5).strong().color(text_primary));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut direct_cn = snap.direct_cn;
                    if ui
                        .checkbox(&mut direct_cn, "国内域名/IP 直连")
                        .on_hover_text("无自带规则的订阅生效")
                        .changed()
                    {
                        self.clash.set_direct_cn(direct_cn);
                    }
                });
            });
            ui.add_space(8.0);

            // 紧凑有序胶囊标签行
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for (idx, code) in snap.country_priority.iter().enumerate() {
                    let cname = crate::clash_proxy::country_name(code);
                    egui::Frame::new()
                        .fill(sub_bg)
                        .stroke(egui::Stroke::new(1.0_f32, sub_border))
                        .corner_radius(999.0)
                        .inner_margin(egui::Margin::symmetric(10, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(egui::RichText::new(format!("{}.", idx + 1)).size(11.0).strong().color(accent));
                                ui.label(egui::RichText::new(format!("{cname} ({code})")).size(12.0).color(text_primary));
                                if idx > 0
                                    && ui
                                        .add(egui::Button::new(egui::RichText::new("◀").size(10.0).color(text_muted)).frame(false))
                                        .on_hover_text("前移")
                                        .clicked()
                                {
                                    self.clash.move_country(idx, -1);
                                }
                                if idx + 1 < snap.country_priority.len()
                                    && ui
                                        .add(egui::Button::new(egui::RichText::new("▶").size(10.0).color(text_muted)).frame(false))
                                        .on_hover_text("后移")
                                        .clicked()
                                {
                                    self.clash.move_country(idx, 1);
                                }
                                if snap.country_priority.len() > 1
                                    && ui
                                        .add(egui::Button::new(egui::RichText::new("×").size(12.0).color(text_muted)).frame(false))
                                        .on_hover_text("移除")
                                        .clicked()
                                {
                                    self.clash.remove_country(idx);
                                }
                            });
                        });
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let sel_name = crate::clash_proxy::country_name(&self.clash.ui.add_country_code);
                egui::ComboBox::from_id_salt("clash-add-country-combo")
                    .width(130.0)
                    .selected_text(format!("{sel_name} ({})", self.clash.ui.add_country_code))
                    .show_ui(ui, |ui| {
                        for &(code, name, _) in crate::clash_proxy::COUNTRY_CATALOG {
                            ui.selectable_value(
                                &mut self.clash.ui.add_country_code,
                                code.to_string(),
                                format!("{name} ({code})"),
                            );
                        }
                    });
                let add_c_btn = egui::Button::new(egui::RichText::new("+ 添加国家").size(12.0).color(text_primary))
                    .fill(sub_bg)
                    .stroke(egui::Stroke::new(1.0_f32, sub_border))
                    .corner_radius(8.0);
                if ui.add(add_c_btn).clicked() {
                    let code = self.clash.ui.add_country_code.clone();
                    self.clash.add_country(&code);
                }
            });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(4.0);
            egui::CollapsingHeader::new(egui::RichText::new("高级：内核目录 (clash_engine)").size(12.0).color(text_muted))
                .default_open(false)
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    egui::Frame::new()
                        .fill(sub_bg)
                        .stroke(egui::Stroke::new(1.0_f32, sub_border))
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut self.settings.clash_engine_dir)
                                    .frame(false)
                                    .desired_width(ui.available_width())
                                    .hint_text("留空自动识别当前项目的 clash_engine"),
                            );
                            if resp.lost_focus() {
                                self.clash.set_custom_dir(&self.settings.clash_engine_dir);
                            }
                        });
                    if let Some(dir) = &snap.engine_dir {
                        ui.add_space(3.0);
                        ui.label(egui::RichText::new(format!("当前路径：{}", dir.display())).color(text_muted).size(11.0));
                        ui.label(egui::RichText::new(format!("代理端口：{}（读取自 data/config.yaml）", snap.port)).color(text_muted).size(11.0));
                    }
                });
        });
    }
}
