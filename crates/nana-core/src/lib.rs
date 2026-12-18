pub mod fcm;
pub mod media;
pub mod sync;
pub mod update;
pub mod youtube;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const PROTOCOL_VERSION: u16 = 1;
pub const SERVER_IDENTITY: &str = "nana-imut-host";
pub const GENERIC_ERROR_BODY: &str = "{\"error\":\"request rejected\"}";
pub const PUBLIC_KEY_LEN: usize = 32;
pub const SIGNATURE_LEN: usize = 64;
pub const NONCE_LEN: usize = 32;
pub const SESSION_TOKEN_LEN: usize = 32;
pub const PAIRING_CODE_LEN: usize = 6;
pub const RESET_CODE_LEN: usize = 6;
pub const MAX_ACCOUNTS: usize = 2;
pub const MAX_DEVICES: usize = 2;
pub const MAX_AVATAR_BYTES: usize = 262_144;
pub const MAX_MLS_PAYLOAD_BYTES: usize = 1_048_576;
pub const PIN_MAX_FAILURES: u32 = 5;
pub const PIN_LOCKOUT_SECS: i64 = 3600;
pub const MEDIA_EXPORTER_LABEL: &str = "nana-imut media key v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandshakeRequest {
    pub protocol_version: u16,
    pub device_public_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandshakeResponse {
    pub challenge: String,
    pub expires_in_seconds: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyRequest {
    pub device_public_key: String,
    pub challenge: String,
    pub signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyResponse {
    pub session_token: String,
    pub expires_in_seconds: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusResponse {
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairRequest {
    pub protocol_version: u16,
    pub code: String,
    pub device_public_key: String,
    pub username: String,
    pub password: String,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairResponse {
    pub account_id: i64,
    pub host_public_key: String,
    pub partner_public_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginResponse {
    pub session_token: String,
    pub expires_in_seconds: u64,
    pub account_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartnerInfoResponse {
    pub host_public_key: String,
    pub partner_public_key: Option<String>,
    pub partner_username: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileEntry {
    pub account_id: i64,
    pub username: String,
    pub display_name: String,
    pub avatar_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileResponse {
    pub own: ProfileEntry,
    pub partner: Option<ProfileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileUpdateRequest {
    pub display_name: String,
    pub avatar_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResetCodeResponse {
    pub code: String,
    pub expires_in_seconds: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasswordResetCompleteRequest {
    pub username: String,
    pub code: String,
    pub new_password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinResetCompleteRequest {
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyPackageUploadRequest {
    pub key_package_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyPackageResponse {
    pub key_package_hex: String,
    pub partner_account_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MlsSendRequest {
    pub kind: String,
    pub payload_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MlsMessageEntry {
    pub id: i64,
    pub sender_account_id: i64,
    pub kind: String,
    pub payload_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MlsInboxResponse {
    pub messages: Vec<MlsMessageEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeResponse {
    pub host_unix_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MlsAckRequest {
    pub ids: Vec<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlobUploadResponse {
    pub blob_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PresenceResponse {
    pub partner_online: bool,
    pub partner_last_seen_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChallengeMessage {
    server_identity: String,
    protocol_version: u16,
    nonce: Vec<u8>,
}

pub fn challenge_message(nonce: &[u8], protocol_version: u16) -> Vec<u8> {
    let message = ChallengeMessage {
        server_identity: SERVER_IDENTITY.to_string(),
        protocol_version,
        nonce: nonce.to_vec(),
    };
    postcard::to_allocvec(&message).unwrap_or_default()
}

pub fn normalize_username(raw: &str) -> Option<String> {
    let username = raw.trim().to_lowercase();
    if username.len() < 3 || username.len() > 32 {
        return None;
    }
    if !username
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
    {
        return None;
    }
    Some(username)
}

pub fn valid_password(password: &str) -> bool {
    password.len() >= 8 && password.len() <= 256
}

pub fn valid_display_name(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty() && trimmed.chars().count() <= 40
}

pub fn valid_pairing_code(code: &str) -> bool {
    code.len() == PAIRING_CODE_LEN && code.bytes().all(|b| b.is_ascii_digit())
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

const WORD_ONSETS: [&str; 32] = [
    "ba", "be", "bi", "bo", "da", "de", "di", "do", "fa", "fe", "fi", "fo", "ga", "ge", "gi", "go",
    "ha", "he", "hi", "ho", "ja", "je", "ji", "jo", "ka", "ke", "ki", "ko", "la", "le", "li", "lo",
];
const WORD_ENDINGS: [&str; 8] = ["ma", "na", "ra", "sa", "ta", "wa", "ya", "za"];

pub fn verification_word(index: u8) -> String {
    let onset = WORD_ONSETS[(index >> 3) as usize];
    let ending = WORD_ENDINGS[(index & 0x07) as usize];
    format!("{}{}", onset, ending)
}

pub fn verification_words(
    host_public_key: &[u8],
    device_key_a: &[u8],
    device_key_b: &[u8],
) -> [String; 4] {
    let (first, second) = if device_key_a <= device_key_b {
        (device_key_a, device_key_b)
    } else {
        (device_key_b, device_key_a)
    };
    let mut hasher = Sha256::new();
    hasher.update(b"nana-imut verification words v1");
    hasher.update(host_public_key);
    hasher.update(first);
    hasher.update(second);
    let digest = hasher.finalize();
    [
        verification_word(digest[0]),
        verification_word(digest[1]),
        verification_word(digest[2]),
        verification_word(digest[3]),
    ]
}

pub fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{:02x}", byte));
    }
    out
}

pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let high = hex_value(bytes[index])?;
        let low = hex_value(bytes[index + 1])?;
        out.push((high << 4) | low);
        index += 2;
    }
    Some(out)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn hex_roundtrip() {
        let bytes = [0u8, 1, 15, 16, 127, 128, 255];
        let encoded = to_hex(&bytes);
        assert_eq!(encoded, "00010f107f80ff");
        assert_eq!(from_hex(&encoded).unwrap(), bytes.to_vec());
    }

    #[test]
    fn hex_rejects_invalid_input() {
        assert_eq!(from_hex("abc"), None);
        assert_eq!(from_hex("zz"), None);
        assert_eq!(from_hex(""), Some(Vec::new()));
    }

    #[test]
    fn challenge_message_binds_nonce_and_version() {
        let nonce_a = [7u8; NONCE_LEN];
        let nonce_b = [9u8; NONCE_LEN];
        let message_a = challenge_message(&nonce_a, PROTOCOL_VERSION);
        let message_b = challenge_message(&nonce_b, PROTOCOL_VERSION);
        let message_c = challenge_message(&nonce_a, PROTOCOL_VERSION + 1);
        assert_ne!(message_a, message_b);
        assert_ne!(message_a, message_c);
        assert_eq!(message_a, challenge_message(&nonce_a, PROTOCOL_VERSION));
    }

    #[test]
    fn wordlist_has_256_unique_words() {
        let words: HashSet<String> = (0u16..=255).map(|i| verification_word(i as u8)).collect();
        assert_eq!(words.len(), 256);
    }

    #[test]
    fn verification_words_are_order_independent_and_bound() {
        let host = [1u8; 32];
        let key_a = [2u8; 32];
        let key_b = [3u8; 32];
        let words_ab = verification_words(&host, &key_a, &key_b);
        let words_ba = verification_words(&host, &key_b, &key_a);
        assert_eq!(words_ab, words_ba);
        let other_host = [9u8; 32];
        assert_ne!(words_ab, verification_words(&other_host, &key_a, &key_b));
        let other_key = [4u8; 32];
        assert_ne!(words_ab, verification_words(&host, &key_a, &other_key));
    }

    #[test]
    fn username_normalization() {
        assert_eq!(normalize_username("  Mochi_01 ").as_deref(), Some("mochi_01"));
        assert_eq!(normalize_username("ab"), None);
        assert_eq!(normalize_username("bad name!"), None);
        assert_eq!(normalize_username(&"x".repeat(33)), None);
    }

    #[test]
    fn constant_time_eq_cases() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }
}
