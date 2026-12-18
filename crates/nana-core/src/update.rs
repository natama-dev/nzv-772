use serde::{Deserialize, Serialize};

pub const UPDATE_APP_NANA: &str = "nana";
pub const UPDATE_APP_HOST: &str = "nana-host";
pub const UPDATE_APPS: [&str; 2] = [UPDATE_APP_NANA, UPDATE_APP_HOST];
pub const UPDATE_MANIFEST_PATH: &str = "/update/manifest";
pub const UPDATE_APK_PATH_PREFIX: &str = "/update/apk/";
pub const MAX_UPDATE_VERSION_BYTES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateApp {
    pub app: String,
    pub version: String,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub version: String,
    pub apps: Vec<UpdateApp>,
}

impl UpdateManifest {
    pub fn app(&self, app: &str) -> Option<&UpdateApp> {
        self.apps.iter().find(|entry| entry.app == app)
    }
}

pub fn valid_update_app(app: &str) -> bool {
    UPDATE_APPS.contains(&app)
}

pub fn update_apk_path(app: &str) -> Option<String> {
    if valid_update_app(app) {
        Some(format!("{}{}", UPDATE_APK_PATH_PREFIX, app))
    } else {
        None
    }
}

pub fn valid_update_version(version: &str) -> bool {
    let trimmed = version.trim();
    !trimmed.is_empty()
        && trimmed.len() <= MAX_UPDATE_VERSION_BYTES
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_'))
}

pub fn valid_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_app_names_are_closed() {
        assert!(valid_update_app("nana"));
        assert!(valid_update_app("nana-host"));
        assert!(!valid_update_app(""));
        assert!(!valid_update_app("nana.apk"));
        assert!(!valid_update_app("../nana"));
        assert!(!valid_update_app("NANA"));
        assert!(!valid_update_app("nana/host"));
    }

    #[test]
    fn update_paths_are_built_only_for_known_apps() {
        assert_eq!(update_apk_path("nana").as_deref(), Some("/update/apk/nana"));
        assert_eq!(
            update_apk_path("nana-host").as_deref(),
            Some("/update/apk/nana-host")
        );
        assert_eq!(update_apk_path("other"), None);
    }

    #[test]
    fn update_version_validation() {
        assert!(valid_update_version("1.0.0"));
        assert!(valid_update_version("1.0.0-rc.1+build5"));
        assert!(!valid_update_version(""));
        assert!(!valid_update_version("1.0.0/../x"));
        assert!(!valid_update_version("version with spaces"));
        assert!(!valid_update_version(&"1".repeat(33)));
    }

    #[test]
    fn sha256_hex_validation() {
        assert!(valid_sha256_hex(&"a".repeat(64)));
        assert!(valid_sha256_hex(&"0123456789abcdef".repeat(4)));
        assert!(!valid_sha256_hex(&"a".repeat(63)));
        assert!(!valid_sha256_hex(&"g".repeat(64)));
    }

    #[test]
    fn manifest_lookup() {
        let manifest = UpdateManifest {
            version: "1.0.0".to_string(),
            apps: vec![UpdateApp {
                app: "nana".to_string(),
                version: "1.0.0".to_string(),
                sha256: "a".repeat(64),
                size_bytes: 42,
            }],
        };
        assert_eq!(manifest.app("nana").unwrap().size_bytes, 42);
        assert!(manifest.app("nana-host").is_none());
    }
}
