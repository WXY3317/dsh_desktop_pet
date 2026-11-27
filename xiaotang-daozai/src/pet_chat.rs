//! 原生 Rust AI 对话窗口（独立 egui Viewport，支持任意 OpenAI 兼容 / DeepSeek 接口）。

use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use eframe::egui::{self, Color32};

#[derive(Clone, Debug)]
pub struct ChatMsg {
    pub role: String, // "user" | "assistant" | "error"
    pub content: String,
}

#[derive(Default)]
pub struct PetChatWindow {
    pub open: bool,
    pub focus_requested: bool,
    pub messages: Vec<ChatMsg>,
    pub input: String,
    pub pending: Option<Receiver<Result<String, String>>>,
    pub last_reply: Option<String>,
}

impl PetChatWindow {
    pub fn open_window(&mut self) {
        self.open = true;
        self.focus_requested = true;
    }

    pub fn poll_reply(&mut self) -> Option<String> {
        let rx = self.pending.as_ref()?;
        match rx.try_recv() {
            Ok(Ok(reply)) => {
                self.pending = None;
                self.messages.push(ChatMsg { role: "assistant".into(), content: reply.clone() });
                self.last_reply = Some(reply.clone());
                Some(reply)
            }
            Ok(Err(err)) => {
                self.pending = None;
                self.messages.push(ChatMsg { role: "error".into(), content: err });
                None
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.pending = None;
                None
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, settings: &crate::model::Settings) -> Option<String> {
        let reply = self.poll_reply();
        if !self.open {
            return reply;
        }
        let id = egui::ViewportId::from_hash_of("daozai-pet-chat");
        let focus = std::mem::take(&mut self.focus_requested);
        let builder = egui::ViewportBuilder::default()
            .with_title("桌宠 AI 对话")
            .with_icon(crate::theme::app_icon())
            .with_inner_size([460.0, 540.0])
            .with_min_inner_size([340.0, 360.0])
            .with_visible(true);

        ctx.show_viewport_immediate(id, builder, |vp_ctx, _| {
            let dark = settings.settings_theme.dark(crate::settings_theme::system_dark(vp_ctx));
            vp_ctx.set_visuals(if dark { egui::Visuals::dark() } else { egui::Visuals::light() });
            if focus {
                vp_ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                vp_ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            if vp_ctx.input(|i| i.viewport().close_requested()) {
                self.open = false;
            }

            egui::TopBottomPanel::top("pet-chat-top").show(vp_ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("桌宠 AI 对话");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("清空对话").clicked() {
                            self.messages.clear();
                        }
                        let model_lbl = if settings.pet_chat_model.trim().is_empty() {
                            "未配置模型"
                        } else {
                            settings.pet_chat_model.trim()
                        };
                        ui.label(egui::RichText::new(model_lbl).weak().size(11.5));
                    });
                });
            });

            egui::TopBottomPanel::bottom("pet-chat-bottom").show(vp_ctx, |ui| {
                ui.add_space(6.0);
                let busy = self.pending.is_some();
                ui.horizontal(|ui| {
                    let edit = ui.add_sized(
                        [ui.available_width() - 72.0, 32.0],
                        egui::TextEdit::singleline(&mut self.input).hint_text("和桌宠聊点什么…（回车发送）"),
                    );
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let clicked = ui.add_enabled(!busy, egui::Button::new(if busy { "思考中" } else { "发送" })).clicked();
                    if (enter || clicked) && !busy && !self.input.trim().is_empty() {
                        self.send(vp_ctx.clone(), settings);
                    }
                });
                ui.add_space(4.0);
            });

            egui::CentralPanel::default().show(vp_ctx, |ui| {
                egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
                    if self.messages.is_empty() {
                        ui.add_space(40.0);
                        ui.vertical_centered(|ui| {
                            ui.label(egui::RichText::new("你好！在下方输入消息即可开始对话").weak());
                            if settings.pet_chat_api_key.trim().is_empty() {
                                ui.add_space(6.0);
                                ui.label(egui::RichText::new("提示：请先在「岛仔设置 → AI 对话」填写 API Key").color(Color32::from_rgb(240, 150, 50)).size(12.0));
                            }
                        });
                    }
                    for msg in &self.messages {
                        let is_user = msg.role == "user";
                        let is_err = msg.role == "error";
                        let fill = if is_user {
                            Color32::from_rgb(40, 120, 220)
                        } else if is_err {
                            Color32::from_rgb(160, 46, 56)
                        } else if dark {
                            Color32::from_rgb(42, 44, 52)
                        } else {
                            Color32::from_rgb(236, 239, 244)
                        };
                        let text_color = if is_user || is_err || dark {
                            Color32::WHITE
                        } else {
                            Color32::from_rgb(28, 30, 36)
                        };
                        ui.with_layout(
                            if is_user { egui::Layout::right_to_left(egui::Align::TOP) } else { egui::Layout::left_to_right(egui::Align::TOP) },
                            |ui| {
                                egui::Frame::new()
                                    .fill(fill)
                                    .corner_radius(10.0)
                                    .inner_margin(egui::Margin::symmetric(10, 7))
                                    .show(ui, |ui| {
                                        ui.set_max_width(340.0);
                                        ui.label(egui::RichText::new(&msg.content).color(text_color).size(13.0));
                                    });
                            },
                        );
                        ui.add_space(6.0);
                    }
                });
            });
            if self.pending.is_some() {
                vp_ctx.request_repaint_after(Duration::from_millis(80));
            }
        });

        reply
    }

    fn send(&mut self, ctx: egui::Context, settings: &crate::model::Settings) {
        let user_text = std::mem::take(&mut self.input).trim().to_string();
        if user_text.is_empty() {
            return;
        }
        self.messages.push(ChatMsg { role: "user".into(), content: user_text });

        let api_url = settings.pet_chat_api_url.trim().trim_end_matches('/').to_string();
        let model = settings.pet_chat_model.trim().to_string();
        let api_key = settings.pet_chat_api_key.trim().to_string();
        let system_prompt = settings.pet_chat_system_prompt.trim().to_string();
        let history = self.messages.clone();

        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        std::thread::Builder::new()
            .name("daozai-pet-chat".into())
            .spawn(move || {
                let result = call_openai_compatible(&api_url, &model, &api_key, &system_prompt, &history);
                let _ = tx.send(result);
                ctx.request_repaint();
            })
            .ok();
    }
}

fn call_openai_compatible(
    api_url: &str,
    model: &str,
    api_key: &str,
    system_prompt: &str,
    history: &[ChatMsg],
) -> Result<String, String> {
    if api_key.is_empty() {
        return Err("请先在「岛仔设置 → AI 对话」填写 API Key".into());
    }
    let endpoint = if api_url.ends_with("/chat/completions") {
        api_url.to_string()
    } else if api_url.is_empty() {
        "https://api.deepseek.com/v1/chat/completions".to_string()
    } else {
        format!("{api_url}/chat/completions")
    };
    let model = if model.is_empty() { "deepseek-chat" } else { model };

    let mut msgs = Vec::new();
    if !system_prompt.is_empty() {
        msgs.push(serde_json::json!({ "role": "system", "content": system_prompt }));
    }
    for m in history.iter().filter(|m| m.role == "user" || m.role == "assistant") {
        msgs.push(serde_json::json!({ "role": m.role, "content": m.content }));
    }

    let body = serde_json::json!({
        "model": model,
        "messages": msgs,
        "stream": false
    });
    let resp = ureq::post(&endpoint)
        .timeout(Duration::from_secs(45))
        .set("Authorization", &format!("Bearer {api_key}"))
        .set("Content-Type", "application/json")
        .send_string(&body.to_string())
        .map_err(|e| format!("请求失败：{e}"))?;
    let raw = resp.into_string().map_err(|e| format!("读取响应失败：{e}"))?;
    let val: serde_json::Value = serde_json::from_str(&raw).map_err(|e| format!("解析响应失败：{e}"))?;
    val.pointer("/choices/0/message/content")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "模型返回内容为空".into())
}

/// 从 `dsh_codex` 既有 `config.json` 读取 API URL / 模型 / Key（一键导入）。
pub fn import_from_dsh_codex() -> Option<(String, String, String)> {
    let appdata = std::env::var_os("APPDATA")?;
    let path = std::path::PathBuf::from(appdata).join("dsh-pet-standalone").join("config.json");
    let raw = std::fs::read_to_string(path).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let url = val.get("api_url").and_then(|v| v.as_str()).unwrap_or("https://api.deepseek.com/v1").to_string();
    let model = val.get("model").and_then(|v| v.as_str()).unwrap_or("deepseek-chat").to_string();
    let key = val.get("api_key").and_then(|v| v.as_str()).unwrap_or("").to_string();
    Some((url, model, key))
}
