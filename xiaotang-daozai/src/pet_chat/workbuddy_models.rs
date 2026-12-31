use std::path::PathBuf;
use eframe::egui::Color32;

use super::config::WorkBuddyModel;
use super::workbuddy::workbuddy_home_dir;

/// 将 WorkBuddy 缓存里的 `credits`（如 `"x0.15"` / `"0x"` / `"0.50x"`）统一格式化为 `"0.15x"` 样式。
pub(super) fn format_workbuddy_credits(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let num_str = s
        .strip_prefix(['x', 'X'])
        .or_else(|| s.strip_suffix(['x', 'X']))
        .unwrap_or(s)
        .trim();
    if let Ok(v) = num_str.parse::<f64>() {
        if v.is_finite() && v >= 0.0 {
            return Some(format!("{v:.2}x"));
        }
    }
    Some(s.to_string())
}

fn parse_wb_badge_color(hex: &str) -> Option<Color32> {
    let s = hex.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    // 对纯红/深绿略微提亮，确保在深色和浅色主题下都清晰易读
    if r >= 230 && g <= 30 && b <= 30 {
        return Some(Color32::from_rgb(239, 68, 68));
    }
    if r <= 30 && g >= 120 && b >= 90 && g <= 165 {
        return Some(Color32::from_rgb(16, 185, 129));
    }
    Some(Color32::from_rgb(r, g, b))
}

fn parse_hhmm_minutes(s: &str) -> Option<u32> {
    let mut parts = s.trim().split(':');
    let h: u32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    if h > 23 || m > 59 {
        return None;
    }
    Some(h * 60 + m)
}

fn promotion_schedule_active(
    schedule: Option<&serde_json::Value>,
    now_utc: chrono::DateTime<chrono::Utc>,
) -> bool {
    let Some(sched) = schedule.and_then(|v| v.as_object()) else {
        return true;
    };
    if let Some(vf) = sched.get("validFrom").and_then(|v| v.as_str()) {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(vf) {
            if now_utc < dt.with_timezone(&chrono::Utc) {
                return false;
            }
        }
    }
    if let Some(vu) = sched.get("validUntil").and_then(|v| v.as_str()) {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(vu) {
            if now_utc >= dt.with_timezone(&chrono::Utc) {
                return false;
            }
        }
    }
    if let Some(daily) = sched.get("daily").and_then(|v| v.as_array()) {
        if !daily.is_empty() {
            use chrono::Timelike;
            let now_mins = if let Some(tz_name) = sched.get("timezone").and_then(|v| v.as_str()) {
                if let Ok(tz) = tz_name.parse::<chrono_tz::Tz>() {
                    let t = now_utc.with_timezone(&tz);
                    t.hour() * 60 + t.minute()
                } else {
                    let t = now_utc.with_timezone(&chrono::Local);
                    t.hour() * 60 + t.minute()
                }
            } else {
                let t = now_utc.with_timezone(&chrono::Local);
                t.hour() * 60 + t.minute()
            };
            let mut matched_window = false;
            for win in daily {
                let Some(start) = win.get("start").and_then(|v| v.as_str()).and_then(parse_hhmm_minutes) else {
                    continue;
                };
                let Some(end) = win.get("end").and_then(|v| v.as_str()).and_then(parse_hhmm_minutes) else {
                    continue;
                };
                let in_win = if start <= end {
                    if end == 23 * 60 + 59 {
                        now_mins >= start && now_mins <= end
                    } else {
                        now_mins >= start && now_mins < end
                    }
                } else {
                    now_mins >= start || now_mins < end
                };
                if in_win {
                    matched_window = true;
                    break;
                }
            }
            if !matched_window {
                return false;
            }
        }
    }
    true
}

fn is_internal_or_non_chat_wb_model(id: &str, m: &serde_json::Value) -> bool {
    let low = id.to_ascii_lowercase();
    if low.starts_with("completion-")
        || low.starts_with("codewise-")
        || low.starts_with("hy4dev")
        || low.starts_with("hy4ctrl")
        || low.starts_with("hy4-preview-")
        || low.starts_with("default-")
        || matches!(low.as_str(), "wb-lite" | "quick-answer")
        || low.contains("completion")
    {
        return true;
    }
    if let Some(tags) = m.get("tags").and_then(|v| v.as_array()) {
        for tag in tags.iter().filter_map(|t| t.as_str()) {
            if matches!(
                tag,
                "text-to-image" | "image-to-image" | "text-to-video" | "image-to-video"
            ) {
                return true;
            }
        }
    }
    false
}

/// 解析单个 WorkBuddy `local_storage` 载荷：提取官方对话模型清单、消耗速率、活动/会员徽章及说明。
pub(super) fn parse_workbuddy_models_payload(
    payload: &serde_json::Value,
    now_utc: chrono::DateTime<chrono::Utc>,
) -> Vec<WorkBuddyModel> {
    let Some(arr) = payload.get("models").and_then(|m| m.as_array()) else {
        return Vec::new();
    };
    let mut by_id: std::collections::HashMap<String, &serde_json::Value> =
        std::collections::HashMap::new();
    for m in arr {
        if let Some(id) = m.get("id").and_then(|v| v.as_str()) {
            let id_s = id.trim();
            if !id_s.is_empty() {
                by_id.entry(id_s.to_string()).or_insert(m);
            }
        }
    }

    // 1. 解析生效中的促销活动（限时免费 / 夜间折扣 / 限时折扣等）
    struct BadgeMeta {
        priority: i64,
        label: String,
        color: Color32,
        note: String,
        override_credits: Option<String>,
    }
    let mut promo_map: std::collections::HashMap<String, BadgeMeta> =
        std::collections::HashMap::new();
    if let Some(promos) = payload.get("modelPromotions").and_then(|v| v.as_array()) {
        for p in promos {
            if p.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
                continue;
            }
            if !promotion_schedule_active(p.get("schedule"), now_utc) {
                continue;
            }
            let priority = p.get("priority").and_then(|v| v.as_i64()).unwrap_or(0);
            let label = p
                .pointer("/badge/label")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let color = p
                .pointer("/badge/color")
                .and_then(|v| v.as_str())
                .and_then(parse_wb_badge_color)
                .unwrap_or(Color32::from_rgb(16, 185, 129));
            let note = p
                .pointer("/hover/textZh")
                .or_else(|| p.pointer("/hover/textEn"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let override_credits = p
                .pointer("/discount/discountedCredits")
                .and_then(|v| v.as_str())
                .and_then(format_workbuddy_credits);
            if let Some(ids) = p.get("modelIds").and_then(|v| v.as_array()) {
                for mid in ids.iter().filter_map(|v| v.as_str()) {
                    let replace = promo_map
                        .get(mid)
                        .is_none_or(|cur| priority > cur.priority);
                    if replace {
                        promo_map.insert(
                            mid.to_string(),
                            BadgeMeta {
                                priority,
                                label: label.clone(),
                                color,
                                note: note.clone(),
                                override_credits: override_credits.clone(),
                            },
                        );
                    }
                }
            }
        }
    }

    // 2. 解析模型调度等级徽章（如 订阅优先）
    let mut tier_map: std::collections::HashMap<String, BadgeMeta> =
        std::collections::HashMap::new();
    if let Some(tiers) = payload.get("modelTiers").and_then(|v| v.as_array()) {
        for t in tiers {
            if t.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
                continue;
            }
            let priority = t.get("priority").and_then(|v| v.as_i64()).unwrap_or(0);
            let label = t
                .pointer("/badge/label")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let note = t
                .pointer("/hover/textZh")
                .or_else(|| t.pointer("/hover/textEn"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if label.is_empty() {
                continue;
            }
            if let Some(ids) = t.get("modelIds").and_then(|v| v.as_array()) {
                for mid in ids.iter().filter_map(|v| v.as_str()) {
                    let replace = tier_map
                        .get(mid)
                        .is_none_or(|cur| priority > cur.priority);
                    if replace {
                        tier_map.insert(
                            mid.to_string(),
                            BadgeMeta {
                                priority,
                                label: label.clone(),
                                color: Color32::from_rgb(217, 155, 58),
                                note: note.clone(),
                                override_credits: None,
                            },
                        );
                    }
                }
            }
        }
    }

    // 3. 构造有序候选模型 ID：
    //    先放智能档位（快速 / 均衡 / 极致），再按官方 cli agent 的 models 顺序排具体对话模型，
    //    过滤补全、生图、生视频、内部实验模型。
    let smart_ids = ["fast-model", "balanced-model", "deep-model"];
    let mut ordered_ids: Vec<(String, bool)> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    for sid in smart_ids {
        if by_id.contains_key(sid) && seen.insert(sid.to_string()) {
            ordered_ids.push((sid.to_string(), true));
        }
    }

    let agent_model_ids: Option<Vec<String>> = payload
        .get("agents")
        .and_then(|v| v.as_array())
        .and_then(|agents| {
            agents
                .iter()
                .find(|a| a.get("name").and_then(|n| n.as_str()) == Some("cli"))
                .or_else(|| agents.first())
                .and_then(|a| a.get("models"))
                .and_then(|m| m.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                })
        })
        .filter(|v| !v.is_empty());

    let mut include_auto_at_end = false;
    if let Some(agent_ids) = agent_model_ids {
        for mid in agent_ids {
            if mid == "auto" {
                include_auto_at_end = true;
                continue;
            }
            if by_id.contains_key(&mid) && seen.insert(mid.clone()) {
                ordered_ids.push((mid, false));
            }
        }
    } else {
        for m in arr {
            let Some(id) = m.get("id").and_then(|v| v.as_str()).map(str::trim) else {
                continue;
            };
            if id.is_empty() || id == "auto" || is_internal_or_non_chat_wb_model(id, m) {
                if id == "auto" {
                    include_auto_at_end = true;
                }
                continue;
            }
            let has_credits = m
                .get("credits")
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.trim().is_empty());
            if has_credits && seen.insert(id.to_string()) {
                ordered_ids.push((id.to_string(), false));
            }
        }
    }
    if include_auto_at_end && seen.insert("auto".to_string()) {
        ordered_ids.push(("auto".to_string(), false));
    }

    let mut out = Vec::new();
    for (id_s, is_smart_tier) in ordered_ids {
        let Some(&m) = by_id.get(&id_s) else {
            if id_s == "auto" {
                out.push(WorkBuddyModel {
                    id: "auto".into(),
                    name: "自动选择".into(),
                    credits: String::new(),
                    badge_label: None,
                    badge_color: None,
                    is_smart_tier: false,
                    tooltip: "auto · 由 WorkBuddy 自动选择合适的模型".into(),
                });
            }
            continue;
        };
        let raw_name = m
            .get("name")
            .or_else(|| m.get("displayName"))
            .and_then(|v| v.as_str())
            .unwrap_or(&id_s)
            .trim();
        let name_s = if id_s == "auto" && raw_name.eq_ignore_ascii_case("auto") {
            "自动选择".to_string()
        } else if raw_name.is_empty() {
            id_s.clone()
        } else {
            raw_name.to_string()
        };

        let base_credits = m
            .get("credits")
            .and_then(|v| v.as_str())
            .and_then(format_workbuddy_credits);
        let promo = promo_map.get(&id_s);
        let tier = tier_map.get(&id_s);

        let credits = promo
            .and_then(|p| p.override_credits.clone())
            .or_else(|| base_credits.clone())
            .unwrap_or_default();

        let (badge_label, badge_color) = if let Some(p) = promo.filter(|p| !p.label.is_empty()) {
            (Some(p.label.clone()), Some(p.color))
        } else if let Some(t) = tier.filter(|t| !t.label.is_empty()) {
            (Some(t.label.clone()), Some(t.color))
        } else {
            (None, None)
        };

        let mut tip_lines: Vec<String> = Vec::new();
        if credits.is_empty() {
            tip_lines.push(format!("{name_s} ({id_s})"));
        } else {
            tip_lines.push(format!("{name_s} ({id_s}) · 消耗速率 {credits}"));
        }
        if let (Some(base), Some(p)) = (&base_credits, promo) {
            if let Some(disc) = &p.override_credits {
                if disc != base {
                    tip_lines.push(format!("原消耗速率 {base} → 当前优惠 {disc}"));
                }
            }
        }
        if let Some(desc) = m
            .get("descriptionZh")
            .or_else(|| m.get("descriptionEn"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            tip_lines.push(desc.to_string());
        }
        if let Some(p) = promo.filter(|p| !p.note.is_empty()) {
            tip_lines.push(format!("{}：{}", p.label, p.note));
        }
        if let Some(t) = tier.filter(|t| !t.note.is_empty()) {
            tip_lines.push(format!("{}：{}", t.label, t.note));
        }

        out.push(WorkBuddyModel {
            id: id_s,
            name: name_s,
            credits,
            badge_label,
            badge_color,
            is_smart_tier,
            tooltip: tip_lines.join("\n"),
        });
    }
    out
}

/// 读取本机 WorkBuddy / 桌宠隔离目录 `local_storage/*.info` 缓存的真实可用模型列表（含消耗速率与优惠徽章）。
pub(super) fn read_cached_workbuddy_models() -> Vec<WorkBuddyModel> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(wb) = workbuddy_home_dir() {
        roots.push(wb);
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        roots.push(PathBuf::from(home).join(".workbuddy"));
    }
    let now_utc = chrono::Utc::now();
    let mut best_ts: f64 = -1.0;
    let mut best_models: Vec<WorkBuddyModel> = Vec::new();
    for root in roots {
        let ls = root.join("local_storage");
        let Ok(rd) = std::fs::read_dir(&ls) else { continue };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.extension().and_then(|e| e.to_str()) != Some("info") {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&p) else { continue };
            if meta.len() > 2_000_000 {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&p) else { continue };
            if !raw.contains("\"models\"") {
                continue;
            }
            let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
                continue;
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);

            let mut cands: Vec<(f64, &serde_json::Value)> = Vec::new();
            if let Some(arr) = val.as_array() {
                for item in arr {
                    if let Some(data) = item.get("data") {
                        if data.get("models").and_then(|m| m.as_array()).is_some() {
                            let ts = item.get("ts").and_then(|x| x.as_f64()).unwrap_or(mtime);
                            cands.push((ts, data));
                        }
                    }
                }
            } else if val.get("models").and_then(|m| m.as_array()).is_some() {
                let ts = val.get("ts").and_then(|x| x.as_f64()).unwrap_or(mtime);
                cands.push((ts, &val));
            }

            for (ts, payload) in cands {
                if ts > best_ts {
                    let parsed = parse_workbuddy_models_payload(payload, now_utc);
                    if !parsed.is_empty() {
                        best_ts = ts;
                        best_models = parsed;
                    }
                }
            }
        }
    }
    best_models
}
