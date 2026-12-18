use crate::logic::server_change::{normalize_server, DEFAULT_SERVER};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const CONFIG_FILE: &str = "app-config.json";
pub const DB_FILE: &str = "nana-imut.db";
pub const MEDIA_CACHE_DIR: &str = "media-cache";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub server: String,
    pub username: String,
    pub device_seed_hex: String,
    pub account_token: String,
    pub account_token_expires_at: i64,
    pub account_id: i64,
    pub pin_json: String,
    pub push_enabled: bool,
    pub fcm_token: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            server: DEFAULT_SERVER.to_string(),
            username: String::new(),
            device_seed_hex: String::new(),
            account_token: String::new(),
            account_token_expires_at: 0,
            account_id: 0,
            pin_json: String::new(),
            push_enabled: true,
            fcm_token: String::new(),
        }
    }
}

impl AppConfig {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(CONFIG_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, dir: &Path) -> bool {
        let path = dir.join(CONFIG_FILE);
        match serde_json::to_string(self) {
            Ok(text) => std::fs::write(&path, text).is_ok(),
            Err(_) => false,
        }
    }

    pub fn ensure_device_seed(&mut self) -> [u8; 32] {
        if let Some(bytes) = nana_core::from_hex(&self.device_seed_hex) {
            if bytes.len() == 32 {
                let mut seed = [0u8; 32];
                seed.copy_from_slice(&bytes);
                return seed;
            }
        }
        let mut seed = [0u8; 32];
        let _ = getrandom::fill(&mut seed);
        self.device_seed_hex = nana_core::to_hex(&seed);
        seed
    }

    pub fn server_host(&self) -> String {
        normalize_server(&self.server).unwrap_or_else(|| DEFAULT_SERVER.to_string())
    }

    pub fn has_valid_session(&self, now_secs: i64) -> bool {
        !self.account_token.is_empty()
            && self.account_id > 0
            && self.account_token_expires_at > now_secs + 60
    }

    pub fn clear_session(&mut self) {
        self.account_token.clear();
        self.account_token_expires_at = 0;
        self.account_id = 0;
    }

    pub fn apply_server_change(&mut self, server: &str) {
        self.server = normalize_server(server).unwrap_or_else(|| DEFAULT_SERVER.to_string());
        self.clear_session();
    }
}

pub fn db_path(dir: &Path) -> PathBuf {
    dir.join(DB_FILE)
}

pub fn media_cache_dir(dir: &Path) -> PathBuf {
    dir.join(MEDIA_CACHE_DIR)
}

pub fn wipe_pairing_data(dir: &Path) {
    let _ = std::fs::remove_file(db_path(dir));
    let cache = media_cache_dir(dir);
    if cache.exists() {
        let _ = std::fs::remove_dir_all(&cache);
    }
    let _ = std::fs::create_dir_all(&cache);
}

pub fn clear_media_cache(dir: &Path) {
    let cache = media_cache_dir(dir);
    if cache.exists() {
        let _ = std::fs::remove_dir_all(&cache);
    }
    let _ = std::fs::create_dir_all(&cache);
}

pub fn media_cache_bytes(dir: &Path) -> u64 {
    fn walk(path: &Path) -> u64 {
        let mut total = 0u64;
        if let Ok(entries) = std::fs::read_dir(path) {
            for entry in entries.flatten() {
                let entry_path = entry.path();
                if entry_path.is_dir() {
                    total += walk(&entry_path);
                } else if let Ok(meta) = entry.metadata() {
                    total += meta.len();
                }
            }
        }
        total
    }
    walk(&media_cache_dir(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nana-app-config-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn config_roundtrip() {
        let dir = temp_dir("roundtrip");
        let mut config = AppConfig::default();
        config.username = "mochi".to_string();
        config.account_token = "tok".to_string();
        config.account_id = 7;
        config.account_token_expires_at = 10_000;
        assert!(config.save(&dir));
        let loaded = AppConfig::load(&dir);
        assert_eq!(loaded.username, "mochi");
        assert_eq!(loaded.account_id, 7);
        assert_eq!(loaded.server, DEFAULT_SERVER);
    }

    #[test]
    fn session_validity_uses_expiry_margin() {
        let mut config = AppConfig::default();
        config.account_token = "tok".to_string();
        config.account_id = 1;
        config.account_token_expires_at = 1_000;
        assert!(config.has_valid_session(900));
        assert!(!config.has_valid_session(950));
        config.clear_session();
        assert!(!config.has_valid_session(900));
    }

    #[test]
    fn device_seed_is_stable_after_generation() {
        let mut config = AppConfig::default();
        let first = config.ensure_device_seed();
        let second = config.ensure_device_seed();
        assert_eq!(first, second);
        assert_eq!(config.device_seed_hex.len(), 64);
    }

    #[test]
    fn server_change_clears_session() {
        let mut config = AppConfig::default();
        config.account_token = "tok".to_string();
        config.account_id = 3;
        config.apply_server_change("HTTPS://Other.Example.com/path");
        assert_eq!(config.server, "other.example.com");
        assert!(!config.has_valid_session(0));
    }

    #[test]
    fn cache_bytes_counts_files() {
        let dir = temp_dir("cache");
        let cache = media_cache_dir(&dir);
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("a.bin"), vec![0u8; 100]).unwrap();
        assert_eq!(media_cache_bytes(&dir), 100);
        clear_media_cache(&dir);
        assert_eq!(media_cache_bytes(&dir), 0);
    }
}
