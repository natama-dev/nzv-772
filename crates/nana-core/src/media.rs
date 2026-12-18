use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    ChaCha20Poly1305, Nonce,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const LIBRARY_EXPORTER_LABEL: &str = "nana-imut library key v1";
pub const LIBRARY_EXPORTER_CONTEXT: &[u8] = b"library-v1";
pub const MEDIA_KEY_LEN: usize = 32;
pub const MEDIA_CHUNK_SIZE: u64 = 1_048_576;
pub const MEDIA_NONCE_LEN: usize = 12;
pub const FILE_ID_HEX_LEN: usize = 32;
pub const MAX_LIBRARY_ENTRIES: usize = 10_000;
pub const MAX_SOURCE_PATH_BYTES: usize = 4_096;
pub const MEDIA_SESSION_TTL_SECS: u64 = 43_200;

pub const VIDEO_EXTENSIONS: [&str; 12] = [
    "mp4", "mkv", "webm", "mov", "avi", "m4v", "ts", "wmv", "flv", "mpg", "mpeg", "3gp",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub file_id: String,
    pub title: String,
    pub duration_ms: Option<i64>,
    pub size_bytes: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub needs_transcode: bool,
    pub has_thumbnail: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryResponse {
    pub entries: Vec<LibraryEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryStatusResponse {
    pub folder_ok: bool,
    pub video_count: u64,
    pub ffmpeg_available: bool,
    pub ffprobe_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RescanResponse {
    pub added: u64,
    pub removed: u64,
    pub updated: u64,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryAddRequest {
    pub source_path: String,
    #[serde(rename = "move")]
    pub move_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryAddResponse {
    pub file_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryKeyRequest {
    pub key_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaSessionKeyRequest {
    pub session_id: String,
    pub key_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaSessionEndRequest {
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaManifest {
    pub file_id: String,
    pub session_id: String,
    pub total_size: u64,
    pub chunk_size: u64,
    pub chunk_count: u64,
    pub duration_ms: Option<i64>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub transcode_state: String,
    pub stream_format: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscodeKind {
    None,
    Remux,
    Full,
}

pub fn transcode_kind(
    container_extension: &str,
    video_codec: Option<&str>,
    audio_codec: Option<&str>,
) -> TranscodeKind {
    let video_ok = matches!(video_codec, Some("h264"));
    let audio_ok = matches!(audio_codec, None | Some("aac") | Some("mp3"));
    if !video_ok || !audio_ok {
        return TranscodeKind::Full;
    }
    let container = container_extension.to_ascii_lowercase();
    if container == "mp4" || container == "m4v" {
        TranscodeKind::None
    } else {
        TranscodeKind::Remux
    }
}

pub fn valid_file_id(file_id: &str) -> bool {
    file_id.len() == FILE_ID_HEX_LEN && file_id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn valid_media_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id.len() <= 64
        && session_id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_video_extension(extension: &str) -> bool {
    let lowered = extension.to_ascii_lowercase();
    VIDEO_EXTENSIONS.contains(&lowered.as_str())
}

pub fn file_id_for(relative_path: &str, size_bytes: u64, mtime_secs: i64) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"nana-imut file id v1");
    hasher.update(relative_path.as_bytes());
    hasher.update(size_bytes.to_le_bytes());
    hasher.update(mtime_secs.to_le_bytes());
    let digest = hasher.finalize();
    crate::to_hex(&digest[..16])
}

pub fn media_chunk_nonce(session_id: &str, file_id: &str, chunk_index: u64) -> [u8; MEDIA_NONCE_LEN] {
    let mut hasher = Sha256::new();
    hasher.update(b"nana-imut media nonce v1");
    hasher.update(session_id.as_bytes());
    hasher.update(file_id.as_bytes());
    hasher.update(chunk_index.to_le_bytes());
    let digest = hasher.finalize();
    let mut nonce = [0u8; MEDIA_NONCE_LEN];
    nonce.copy_from_slice(&digest[..MEDIA_NONCE_LEN]);
    nonce
}

fn media_chunk_aad(session_id: &str, file_id: &str, chunk_index: u64) -> Vec<u8> {
    let mut aad = Vec::with_capacity(64);
    aad.extend_from_slice(b"nana-imut media chunk v1");
    aad.extend_from_slice(session_id.as_bytes());
    aad.extend_from_slice(file_id.as_bytes());
    aad.extend_from_slice(&chunk_index.to_le_bytes());
    aad
}

pub fn encrypt_media_chunk(
    key: &[u8],
    session_id: &str,
    file_id: &str,
    chunk_index: u64,
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    if key.len() != MEDIA_KEY_LEN {
        return Err("invalid media key length".to_string());
    }
    let cipher = ChaCha20Poly1305::new_from_slice(key).map_err(|error| error.to_string())?;
    let nonce_bytes = media_chunk_nonce(session_id, file_id, chunk_index);
    let nonce = Nonce::try_from(nonce_bytes.as_slice()).map_err(|error| error.to_string())?;
    let aad = media_chunk_aad(session_id, file_id, chunk_index);
    cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|error| error.to_string())
}

pub fn decrypt_media_chunk(
    key: &[u8],
    session_id: &str,
    file_id: &str,
    chunk_index: u64,
    ciphertext: &[u8],
) -> Result<Vec<u8>, String> {
    if key.len() != MEDIA_KEY_LEN {
        return Err("invalid media key length".to_string());
    }
    let cipher = ChaCha20Poly1305::new_from_slice(key).map_err(|error| error.to_string())?;
    let nonce_bytes = media_chunk_nonce(session_id, file_id, chunk_index);
    let nonce = Nonce::try_from(nonce_bytes.as_slice()).map_err(|error| error.to_string())?;
    let aad = media_chunk_aad(session_id, file_id, chunk_index);
    cipher
        .decrypt(
            &nonce,
            Payload {
                msg: ciphertext,
                aad: &aad,
            },
        )
        .map_err(|error| error.to_string())
}

fn thumbnail_aad(file_id: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(48);
    aad.extend_from_slice(b"nana-imut thumbnail v1");
    aad.extend_from_slice(file_id.as_bytes());
    aad
}

pub fn encrypt_thumbnail(
    key: &[u8],
    file_id: &str,
    nonce_bytes: &[u8; MEDIA_NONCE_LEN],
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    if key.len() != MEDIA_KEY_LEN {
        return Err("invalid library key length".to_string());
    }
    let cipher = ChaCha20Poly1305::new_from_slice(key).map_err(|error| error.to_string())?;
    let nonce = Nonce::try_from(nonce_bytes.as_slice()).map_err(|error| error.to_string())?;
    let aad = thumbnail_aad(file_id);
    let ciphertext = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|error| error.to_string())?;
    let mut out = Vec::with_capacity(MEDIA_NONCE_LEN + ciphertext.len());
    out.extend_from_slice(nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

pub fn decrypt_thumbnail(key: &[u8], file_id: &str, wire: &[u8]) -> Result<Vec<u8>, String> {
    if key.len() != MEDIA_KEY_LEN || wire.len() <= MEDIA_NONCE_LEN {
        return Err("invalid library key or thumbnail payload".to_string());
    }
    let cipher = ChaCha20Poly1305::new_from_slice(key).map_err(|error| error.to_string())?;
    let nonce = Nonce::try_from(&wire[..MEDIA_NONCE_LEN]).map_err(|error| error.to_string())?;
    let aad = thumbnail_aad(file_id);
    cipher
        .decrypt(
            &nonce,
            Payload {
                msg: &wire[MEDIA_NONCE_LEN..],
                aad: &aad,
            },
        )
        .map_err(|error| error.to_string())
}

pub fn chunk_count_for(total_size: u64, chunk_size: u64) -> u64 {
    if total_size == 0 || chunk_size == 0 {
        return 0;
    }
    total_size.div_ceil(chunk_size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcode_decision_matrix() {
        assert_eq!(
            transcode_kind("mp4", Some("h264"), Some("aac")),
            TranscodeKind::None
        );
        assert_eq!(
            transcode_kind("m4v", Some("h264"), None),
            TranscodeKind::None
        );
        assert_eq!(
            transcode_kind("mkv", Some("h264"), Some("aac")),
            TranscodeKind::Remux
        );
        assert_eq!(
            transcode_kind("mov", Some("h264"), Some("mp3")),
            TranscodeKind::Remux
        );
        assert_eq!(
            transcode_kind("mp4", Some("hevc"), Some("aac")),
            TranscodeKind::Full
        );
        assert_eq!(
            transcode_kind("webm", Some("vp9"), Some("opus")),
            TranscodeKind::Full
        );
        assert_eq!(
            transcode_kind("avi", Some("mpeg4"), Some("mp3")),
            TranscodeKind::Full
        );
        assert_eq!(
            transcode_kind("mp4", Some("h264"), Some("ac3")),
            TranscodeKind::Full
        );
        assert_eq!(transcode_kind("mp4", None, None), TranscodeKind::Full);
    }

    #[test]
    fn chunk_crypto_roundtrip_and_binding() {
        let key = [7u8; MEDIA_KEY_LEN];
        let file_id = file_id_for("movie.mp4", 100, 5);
        let plaintext = vec![42u8; 1000];
        let ciphertext = encrypt_media_chunk(&key, "sess1", &file_id, 3, &plaintext).unwrap();
        assert_eq!(
            decrypt_media_chunk(&key, "sess1", &file_id, 3, &ciphertext).unwrap(),
            plaintext
        );
        assert!(decrypt_media_chunk(&key, "sess2", &file_id, 3, &ciphertext).is_err());
        assert!(decrypt_media_chunk(&key, "sess1", &file_id, 4, &ciphertext).is_err());
        assert!(decrypt_media_chunk(&[8u8; MEDIA_KEY_LEN], "sess1", &file_id, 3, &ciphertext).is_err());
        let mut tampered = ciphertext.clone();
        tampered[0] ^= 1;
        assert!(decrypt_media_chunk(&key, "sess1", &file_id, 3, &tampered).is_err());
        assert_ne!(
            media_chunk_nonce("sess1", &file_id, 3),
            media_chunk_nonce("sess1", &file_id, 4)
        );
        assert_ne!(
            media_chunk_nonce("sess1", &file_id, 3),
            media_chunk_nonce("sess2", &file_id, 3)
        );
    }

    #[test]
    fn thumbnail_crypto_roundtrip() {
        let key = [3u8; MEDIA_KEY_LEN];
        let file_id = file_id_for("clip.mkv", 50, 9);
        let nonce = [1u8; MEDIA_NONCE_LEN];
        let wire = encrypt_thumbnail(&key, &file_id, &nonce, b"\xff\xd8jpeg").unwrap();
        assert_eq!(decrypt_thumbnail(&key, &file_id, &wire).unwrap(), b"\xff\xd8jpeg");
        assert!(decrypt_thumbnail(&key, "00", &wire).is_err());
        assert!(decrypt_thumbnail(&[4u8; MEDIA_KEY_LEN], &file_id, &wire).is_err());
    }

    #[test]
    fn file_id_stable_and_sensitive() {
        let a = file_id_for("a/b.mp4", 10, 100);
        assert_eq!(a, file_id_for("a/b.mp4", 10, 100));
        assert_ne!(a, file_id_for("a/b.mp4", 11, 100));
        assert_ne!(a, file_id_for("a/b.mp4", 10, 101));
        assert_ne!(a, file_id_for("a/c.mp4", 10, 100));
        assert!(valid_file_id(&a));
        assert!(!valid_file_id("xyz"));
        assert!(valid_media_session_id("0123456789abcdef"));
        assert!(!valid_media_session_id(""));
        assert!(!valid_media_session_id("not hex!"));
        assert_eq!(chunk_count_for(0, MEDIA_CHUNK_SIZE), 0);
        assert_eq!(chunk_count_for(1, MEDIA_CHUNK_SIZE), 1);
        assert_eq!(chunk_count_for(MEDIA_CHUNK_SIZE + 1, MEDIA_CHUNK_SIZE), 2);
    }
}
