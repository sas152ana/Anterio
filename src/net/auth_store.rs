use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::net::crypto::{
    bytes_to_hex, derive_player_password_verifier, hex_to_bytes_32,
};
use crate::net::protocol::PlayerRole;

pub const PLAYER_AUTH_HISTORY_PATH: &str = "settings/player_auth_history.json";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PlayerAuthHistory {
    pub previous_verifiers: Vec<String>,
}

impl PlayerAuthHistory {
    pub fn load_from_file(path: &str) -> Self {
        let read_store = |p: &str| -> Option<Self> {
            let content = std::fs::read_to_string(p).ok()?;
            let mut parsed = serde_json::from_str::<Self>(&content).ok()?;
            parsed
                .previous_verifiers
                .retain(|h| hex_to_bytes_32(h).is_some());
            parsed.previous_verifiers.truncate(16);
            Some(parsed)
        };

        if let Some(store) = read_store(path) {
            return store;
        }
        if let Some(file_name) = std::path::Path::new(path).file_name() {
            if std::path::Path::new(path) != std::path::Path::new(file_name) {
                if let Some(file_str) = file_name.to_str() {
                    if let Some(store) = read_store(file_str) {
                        return store;
                    }
                }
            }
        }
        Self::default()
    }

    pub fn save_to_file(&self, path: &str) -> Result<(), String> {
        if let Some(parent) = std::path::Path::new(path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }

    pub fn record_old_password(&mut self, old_password: &str) {
        let hex = bytes_to_hex(&derive_player_password_verifier(old_password));
        self.previous_verifiers.retain(|x| x != &hex);
        self.previous_verifiers.insert(0, hex);
        self.previous_verifiers.truncate(16);
    }

    pub fn verifier_candidates(&self) -> Vec<[u8; 32]> {
        self.previous_verifiers
            .iter()
            .filter_map(|h| hex_to_bytes_32(h))
            .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ServerPlayerRecord {
    pub nickname: String,
    pub password_verifier_hex: String,
    pub role: PlayerRole,
    pub last_pos: [f32; 3],
    pub last_yaw: f32,
    pub last_pitch: f32,
    pub last_subspace: u8,
}

impl ServerPlayerRecord {
    pub fn verifier_bytes(&self) -> Option<[u8; 32]> {
        hex_to_bytes_32(&self.password_verifier_hex)
    }

    pub fn set_verifier(&mut self, v: &[u8; 32]) {
        self.password_verifier_hex = bytes_to_hex(v);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct ServerPlayersDatabase {
    pub players: HashMap<String, ServerPlayerRecord>,
}

impl ServerPlayersDatabase {
    #[inline]
    pub fn nick_key(nickname: &str) -> String {
        nickname.trim().to_lowercase()
    }

    pub fn legacy_players_db_path_for_project(project_path: &str) -> String {
        format!("{}.players.json", project_path)
    }

    pub fn to_json_bytes(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec_pretty(self).map_err(|e| e.to_string())
    }

    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice::<Self>(bytes).map_err(|e| e.to_string())
    }

    pub fn load_from_file(path: &str) -> Self {
        if let Ok(content) = std::fs::read_to_string(path) {
            if let Ok(parsed) = serde_json::from_str::<Self>(&content) {
                return parsed;
            }
        }
        Self::default()
    }
}