use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const EOS_CONFIG_FILE_NAME: &str = "eos_config.json";

mod embedded_eos {
    include!(concat!(env!("OUT_DIR"), "/embedded_eos.rs"));
}

/// Значения по умолчанию без учёта зашитых при сборке ключей.
pub const DEFAULT_EOS_PRODUCT_NAME: &str = "Anterio";
pub const DEFAULT_EOS_PRODUCT_VERSION: &str = "0.1.0";
pub const DEFAULT_EOS_PRODUCT_ID: &str = "";
pub const DEFAULT_EOS_SANDBOX_ID: &str = "";
pub const DEFAULT_EOS_DEPLOYMENT_ID: &str = "";
pub const DEFAULT_EOS_CLIENT_ID: &str = "";
pub const DEFAULT_EOS_CLIENT_SECRET: &str = "";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EosAppConfig {
    pub product_name: String,
    pub product_version: String,
    pub product_id: String,
    pub sandbox_id: String,
    pub deployment_id: String,
    pub client_id: String,
    pub client_secret: String,
    pub force_relays: bool,
}

impl Default for EosAppConfig {
    fn default() -> Self {
        Self {
            product_name: DEFAULT_EOS_PRODUCT_NAME.to_string(),
            product_version: DEFAULT_EOS_PRODUCT_VERSION.to_string(),
            product_id: DEFAULT_EOS_PRODUCT_ID.to_string(),
            sandbox_id: DEFAULT_EOS_SANDBOX_ID.to_string(),
            deployment_id: DEFAULT_EOS_DEPLOYMENT_ID.to_string(),
            client_id: DEFAULT_EOS_CLIENT_ID.to_string(),
            client_secret: DEFAULT_EOS_CLIENT_SECRET.to_string(),
            force_relays: false,
        }
    }
}

impl EosAppConfig {
    fn decode_embedded(bytes: &[u8], salt: u8) -> String {
        if bytes.is_empty() {
            return String::new();
        }
        let decoded: Vec<u8> = bytes
            .iter()
            .enumerate()
            .map(|(i, &b)| {
                b ^ embedded_eos::MASK[(i + salt as usize) & 15] ^ salt.wrapping_mul(29)
            })
            .collect();
        String::from_utf8(decoded).unwrap_or_default()
    }

    pub fn embedded_defaults() -> Self {
        let mut cfg = Self {
            product_name: Self::decode_embedded(embedded_eos::PRODUCT_NAME, 1),
            product_version: Self::decode_embedded(embedded_eos::PRODUCT_VERSION, 2),
            product_id: Self::decode_embedded(embedded_eos::PRODUCT_ID, 3),
            sandbox_id: Self::decode_embedded(embedded_eos::SANDBOX_ID, 4),
            deployment_id: Self::decode_embedded(embedded_eos::DEPLOYMENT_ID, 5),
            client_id: Self::decode_embedded(embedded_eos::CLIENT_ID, 6),
            client_secret: Self::decode_embedded(embedded_eos::CLIENT_SECRET, 7),
            force_relays: embedded_eos::FORCE_RELAYS,
        };
        cfg.trim_fields();
        cfg
    }

    pub fn load() -> Self {
        let mut cfg = Self::embedded_defaults();

        for path in Self::candidate_config_paths() {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(mut parsed) = serde_json::from_str::<Self>(&raw) {
                    parsed.trim_fields();
                    if !Self::is_placeholder_val(&parsed.product_name) {
                        cfg.product_name = parsed.product_name.clone();
                    }
                    if !Self::is_placeholder_val(&parsed.product_version) {
                        cfg.product_version = parsed.product_version.clone();
                    }
                    if !Self::is_placeholder_val(&parsed.product_id) {
                        cfg.product_id = parsed.product_id.clone();
                    }
                    if !Self::is_placeholder_val(&parsed.sandbox_id) {
                        cfg.sandbox_id = parsed.sandbox_id.clone();
                    }
                    if !Self::is_placeholder_val(&parsed.deployment_id) {
                        cfg.deployment_id = parsed.deployment_id.clone();
                    }
                    if !Self::is_placeholder_val(&parsed.client_id) {
                        cfg.client_id = parsed.client_id.clone();
                    }
                    if !Self::is_placeholder_val(&parsed.client_secret) {
                        cfg.client_secret = parsed.client_secret.clone();
                    }
                    if parsed.is_configured() {
                        cfg.force_relays = parsed.force_relays;
                    }
                    break;
                }
            }
        }

        if let Ok(v) = std::env::var("ANTERIO_EOS_PRODUCT_NAME") {
            if !v.trim().is_empty() {
                cfg.product_name = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("ANTERIO_EOS_PRODUCT_VERSION") {
            if !v.trim().is_empty() {
                cfg.product_version = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("ANTERIO_EOS_PRODUCT_ID") {
            if !v.trim().is_empty() {
                cfg.product_id = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("ANTERIO_EOS_SANDBOX_ID") {
            if !v.trim().is_empty() {
                cfg.sandbox_id = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("ANTERIO_EOS_DEPLOYMENT_ID") {
            if !v.trim().is_empty() {
                cfg.deployment_id = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("ANTERIO_EOS_CLIENT_ID") {
            if !v.trim().is_empty() {
                cfg.client_id = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("ANTERIO_EOS_CLIENT_SECRET") {
            if !v.trim().is_empty() {
                cfg.client_secret = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("ANTERIO_EOS_FORCE_RELAYS") {
            cfg.force_relays = matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes");
        }

        cfg.trim_fields();
        cfg
    }

    pub fn candidate_config_paths() -> Vec<PathBuf> {
        let mut list = Vec::new();
        list.push(PathBuf::from("settings").join(EOS_CONFIG_FILE_NAME));
        list.push(PathBuf::from(EOS_CONFIG_FILE_NAME));
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let p_settings = dir.join("settings").join(EOS_CONFIG_FILE_NAME);
                if !list.contains(&p_settings) {
                    list.push(p_settings);
                }
                let p_root = dir.join(EOS_CONFIG_FILE_NAME);
                if !list.contains(&p_root) {
                    list.push(p_root);
                }
            }
        }
        list
    }

    pub fn trim_fields(&mut self) {
        self.product_name = self.product_name.trim().to_string();
        if self.product_name.is_empty() {
            self.product_name = DEFAULT_EOS_PRODUCT_NAME.to_string();
        }
        self.product_version = self.product_version.trim().to_string();
        if self.product_version.is_empty() {
            self.product_version = DEFAULT_EOS_PRODUCT_VERSION.to_string();
        }
        self.product_id = self.product_id.trim().to_string();
        self.sandbox_id = self.sandbox_id.trim().to_string();
        self.deployment_id = self.deployment_id.trim().to_string();
        self.client_id = self.client_id.trim().to_string();
        self.client_secret = self.client_secret.trim().to_string();
    }

    fn is_placeholder_val(s: &str) -> bool {
        let up = s.trim().to_ascii_uppercase();
        up.is_empty()
            || up.contains("ВАШ_")
            || up.contains("YOUR_")
            || up.contains("PLACEHOLDER")
            || up == "..."
    }

    pub fn is_configured(&self) -> bool {
        !Self::is_placeholder_val(&self.product_id)
            && !Self::is_placeholder_val(&self.sandbox_id)
            && !Self::is_placeholder_val(&self.deployment_id)
            && !Self::is_placeholder_val(&self.client_id)
            && !Self::is_placeholder_val(&self.client_secret)
    }
}