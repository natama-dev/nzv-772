use nana_core::fcm::{
    valid_fid, FcmStatusResponse, FCM_DATA_VERSION, FCM_PROJECT_ID, FCM_TYPE_MLS, FCM_TYPE_PRESENCE,
};
use rsa::pkcs8::DecodePrivateKey;
use rsa::{Pkcs1v15Sign, RsaPrivateKey};
use rusqlite::params;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use crate::{now_ms, now_seconds, HostState};

pub const FCM_DEFAULT_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const FCM_DEFAULT_BASE_URL: &str = "https://fcm.googleapis.com";
pub const FCM_SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
pub const MAX_SERVICE_ACCOUNT_BYTES: usize = 65_536;
pub const FCM_TOKEN_TTL_SECS: i64 = 3600;

#[derive(Debug, Clone)]
pub struct FcmConfig {
    pub project_id: String,
    pub token_url: String,
    pub base_url: String,
    pub scope: String,
    pub request_timeout_secs: u64,
    pub min_interval_secs: u64,
}

impl Default for FcmConfig {
    fn default() -> Self {
        Self {
            project_id: std::env::var("NANA_FCM_PROJECT_ID")
                .unwrap_or_else(|_| FCM_PROJECT_ID.to_string()),
            token_url: std::env::var("NANA_FCM_TOKEN_URL")
                .unwrap_or_else(|_| FCM_DEFAULT_TOKEN_URL.to_string()),
            base_url: std::env::var("NANA_FCM_BASE_URL")
                .unwrap_or_else(|_| FCM_DEFAULT_BASE_URL.to_string()),
            scope: FCM_SCOPE.to_string(),
            request_timeout_secs: 10,
            min_interval_secs: 5,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServiceAccount {
    #[serde(rename = "type")]
    pub account_type: String,
    pub project_id: String,
    pub private_key_id: String,
    pub private_key: String,
    pub client_email: String,
    #[serde(default)]
    pub token_uri: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FcmSendError {
    Unregistered,
    Unauthorized,
    Transient,
    Permanent,
}

impl FcmSendError {
    pub fn code(&self) -> &'static str {
        match self {
            FcmSendError::Unregistered => "unregistered",
            FcmSendError::Unauthorized => "unauthorized",
            FcmSendError::Transient => "transient",
            FcmSendError::Permanent => "permanent",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FcmSkip {
    NotConfigured,
    NoRegistrations,
    RecipientOnline,
    Debounced,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FcmPushReport {
    pub sent: usize,
    pub cleaned: usize,
    pub failed: usize,
    pub skipped: Option<FcmSkip>,
}

impl FcmPushReport {
    fn skipped(skip: FcmSkip) -> Self {
        Self {
            skipped: Some(skip),
            ..Self::default()
        }
    }
}

pub struct CachedToken {
    pub token: String,
    pub expires_at: i64,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: Option<i64>,
}

pub struct FcmHttpRequest {
    pub url: String,
    pub authorization: Option<String>,
    pub content_type: String,
    pub body: String,
    pub timeout: Duration,
}

pub struct FcmHttpResponse {
    pub status: u16,
    pub body: String,
}

pub trait FcmTransport: Send + Sync {
    fn post<'a>(
        &'a self,
        request: FcmHttpRequest,
    ) -> Pin<Box<dyn Future<Output = Option<FcmHttpResponse>> + Send + 'a>>;
}

pub struct ReqwestFcmTransport {
    client: reqwest::Client,
}

impl ReqwestFcmTransport {
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::new(),
        }
    }
}

impl FcmTransport for ReqwestFcmTransport {
    fn post<'a>(
        &'a self,
        request: FcmHttpRequest,
    ) -> Pin<Box<dyn Future<Output = Option<FcmHttpResponse>> + Send + 'a>> {
        Box::pin(async move {
            let mut builder = self
                .client
                .post(&request.url)
                .header("Content-Type", request.content_type)
                .timeout(request.timeout)
                .body(request.body);
            if let Some(authorization) = request.authorization {
                builder = builder.header("Authorization", authorization);
            }
            let response = builder.send().await.ok()?;
            let status = response.status().as_u16();
            let body = response.text().await.unwrap_or_default();
            Some(FcmHttpResponse { status, body })
        })
    }
}

const BASE64_URL_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn base64_url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 4).div_ceil(3));
    for chunk in data.chunks(3) {
        let first = chunk[0] as u32;
        let second = *chunk.get(1).unwrap_or(&0) as u32;
        let third = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (first << 16) | (second << 8) | third;
        out.push(BASE64_URL_ALPHABET[((triple >> 18) & 63) as usize] as char);
        out.push(BASE64_URL_ALPHABET[((triple >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(BASE64_URL_ALPHABET[((triple >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(BASE64_URL_ALPHABET[(triple & 63) as usize] as char);
        }
    }
    out
}

fn base64_url_value(byte: u8) -> Option<u32> {
    match byte {
        b'A'..=b'Z' => Some((byte - b'A') as u32),
        b'a'..=b'z' => Some((byte - b'a' + 26) as u32),
        b'0'..=b'9' => Some((byte - b'0' + 52) as u32),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

pub fn base64_url_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut values = [0u32; 4];
        for (index, byte) in chunk.iter().enumerate() {
            values[index] = base64_url_value(*byte)?;
        }
        let triple = (values[0] << 18) | (values[1] << 12) | (values[2] << 6) | values[3];
        out.push(((triple >> 16) & 255) as u8);
        if chunk.len() > 2 {
            out.push(((triple >> 8) & 255) as u8);
        }
        if chunk.len() > 3 {
            out.push((triple & 255) as u8);
        }
    }
    Some(out)
}

fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{:02X}", byte)),
        }
    }
    out
}

pub fn parse_service_account(json: &str, expected_project_id: &str) -> Option<ServiceAccount> {
    if json.len() > MAX_SERVICE_ACCOUNT_BYTES {
        return None;
    }
    let account: ServiceAccount = serde_json::from_str(json).ok()?;
    if account.account_type != "service_account" {
        return None;
    }
    if account.project_id != expected_project_id {
        return None;
    }
    if account.private_key_id.is_empty() || account.private_key_id.len() > 128 {
        return None;
    }
    let email = account.client_email.trim();
    if email.len() > 256 || !email.contains('@') || email.chars().any(|c| c.is_whitespace()) {
        return None;
    }
    if let Some(token_uri) = &account.token_uri {
        if !token_uri.starts_with("https://") && !token_uri.starts_with("http://127.0.0.1") {
            return None;
        }
    }
    RsaPrivateKey::from_pkcs8_pem(&account.private_key).ok()?;
    Some(account)
}

pub fn build_service_account_jwt(
    account: &ServiceAccount,
    token_url: &str,
    scope: &str,
    issued_at: i64,
    ttl_secs: i64,
) -> Option<String> {
    let header = serde_json::json!({
        "alg": "RS256",
        "typ": "JWT",
        "kid": account.private_key_id,
    });
    let claims = serde_json::json!({
        "iss": account.client_email,
        "scope": scope,
        "aud": token_url,
        "iat": issued_at,
        "exp": issued_at + ttl_secs,
    });
    let signing_input = format!(
        "{}.{}",
        base64_url_encode(header.to_string().as_bytes()),
        base64_url_encode(claims.to_string().as_bytes())
    );
    let key = RsaPrivateKey::from_pkcs8_pem(&account.private_key).ok()?;
    let prefixed = sha256_digest_info(signing_input.as_bytes());
    let signature = key.sign(Pkcs1v15Sign::new_unprefixed(), &prefixed).ok()?;
    Some(format!("{}.{}", signing_input, base64_url_encode(&signature)))
}

pub fn sha256_digest_info(data: &[u8]) -> Vec<u8> {
    const PREFIX: [u8; 19] = [
        0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01,
        0x05, 0x00, 0x04, 0x20,
    ];
    let digest = Sha256::digest(data);
    let mut prefixed = Vec::with_capacity(PREFIX.len() + digest.len());
    prefixed.extend_from_slice(&PREFIX);
    prefixed.extend_from_slice(&digest);
    prefixed
}

pub fn build_send_payload(fid: &str, push_type: &str) -> serde_json::Value {
    serde_json::json!({
        "message": {
            "fid": fid,
            "data": {
                "type": push_type,
                "v": FCM_DATA_VERSION,
            },
            "android": {
                "priority": "HIGH",
            },
        },
    })
}

pub fn classify_send_error(status: u16, body: &str) -> FcmSendError {
    if status == 401 {
        return FcmSendError::Unauthorized;
    }
    if status == 429 || status >= 500 {
        return FcmSendError::Transient;
    }
    let unregistered = serde_json::from_str::<serde_json::Value>(body)
        .map(|value| {
            let error = value.get("error");
            let status_text = error
                .and_then(|error| error.get("status"))
                .and_then(|status| status.as_str())
                .unwrap_or("");
            if status_text == "NOT_FOUND" || status_text == "UNREGISTERED" {
                return true;
            }
            error
                .and_then(|error| error.get("details"))
                .and_then(|details| details.as_array())
                .map(|details| {
                    details.iter().any(|detail| {
                        detail
                            .get("errorCode")
                            .and_then(|code| code.as_str())
                            .map(|code| code == "UNREGISTERED")
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false)
        })
        .unwrap_or(false);
    if status == 404 || unregistered {
        return FcmSendError::Unregistered;
    }
    FcmSendError::Permanent
}

fn write_secret_file(path: &std::path::Path, contents: &str) -> bool {
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(_) => return false,
    };
    use std::io::Write;
    if file.write_all(contents.as_bytes()).is_err() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).is_err() {
            return false;
        }
    }
    true
}

pub fn load_service_account(
    config: &FcmConfig,
    path: Option<&std::path::Path>,
) -> Option<ServiceAccount> {
    let path = path?;
    let content = std::fs::read_to_string(path).ok()?;
    let account = parse_service_account(&content, &config.project_id);
    if account.is_none() {
        eprintln!("fcm service account ignored reason=invalid");
    }
    account
}

fn log_fcm_failure(code: &str) {
    eprintln!("fcm push failed reason={}", code);
}

impl HostState {
    pub fn set_fcm_transport(&self, transport: Arc<dyn FcmTransport>) {
        {
            let mut guard = self
                .fcm_transport
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *guard = transport;
        }
        self.clear_fcm_token_cache();
    }

    fn fcm_transport(&self) -> Arc<dyn FcmTransport> {
        self.fcm_transport
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    pub fn fcm_configured(&self) -> bool {
        self.fcm_account
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
    }

    pub fn fcm_status(&self) -> FcmStatusResponse {
        FcmStatusResponse {
            configured: self.fcm_configured(),
        }
    }

    pub fn set_fcm_service_account(&self, json: &str) -> bool {
        let account = match parse_service_account(json, &self.config.fcm.project_id) {
            Some(account) => account,
            None => return false,
        };
        if let Some(path) = &self.fcm_service_account_path {
            if !write_secret_file(path, json.trim()) {
                return false;
            }
        }
        {
            let mut guard = self
                .fcm_account
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *guard = Some(account);
        }
        self.clear_fcm_token_cache();
        true
    }

    pub fn clear_fcm_service_account(&self) -> bool {
        if let Some(path) = &self.fcm_service_account_path {
            if path.exists() && std::fs::remove_file(path).is_err() {
                return false;
            }
        }
        {
            let mut guard = self
                .fcm_account
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *guard = None;
        }
        self.clear_fcm_token_cache();
        true
    }

    pub fn register_fcm_fid(&self, account_id: i64, public_key: &[u8], fid: &str) -> bool {
        if !valid_fid(fid) {
            return false;
        }
        let db = self.lock_db();
        let _ = db.execute(
            "DELETE FROM fcm_registrations WHERE fid = ?1 AND NOT (account_id = ?2 AND public_key = ?3)",
            params![fid, account_id, public_key],
        );
        db.execute(
            "INSERT INTO fcm_registrations (account_id, public_key, fid, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(account_id, public_key) DO UPDATE SET fid = ?3, updated_at = ?4",
            params![account_id, public_key, fid, now_seconds()],
        )
        .is_ok()
    }

    pub fn unregister_fcm_fid(&self, account_id: i64, public_key: &[u8]) -> bool {
        let db = self.lock_db();
        db.execute(
            "DELETE FROM fcm_registrations WHERE account_id = ?1 AND public_key = ?2",
            params![account_id, public_key],
        )
        .is_ok()
    }

    pub fn fcm_registration_count(&self, account_id: i64) -> usize {
        let db = self.lock_db();
        db.query_row(
            "SELECT COUNT(*) FROM fcm_registrations WHERE account_id = ?1",
            params![account_id],
            |row| row.get::<_, i64>(0),
        )
        .map(|count| count.max(0) as usize)
        .unwrap_or(0)
    }

    fn fcm_fids_for_account(&self, account_id: i64) -> Vec<String> {
        let db = self.lock_db();
        let mut out = Vec::new();
        if let Ok(mut statement) =
            db.prepare("SELECT fid FROM fcm_registrations WHERE account_id = ?1 ORDER BY updated_at")
        {
            if let Ok(rows) = statement.query_map(params![account_id], |row| row.get::<_, String>(0))
            {
                out = rows.flatten().collect();
            }
        }
        out
    }

    fn delete_fcm_fid(&self, fid: &str) {
        let db = self.lock_db();
        let _ = db.execute(
            "DELETE FROM fcm_registrations WHERE fid = ?1",
            params![fid],
        );
    }

    fn account_online(&self, account_id: i64) -> bool {
        let db = self.lock_db();
        let last_seen_ms = db
            .query_row(
                "SELECT last_seen_ms FROM accounts WHERE id = ?1",
                params![account_id],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0);
        let window_ms = self.config.presence_window_secs as i64 * 1000;
        last_seen_ms > 0 && now_ms() - last_seen_ms <= window_ms
    }

    fn fcm_debounced(&self, account_id: i64, push_type: &str) -> bool {
        let key = format!("{}:{}", account_id, push_type);
        let now = now_seconds();
        let mut guard = self
            .fcm_last_push
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(last) = guard.get(&key) {
            if now - *last < self.config.fcm.min_interval_secs as i64 {
                return true;
            }
        }
        guard.insert(key, now);
        false
    }

    fn fcm_account_value(&self) -> Option<ServiceAccount> {
        self.fcm_account
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn clear_fcm_token_cache(&self) {
        let mut guard = self
            .fcm_token
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *guard = None;
    }

    fn effective_token_url(&self, account: &ServiceAccount) -> String {
        if self.config.fcm.token_url != FCM_DEFAULT_TOKEN_URL {
            return self.config.fcm.token_url.clone();
        }
        account
            .token_uri
            .clone()
            .unwrap_or_else(|| FCM_DEFAULT_TOKEN_URL.to_string())
    }

    async fn fcm_access_token(&self) -> Option<String> {
        let now = now_seconds();
        {
            let guard = self
                .fcm_token
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(cached) = guard.as_ref() {
                if cached.expires_at > now {
                    return Some(cached.token.clone());
                }
            }
        }
        let account = self.fcm_account_value()?;
        let token_url = self.effective_token_url(&account);
        let jwt = build_service_account_jwt(
            &account,
            &token_url,
            &self.config.fcm.scope,
            now,
            FCM_TOKEN_TTL_SECS,
        )?;
        let body = format!(
            "grant_type={}&assertion={}",
            percent_encode("urn:ietf:params:oauth:grant-type:jwt-bearer"),
            jwt
        );
        let response = self
            .fcm_transport()
            .post(FcmHttpRequest {
                url: token_url,
                authorization: None,
                content_type: "application/x-www-form-urlencoded".to_string(),
                body,
                timeout: Duration::from_secs(self.config.fcm.request_timeout_secs),
            })
            .await?;
        if response.status != 200 {
            log_fcm_failure("token");
            return None;
        }
        let parsed: TokenResponse = serde_json::from_str(&response.body).ok()?;
        if parsed.access_token.is_empty() || parsed.access_token.len() > 4096 {
            log_fcm_failure("token");
            return None;
        }
        let lifetime = parsed.expires_in.unwrap_or(FCM_TOKEN_TTL_SECS);
        let expires_at = now + lifetime - 60;
        if expires_at > now {
            let mut guard = self
                .fcm_token
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *guard = Some(CachedToken {
                token: parsed.access_token.clone(),
                expires_at,
            });
        }
        Some(parsed.access_token)
    }

    async fn send_one(
        &self,
        access_token: &str,
        fid: &str,
        push_type: &str,
    ) -> Result<(), FcmSendError> {
        let url = format!(
            "{}/v1/projects/{}/messages:send",
            self.config.fcm.base_url.trim_end_matches('/'),
            self.config.fcm.project_id
        );
        let payload = build_send_payload(fid, push_type).to_string();
        let response = self
            .fcm_transport()
            .post(FcmHttpRequest {
                url,
                authorization: Some(format!("Bearer {}", access_token)),
                content_type: "application/json".to_string(),
                body: payload,
                timeout: Duration::from_secs(self.config.fcm.request_timeout_secs),
            })
            .await
            .ok_or(FcmSendError::Transient)?;
        if response.status == 200 {
            return Ok(());
        }
        Err(classify_send_error(response.status, &response.body))
    }

    pub async fn push_to_account(&self, account_id: i64, push_type: &str) -> FcmPushReport {
        if !self.fcm_configured() {
            return FcmPushReport::skipped(FcmSkip::NotConfigured);
        }
        let fids = self.fcm_fids_for_account(account_id);
        if fids.is_empty() {
            return FcmPushReport::skipped(FcmSkip::NoRegistrations);
        }
        if self.fcm_debounced(account_id, push_type) {
            return FcmPushReport::skipped(FcmSkip::Debounced);
        }
        let mut report = FcmPushReport::default();
        let mut token = match self.fcm_access_token().await {
            Some(token) => token,
            None => {
                report.failed = fids.len();
                return report;
            }
        };
        let mut refreshed = false;
        for fid in &fids {
            match self.send_one(&token, fid, push_type).await {
                Ok(()) => report.sent += 1,
                Err(FcmSendError::Unregistered) => {
                    self.delete_fcm_fid(fid);
                    report.cleaned += 1;
                    log_fcm_failure(FcmSendError::Unregistered.code());
                }
                Err(FcmSendError::Unauthorized) => {
                    if refreshed {
                        report.failed += 1;
                        log_fcm_failure(FcmSendError::Unauthorized.code());
                        continue;
                    }
                    refreshed = true;
                    self.clear_fcm_token_cache();
                    match self.fcm_access_token().await {
                        Some(fresh) => {
                            token = fresh;
                            match self.send_one(&token, fid, push_type).await {
                                Ok(()) => report.sent += 1,
                                Err(FcmSendError::Unregistered) => {
                                    self.delete_fcm_fid(fid);
                                    report.cleaned += 1;
                                    log_fcm_failure(FcmSendError::Unregistered.code());
                                }
                                Err(error) => {
                                    report.failed += 1;
                                    log_fcm_failure(error.code());
                                }
                            }
                        }
                        None => {
                            report.failed += 1;
                        }
                    }
                }
                Err(error) => {
                    report.failed += 1;
                    log_fcm_failure(error.code());
                }
            }
        }
        report
    }

    pub async fn notify_mls_queued(&self, recipient_account_id: i64) -> FcmPushReport {
        if !self.fcm_configured() {
            return FcmPushReport::skipped(FcmSkip::NotConfigured);
        }
        if self.account_online(recipient_account_id) {
            return FcmPushReport::skipped(FcmSkip::RecipientOnline);
        }
        self.push_to_account(recipient_account_id, FCM_TYPE_MLS).await
    }

    pub async fn notify_presence_online(&self, account_id: i64) -> FcmPushReport {
        if !self.fcm_configured() {
            return FcmPushReport::skipped(FcmSkip::NotConfigured);
        }
        let partner_id = match self.partner_account(account_id) {
            Some(partner_id) => partner_id,
            None => return FcmPushReport::skipped(FcmSkip::NoRegistrations),
        };
        if self.account_online(partner_id) {
            return FcmPushReport::skipped(FcmSkip::RecipientOnline);
        }
        self.push_to_account(partner_id, FCM_TYPE_PRESENCE).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_url_roundtrip() {
        for sample in [
            &b""[..],
            b"a",
            b"ab",
            b"abc",
            b"abcd",
            b"\xfb\xff\xfe\x00\x01",
            b"hello world this is a longer sample value",
        ] {
            let encoded = base64_url_encode(sample);
            assert!(!encoded.contains('='));
            assert!(!encoded.contains('+'));
            assert!(!encoded.contains('/'));
            assert_eq!(base64_url_decode(&encoded).unwrap(), sample.to_vec());
        }
        assert_eq!(base64_url_decode("a"), None);
        assert_eq!(base64_url_decode("ab!c"), None);
    }

    #[test]
    fn percent_encoding() {
        assert_eq!(
            percent_encode("urn:ietf:params:oauth:grant-type:jwt-bearer"),
            "urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer"
        );
        assert_eq!(percent_encode("abc-._~"), "abc-._~");
    }

    #[test]
    fn send_payload_is_data_only() {
        let payload = build_send_payload("fidExample1234567890", FCM_TYPE_MLS);
        let message = payload.get("message").unwrap();
        assert_eq!(message.get("fid").unwrap(), "fidExample1234567890");
        assert!(message.get("notification").is_none());
        assert!(message.get("token").is_none());
        assert!(message.get("topic").is_none());
        let data = message.get("data").unwrap().as_object().unwrap();
        assert_eq!(data.len(), 2);
        assert_eq!(data.get("type").unwrap(), "mls");
        assert_eq!(data.get("v").unwrap(), "1");
        let android = message.get("android").unwrap().as_object().unwrap();
        assert_eq!(android.len(), 1);
        assert_eq!(android.get("priority").unwrap(), "HIGH");
    }

    #[test]
    fn error_classification() {
        let unregistered = serde_json::json!({
            "error": {
                "code": 404,
                "status": "NOT_FOUND",
                "details": [{"errorCode": "UNREGISTERED"}]
            }
        })
        .to_string();
        assert_eq!(
            classify_send_error(404, &unregistered),
            FcmSendError::Unregistered
        );
        assert_eq!(classify_send_error(404, ""), FcmSendError::Unregistered);
        assert_eq!(classify_send_error(401, ""), FcmSendError::Unauthorized);
        assert_eq!(classify_send_error(429, ""), FcmSendError::Transient);
        assert_eq!(classify_send_error(503, ""), FcmSendError::Transient);
        assert_eq!(classify_send_error(400, "{}"), FcmSendError::Permanent);
    }

    #[test]
    fn service_account_rejects_bad_inputs() {
        assert!(parse_service_account("not json", FCM_PROJECT_ID).is_none());
        assert!(parse_service_account("{}", FCM_PROJECT_ID).is_none());
        let wrong_type = serde_json::json!({
            "type": "authorized_user",
            "project_id": FCM_PROJECT_ID,
            "private_key_id": "abc",
            "private_key": "not a pem",
            "client_email": "svc@example.com"
        })
        .to_string();
        assert!(parse_service_account(&wrong_type, FCM_PROJECT_ID).is_none());
        let oversized = "x".repeat(MAX_SERVICE_ACCOUNT_BYTES + 1);
        assert!(parse_service_account(&oversized, FCM_PROJECT_ID).is_none());
    }
}
