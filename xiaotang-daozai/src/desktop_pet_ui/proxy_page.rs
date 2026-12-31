use super::*;

impl App {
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
}
