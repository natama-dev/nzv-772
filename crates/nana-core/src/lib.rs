use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u16 = 1;
pub const SERVER_IDENTITY: &str = "nana-imut-host";
pub const GENERIC_ERROR_BODY: &str = "{\"error\":\"request rejected\"}";
pub const PUBLIC_KEY_LEN: usize = 32;
pub const SIGNATURE_LEN: usize = 64;
pub const NONCE_LEN: usize = 32;
pub const SESSION_TOKEN_LEN: usize = 32;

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
}
