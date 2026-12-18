use axum::{
    body::Bytes,
    extract::{ConnectInfo, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use ed25519_dalek::{Signature, VerifyingKey};
use nana_core::{
    challenge_message, from_hex, to_hex, HandshakeRequest, HandshakeResponse, StatusResponse,
    VerifyRequest, VerifyResponse, GENERIC_ERROR_BODY, NONCE_LEN, PROTOCOL_VERSION,
    PUBLIC_KEY_LEN, SESSION_TOKEN_LEN, SIGNATURE_LEN,
};
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fmt,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub challenge_ttl_secs: u64,
    pub session_ttl_secs: u64,
    pub rate_limit_max: u32,
    pub rate_limit_window_secs: u64,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            challenge_ttl_secs: 60,
            session_ttl_secs: 3600,
            rate_limit_max: 10,
            rate_limit_window_secs: 60,
        }
    }
}

#[derive(Debug)]
pub enum HostError {
    Database(String),
    InvalidPublicKey,
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostError::Database(message) => write!(f, "database error: {}", message),
            HostError::InvalidPublicKey => write!(f, "invalid public key"),
        }
    }
}

impl std::error::Error for HostError {}

pub struct HostState {
    db: Mutex<Connection>,
    config: HostConfig,
    attempts: Mutex<HashMap<IpAddr, Vec<i64>>>,
}

impl HostState {
    pub fn open(path: &str, config: HostConfig) -> Result<Self, HostError> {
        let connection =
            Connection::open(path).map_err(|error| HostError::Database(error.to_string()))?;
        Self::from_connection(connection, config)
    }

    pub fn in_memory(config: HostConfig) -> Result<Self, HostError> {
        let connection = Connection::open_in_memory()
            .map_err(|error| HostError::Database(error.to_string()))?;
        Self::from_connection(connection, config)
    }

    fn from_connection(connection: Connection, config: HostConfig) -> Result<Self, HostError> {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS paired_devices (
                    public_key BLOB PRIMARY KEY,
                    added_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS challenges (
                    nonce BLOB PRIMARY KEY,
                    public_key BLOB NOT NULL,
                    expires_at INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS sessions (
                    token_hash BLOB PRIMARY KEY,
                    public_key BLOB NOT NULL,
                    expires_at INTEGER NOT NULL
                );",
            )
            .map_err(|error| HostError::Database(error.to_string()))?;
        Ok(Self {
            db: Mutex::new(connection),
            config,
            attempts: Mutex::new(HashMap::new()),
        })
    }

    pub fn add_paired_device(&self, public_key: &[u8]) -> Result<(), HostError> {
        if public_key.len() != PUBLIC_KEY_LEN {
            return Err(HostError::InvalidPublicKey);
        }
        let db = self.lock_db();
        db.execute(
            "INSERT OR IGNORE INTO paired_devices (public_key, added_at) VALUES (?1, ?2)",
            params![public_key, now_seconds()],
        )
        .map_err(|error| HostError::Database(error.to_string()))?;
        Ok(())
    }

    fn lock_db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn is_paired(&self, public_key: &[u8]) -> bool {
        let db = self.lock_db();
        db.query_row(
            "SELECT COUNT(*) FROM paired_devices WHERE public_key = ?1",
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

    fn store_session(&self, token_hash: &[u8], public_key: &[u8], expires_at: i64) -> bool {
        let db = self.lock_db();
        db.execute(
            "INSERT INTO sessions (token_hash, public_key, expires_at) VALUES (?1, ?2, ?3)",
            params![token_hash, public_key, expires_at],
        )
        .is_ok()
    }

    fn session_valid(&self, token_hash: &[u8]) -> bool {
        let db = self.lock_db();
        let expires_at = db
            .query_row(
                "SELECT expires_at FROM sessions WHERE token_hash = ?1",
                params![token_hash],
                |row| row.get::<_, i64>(0),
            )
            .ok();
        match expires_at {
            Some(expires_at) if expires_at > now_seconds() => true,
            Some(_) => {
                let _ = db.execute(
                    "DELETE FROM sessions WHERE token_hash = ?1",
                    params![token_hash],
                );
                false
            }
            None => false,
        }
    }

    fn rate_limited(&self, ip: IpAddr) -> bool {
        let now = now_seconds();
        let window = self.config.rate_limit_window_secs as i64;
        let mut attempts = self
            .attempts
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let entries = attempts.entry(ip).or_default();
        entries.retain(|time| now - *time < window);
        if entries.len() >= self.config.rate_limit_max as usize {
            return true;
        }
        entries.push(now);
        false
    }
}

pub fn build_router(state: Arc<HostState>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/handshake", post(handshake))
        .route("/handshake/verify", post(verify))
        .route("/session/ping", get(ping))
        .fallback(generic_fallback)
        .method_not_allowed_fallback(generic_fallback)
        .with_state(state)
}

async fn health() -> Response {
    Json(StatusResponse {
        status: "ok".to_string(),
    })
    .into_response()
}

async fn handshake(
    State(state): State<Arc<HostState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    body: Bytes,
) -> Response {
    if state.rate_limited(addr.ip()) {
        return generic_error();
    }
    let request: HandshakeRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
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

async fn verify(
    State(state): State<Arc<HostState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    body: Bytes,
) -> Response {
    if state.rate_limited(addr.ip()) {
        return generic_error();
    }
    let request: VerifyRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return generic_error(),
    };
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
    if !state.store_session(&token_hash, &public_key, session_expires_at) {
        return generic_error();
    }
    Json(VerifyResponse {
        session_token: to_hex(&token),
        expires_in_seconds: state.config.session_ttl_secs,
    })
    .into_response()
}

async fn ping(State(state): State<Arc<HostState>>, headers: HeaderMap) -> Response {
    let token = match bearer_token(&headers) {
        Some(token) => token,
        None => return generic_error(),
    };
    let token_hash = Sha256::digest(&token).to_vec();
    if !state.session_valid(&token_hash) {
        return generic_error();
    }
    Json(StatusResponse {
        status: "ok".to_string(),
    })
    .into_response()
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

fn bearer_token(headers: &HeaderMap) -> Option<Vec<u8>> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let encoded = value.strip_prefix("Bearer ")?;
    let token = from_hex(encoded)?;
    if token.len() != SESSION_TOKEN_LEN {
        return None;
    }
    Some(token)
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
