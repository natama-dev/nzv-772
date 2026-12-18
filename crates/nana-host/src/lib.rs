pub mod fcm;
pub mod library;
pub mod runtime;
pub mod strings;
pub mod update;
pub mod youtube;

use argon2::{
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Argon2,
};
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use ed25519_dalek::{Signature, SigningKey, VerifyingKey};
use library::{generate_thumbnail, probe_file, run_transcode, scan_video_dir, LibraryConfig};
use nana_core::{
    challenge_message, constant_time_eq, from_hex,
    media::{
        chunk_count_for, encrypt_media_chunk, encrypt_thumbnail, transcode_kind, valid_file_id,
        valid_media_session_id, LibraryAddRequest, LibraryAddResponse, LibraryEntry,
        LibraryKeyRequest, LibraryResponse, LibraryStatusResponse, MediaManifest,
        MediaSessionEndRequest, MediaSessionKeyRequest, RescanResponse, TranscodeKind,
        MAX_LIBRARY_ENTRIES, MAX_SOURCE_PATH_BYTES, MEDIA_CHUNK_SIZE, MEDIA_KEY_LEN,
        MEDIA_NONCE_LEN, MEDIA_SESSION_TTL_SECS,
    },
    normalize_username,
    sync::{valid_blob_id, MAX_BLOBS_PER_RECIPIENT, MAX_BLOB_BYTES},
    to_hex, valid_display_name, valid_pairing_code, valid_password,
    fcm::FcmRegisterRequest,
    youtube::{
        youtube_error_body, YoutubeResolveRequest, YoutubeResolveResponse, YoutubeSearchRequest,
    },
    BlobUploadResponse,
    HandshakeRequest, HandshakeResponse, KeyPackageResponse, KeyPackageUploadRequest,
    LoginRequest, LoginResponse, MlsAckRequest, MlsInboxResponse, MlsMessageEntry,
    MlsSendRequest, PairRequest, PairResponse, PartnerInfoResponse,
    PasswordResetCompleteRequest, PinResetCompleteRequest, PresenceResponse, ProfileEntry,
    ProfileResponse, ProfileUpdateRequest, ResetCodeResponse, StatusResponse, TimeResponse,
    VerifyRequest, VerifyResponse, GENERIC_ERROR_BODY, MAX_ACCOUNTS, MAX_AVATAR_BYTES,
    MAX_DEVICES, MAX_MLS_PAYLOAD_BYTES, NONCE_LEN, PROTOCOL_VERSION, PUBLIC_KEY_LEN,
    SESSION_TOKEN_LEN, SIGNATURE_LEN,
};
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fmt, fs,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
    sync::{
        atomic::AtomicI64,
        Arc, Mutex, MutexGuard,
    },
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub challenge_ttl_secs: u64,
    pub session_ttl_secs: u64,
    pub rate_limit_max: u32,
    pub rate_limit_window_secs: u64,
    pub global_rate_limit_max: u32,
    pub pairing_window_ttl_secs: u64,
    pub pairing_max_attempts: u32,
    pub reset_code_ttl_secs: u64,
    pub reset_max_attempts: u32,
    pub presence_window_secs: u64,
    pub library: LibraryConfig,
    pub media_rate_limit_max: u32,
    pub media_session_ttl_secs: u64,
    pub youtube: youtube::YoutubeConfig,
    pub fcm: fcm::FcmConfig,
    pub update: update::UpdateConfig,
    pub idle_timeout_secs: u64,
    pub public_base_url: String,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            challenge_ttl_secs: 60,
            session_ttl_secs: 3600,
            rate_limit_max: 10,
            rate_limit_window_secs: 60,
            global_rate_limit_max: 100,
            pairing_window_ttl_secs: 300,
            pairing_max_attempts: 5,
            reset_code_ttl_secs: 600,
            reset_max_attempts: 5,
            presence_window_secs: 45,
            library: LibraryConfig::from_env(),
            media_rate_limit_max: 1_200,
            media_session_ttl_secs: MEDIA_SESSION_TTL_SECS,
            youtube: youtube::YoutubeConfig::default(),
            fcm: fcm::FcmConfig::default(),
            update: update::UpdateConfig::default(),
            idle_timeout_secs: runtime::DEFAULT_IDLE_TIMEOUT_SECS,
            public_base_url: std::env::var("NANA_PUBLIC_BASE_URL")
                .unwrap_or_else(|_| runtime::DEFAULT_PUBLIC_BASE_URL.to_string()),
        }
    }
}

#[derive(Debug)]
pub enum HostError {
    Database(String),
    InvalidPublicKey,
    Randomness,
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostError::Database(message) => write!(f, "database error: {}", message),
            HostError::InvalidPublicKey => write!(f, "invalid public key"),
            HostError::Randomness => write!(f, "randomness unavailable"),
        }
    }
}

impl std::error::Error for HostError {}

struct RateLimiter {
    per_key: HashMap<String, Vec<i64>>,
    global: Vec<i64>,
}

impl RateLimiter {
    fn new() -> Self {
        Self {
            per_key: HashMap::new(),
            global: Vec::new(),
        }
    }

    fn limited(&mut self, key: &str, max: u32, global_max: u32, window_secs: u64) -> bool {
        let now = now_seconds();
        let window = window_secs as i64;
        self.global.retain(|time| now - *time < window);
        if self.global.len() >= global_max as usize {
            return true;
        }
        let entries = self.per_key.entry(key.to_string()).or_default();
        entries.retain(|time| now - *time < window);
        if entries.len() >= max as usize {
            return true;
        }
        entries.push(now);
        self.global.push(now);
        if self.per_key.len() > 4096 {
            self.per_key.retain(|_, times| !times.is_empty());
        }
        false
    }
}

#[derive(Debug, Clone)]
struct SessionInfo {
    public_key: Vec<u8>,
    account_id: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TranscodeJobState {
    Running,
    Done,
    Failed,
}

struct MediaSessionState {
    session_id: String,
    key: [u8; MEDIA_KEY_LEN],
    account_id: i64,
    expires_at: i64,
}

#[derive(Debug, Clone)]
struct LibraryRow {
    file_id: String,
    relative_path: String,
    title: String,
    extension: String,
    size_bytes: u64,
    duration_ms: Option<i64>,
    width: Option<u32>,
    height: Option<u32>,
    video_codec: Option<String>,
    audio_codec: Option<String>,
}

pub struct HostState {
    db: Mutex<Connection>,
    config: HostConfig,
    limiter: Mutex<RateLimiter>,
    host_signing_key: SigningKey,
    dummy_password_hash: String,
    media_session: Mutex<Option<MediaSessionState>>,
    library_key: Mutex<Option<[u8; MEDIA_KEY_LEN]>>,
    media_limiter: Mutex<RateLimiter>,
    transcode_jobs: Mutex<HashMap<String, (TranscodeJobState, i64)>>,
    youtube_key: Mutex<Option<String>>,
    youtube_key_path: Option<PathBuf>,
    youtube_http: reqwest::Client,
    fcm_account: Mutex<Option<fcm::ServiceAccount>>,
    fcm_service_account_path: Option<PathBuf>,
    fcm_token: Mutex<Option<fcm::CachedToken>>,
    fcm_last_push: Mutex<HashMap<String, i64>>,
    fcm_transport: Mutex<Arc<dyn fcm::FcmTransport>>,
    last_activity_ms: AtomicI64,
    started_at_ms: i64,
    data_dir: Option<PathBuf>,
    tunnel_token: Mutex<Option<String>>,
    tunnel_token_path: Option<PathBuf>,
    update_hash_cache: Mutex<HashMap<String, (u64, i64, String)>>,
}

impl HostState {
    pub fn open(path: &str, config: HostConfig) -> Result<Self, HostError> {
        let connection =
            Connection::open(path).map_err(|error| HostError::Database(error.to_string()))?;
        let key_path = std::path::Path::new(path)
            .parent()
            .map(|parent| parent.join("youtube-api-key"))
            .or_else(|| Some(PathBuf::from("youtube-api-key")));
        let fcm_path = std::path::Path::new(path)
            .parent()
            .map(|parent| parent.join("fcm-service-account.json"))
            .or_else(|| Some(PathBuf::from("fcm-service-account.json")));
        let data_dir = std::path::Path::new(path)
            .parent()
            .map(|parent| parent.to_path_buf())
            .filter(|parent| !parent.as_os_str().is_empty())
            .or_else(|| Some(PathBuf::from(".")));
        let tunnel_path = data_dir
            .as_ref()
            .map(|dir| dir.join(runtime::TUNNEL_TOKEN_FILE_NAME));
        Self::from_connection(
            connection,
            config,
            key_path,
            fcm_path,
            data_dir,
            tunnel_path,
        )
    }

    pub fn in_memory(config: HostConfig) -> Result<Self, HostError> {
        let connection = Connection::open_in_memory()
            .map_err(|error| HostError::Database(error.to_string()))?;
        Self::from_connection(connection, config, None, None, None, None)
    }

    fn from_connection(
        connection: Connection,
        config: HostConfig,
        youtube_key_path: Option<PathBuf>,
        fcm_service_account_path: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        tunnel_token_path: Option<PathBuf>,
    ) -> Result<Self, HostError> {
        let db_error = |error: rusqlite::Error| HostError::Database(error.to_string());
        connection
            .execute_batch("PRAGMA busy_timeout = 5000; PRAGMA foreign_keys = ON;")
            .map_err(db_error)?;
        let has_account_column = connection
            .prepare("SELECT account_id FROM sessions LIMIT 0")
            .is_ok();
        if !has_account_column {
            connection
                .execute_batch("DROP TABLE IF EXISTS sessions;")
                .map_err(db_error)?;
        }
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS meta (
                    key TEXT PRIMARY KEY,
                    value BLOB NOT NULL
                );
                CREATE TABLE IF NOT EXISTS accounts (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    username TEXT NOT NULL UNIQUE,
                    password_hash TEXT NOT NULL,
                    display_name TEXT NOT NULL,
                    avatar BLOB NOT NULL DEFAULT X'',
                    created_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS devices (
                    public_key BLOB PRIMARY KEY,
                    account_id INTEGER REFERENCES accounts(id),
                    paired_at INTEGER NOT NULL,
                    revoked_at INTEGER
                );
                CREATE TABLE IF NOT EXISTS challenges (
                    nonce BLOB PRIMARY KEY,
                    public_key BLOB NOT NULL,
                    expires_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS sessions (
                    token_hash BLOB PRIMARY KEY,
                    public_key BLOB NOT NULL,
                    account_id INTEGER REFERENCES accounts(id),
                    expires_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS pairing_windows (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    code_salt BLOB NOT NULL,
                    code_hash BLOB NOT NULL,
                    expires_at INTEGER NOT NULL,
                    attempts INTEGER NOT NULL DEFAULT 0,
                    consumed INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS reset_codes (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    account_id INTEGER NOT NULL REFERENCES accounts(id),
                    kind TEXT NOT NULL,
                    code_salt BLOB NOT NULL,
                    code_hash BLOB NOT NULL,
                    expires_at INTEGER NOT NULL,
                    attempts INTEGER NOT NULL DEFAULT 0,
                    used INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS mls_key_packages (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    account_id INTEGER NOT NULL REFERENCES accounts(id),
                    public_key BLOB NOT NULL,
                    package BLOB NOT NULL,
                    created_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS mls_messages (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    recipient_account_id INTEGER NOT NULL REFERENCES accounts(id),
                    sender_account_id INTEGER NOT NULL REFERENCES accounts(id),
                    kind TEXT NOT NULL,
                    payload BLOB NOT NULL,
                    created_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS blobs (
                    id TEXT PRIMARY KEY,
                    uploader_account_id INTEGER NOT NULL REFERENCES accounts(id),
                    recipient_account_id INTEGER NOT NULL REFERENCES accounts(id),
                    data BLOB NOT NULL,
                    created_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS library_files (
                    file_id TEXT PRIMARY KEY,
                    relative_path TEXT NOT NULL UNIQUE,
                    title TEXT NOT NULL,
                    extension TEXT NOT NULL,
                    size_bytes INTEGER NOT NULL,
                    mtime_secs INTEGER NOT NULL,
                    duration_ms INTEGER,
                    width INTEGER,
                    height INTEGER,
                    video_codec TEXT,
                    audio_codec TEXT,
                    scanned_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS yt_search_cache (
                    cache_key TEXT PRIMARY KEY,
                    response_json TEXT NOT NULL,
                    fetched_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS yt_video_cache (
                    video_id TEXT PRIMARY KEY,
                    video_json TEXT NOT NULL,
                    fetched_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS yt_quota (
                    day TEXT PRIMARY KEY,
                    search_calls INTEGER NOT NULL DEFAULT 0,
                    units INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS fcm_registrations (
                    account_id INTEGER NOT NULL REFERENCES accounts(id),
                    public_key BLOB NOT NULL,
                    fid TEXT NOT NULL,
                    updated_at INTEGER NOT NULL,
                    PRIMARY KEY (account_id, public_key)
                );",
            )
            .map_err(db_error)?;
        let legacy = connection
            .prepare("SELECT public_key, added_at FROM paired_devices")
            .is_ok();
        if legacy {
            connection
                .execute_batch(
                    "INSERT OR IGNORE INTO devices (public_key, account_id, paired_at, revoked_at)
                     SELECT public_key, NULL, added_at, NULL FROM paired_devices;
                     DROP TABLE paired_devices;",
                )
                .map_err(db_error)?;
        }
        let has_last_seen = connection
            .prepare("SELECT last_seen_ms FROM accounts LIMIT 0")
            .is_ok();
        if !has_last_seen {
            connection
                .execute_batch(
                    "ALTER TABLE accounts ADD COLUMN last_seen_ms INTEGER NOT NULL DEFAULT 0;",
                )
                .map_err(db_error)?;
        }
        let host_signing_key = load_or_create_host_key(&connection)?;
        let dummy_password_hash = hash_password(&to_hex(
            &random_bytes(16).ok_or(HostError::Randomness)?,
        ))
        .ok_or(HostError::Randomness)?;
        let youtube_key = youtube::load_youtube_key(
            &config.youtube.api_key,
            youtube_key_path.as_deref(),
        );
        let fcm_account =
            fcm::load_service_account(&config.fcm, fcm_service_account_path.as_deref());
        let tunnel_token = runtime::load_tunnel_token(tunnel_token_path.as_deref());
        let started_at_ms = now_ms();
        Ok(Self {
            db: Mutex::new(connection),
            config,
            limiter: Mutex::new(RateLimiter::new()),
            host_signing_key,
            dummy_password_hash,
            media_session: Mutex::new(None),
            library_key: Mutex::new(None),
            media_limiter: Mutex::new(RateLimiter::new()),
            transcode_jobs: Mutex::new(HashMap::new()),
            youtube_key: Mutex::new(youtube_key),
            youtube_key_path,
            youtube_http: reqwest::Client::new(),
            fcm_account: Mutex::new(fcm_account),
            fcm_service_account_path,
            fcm_token: Mutex::new(None),
            fcm_last_push: Mutex::new(HashMap::new()),
            fcm_transport: Mutex::new(Arc::new(fcm::ReqwestFcmTransport::new())),
            last_activity_ms: AtomicI64::new(started_at_ms),
            started_at_ms,
            data_dir,
            tunnel_token: Mutex::new(tunnel_token),
            tunnel_token_path,
            update_hash_cache: Mutex::new(HashMap::new()),
        })
    }

    pub fn host_public_key(&self) -> [u8; PUBLIC_KEY_LEN] {
        self.host_signing_key.verifying_key().to_bytes()
    }

    pub fn host_public_key_hex(&self) -> String {
        to_hex(&self.host_public_key())
    }

    pub fn add_paired_device(&self, public_key: &[u8]) -> Result<(), HostError> {
        if public_key.len() != PUBLIC_KEY_LEN {
            return Err(HostError::InvalidPublicKey);
        }
        let db = self.lock_db();
        db.execute(
            "INSERT INTO devices (public_key, account_id, paired_at, revoked_at)
             VALUES (?1, NULL, ?2, NULL)
             ON CONFLICT(public_key) DO UPDATE SET revoked_at = NULL, paired_at = ?2",
            params![public_key, now_seconds()],
        )
        .map_err(|error| HostError::Database(error.to_string()))?;
        Ok(())
    }

    pub fn open_pairing_window(&self) -> Result<String, HostError> {
        let code = numeric_code().ok_or(HostError::Randomness)?;
        let salt = random_bytes(16).ok_or(HostError::Randomness)?;
        let hash = code_hash(&salt, &code);
        let db = self.lock_db();
        db.execute("UPDATE pairing_windows SET consumed = 1 WHERE consumed = 0", [])
            .map_err(|error| HostError::Database(error.to_string()))?;
        db.execute(
            "INSERT INTO pairing_windows (code_salt, code_hash, expires_at, attempts, consumed)
             VALUES (?1, ?2, ?3, 0, 0)",
            params![
                salt,
                hash,
                now_seconds() + self.config.pairing_window_ttl_secs as i64
            ],
        )
        .map_err(|error| HostError::Database(error.to_string()))?;
        Ok(code)
    }

    pub fn issue_password_reset_code(&self, username: &str) -> Option<String> {
        let username = normalize_username(username)?;
        let account_id = {
            let db = self.lock_db();
            db.query_row(
                "SELECT id FROM accounts WHERE username = ?1",
                params![username],
                |row| row.get::<_, i64>(0),
            )
            .ok()?
        };
        self.issue_reset_code(account_id, "password")
    }

    fn issue_reset_code(&self, account_id: i64, kind: &str) -> Option<String> {
        let code = numeric_code()?;
        let salt = random_bytes(16)?;
        let hash = code_hash(&salt, &code);
        let db = self.lock_db();
        let _ = db.execute(
            "UPDATE reset_codes SET used = 1 WHERE account_id = ?1 AND kind = ?2 AND used = 0",
            params![account_id, kind],
        );
        db.execute(
            "INSERT INTO reset_codes (account_id, kind, code_salt, code_hash, expires_at, attempts, used)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0)",
            params![
                account_id,
                kind,
                salt,
                hash,
                now_seconds() + self.config.reset_code_ttl_secs as i64
            ],
        )
        .ok()?;
        Some(code)
    }

    fn lock_db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn rate_limited(&self, key: &str) -> bool {
        let mut limiter = self
            .limiter
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        limiter.limited(
            key,
            self.config.rate_limit_max,
            self.config.global_rate_limit_max,
            self.config.rate_limit_window_secs,
        )
    }

    fn is_paired(&self, public_key: &[u8]) -> bool {
        let db = self.lock_db();
        db.query_row(
            "SELECT COUNT(*) FROM devices WHERE public_key = ?1 AND revoked_at IS NULL",
            params![public_key],
            |row| row.get::<_, i64>(0),
        )
        .map(|count| count > 0)
        .unwrap_or(false)
    }

    fn store_challenge(&self, nonce: &[u8], public_key: &[u8], expires_at: i64) -> bool {
        let db = self.lock_db();
        let _ = db.execute(
            "DELETE FROM challenges WHERE expires_at <= ?1",
            params![now_seconds()],
        );
        db.execute(
            "INSERT INTO challenges (nonce, public_key, expires_at) VALUES (?1, ?2, ?3)",
            params![nonce, public_key, expires_at],
        )
        .is_ok()
    }

    fn take_challenge(&self, nonce: &[u8]) -> Option<(Vec<u8>, i64)> {
        let db = self.lock_db();
        let found = db
            .query_row(
                "SELECT public_key, expires_at FROM challenges WHERE nonce = ?1",
                params![nonce],
                |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, i64>(1)?)),
            )
            .ok();
        if found.is_some() {
            let _ = db.execute("DELETE FROM challenges WHERE nonce = ?1", params![nonce]);
        }
        found
    }

    fn store_session(
        &self,
        token_hash: &[u8],
        public_key: &[u8],
        account_id: Option<i64>,
        expires_at: i64,
    ) -> bool {
        let db = self.lock_db();
        db.execute(
            "INSERT INTO sessions (token_hash, public_key, account_id, expires_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![token_hash, public_key, account_id, expires_at],
        )
        .is_ok()
    }

    fn session_info(&self, token_hash: &[u8]) -> Option<SessionInfo> {
        let db = self.lock_db();
        let found = db
            .query_row(
                "SELECT public_key, account_id, expires_at FROM sessions WHERE token_hash = ?1",
                params![token_hash],
                |row| {
                    Ok((
                        row.get::<_, Vec<u8>>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .ok()?;
        if found.2 <= now_seconds() {
            let _ = db.execute(
                "DELETE FROM sessions WHERE token_hash = ?1",
                params![token_hash],
            );
            return None;
        }
        let device_active = db
            .query_row(
                "SELECT COUNT(*) FROM devices WHERE public_key = ?1 AND revoked_at IS NULL",
                params![found.0],
                |row| row.get::<_, i64>(0),
            )
            .map(|count| count > 0)
            .unwrap_or(false);
        if !device_active {
            return None;
        }
        Some(SessionInfo {
            public_key: found.0,
            account_id: found.1,
        })
    }

    fn device_account(&self, public_key: &[u8]) -> Option<i64> {
        let db = self.lock_db();
        db.query_row(
            "SELECT account_id FROM devices WHERE public_key = ?1 AND revoked_at IS NULL",
            params![public_key],
            |row| row.get::<_, Option<i64>>(0),
        )
        .ok()
        .flatten()
    }

    fn partner_account(&self, account_id: i64) -> Option<i64> {
        let db = self.lock_db();
        db.query_row(
            "SELECT id FROM accounts WHERE id != ?1 ORDER BY id LIMIT 1",
            params![account_id],
            |row| row.get::<_, i64>(0),
        )
        .ok()
    }

    fn pair_device(&self, request: &PairRequest) -> Option<PairResponse> {
        if request.protocol_version != PROTOCOL_VERSION || !valid_pairing_code(&request.code) {
            return None;
        }
        let public_key = from_hex(&request.device_public_key)
            .filter(|bytes| bytes.len() == PUBLIC_KEY_LEN)?;
        let mut key_bytes = [0u8; PUBLIC_KEY_LEN];
        key_bytes.copy_from_slice(&public_key);
        VerifyingKey::from_bytes(&key_bytes).ok()?;
        let username = normalize_username(&request.username)?;
        if !valid_password(&request.password) || !valid_display_name(&request.display_name) {
            return None;
        }
        let db = self.lock_db();
        let window = db
            .query_row(
                "SELECT id, code_salt, code_hash, expires_at, attempts FROM pairing_windows
                 WHERE consumed = 0 ORDER BY id DESC LIMIT 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                    ))
                },
            )
            .ok()?;
        let (window_id, salt, expected_hash, expires_at, attempts) = window;
        let fail = |db: &Connection| -> Option<PairResponse> {
            let next = attempts + 1;
            if next >= self.config.pairing_max_attempts as i64 {
                let _ = db.execute(
                    "UPDATE pairing_windows SET attempts = ?1, consumed = 1 WHERE id = ?2",
                    params![next, window_id],
                );
            } else {
                let _ = db.execute(
                    "UPDATE pairing_windows SET attempts = ?1 WHERE id = ?2",
                    params![next, window_id],
                );
            }
            None
        };
        if expires_at <= now_seconds() {
            let _ = db.execute(
                "UPDATE pairing_windows SET consumed = 1 WHERE id = ?1",
                params![window_id],
            );
            return None;
        }
        let submitted_hash = code_hash(&salt, &request.code);
        if !constant_time_eq(&submitted_hash, &expected_hash) {
            return fail(&db);
        }
        let existing = db
            .query_row(
                "SELECT id, password_hash FROM accounts WHERE username = ?1",
                params![username],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .ok();
        let device_owner = db
            .query_row(
                "SELECT account_id FROM devices WHERE public_key = ?1 AND revoked_at IS NULL",
                params![public_key],
                |row| row.get::<_, Option<i64>>(0),
            )
            .ok()
            .flatten();
        let account_id = match existing {
            Some((account_id, password_hash)) => {
                if !verify_password(&request.password, &password_hash) {
                    return fail(&db);
                }
                if let Some(owner) = device_owner {
                    if owner != account_id {
                        return fail(&db);
                    }
                }
                let now = now_seconds();
                let _ = db.execute(
                    "DELETE FROM sessions WHERE account_id = ?1 OR public_key IN
                     (SELECT public_key FROM devices WHERE account_id = ?1)",
                    params![account_id],
                );
                let _ = db.execute(
                    "UPDATE devices SET revoked_at = ?1 WHERE account_id = ?2 AND revoked_at IS NULL",
                    params![now, account_id],
                );
                let _ = db.execute(
                    "DELETE FROM fcm_registrations WHERE account_id = ?1",
                    params![account_id],
                );
                let _ = db.execute(
                    "UPDATE accounts SET display_name = ?1 WHERE id = ?2",
                    params![request.display_name.trim(), account_id],
                );
                account_id
            }
            None => {
                let account_count: i64 = db
                    .query_row("SELECT COUNT(*) FROM accounts", [], |row| row.get(0))
                    .unwrap_or(0);
                if account_count >= MAX_ACCOUNTS as i64 {
                    return fail(&db);
                }
                let device_count: i64 = db
                    .query_row(
                        "SELECT COUNT(*) FROM devices WHERE revoked_at IS NULL AND account_id IS NOT NULL",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap_or(0);
                if device_count >= MAX_DEVICES as i64 {
                    return fail(&db);
                }
                if device_owner.is_some() {
                    return fail(&db);
                }
                let password_hash = hash_password(&request.password)?;
                db.execute(
                    "INSERT INTO accounts (username, password_hash, display_name, avatar, created_at)
                     VALUES (?1, ?2, ?3, X'', ?4)",
                    params![
                        username,
                        password_hash,
                        request.display_name.trim(),
                        now_seconds()
                    ],
                )
                .ok()?;
                db.last_insert_rowid()
            }
        };
        db.execute(
            "INSERT INTO devices (public_key, account_id, paired_at, revoked_at)
             VALUES (?1, ?2, ?3, NULL)
             ON CONFLICT(public_key) DO UPDATE SET account_id = ?2, paired_at = ?3, revoked_at = NULL",
            params![public_key, account_id, now_seconds()],
        )
        .ok()?;
        let _ = db.execute(
            "UPDATE pairing_windows SET consumed = 1 WHERE id = ?1",
            params![window_id],
        );
        let partner_public_key = db
            .query_row(
                "SELECT public_key FROM devices
                 WHERE account_id IS NOT NULL AND account_id != ?1 AND revoked_at IS NULL
                 ORDER BY paired_at LIMIT 1",
                params![account_id],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .ok()
            .map(|bytes| to_hex(&bytes));
        Some(PairResponse {
            account_id,
            host_public_key: self.host_public_key_hex(),
            partner_public_key,
        })
    }

    fn login(&self, session: &SessionInfo, request: &LoginRequest) -> Option<LoginResponse> {
        let device_account = self.device_account(&session.public_key)?;
        let username = normalize_username(&request.username)?;
        let account = {
            let db = self.lock_db();
            db.query_row(
                "SELECT id, password_hash FROM accounts WHERE username = ?1",
                params![username],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .ok()
        };
        let (account_id, password_hash) = match account {
            Some(found) => found,
            None => {
                let _ = verify_password(&request.password, &self.dummy_password_hash);
                return None;
            }
        };
        let password_ok = verify_password(&request.password, &password_hash);
        if !password_ok || account_id != device_account {
            return None;
        }
        let token = random_bytes(SESSION_TOKEN_LEN)?;
        let token_hash = Sha256::digest(&token).to_vec();
        let expires_at = now_seconds() + self.config.session_ttl_secs as i64;
        if !self.store_session(&token_hash, &session.public_key, Some(account_id), expires_at) {
            return None;
        }
        Some(LoginResponse {
            session_token: to_hex(&token),
            expires_in_seconds: self.config.session_ttl_secs,
            account_id,
        })
    }

    fn check_reset_code(&self, account_id: i64, kind: &str, code: &str) -> bool {
        if !valid_pairing_code(code) {
            return false;
        }
        let db = self.lock_db();
        let found = db
            .query_row(
                "SELECT id, code_salt, code_hash, expires_at, attempts FROM reset_codes
                 WHERE account_id = ?1 AND kind = ?2 AND used = 0 ORDER BY id DESC LIMIT 1",
                params![account_id, kind],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                    ))
                },
            )
            .ok();
        let (id, salt, expected, expires_at, attempts) = match found {
            Some(found) => found,
            None => return false,
        };
        if expires_at <= now_seconds() {
            let _ = db.execute("UPDATE reset_codes SET used = 1 WHERE id = ?1", params![id]);
            return false;
        }
        let submitted = code_hash(&salt, code);
        if constant_time_eq(&submitted, &expected) {
            let _ = db.execute("UPDATE reset_codes SET used = 1 WHERE id = ?1", params![id]);
            true
        } else {
            let next = attempts + 1;
            if next >= self.config.reset_max_attempts as i64 {
                let _ = db.execute(
                    "UPDATE reset_codes SET attempts = ?1, used = 1 WHERE id = ?2",
                    params![next, id],
                );
            } else {
                let _ = db.execute(
                    "UPDATE reset_codes SET attempts = ?1 WHERE id = ?2",
                    params![next, id],
                );
            }
            false
        }
    }

    fn touch_last_seen(&self, account_id: i64) -> bool {
        let now = now_ms();
        let db = self.lock_db();
        let previous = db
            .query_row(
                "SELECT last_seen_ms FROM accounts WHERE id = ?1",
                params![account_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0);
        let _ = db.execute(
            "UPDATE accounts SET last_seen_ms = ?1 WHERE id = ?2",
            params![now, account_id],
        );
        previous <= 0 || now - previous > self.config.presence_window_secs as i64 * 1000
    }

    fn partner_last_seen_ms(&self, account_id: i64) -> Option<i64> {
        let partner_id = self.partner_account(account_id)?;
        let db = self.lock_db();
        db.query_row(
            "SELECT last_seen_ms FROM accounts WHERE id = ?1",
            params![partner_id],
            |row| row.get::<_, i64>(0),
        )
        .ok()
    }

    fn profile_entry(&self, account_id: i64) -> Option<ProfileEntry> {
        let db = self.lock_db();
        db.query_row(
            "SELECT username, display_name, avatar FROM accounts WHERE id = ?1",
            params![account_id],
            |row| {
                Ok(ProfileEntry {
                    account_id,
                    username: row.get::<_, String>(0)?,
                    display_name: row.get::<_, String>(1)?,
                    avatar_hex: to_hex(&row.get::<_, Vec<u8>>(2)?),
                })
            },
        )
        .ok()
    }

    fn media_rate_limited(&self, account_id: i64) -> bool {
        let mut limiter = self
            .media_limiter
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        limiter.limited(
            &account_id.to_string(),
            self.config.media_rate_limit_max,
            self.config.media_rate_limit_max.saturating_mul(4),
            self.config.rate_limit_window_secs,
        )
    }

    pub fn rescan_library(&self) -> RescanResponse {
        let video_dir = self.config.library.video_dir.clone();
        let scanned = scan_video_dir(&video_dir);
        let existing: HashMap<String, String> = {
            let db = self.lock_db();
            let mut map = HashMap::new();
            if let Ok(mut statement) =
                db.prepare("SELECT relative_path, file_id FROM library_files")
            {
                if let Ok(rows) = statement.query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                }) {
                    for row in rows.flatten() {
                        map.insert(row.0, row.1);
                    }
                }
            }
            map
        };
        let mut added = 0u64;
        let mut updated = 0u64;
        let mut seen_paths: std::collections::HashSet<String> = std::collections::HashSet::new();
        for file in &scanned {
            seen_paths.insert(file.relative_path.clone());
            match existing.get(&file.relative_path) {
                Some(old_id) if *old_id == file.file_id => {}
                Some(_) => {
                    updated += 1;
                    self.index_library_file(file);
                }
                None => {
                    added += 1;
                    self.index_library_file(file);
                }
            }
        }
        let mut removed = 0u64;
        {
            let db = self.lock_db();
            for (path, file_id) in &existing {
                if !seen_paths.contains(path) {
                    let _ = db.execute(
                        "DELETE FROM library_files WHERE file_id = ?1",
                        params![file_id],
                    );
                    removed += 1;
                }
            }
        }
        {
            let current_ids: std::collections::HashSet<&str> =
                scanned.iter().map(|file| file.file_id.as_str()).collect();
            for file_id in existing.values() {
                if !current_ids.contains(file_id.as_str()) {
                    let _ = fs::remove_file(self.config.library.thumbnail_path(file_id));
                    let _ = fs::remove_file(self.config.library.transcoded_path(file_id));
                }
            }
        }
        {
            let db = self.lock_db();
            let _ = db.execute(
                "INSERT INTO meta (key, value) VALUES ('library_scanned', X'01')
                 ON CONFLICT(key) DO UPDATE SET value = X'01'",
                [],
            );
        }
        RescanResponse {
            added,
            removed,
            updated,
            total: scanned.len() as u64,
        }
    }

    fn index_library_file(&self, file: &library::ScannedFile) {
        let probe = self
            .config
            .library
            .ffprobe
            .as_ref()
            .and_then(|ffprobe| probe_file(ffprobe, &file.absolute_path))
            .unwrap_or_default();
        {
            let db = self.lock_db();
            let _ = db.execute(
                "INSERT INTO library_files
                 (file_id, relative_path, title, extension, size_bytes, mtime_secs,
                  duration_ms, width, height, video_codec, audio_codec, scanned_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(relative_path) DO UPDATE SET
                  file_id = ?1, title = ?3, extension = ?4, size_bytes = ?5,
                  mtime_secs = ?6, duration_ms = ?7, width = ?8, height = ?9,
                  video_codec = ?10, audio_codec = ?11, scanned_at = ?12",
                params![
                    file.file_id,
                    file.relative_path,
                    file.title,
                    file.extension,
                    file.size_bytes as i64,
                    file.mtime_secs,
                    probe.duration_ms,
                    probe.width.map(|value| value as i64),
                    probe.height.map(|value| value as i64),
                    probe.video_codec,
                    probe.audio_codec,
                    now_seconds()
                ],
            );
        }
        self.ensure_thumbnail(&file.file_id, &file.absolute_path, probe.duration_ms);
    }

    fn ensure_scanned(&self) {
        let scanned = {
            let db = self.lock_db();
            db.query_row(
                "SELECT COUNT(*) FROM meta WHERE key = 'library_scanned'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map(|count| count > 0)
            .unwrap_or(false)
        };
        if !scanned {
            self.rescan_library();
        }
    }

    fn library_row(&self, file_id: &str) -> Option<LibraryRow> {
        let db = self.lock_db();
        db.query_row(
            "SELECT file_id, relative_path, title, extension, size_bytes, duration_ms,
                    width, height, video_codec, audio_codec
             FROM library_files WHERE file_id = ?1",
            params![file_id],
            |row| {
                Ok(LibraryRow {
                    file_id: row.get::<_, String>(0)?,
                    relative_path: row.get::<_, String>(1)?,
                    title: row.get::<_, String>(2)?,
                    extension: row.get::<_, String>(3)?,
                    size_bytes: row.get::<_, i64>(4)? as u64,
                    duration_ms: row.get::<_, Option<i64>>(5)?,
                    width: row.get::<_, Option<i64>>(6)?.map(|value| value as u32),
                    height: row.get::<_, Option<i64>>(7)?.map(|value| value as u32),
                    video_codec: row.get::<_, Option<String>>(8)?,
                    audio_codec: row.get::<_, Option<String>>(9)?,
                })
            },
        )
        .ok()
    }

    fn library_entries(&self) -> Vec<LibraryEntry> {
        self.ensure_scanned();
        let rows: Vec<LibraryRow> = {
            let db = self.lock_db();
            let mut out = Vec::new();
            if let Ok(mut statement) = db.prepare(
                "SELECT file_id, relative_path, title, extension, size_bytes, duration_ms,
                        width, height, video_codec, audio_codec
                 FROM library_files ORDER BY relative_path LIMIT ?1",
            ) {
                if let Ok(mapped) = statement.query_map(
                    params![MAX_LIBRARY_ENTRIES as i64],
                    |row| {
                        Ok(LibraryRow {
                            file_id: row.get::<_, String>(0)?,
                            relative_path: row.get::<_, String>(1)?,
                            title: row.get::<_, String>(2)?,
                            extension: row.get::<_, String>(3)?,
                            size_bytes: row.get::<_, i64>(4)? as u64,
                            duration_ms: row.get::<_, Option<i64>>(5)?,
                            width: row.get::<_, Option<i64>>(6)?.map(|value| value as u32),
                            height: row.get::<_, Option<i64>>(7)?.map(|value| value as u32),
                            video_codec: row.get::<_, Option<String>>(8)?,
                            audio_codec: row.get::<_, Option<String>>(9)?,
                        })
                    },
                ) {
                    out = mapped.flatten().collect();
                }
            }
            out
        };
        rows.into_iter()
            .map(|row| {
                let kind = transcode_kind(
                    &row.extension,
                    row.video_codec.as_deref(),
                    row.audio_codec.as_deref(),
                );
                LibraryEntry {
                    has_thumbnail: self
                        .config
                        .library
                        .thumbnail_path(&row.file_id)
                        .is_file(),
                    file_id: row.file_id,
                    title: row.title,
                    duration_ms: row.duration_ms,
                    size_bytes: row.size_bytes,
                    width: row.width,
                    height: row.height,
                    video_codec: row.video_codec,
                    audio_codec: row.audio_codec,
                    needs_transcode: kind != TranscodeKind::None,
                }
            })
            .collect()
    }

    pub fn library_status(&self) -> LibraryStatusResponse {
        self.ensure_scanned();
        let video_count = {
            let db = self.lock_db();
            db.query_row("SELECT COUNT(*) FROM library_files", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap_or(0) as u64
        };
        LibraryStatusResponse {
            folder_ok: self.config.library.video_dir.is_dir(),
            video_count,
            ffmpeg_available: self.config.library.ffmpeg.is_some(),
            ffprobe_available: self.config.library.ffprobe.is_some(),
        }
    }

    pub fn add_library_file(&self, request: &LibraryAddRequest) -> Option<String> {
        if request.source_path.len() > MAX_SOURCE_PATH_BYTES {
            return None;
        }
        let source = fs::canonicalize(&request.source_path).ok()?;
        if !source.is_file() {
            return None;
        }
        let extension = source
            .extension()
            .and_then(|value| value.to_str())
            .filter(|extension| nana_core::media::is_video_extension(extension))?;
        let _ = extension;
        let file_name = source.file_name()?.to_os_string();
        let video_dir = &self.config.library.video_dir;
        fs::create_dir_all(video_dir).ok()?;
        let canonical_dir = fs::canonicalize(video_dir).ok()?;
        let destination = canonical_dir.join(&file_name);
        if destination.exists() {
            return None;
        }
        if source == destination {
            return None;
        }
        if request.move_file {
            if fs::rename(&source, &destination).is_err() {
                fs::copy(&source, &destination).ok()?;
                fs::remove_file(&source).ok()?;
            }
        } else {
            fs::copy(&source, &destination).ok()?;
        }
        let scanned = scan_video_dir(&canonical_dir);
        let relative = destination
            .strip_prefix(&canonical_dir)
            .ok()?
            .to_string_lossy()
            .replace('\\', "/");
        let file = scanned
            .into_iter()
            .find(|candidate| candidate.relative_path == relative)?;
        self.index_library_file(&file);
        Some(file.file_id)
    }

    fn ensure_thumbnail(&self, file_id: &str, source: &std::path::Path, duration_ms: Option<i64>) {
        let destination = self.config.library.thumbnail_path(file_id);
        if destination.is_file() {
            return;
        }
        if let Some(ffmpeg) = &self.config.library.ffmpeg {
            generate_thumbnail(ffmpeg, source, &destination, duration_ms);
        }
    }

    fn thumbnail_ciphertext(&self, file_id: &str) -> Option<Vec<u8>> {
        let key = {
            let guard = self
                .library_key
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            (*guard)?
        };
        let row = self.library_row(file_id)?;
        let source = self.config.library.video_dir.join(&row.relative_path);
        self.ensure_thumbnail(file_id, &source, row.duration_ms);
        let plaintext = fs::read(self.config.library.thumbnail_path(file_id)).ok()?;
        let nonce_bytes = random_bytes(MEDIA_NONCE_LEN)?;
        let mut nonce = [0u8; MEDIA_NONCE_LEN];
        nonce.copy_from_slice(&nonce_bytes);
        encrypt_thumbnail(&key, file_id, &nonce, &plaintext).ok()
    }

    fn set_library_key(&self, key_hex: &str) -> bool {
        let key = match from_hex(key_hex) {
            Some(bytes) if bytes.len() == MEDIA_KEY_LEN => bytes,
            _ => return false,
        };
        let mut stored = [0u8; MEDIA_KEY_LEN];
        stored.copy_from_slice(&key);
        let mut guard = self
            .library_key
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *guard = Some(stored);
        true
    }

    fn set_media_key(&self, account_id: i64, request: &MediaSessionKeyRequest) -> bool {
        if !valid_media_session_id(&request.session_id) {
            return false;
        }
        let key = match from_hex(&request.key_hex) {
            Some(bytes) if bytes.len() == MEDIA_KEY_LEN => bytes,
            _ => return false,
        };
        let mut stored = [0u8; MEDIA_KEY_LEN];
        stored.copy_from_slice(&key);
        let mut guard = self
            .media_session
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *guard = Some(MediaSessionState {
            session_id: request.session_id.clone(),
            key: stored,
            account_id,
            expires_at: now_seconds() + self.config.media_session_ttl_secs as i64,
        });
        true
    }

    fn clear_media_key(&self, account_id: i64, session_id: &str) -> bool {
        let mut guard = self
            .media_session
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let allowed = match guard.as_ref() {
            Some(session) if session.session_id == session_id => {
                session.account_id == account_id
                    || self.partner_account(session.account_id) == Some(account_id)
            }
            _ => false,
        };
        if allowed {
            *guard = None;
        }
        allowed
    }

    fn active_media_session(&self) -> Option<(String, [u8; MEDIA_KEY_LEN])> {
        let mut guard = self
            .media_session
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let session = guard.as_ref()?;
        if session.expires_at <= now_seconds() {
            *guard = None;
            return None;
        }
        Some((session.session_id.clone(), session.key))
    }

    fn served_path(&self, row: &LibraryRow) -> Option<(PathBuf, TranscodeKind)> {
        let kind = transcode_kind(
            &row.extension,
            row.video_codec.as_deref(),
            row.audio_codec.as_deref(),
        );
        match kind {
            TranscodeKind::None => Some((
                self.config.library.video_dir.join(&row.relative_path),
                kind,
            )),
            _ => {
                let transcoded = self.config.library.transcoded_path(&row.file_id);
                if transcoded.is_file() {
                    Some((transcoded, kind))
                } else {
                    None
                }
            }
        }
    }

    fn transcode_state(&self, row: &LibraryRow) -> String {
        let kind = transcode_kind(
            &row.extension,
            row.video_codec.as_deref(),
            row.audio_codec.as_deref(),
        );
        if kind == TranscodeKind::None {
            return "ready".to_string();
        }
        if self
            .config
            .library
            .transcoded_path(&row.file_id)
            .is_file()
        {
            return "ready".to_string();
        }
        let jobs = self
            .transcode_jobs
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        match jobs.get(&row.file_id) {
            Some((TranscodeJobState::Running, _)) => "transcoding".to_string(),
            Some((TranscodeJobState::Failed, _)) => "failed".to_string(),
            Some((TranscodeJobState::Done, _)) => "ready".to_string(),
            None => "needed".to_string(),
        }
    }

    fn start_transcode_if_needed(self: &Arc<Self>, row: &LibraryRow) {
        let kind = transcode_kind(
            &row.extension,
            row.video_codec.as_deref(),
            row.audio_codec.as_deref(),
        );
        if kind == TranscodeKind::None {
            return;
        }
        if self
            .config
            .library
            .transcoded_path(&row.file_id)
            .is_file()
        {
            return;
        }
        let ffmpeg = match &self.config.library.ffmpeg {
            Some(ffmpeg) => ffmpeg.clone(),
            None => return,
        };
        {
            let mut jobs = self
                .transcode_jobs
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            match jobs.get(&row.file_id) {
                Some((TranscodeJobState::Running, _)) => return,
                Some((TranscodeJobState::Failed, failed_at))
                    if now_seconds() - *failed_at < 60 =>
                {
                    return;
                }
                _ => {}
            }
            jobs.insert(
                row.file_id.clone(),
                (TranscodeJobState::Running, now_seconds()),
            );
        }
        let state = Arc::clone(self);
        let source = self.config.library.video_dir.join(&row.relative_path);
        let destination = self.config.library.transcoded_path(&row.file_id);
        let file_id = row.file_id.clone();
        std::thread::spawn(move || {
            let ok = run_transcode(&ffmpeg, &source, &destination, kind);
            let mut jobs = state
                .transcode_jobs
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            jobs.insert(
                file_id,
                (
                    if ok {
                        TranscodeJobState::Done
                    } else {
                        TranscodeJobState::Failed
                    },
                    now_seconds(),
                ),
            );
        });
    }

    fn media_manifest(self: &Arc<Self>, file_id: &str) -> Option<MediaManifest> {
        let (session_id, _) = self.active_media_session()?;
        let row = self.library_row(file_id)?;
        self.start_transcode_if_needed(&row);
        let state = self.transcode_state(&row);
        let kind = transcode_kind(
            &row.extension,
            row.video_codec.as_deref(),
            row.audio_codec.as_deref(),
        );
        let (total_size, chunk_count, stream_format, video_codec, audio_codec) = if state == "ready"
        {
            let (path, _) = self.served_path(&row)?;
            let size = fs::metadata(&path).ok()?.len();
            if kind == TranscodeKind::None {
                (
                    size,
                    chunk_count_for(size, MEDIA_CHUNK_SIZE),
                    "original".to_string(),
                    row.video_codec.clone(),
                    row.audio_codec.clone(),
                )
            } else {
                (
                    size,
                    chunk_count_for(size, MEDIA_CHUNK_SIZE),
                    "mp4".to_string(),
                    Some("h264".to_string()),
                    Some("aac".to_string()),
                )
            }
        } else {
            (
                0,
                0,
                "mp4".to_string(),
                row.video_codec.clone(),
                row.audio_codec.clone(),
            )
        };
        Some(MediaManifest {
            file_id: row.file_id.clone(),
            session_id,
            total_size,
            chunk_size: MEDIA_CHUNK_SIZE,
            chunk_count,
            duration_ms: row.duration_ms,
            video_codec,
            audio_codec,
            transcode_state: state,
            stream_format,
        })
    }

    fn media_chunk(&self, file_id: &str, chunk_index: u64) -> Option<Vec<u8>> {
        let (session_id, key) = self.active_media_session()?;
        let row = self.library_row(file_id)?;
        let (path, _) = self.served_path(&row)?;
        let total_size = fs::metadata(&path).ok()?.len();
        let chunk_count = chunk_count_for(total_size, MEDIA_CHUNK_SIZE);
        if chunk_index >= chunk_count {
            return None;
        }
        let offset = chunk_index.checked_mul(MEDIA_CHUNK_SIZE)?;
        let mut file = fs::File::open(&path).ok()?;
        file.seek(SeekFrom::Start(offset)).ok()?;
        let remaining = total_size - offset;
        let read_len = remaining.min(MEDIA_CHUNK_SIZE) as usize;
        let mut plaintext = vec![0u8; read_len];
        file.read_exact(&mut plaintext).ok()?;
        encrypt_media_chunk(&key, &session_id, file_id, chunk_index, &plaintext).ok()
    }
}

pub fn build_router(state: Arc<HostState>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/handshake", post(handshake))
        .route("/handshake/verify", post(verify))
        .route("/session/ping", get(ping))
        .route("/pair", post(pair))
        .route("/login", post(login))
        .route("/account/partner", get(partner_info))
        .route("/account/profile", get(get_profile).post(update_profile))
        .route("/account/reset/request", post(request_password_reset))
        .route("/account/reset/complete", post(complete_password_reset))
        .route("/account/pin-reset/request", post(request_pin_reset))
        .route("/account/pin-reset/complete", post(complete_pin_reset))
        .route("/mls/key-package", post(upload_key_package))
        .route("/mls/key-package/partner", get(fetch_partner_key_package))
        .route("/mls/send", post(mls_send))
        .route("/mls/inbox", get(mls_inbox))
        .route("/mls/ack", post(mls_ack))
        .route("/time", get(time))
        .route("/presence", get(presence))
        .route(
            "/blob/{id}",
            post(blob_upload)
                .get(blob_download)
                .delete(blob_delete)
                .layer(DefaultBodyLimit::max(MAX_BLOB_BYTES + 65_536)),
        )
        .route("/library", get(library_list))
        .route("/library/status", get(library_status))
        .route("/library/rescan", post(library_rescan))
        .route("/library/add", post(library_add))
        .route("/library/key", post(library_key))
        .route("/library/{file_id}/thumbnail", get(library_thumbnail))
        .route(
            "/media/session-key",
            post(media_session_key).delete(media_session_end),
        )
        .route("/media/{file_id}/manifest", get(media_manifest))
        .route("/media/{file_id}/chunk/{index}", get(media_chunk))
        .route("/youtube/search", post(youtube_search))
        .route("/youtube/resolve", post(youtube_resolve))
        .route("/youtube/status", get(youtube_status))
        .route(
            "/fcm/register",
            post(fcm_register).delete(fcm_unregister),
        )
        .route("/fcm/status", get(fcm_status))
        .route("/update/manifest", get(update::update_manifest_handler))
        .route("/update/apk/{app}", get(update::update_apk_handler))
        .fallback(generic_fallback)
        .method_not_allowed_fallback(generic_fallback)
        .with_state(state)
}

async fn health() -> Response {
    (
        [(
            header::HeaderName::from_static(runtime::HEALTH_HEADER_NAME),
            header::HeaderValue::from_static(runtime::HEALTH_HEADER_VALUE),
        )],
        Json(StatusResponse {
            status: "ok".to_string(),
        }),
    )
        .into_response()
}

async fn handshake(State(state): State<Arc<HostState>>, body: Bytes) -> Response {
    let request: HandshakeRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => {
            let _ = state.rate_limited("");
            return generic_error();
        }
    };
    if state.rate_limited(&rate_key(&request.device_public_key)) {
        return generic_error();
    }
    if request.protocol_version != PROTOCOL_VERSION {
        return generic_error();
    }
    let public_key = match from_hex(&request.device_public_key) {
        Some(bytes) if bytes.len() == PUBLIC_KEY_LEN => bytes,
        _ => return generic_error(),
    };
    if !state.is_paired(&public_key) {
        return generic_error();
    }
    let nonce = match random_bytes(NONCE_LEN) {
        Some(bytes) => bytes,
        None => return generic_error(),
    };
    let expires_at = now_seconds() + state.config.challenge_ttl_secs as i64;
    if !state.store_challenge(&nonce, &public_key, expires_at) {
        return generic_error();
    }
    Json(HandshakeResponse {
        challenge: to_hex(&nonce),
        expires_in_seconds: state.config.challenge_ttl_secs,
    })
    .into_response()
}

async fn verify(State(state): State<Arc<HostState>>, body: Bytes) -> Response {
    let request: VerifyRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => {
            let _ = state.rate_limited("");
            return generic_error();
        }
    };
    if state.rate_limited(&rate_key(&request.device_public_key)) {
        return generic_error();
    }
    let public_key = match from_hex(&request.device_public_key) {
        Some(bytes) if bytes.len() == PUBLIC_KEY_LEN => bytes,
        _ => return generic_error(),
    };
    let nonce = match from_hex(&request.challenge) {
        Some(bytes) if bytes.len() == NONCE_LEN => bytes,
        _ => return generic_error(),
    };
    let signature_bytes = match from_hex(&request.signature) {
        Some(bytes) if bytes.len() == SIGNATURE_LEN => bytes,
        _ => return generic_error(),
    };
    let (challenge_key, expires_at) = match state.take_challenge(&nonce) {
        Some(found) => found,
        None => return generic_error(),
    };
    if challenge_key != public_key || expires_at <= now_seconds() {
        return generic_error();
    }
    let mut key_bytes = [0u8; PUBLIC_KEY_LEN];
    key_bytes.copy_from_slice(&public_key);
    let verifying_key = match VerifyingKey::from_bytes(&key_bytes) {
        Ok(key) => key,
        Err(_) => return generic_error(),
    };
    let signature = match Signature::from_slice(&signature_bytes) {
        Ok(signature) => signature,
        Err(_) => return generic_error(),
    };
    let message = challenge_message(&nonce, PROTOCOL_VERSION);
    if verifying_key.verify_strict(&message, &signature).is_err() {
        return generic_error();
    }
    let token = match random_bytes(SESSION_TOKEN_LEN) {
        Some(bytes) => bytes,
        None => return generic_error(),
    };
    let token_hash = Sha256::digest(&token).to_vec();
    let session_expires_at = now_seconds() + state.config.session_ttl_secs as i64;
    if !state.store_session(&token_hash, &public_key, None, session_expires_at) {
        return generic_error();
    }
    Json(VerifyResponse {
        session_token: to_hex(&token),
        expires_in_seconds: state.config.session_ttl_secs,
    })
    .into_response()
}

async fn ping(State(state): State<Arc<HostState>>, headers: HeaderMap) -> Response {
    if session_from_headers(&state, &headers).is_none() {
        return generic_error();
    }
    state.note_activity();
    Json(StatusResponse {
        status: "ok".to_string(),
    })
    .into_response()
}

async fn pair(State(state): State<Arc<HostState>>, body: Bytes) -> Response {
    let request: PairRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => {
            let _ = state.rate_limited("");
            return generic_error();
        }
    };
    if state.rate_limited(&rate_key(&request.device_public_key)) {
        return generic_error();
    }
    match state.pair_device(&request) {
        Some(response) => Json(response).into_response(),
        None => generic_error(),
    }
}

async fn login(State(state): State<Arc<HostState>>, headers: HeaderMap, body: Bytes) -> Response {
    let session = match session_from_headers(&state, &headers) {
        Some(session) => session,
        None => return generic_error(),
    };
    if state.rate_limited(&to_hex(&session.public_key)) {
        return generic_error();
    }
    let request: LoginRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
    match state.login(&session, &request) {
        Some(response) => Json(response).into_response(),
        None => generic_error(),
    }
}

async fn partner_info(State(state): State<Arc<HostState>>, headers: HeaderMap) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    let (partner_public_key, partner_username) = match state.partner_account(account_id) {
        Some(partner_id) => {
            let db = state.lock_db();
            let key = db
                .query_row(
                    "SELECT public_key FROM devices WHERE account_id = ?1 AND revoked_at IS NULL
                     ORDER BY paired_at LIMIT 1",
                    params![partner_id],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .ok()
                .map(|bytes| to_hex(&bytes));
            let username = db
                .query_row(
                    "SELECT username FROM accounts WHERE id = ?1",
                    params![partner_id],
                    |row| row.get::<_, String>(0),
                )
                .ok();
            (key, username)
        }
        None => (None, None),
    };
    Json(PartnerInfoResponse {
        host_public_key: state.host_public_key_hex(),
        partner_public_key,
        partner_username,
    })
    .into_response()
}

async fn get_profile(State(state): State<Arc<HostState>>, headers: HeaderMap) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    let own = match state.profile_entry(account_id) {
        Some(entry) => entry,
        None => return generic_error(),
    };
    let partner = state
        .partner_account(account_id)
        .and_then(|partner_id| state.profile_entry(partner_id));
    Json(ProfileResponse { own, partner }).into_response()
}

async fn update_profile(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    let request: ProfileUpdateRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
    if !valid_display_name(&request.display_name) {
        return generic_error();
    }
    let avatar = match from_hex(&request.avatar_hex) {
        Some(bytes) if bytes.len() <= MAX_AVATAR_BYTES => bytes,
        _ => return generic_error(),
    };
    let db = state.lock_db();
    let updated = db
        .execute(
            "UPDATE accounts SET display_name = ?1, avatar = ?2 WHERE id = ?3",
            params![request.display_name.trim(), avatar, account_id],
        )
        .is_ok();
    if !updated {
        return generic_error();
    }
    Json(StatusResponse {
        status: "ok".to_string(),
    })
    .into_response()
}

async fn request_password_reset(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    let partner_id = match state.partner_account(account_id) {
        Some(partner_id) => partner_id,
        None => return generic_error(),
    };
    match state.issue_reset_code(partner_id, "password") {
        Some(code) => Json(ResetCodeResponse {
            code,
            expires_in_seconds: state.config.reset_code_ttl_secs,
        })
        .into_response(),
        None => generic_error(),
    }
}

async fn complete_password_reset(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let session = match session_from_headers(&state, &headers) {
        Some(session) => session,
        None => return generic_error(),
    };
    if state.rate_limited(&to_hex(&session.public_key)) {
        return generic_error();
    }
    let request: PasswordResetCompleteRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
    if !valid_password(&request.new_password) {
        return generic_error();
    }
    let account_id = match state.device_account(&session.public_key) {
        Some(account_id) => account_id,
        None => return generic_error(),
    };
    let username_matches = {
        let db = state.lock_db();
        db.query_row(
            "SELECT username FROM accounts WHERE id = ?1",
            params![account_id],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .map(|stored| normalize_username(&request.username).as_deref() == Some(stored.as_str()))
        .unwrap_or(false)
    };
    if !username_matches {
        return generic_error();
    }
    if !state.check_reset_code(account_id, "password", &request.code) {
        return generic_error();
    }
    let password_hash = match hash_password(&request.new_password) {
        Some(hash) => hash,
        None => return generic_error(),
    };
    let db = state.lock_db();
    let _ = db.execute(
        "UPDATE accounts SET password_hash = ?1 WHERE id = ?2",
        params![password_hash, account_id],
    );
    let _ = db.execute(
        "DELETE FROM sessions WHERE account_id = ?1 OR public_key IN
         (SELECT public_key FROM devices WHERE account_id = ?1)",
        params![account_id],
    );
    Json(StatusResponse {
        status: "ok".to_string(),
    })
    .into_response()
}

async fn request_pin_reset(State(state): State<Arc<HostState>>, headers: HeaderMap) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    let partner_id = match state.partner_account(account_id) {
        Some(partner_id) => partner_id,
        None => return generic_error(),
    };
    match state.issue_reset_code(partner_id, "pin") {
        Some(code) => Json(ResetCodeResponse {
            code,
            expires_in_seconds: state.config.reset_code_ttl_secs,
        })
        .into_response(),
        None => generic_error(),
    }
}

async fn complete_pin_reset(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let session = match session_from_headers(&state, &headers) {
        Some(session) => session,
        None => return generic_error(),
    };
    if state.rate_limited(&to_hex(&session.public_key)) {
        return generic_error();
    }
    let request: PinResetCompleteRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
    let account_id = match state.device_account(&session.public_key) {
        Some(account_id) => account_id,
        None => return generic_error(),
    };
    if !state.check_reset_code(account_id, "pin", &request.code) {
        return generic_error();
    }
    Json(StatusResponse {
        status: "ok".to_string(),
    })
    .into_response()
}

async fn upload_key_package(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (account_id, public_key) = match account_session(&state, &headers) {
        Some(found) => found,
        None => return generic_error(),
    };
    let request: KeyPackageUploadRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
    let package = match from_hex(&request.key_package_hex) {
        Some(bytes) if !bytes.is_empty() && bytes.len() <= MAX_MLS_PAYLOAD_BYTES => bytes,
        _ => return generic_error(),
    };
    let db = state.lock_db();
    let stored = db
        .execute(
            "INSERT INTO mls_key_packages (account_id, public_key, package, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![account_id, public_key, package, now_seconds()],
        )
        .is_ok();
    if !stored {
        return generic_error();
    }
    Json(StatusResponse {
        status: "ok".to_string(),
    })
    .into_response()
}

async fn fetch_partner_key_package(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    let partner_id = match state.partner_account(account_id) {
        Some(partner_id) => partner_id,
        None => return generic_error(),
    };
    let db = state.lock_db();
    let found = db
        .query_row(
            "SELECT id, package FROM mls_key_packages WHERE account_id = ?1 ORDER BY id LIMIT 1",
            params![partner_id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?)),
        )
        .ok();
    let (id, package) = match found {
        Some(found) => found,
        None => return generic_error(),
    };
    let _ = db.execute("DELETE FROM mls_key_packages WHERE id = ?1", params![id]);
    Json(KeyPackageResponse {
        key_package_hex: to_hex(&package),
        partner_account_id: partner_id,
    })
    .into_response()
}

async fn mls_send(State(state): State<Arc<HostState>>, headers: HeaderMap, body: Bytes) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    let request: MlsSendRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
    if !valid_mls_kind(&request.kind) {
        return generic_error();
    }
    let payload = match from_hex(&request.payload_hex) {
        Some(bytes) if !bytes.is_empty() && bytes.len() <= MAX_MLS_PAYLOAD_BYTES => bytes,
        _ => return generic_error(),
    };
    let partner_id = match state.partner_account(account_id) {
        Some(partner_id) => partner_id,
        None => return generic_error(),
    };
    let db = state.lock_db();
    let stored = db
        .execute(
            "INSERT INTO mls_messages (recipient_account_id, sender_account_id, kind, payload, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![partner_id, account_id, request.kind, payload, now_seconds()],
        )
        .is_ok();
    if !stored {
        return generic_error();
    }
    drop(db);
    {
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            state.notify_mls_queued(partner_id).await;
        });
    }
    Json(StatusResponse {
        status: "ok".to_string(),
    })
    .into_response()
}

async fn mls_inbox(State(state): State<Arc<HostState>>, headers: HeaderMap) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    let db = state.lock_db();
    let mut statement = match db.prepare(
        "SELECT id, sender_account_id, kind, payload FROM mls_messages
         WHERE recipient_account_id = ?1 ORDER BY id LIMIT 200",
    ) {
        Ok(statement) => statement,
        Err(_) => return generic_error(),
    };
    let messages: Vec<MlsMessageEntry> = {
        let rows = statement.query_map(params![account_id], |row| {
            Ok(MlsMessageEntry {
                id: row.get::<_, i64>(0)?,
                sender_account_id: row.get::<_, i64>(1)?,
                kind: row.get::<_, String>(2)?,
                payload_hex: to_hex(&row.get::<_, Vec<u8>>(3)?),
            })
        });
        match rows {
            Ok(rows) => rows.filter_map(|row| row.ok()).collect(),
            Err(_) => return generic_error(),
        }
    };
    Json(MlsInboxResponse { messages }).into_response()
}

async fn mls_ack(State(state): State<Arc<HostState>>, headers: HeaderMap, body: Bytes) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    let request: MlsAckRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
    if request.ids.len() > 1000 {
        return generic_error();
    }
    let db = state.lock_db();
    for id in &request.ids {
        let _ = db.execute(
            "DELETE FROM mls_messages WHERE id = ?1 AND recipient_account_id = ?2",
            params![id, account_id],
        );
    }
    Json(StatusResponse {
        status: "ok".to_string(),
    })
    .into_response()
}

async fn time(State(state): State<Arc<HostState>>, headers: HeaderMap) -> Response {
    if account_session(&state, &headers).is_none() {
        return generic_error();
    }
    Json(TimeResponse {
        host_unix_ms: now_ms(),
    })
    .into_response()
}

async fn presence(State(state): State<Arc<HostState>>, headers: HeaderMap) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    let last_seen_ms = state.partner_last_seen_ms(account_id).unwrap_or(0);
    let window_ms = state.config.presence_window_secs as i64 * 1000;
    let partner_online = last_seen_ms > 0 && now_ms() - last_seen_ms <= window_ms;
    Json(PresenceResponse {
        partner_online,
        partner_last_seen_ms: last_seen_ms,
    })
    .into_response()
}

async fn blob_upload(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    Path(blob_id): Path<String>,
    body: Bytes,
) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    if !valid_blob_id(&blob_id) || body.is_empty() || body.len() > MAX_BLOB_BYTES {
        return generic_error();
    }
    let partner_id = match state.partner_account(account_id) {
        Some(partner_id) => partner_id,
        None => return generic_error(),
    };
    let db = state.lock_db();
    let existing: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM blobs WHERE recipient_account_id = ?1",
            params![partner_id],
            |row| row.get(0),
        )
        .unwrap_or(MAX_BLOBS_PER_RECIPIENT);
    if existing >= MAX_BLOBS_PER_RECIPIENT {
        return generic_error();
    }
    let stored = db
        .execute(
            "INSERT INTO blobs (id, uploader_account_id, recipient_account_id, data, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![blob_id, account_id, partner_id, body.to_vec(), now_seconds()],
        )
        .is_ok();
    if !stored {
        return generic_error();
    }
    Json(BlobUploadResponse { blob_id }).into_response()
}

async fn blob_download(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    Path(blob_id): Path<String>,
) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    if !valid_blob_id(&blob_id) {
        return generic_error();
    }
    let db = state.lock_db();
    let data = db
        .query_row(
            "SELECT data FROM blobs WHERE id = ?1 AND recipient_account_id = ?2",
            params![blob_id, account_id],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .ok();
    match data {
        Some(bytes) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/octet-stream")],
            bytes,
        )
            .into_response(),
        None => generic_error(),
    }
}

async fn blob_delete(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    Path(blob_id): Path<String>,
) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    if !valid_blob_id(&blob_id) {
        return generic_error();
    }
    let db = state.lock_db();
    let deleted = db
        .execute(
            "DELETE FROM blobs WHERE id = ?1 AND recipient_account_id = ?2",
            params![blob_id, account_id],
        )
        .unwrap_or(0);
    if deleted == 0 {
        return generic_error();
    }
    Json(StatusResponse {
        status: "ok".to_string(),
    })
    .into_response()
}

async fn library_list(State(state): State<Arc<HostState>>, headers: HeaderMap) -> Response {
    if account_session(&state, &headers).is_none() {
        return generic_error();
    }
    Json(LibraryResponse {
        entries: state.library_entries(),
    })
    .into_response()
}

async fn library_status(State(state): State<Arc<HostState>>, headers: HeaderMap) -> Response {
    if account_session(&state, &headers).is_none() {
        return generic_error();
    }
    Json(state.library_status()).into_response()
}

async fn library_rescan(State(state): State<Arc<HostState>>, headers: HeaderMap) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    if state.media_rate_limited(account_id) {
        return generic_error();
    }
    Json(state.rescan_library()).into_response()
}

async fn library_add(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if account_session(&state, &headers).is_none() {
        return generic_error();
    }
    let request: LibraryAddRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
    match state.add_library_file(&request) {
        Some(file_id) => Json(LibraryAddResponse { file_id }).into_response(),
        None => generic_error(),
    }
}

async fn library_key(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if account_session(&state, &headers).is_none() {
        return generic_error();
    }
    let request: LibraryKeyRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
    if !state.set_library_key(&request.key_hex) {
        return generic_error();
    }
    Json(StatusResponse {
        status: "ok".to_string(),
    })
    .into_response()
}

async fn library_thumbnail(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    Path(file_id): Path<String>,
) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    if state.media_rate_limited(account_id) {
        return generic_error();
    }
    if !valid_file_id(&file_id) {
        return generic_error();
    }
    match state.thumbnail_ciphertext(&file_id) {
        Some(bytes) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/octet-stream")],
            bytes,
        )
            .into_response(),
        None => generic_error(),
    }
}

async fn media_session_key(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    let request: MediaSessionKeyRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
    if !state.set_media_key(account_id, &request) {
        return generic_error();
    }
    Json(StatusResponse {
        status: "ok".to_string(),
    })
    .into_response()
}

async fn media_session_end(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    let request: MediaSessionEndRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
    if !state.clear_media_key(account_id, &request.session_id) {
        return generic_error();
    }
    Json(StatusResponse {
        status: "ok".to_string(),
    })
    .into_response()
}

async fn media_manifest(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    Path(file_id): Path<String>,
) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    if state.media_rate_limited(account_id) {
        return generic_error();
    }
    if !valid_file_id(&file_id) {
        return generic_error();
    }
    match state.media_manifest(&file_id) {
        Some(manifest) => Json(manifest).into_response(),
        None => generic_error(),
    }
}

async fn media_chunk(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    Path((file_id, index)): Path<(String, String)>,
) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    if state.media_rate_limited(account_id) {
        return generic_error();
    }
    if !valid_file_id(&file_id) {
        return generic_error();
    }
    let chunk_index: u64 = match index.parse() {
        Ok(index) => index,
        Err(_) => return generic_error(),
    };
    match state.media_chunk(&file_id, chunk_index) {
        Some(bytes) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/octet-stream")],
            bytes,
        )
            .into_response(),
        None => generic_error(),
    }
}

fn youtube_typed_error(error: youtube::YoutubeServiceError) -> Response {
    eprintln!("youtube request failed reason={}", error.code());
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        youtube_error_body(error.code()),
    )
        .into_response()
}

async fn youtube_search(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    if state.media_rate_limited(account_id) {
        return generic_error();
    }
    let request: YoutubeSearchRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
    match state
        .youtube_search(&request.query, request.page_token.as_deref())
        .await
    {
        Ok(response) => Json(response).into_response(),
        Err(youtube::YoutubeServiceError::Invalid) => generic_error(),
        Err(error) => youtube_typed_error(error),
    }
}

async fn youtube_resolve(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let account_id = match account_session(&state, &headers) {
        Some((account_id, _)) => account_id,
        None => return generic_error(),
    };
    if state.media_rate_limited(account_id) {
        return generic_error();
    }
    let request: YoutubeResolveRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
    match state.youtube_resolve(&request.url_or_id).await {
        Ok(video) => Json(YoutubeResolveResponse { video }).into_response(),
        Err(youtube::YoutubeServiceError::Invalid) => generic_error(),
        Err(error) => youtube_typed_error(error),
    }
}

async fn youtube_status(State(state): State<Arc<HostState>>, headers: HeaderMap) -> Response {
    if account_session(&state, &headers).is_none() {
        return generic_error();
    }
    Json(state.youtube_status()).into_response()
}

async fn fcm_register(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (account_id, public_key) = match account_session(&state, &headers) {
        Some(found) => found,
        None => return generic_error(),
    };
    let request: FcmRegisterRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
    if !state.register_fcm_fid(account_id, &public_key, &request.fid) {
        return generic_error();
    }
    Json(StatusResponse {
        status: "ok".to_string(),
    })
    .into_response()
}

async fn fcm_unregister(State(state): State<Arc<HostState>>, headers: HeaderMap) -> Response {
    let (account_id, public_key) = match account_session(&state, &headers) {
        Some(found) => found,
        None => return generic_error(),
    };
    if !state.unregister_fcm_fid(account_id, &public_key) {
        return generic_error();
    }
    Json(StatusResponse {
        status: "ok".to_string(),
    })
    .into_response()
}

async fn fcm_status(State(state): State<Arc<HostState>>, headers: HeaderMap) -> Response {
    if account_session(&state, &headers).is_none() {
        return generic_error();
    }
    Json(state.fcm_status()).into_response()
}

async fn generic_fallback() -> Response {
    generic_error()
}

fn generic_error() -> Response {
    (
        StatusCode::FORBIDDEN,
        [(header::CONTENT_TYPE, "application/json")],
        GENERIC_ERROR_BODY,
    )
        .into_response()
}

fn session_from_headers(state: &HostState, headers: &HeaderMap) -> Option<SessionInfo> {
    let token = bearer_token(headers)?;
    let token_hash = Sha256::digest(&token).to_vec();
    state.session_info(&token_hash)
}

fn account_session(state: &Arc<HostState>, headers: &HeaderMap) -> Option<(i64, Vec<u8>)> {
    let session = session_from_headers(state, headers)?;
    let account_id = session.account_id?;
    if state.device_account(&session.public_key) != Some(account_id) {
        return None;
    }
    state.note_activity();
    let was_offline = state.touch_last_seen(account_id);
    if was_offline {
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let state = Arc::clone(state);
            handle.spawn(async move {
                state.notify_presence_online(account_id).await;
            });
        }
    }
    Some((account_id, session.public_key))
}

fn bearer_token(headers: &HeaderMap) -> Option<Vec<u8>> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let encoded = value.strip_prefix("Bearer ")?;
    let token = from_hex(encoded)?;
    if token.len() != SESSION_TOKEN_LEN {
        return None;
    }
    Some(token)
}

fn rate_key(submitted: &str) -> String {
    submitted.chars().take(128).collect()
}

fn valid_mls_kind(kind: &str) -> bool {
    matches!(kind, "welcome" | "commit" | "application" | "proposal")
}

fn load_or_create_host_key(connection: &Connection) -> Result<SigningKey, HostError> {
    let stored = connection
        .query_row("SELECT value FROM meta WHERE key = 'host_seed'", [], |row| {
            row.get::<_, Vec<u8>>(0)
        })
        .ok();
    if let Some(seed) = stored {
        if seed.len() == PUBLIC_KEY_LEN {
            let mut bytes = [0u8; PUBLIC_KEY_LEN];
            bytes.copy_from_slice(&seed);
            return Ok(SigningKey::from_bytes(&bytes));
        }
    }
    let seed = random_bytes(PUBLIC_KEY_LEN).ok_or(HostError::Randomness)?;
    connection
        .execute(
            "INSERT INTO meta (key, value) VALUES ('host_seed', ?1)
             ON CONFLICT(key) DO UPDATE SET value = ?1",
            params![seed],
        )
        .map_err(|error| HostError::Database(error.to_string()))?;
    let mut bytes = [0u8; PUBLIC_KEY_LEN];
    bytes.copy_from_slice(&seed);
    Ok(SigningKey::from_bytes(&bytes))
}

fn hash_password(password: &str) -> Option<String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .ok()
        .map(|hash| hash.to_string())
}

fn verify_password(password: &str, phc: &str) -> bool {
    let parsed = match PasswordHash::new(phc) {
        Ok(parsed) => parsed,
        Err(_) => return false,
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

fn code_hash(salt: &[u8], code: &str) -> Vec<u8> {
    let mut hasher = Sha256::new();
    hasher.update(b"nana-imut code v1");
    hasher.update(salt);
    hasher.update(code.as_bytes());
    hasher.finalize().to_vec()
}

fn numeric_code() -> Option<String> {
    let bytes = random_bytes(4)?;
    let value = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    Some(format!("{:06}", value % 1_000_000))
}

fn random_bytes(len: usize) -> Option<Vec<u8>> {
    let mut bytes = vec![0u8; len];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes)
}

fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}
