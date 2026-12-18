use serde::{Deserialize, Serialize};

pub const FCM_PROJECT_ID: &str = "nana-imut-37a2b";
pub const FCM_DATA_VERSION: &str = "1";
pub const FCM_TYPE_MLS: &str = "mls";
pub const FCM_TYPE_PRESENCE: &str = "presence";
pub const MIN_FID_BYTES: usize = 8;
pub const MAX_FID_BYTES: usize = 512;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FcmRegisterRequest {
    pub fid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FcmStatusResponse {
    pub configured: bool,
}

pub fn valid_fid(fid: &str) -> bool {
    fid.len() >= MIN_FID_BYTES
        && fid.len() <= MAX_FID_BYTES
        && fid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b':' || b == b'.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fid_validation() {
        assert!(valid_fid("cX9k2LmN8pQrStUvWxYz01"));
        assert!(valid_fid("fcm-token:APA91bExample_123-ABC"));
        assert!(!valid_fid("short"));
        assert!(!valid_fid("has space in it"));
        assert!(!valid_fid("quote\"inside"));
        assert!(!valid_fid(&"a".repeat(MAX_FID_BYTES + 1)));
        assert!(valid_fid(&"a".repeat(MAX_FID_BYTES)));
    }

    #[test]
    fn fcm_constants() {
        assert_eq!(FCM_PROJECT_ID, "nana-imut-37a2b");
        assert_eq!(FCM_DATA_VERSION, "1");
        assert_eq!(FCM_TYPE_MLS, "mls");
        assert_eq!(FCM_TYPE_PRESENCE, "presence");
    }
}
