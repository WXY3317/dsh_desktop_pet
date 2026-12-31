use std::path::PathBuf;

use super::PetChatWindow;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ChatMsg {
    pub role: String, // "user" | "assistant" | "error"
    pub content: String,
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ChatSession {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub updated_label: String,
    pub messages: Vec<ChatMsg>,
    #[serde(default)]
    pub dsh_session_id: String,
    #[serde(default)]
    pub workbuddy_session_id: String,
    #[serde(default)]
    pub antigravity_session_id: String,
}

impl PetChatWindow {
    fn sessions_path() -> PathBuf {
        crate::model::config_dir().join("pet-chat-sessions.json")
    }

    pub(super) fn ensure_loaded(&mut self) {
        self.dsh.ensure_loaded();
        if self.loaded {
            return;
        }
        self.loaded = true;
        if let Ok(raw) = std::fs::read_to_string(Self::sessions_path()) {
            if let Ok(list) = serde_json::from_str::<Vec<ChatSession>>(&raw) {
                if !list.is_empty() {
                    self.sessions = list;
                    self.active_idx = 0;
                }
            }
        }
    }

    pub(super) fn save_sessions(&self) {
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.sessions) {
            let _ = crate::model::atomic_write(&Self::sessions_path(), &bytes);
        }
    }
}
