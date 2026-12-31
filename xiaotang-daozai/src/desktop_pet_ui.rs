//! 桌宠窗口调度 + 岛仔设置窗内「桌宠 / 代理 / AI 对话」三页原生 egui 界面。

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

    /// 根据当前国家选项行数动态返回灵动岛「代理」页高度，确保底部与翻页圆点不重叠。
    pub(crate) fn proxy_page_height(&self) -> f32 {
        let snap = self.clash.snapshot();
        let countries = crate::clash_proxy::available_countries(&snap.nodes, &snap.country_priority);
        let n = if countries.is_empty() {
            snap.country_priority.len()
        } else {
            countries.len()
        };
        // 主状态卡片 + 订阅切换栏 + 「自动优选」与国家列表（每行最多 5 个，<= 4 个国家单行，> 4 个国家双行）
        if n <= 4 { 194.0 } else { 224.0 }
    }

    /// 灵动岛「代理」页面：呼吸状态灯、当前节点与延迟、实时上下行网速与本次流量、一键测速优选、国家自由切换。
    pub(crate) fn page_proxy(&mut self, c: &crate::paint::Card) {
        use crate::paint::H;
        use crate::theme::{self, W};

        let snap = self.clash.snapshot();
        let ctx = c.ui.ctx().clone();
        // 保持呼吸灯与实时网速顺滑刷新
        ctx.request_repaint_after(std::time::Duration::from_millis(65));

        // 1. 主状态与网速卡片（避开顶栏时钟/频谱与左右翻页箭头：x: 38..381, y: 40..104）
        c.fill(38.0, 40.0, 343.0, 64.0, 14.0, Color32::from_white_alpha(15));
        c.stroke(38.0, 40.0, 343.0, 64.0, 14.0, 1.0, Color32::from_white_alpha(26));

        // 呼吸状态指示灯（已连接=绿色呼吸，未连接=红色呼吸）
        let breath = 0.5_f32 + 0.5_f32 * ((self.t as f32) * 2.6).sin();
        let (led_r, led_g, led_b) = if snap.connected {
            (48u8, 209u8, 88u8)
        } else {
            (239u8, 68u8, 68u8)
        };
        c.circle(
            52.0,
            58.0,
            4.6 + 2.0 * breath,
            Color32::from_rgba_unmultiplied(led_r, led_g, led_b, (42.0 + 55.0 * breath) as u8),
        );
        c.circle(
            52.0,
            58.0,
            3.3 + 0.4 * breath,
            Color32::from_rgba_unmultiplied(led_r, led_g, led_b, (205.0 + 50.0 * breath) as u8),
        );

        let node_title = if !snap.connected {
            "代理未连接".to_string()
        } else if snap.refreshing_nodes {
            "正在切换订阅…".to_string()
        } else if snap.current_node.is_empty() {
            if snap.testing_delays {
                "正在优选节点…".to_string()
            } else {
                "已连接".to_string()
            }
        } else {
            snap.current_node.clone()
        };
        let node_fitted = c.fit(&node_title, 13.5, W::Semibold, 128.0);
        let node_w = c.text(63.0, 62.5, &node_fitted, 13.5, W::Semibold, theme::WHITE, H::Left);

        // 节点名右侧紧跟高对比度延迟徽章
        let (delay_txt, delay_fg, delay_bg) = if snap.refreshing_nodes {
            (
                "切换中".to_string(),
                theme::CYAN,
                Color32::from_rgba_unmultiplied(56, 189, 248, 38),
            )
        } else if snap.testing_delays {
            (
                "测速中".to_string(),
                theme::CYAN,
                Color32::from_rgba_unmultiplied(56, 189, 248, 38),
            )
        } else if !snap.connected {
            (
                "离线".to_string(),
                Color32::from_rgb(252, 165, 165),
                Color32::from_rgba_unmultiplied(239, 68, 68, 38),
            )
        } else {
            match snap.delay_ms {
                Some(0) => (
                    "超时".to_string(),
                    Color32::from_rgb(252, 165, 165),
                    Color32::from_rgba_unmultiplied(239, 68, 68, 44),
                ),
                Some(ms) if ms < 200 => (
                    format!("{ms}ms"),
                    Color32::from_rgb(134, 239, 172),
                    Color32::from_rgba_unmultiplied(34, 197, 94, 42),
                ),
                Some(ms) if ms < 400 => (
                    format!("{ms}ms"),
                    Color32::from_rgb(147, 197, 253),
                    Color32::from_rgba_unmultiplied(59, 130, 246, 46),
                ),
                Some(ms) if ms < 600 => (
                    format!("{ms}ms"),
                    Color32::from_rgb(253, 224, 71),
                    Color32::from_rgba_unmultiplied(234, 179, 8, 42),
                ),
                Some(ms) => (
                    format!("{ms}ms"),
                    Color32::from_rgb(252, 165, 165),
                    Color32::from_rgba_unmultiplied(239, 68, 68, 44),
                ),
                None => (
                    "待测".to_string(),
                    Color32::from_white_alpha(210),
                    Color32::from_white_alpha(28),
                ),
            }
        };
        let badge_w = (c.text_w(&delay_txt, 9.5, W::Semibold) + 12.0).clamp(34.0, 52.0);
        let badge_x = (63.0 + node_w + 7.0).min(252.0 - badge_w);
        c.fill(badge_x, 49.0, badge_w, 18.0, 9.0, delay_bg);
        c.centered_text(badge_x + badge_w * 0.5, 58.0, &delay_txt, 9.5, W::Semibold, delay_fg, H::Center);

        // 卡片右上角操作按钮：测速 + 连接/断开
        let test_hit = c
            .hit(258.0, 46.0, 54.0, 24.0, "island-proxy-test")
            .on_hover_text("一键检测 ChatGPT 和 Antigravity 连通性，并切换到可用节点中延迟最低的线路（每 10 分钟自动优选）")
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let test_hover = test_hit.hovered();
        let test_bg = if snap.testing_delays {
            Color32::from_rgba_unmultiplied(56, 189, 248, 46)
        } else if test_hover {
            Color32::from_white_alpha(44)
        } else {
            Color32::from_white_alpha(22)
        };
        c.fill(258.0, 46.0, 54.0, 24.0, 8.0, test_bg);
        c.stroke(258.0, 46.0, 54.0, 24.0, 8.0, 1.0, Color32::from_white_alpha(28));
        let test_lbl = if snap.testing_delays { "测速中" } else { "测速" };
        c.centered_text(
            285.0,
            58.0,
            test_lbl,
            10.0,
            W::Semibold,
            if snap.testing_delays { theme::CYAN } else { theme::WHITE },
            H::Center,
        );
        if test_hit.clicked() && !snap.testing_delays && !snap.refreshing_nodes && !snap.busy && snap.connected {
            self.clash.test_and_select_best(ctx.clone());
        }

        let toggle_hit = c
            .hit(318.0, 46.0, 54.0, 24.0, "island-proxy-toggle")
            .on_hover_text(if snap.connected {
                "断开代理"
            } else {
                "连接代理并自动选择延迟最低的国家"
            })
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let toggle_hover = toggle_hit.hovered();
        let (toggle_bg, toggle_stroke, toggle_fg, toggle_lbl) = if snap.busy {
            (
                Color32::from_white_alpha(24),
                Color32::from_white_alpha(28),
                theme::DIM,
                "处理中",
            )
        } else if snap.connected {
            (
                Color32::from_rgba_unmultiplied(239, 68, 68, if toggle_hover { 84 } else { 54 }),
                Color32::from_rgba_unmultiplied(248, 113, 113, 110),
                Color32::from_rgb(254, 180, 180),
                "断开",
            )
        } else {
            (
                Color32::from_rgba_unmultiplied(34, 197, 94, if toggle_hover { 235 } else { 205 }),
                Color32::from_rgba_unmultiplied(74, 222, 128, 140),
                Color32::WHITE,
                "连接",
            )
        };
        c.fill(318.0, 46.0, 54.0, 24.0, 8.0, toggle_bg);
        c.stroke(318.0, 46.0, 54.0, 24.0, 8.0, 1.0, toggle_stroke);
        c.centered_text(345.0, 58.0, toggle_lbl, 10.0, W::Semibold, toggle_fg, H::Center);
        if toggle_hit.clicked() && !snap.busy {
            self.clash.toggle(ctx.clone());
        }

        // 卡片内细分割线 + 底部实时网速与流量行
        c.fill(48.0, 75.0, 323.0, 1.0, 0.5, Color32::from_white_alpha(16));
        if snap.connected {
            let down_txt = format!("↓ {}", crate::clash_proxy::format_speed(snap.down_bps));
            let up_txt = format!("↑ {}", crate::clash_proxy::format_speed(snap.up_bps));
            let total_txt = format!("流量 {}", crate::clash_proxy::format_bytes(snap.session_bytes));

            let mut tx = 50.0_f32;
            let dw = c.text(tx, 93.0, &down_txt, 10.5, W::Semibold, Color32::from_rgb(74, 222, 128), H::Left);
            tx += dw.max(58.0) + 12.0;
            let uw = c.text(tx, 93.0, &up_txt, 10.5, W::Semibold, Color32::from_rgb(96, 165, 250), H::Left);
            tx += uw.max(56.0) + 12.0;
            let total_fitted = c.fit(&total_txt, 10.0, W::Regular, (306.0 - tx).max(60.0));
            c.text(tx, 93.0, &total_fitted, 10.0, W::Regular, Color32::from_white_alpha(165), H::Left);

            // 右下角简洁模式徽章（规则·TUN / 全局 / 直连）
            let mode_str = match snap.mode.as_str() {
                "global" => "全局",
                "direct" => "直连",
                _ => "规则",
            };
            let mode_tag = if snap.tun_active || snap.tun_mode {
                format!("{mode_str}·TUN")
            } else {
                mode_str.to_string()
            };
            let tag_w = (c.text_w(&mode_tag, 9.0, W::Semibold) + 10.0).clamp(34.0, 62.0);
            let tag_x = 372.0 - tag_w;
            c.fill(tag_x, 81.0, tag_w, 16.0, 8.0, Color32::from_white_alpha(18));
            c.centered_text(
                tag_x + tag_w * 0.5,
                89.0,
                &mode_tag,
                9.0,
                W::Semibold,
                Color32::from_white_alpha(190),
                H::Center,
            );
        } else {
            let idle_hint = if snap.status_text.contains("切换") {
                snap.status_text.as_str()
            } else {
                "点击「连接」自动优选最低延迟国家 · 默认规则模式 + TUN"
            };
            let fitted_hint = c.fit(idle_hint, 10.0, W::Regular, 322.0);
            c.text(
                50.0,
                93.0,
                &fitted_hint,
                10.0,
                W::Regular,
                Color32::from_white_alpha(145),
                H::Left,
            );
        }

        // 2. 订阅快速切换栏（x: 38..381, y: 110..136）
        let sub_x = 38.0_f32;
        let sub_y = 110.0_f32;
        let sub_w = 343.0_f32;
        let sub_h = 26.0_f32;
        c.fill(sub_x, sub_y, sub_w, sub_h, 9.0, Color32::from_white_alpha(12));
        c.stroke(sub_x, sub_y, sub_w, sub_h, 9.0, 1.0, Color32::from_white_alpha(22));
        c.centered_text(
            46.0,
            sub_y + sub_h * 0.5,
            "订阅",
            9.5,
            W::Semibold,
            Color32::from_white_alpha(150),
            H::Left,
        );
        c.fill(71.0, sub_y + 6.5, 1.0, 13.0, 0.5, Color32::from_white_alpha(24));

        let inner_x = 76.0_f32;
        let inner_y = sub_y + 3.0;
        let inner_h = sub_h - 6.0;
        let inner_right = sub_x + sub_w - 3.0;

        if snap.sources.is_empty() {
            let empty_w = inner_right - inner_x;
            let add_hit = c
                .hit(inner_x, inner_y, empty_w, inner_h, "island-proxy-sub-empty")
                .on_hover_text("打开代理设置添加订阅链接或本地 YAML")
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if add_hit.hovered() {
                c.fill(inner_x, inner_y, empty_w, inner_h, 6.5, Color32::from_white_alpha(22));
            }
            c.centered_text(
                inner_x + 8.0,
                inner_y + inner_h * 0.5,
                "暂无订阅 · 点击前往设置添加",
                9.5,
                W::Regular,
                if add_hit.hovered() {
                    theme::WHITE
                } else {
                    Color32::from_white_alpha(160)
                },
                H::Left,
            );
            if add_hit.clicked() {
                self.open_page_settings(crate::app::PROXY_PAGE);
            }
        } else {
            const MAX_VISIBLE_SUBS: usize = 3;
            let active_idx = snap.sources.iter().position(|s| s.enabled);
            let total_pages = snap.sources.len().div_ceil(MAX_VISIBLE_SUBS);
            if active_idx != self.clash.ui.island_last_active_sub {
                self.clash.ui.island_last_active_sub = active_idx;
                if let Some(a) = active_idx {
                    self.clash.ui.island_sub_page = a / MAX_VISIBLE_SUBS;
                }
            }
            self.clash.ui.island_sub_page = self
                .clash
                .ui
                .island_sub_page
                .min(total_pages.saturating_sub(1));
            let page = self.clash.ui.island_sub_page;
            let has_pager = total_pages > 1;
            let slots_w = if has_pager {
                338.0 - inner_x
            } else {
                inner_right - inner_x
            };
            let start_idx = page * MAX_VISIBLE_SUBS;
            let end_idx = (start_idx + MAX_VISIBLE_SUBS).min(snap.sources.len());
            let visible_count = end_idx - start_idx;
            let sub_gap = 4.0_f32;
            let pill_w = (slots_w - sub_gap * (visible_count as f32 - 1.0)) / visible_count as f32;

            for (slot_i, idx) in (start_idx..end_idx).enumerate() {
                let src = &snap.sources[idx];
                let px = inner_x + slot_i as f32 * (pill_w + sub_gap);
                let selected = src.enabled;
                let switching = selected && snap.refreshing_nodes;
                let label = src.display_label();
                let rem = if !src.url.is_empty() {
                    snap.allowances.get(&src.url)
                } else {
                    None
                };
                let mut tip = if switching {
                    format!("{label}（正在切换订阅…）")
                } else if selected {
                    format!("{label}（当前使用中的订阅）")
                } else {
                    format!("切换到订阅「{label}」并自动优选节点")
                };
                if let Some(r) = rem {
                    tip.push_str(&format!("\n剩余流量：{r}"));
                }

                let hit = c
                    .hit(px, inner_y, pill_w, inner_h, ("island-proxy-source", idx))
                    .on_hover_text(tip)
                    .on_hover_cursor(if selected || snap.busy || snap.refreshing_nodes {
                        egui::CursorIcon::Default
                    } else {
                        egui::CursorIcon::PointingHand
                    });
                let hover = hit.hovered();
                if switching {
                    c.fill(
                        px,
                        inner_y,
                        pill_w,
                        inner_h,
                        6.5,
                        Color32::from_rgba_unmultiplied(56, 189, 248, 48),
                    );
                    c.stroke(
                        px,
                        inner_y,
                        pill_w,
                        inner_h,
                        6.5,
                        1.0,
                        Color32::from_rgba_unmultiplied(56, 189, 248, 170),
                    );
                } else if selected {
                    c.fill(
                        px,
                        inner_y,
                        pill_w,
                        inner_h,
                        6.5,
                        Color32::from_rgba_unmultiplied(48, 209, 88, 46),
                    );
                    c.stroke(
                        px,
                        inner_y,
                        pill_w,
                        inner_h,
                        6.5,
                        1.0,
                        Color32::from_rgba_unmultiplied(48, 209, 88, 165),
                    );
                } else if hover {
                    c.fill(px, inner_y, pill_w, inner_h, 6.5, Color32::from_white_alpha(26));
                }

                let display_txt = if visible_count == 1 {
                    if let Some(r) = rem {
                        format!("{label} · 剩 {r}")
                    } else {
                        label.clone()
                    }
                } else {
                    label.clone()
                };
                let cy = inner_y + inner_h * 0.5;
                if selected {
                    let dot_space = 10.0_f32;
                    let fitted = c.fit(&display_txt, 10.0, W::Semibold, (pill_w - 12.0 - dot_space).max(16.0));
                    let tw = c.text_w(&fitted, 10.0, W::Semibold);
                    let content_w = dot_space + tw;
                    let sx = px + (pill_w - content_w) * 0.5;
                    let dot_col = if switching {
                        Color32::from_rgba_unmultiplied(56, 189, 248, (150.0 + 105.0 * breath) as u8)
                    } else {
                        Color32::from_rgb(48, 209, 88)
                    };
                    c.circle(sx + 2.6, cy, 2.6, dot_col);
                    c.centered_text(sx + dot_space, cy, &fitted, 10.0, W::Semibold, theme::WHITE, H::Left);
                } else {
                    let fitted = c.fit(&display_txt, 10.0, W::Regular, (pill_w - 10.0).max(16.0));
                    c.centered_text(
                        px + pill_w * 0.5,
                        cy,
                        &fitted,
                        10.0,
                        W::Regular,
                        if hover {
                            theme::WHITE
                        } else {
                            Color32::from_white_alpha(190)
                        },
                        H::Center,
                    );
                }

                if hit.clicked() && !selected && !snap.busy && !snap.refreshing_nodes {
                    self.clash.select_source(idx, ctx.clone());
                }
            }

            if has_pager {
                for (ax, delta, glyph, id) in [
                    (342.0_f32, total_pages - 1, "‹", "island-proxy-sub-prev"),
                    (361.0_f32, 1usize, "›", "island-proxy-sub-next"),
                ] {
                    let ahit = c
                        .hit(ax, inner_y, 17.0, inner_h, id)
                        .on_hover_text(format!("订阅第 {}/{total_pages} 页", page + 1))
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if ahit.hovered() {
                        c.fill(ax, inner_y, 17.0, inner_h, 5.5, Color32::from_white_alpha(26));
                    }
                    c.centered_text(
                        ax + 8.5,
                        inner_y + inner_h * 0.5 - 0.5,
                        glyph,
                        12.0,
                        W::Semibold,
                        if ahit.hovered() {
                            theme::WHITE
                        } else {
                            Color32::from_white_alpha(175)
                        },
                        H::Center,
                    );
                    if ahit.clicked() {
                        self.clash.ui.island_sub_page = (page + delta) % total_pages;
                    }
                }
            }
        }

        // 3. 国家自由选择胶囊（每行最多 5 个，5 个国家刚好整齐单行无孤立落单）
        let mut choices: Vec<(Option<String>, String)> = vec![(None, "自动优选".into())];
        let mut countries = crate::clash_proxy::available_countries(&snap.nodes, &snap.country_priority);
        if countries.is_empty() {
            countries = snap.country_priority.clone();
        }
        for code in countries.into_iter().take(9) {
            let label = crate::clash_proxy::country_name(&code);
            choices.push((Some(code), label));
        }

        let start_x = 38.0_f32;
        let start_y = 142.0_f32;
        let gap_x = 5.0_f32;
        let gap_y = 6.0_f32;
        let cols = choices.len().clamp(1, 5);
        let chip_w = (343.0 - gap_x * (cols as f32 - 1.0)) / cols as f32;
        let chip_h = if choices.len() <= 5 { 26.0_f32 } else { 24.0_f32 };

        for (i, (code_opt, label)) in choices.iter().enumerate() {
            let row = i / 5;
            let col = i % 5;
            let x = start_x + col as f32 * (chip_w + gap_x);
            let y = start_y + row as f32 * (chip_h + gap_y);
            let selected = snap.selected_country == *code_opt;
            let hit = c
                .hit(x, y, chip_w, chip_h, ("island-proxy-country", i))
                .on_hover_text(match code_opt {
                    Some(code) => format!("切换到「{label} ({code})」并优选可连接 ChatGPT 和 Antigravity 的低延迟节点"),
                    None => "自动在所有国家中选择可连接 ChatGPT 和 Antigravity 的低延迟节点（每 10 分钟自动优选）".into(),
                })
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let hover = hit.hovered();
            let bg = if selected {
                Color32::from_rgba_unmultiplied(56, 189, 248, 56)
            } else if hover {
                Color32::from_white_alpha(32)
            } else {
                Color32::from_white_alpha(15)
            };
            c.fill(x, y, chip_w, chip_h, 8.5, bg);
            if selected {
                c.stroke(x, y, chip_w, chip_h, 8.5, 1.0, Color32::from_rgba_unmultiplied(56, 189, 248, 185));
            }
            let txt = c.fit(label, 10.5, if selected { W::Semibold } else { W::Regular }, chip_w - 8.0);
            c.centered_text(
                x + chip_w * 0.5,
                y + chip_h * 0.5,
                &txt,
                10.5,
                if selected { W::Semibold } else { W::Regular },
                if selected { theme::WHITE } else { Color32::from_white_alpha(210) },
                H::Center,
            );
            if hit.clicked() {
                self.clash.select_country_and_pick_best(code_opt.clone(), ctx.clone());
            }
        }
    }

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
