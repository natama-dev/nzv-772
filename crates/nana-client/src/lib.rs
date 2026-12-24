pub mod engine;
pub mod media;
pub mod mls;
pub mod pin;
pub mod storage;
pub mod sync;
pub mod youtube;

use ed25519_dalek::{Signer, SigningKey};
use nana_core::{
    challenge_message, from_hex,
    media::{
        LibraryAddRequest, LibraryAddResponse, LibraryKeyRequest, LibraryResponse,
        LibraryStatusResponse, MediaManifest, MediaSessionEndRequest, MediaSessionKeyRequest,
        RescanResponse,
    },
    to_hex, verification_words, HandshakeRequest, HandshakeResponse, KeyPackageResponse,
    KeyPackageUploadRequest, LoginRequest, LoginResponse, MlsAckRequest, MlsInboxResponse,
    MlsSendRequest, PairRequest, PairResponse, PartnerInfoResponse, PasswordResetCompleteRequest,
    PinResetCompleteRequest, PresenceResponse, ProfileResponse, ProfileUpdateRequest,
    ResetCodeResponse, TimeResponse, VerifyRequest, VerifyResponse, PROTOCOL_VERSION,
    PUBLIC_KEY_LEN,
};
use std::{fmt, time::Duration};

#[derive(Debug)]
pub enum ClientError {
    Rejected,
    Transport(String),
    Protocol(String),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClientError::Rejected => write!(f, "request rejected"),
            ClientError::Transport(message) => write!(f, "transport error: {}", message),
            ClientError::Protocol(message) => write!(f, "protocol error: {}", message),
        }
    }
}

impl std::error::Error for ClientError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YoutubeError {
    Quota,
    Upstream,
    NotConfigured,
    NotFound,
    Rejected,
    Transport(String),
    Protocol(String),
}

impl fmt::Display for YoutubeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            YoutubeError::Quota => write!(f, "youtube quota exhausted"),
            YoutubeError::Upstream => write!(f, "youtube upstream failure"),
            YoutubeError::NotConfigured => write!(f, "youtube api key not configured"),
            YoutubeError::NotFound => write!(f, "youtube video not found"),
            YoutubeError::Rejected => write!(f, "request rejected"),
            YoutubeError::Transport(message) => write!(f, "transport error: {}", message),
            YoutubeError::Protocol(message) => write!(f, "protocol error: {}", message),
        }
    }
}

impl std::error::Error for YoutubeError {}

fn parse_youtube_typed_error(text: &str) -> Option<YoutubeError> {
    let body: nana_core::youtube::YoutubeErrorBody = serde_json::from_str(text).ok()?;
    match body.error.as_str() {
        "quota" => Some(YoutubeError::Quota),
        "upstream" => Some(YoutubeError::Upstream),
        "not_configured" => Some(YoutubeError::NotConfigured),
        "not_found" => Some(YoutubeError::NotFound),
        _ => None,
    }
}

pub fn tls_config() -> rustls::ClientConfig {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("tls protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config
}

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .tls_backend_preconfigured(tls_config())
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

pub fn shared_http_client() -> reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(http_client).clone()
}

pub struct DeviceKeypair {
    signing_key: SigningKey,
}

impl DeviceKeypair {
    pub fn generate() -> Self {
        let mut seed = [0u8; PUBLIC_KEY_LEN];
        getrandom::fill(&mut seed).expect("operating system randomness unavailable");
        Self::from_seed(&seed)
    }

    pub fn from_seed(seed: &[u8; PUBLIC_KEY_LEN]) -> Self {
        Self {
            signing_key: SigningKey::from_bytes(seed),
        }
    }

    pub fn public_key_bytes(&self) -> [u8; PUBLIC_KEY_LEN] {
        self.signing_key.verifying_key().to_bytes()
    }

    pub fn public_key_hex(&self) -> String {
        to_hex(&self.public_key_bytes())
    }

    pub fn sign_challenge(&self, nonce: &[u8]) -> String {
        let message = challenge_message(nonce, PROTOCOL_VERSION);
        to_hex(&self.signing_key.sign(&message).to_bytes())
    }
}

#[derive(Debug, Clone)]
pub struct Session {
    pub token: String,
    pub expires_in_seconds: u64,
}

#[derive(Debug, Clone)]
pub struct AccountSession {
    pub token: String,
    pub expires_in_seconds: u64,
    pub account_id: i64,
}

#[derive(Debug, Clone)]
pub struct PairOutcome {
    pub account_id: i64,
    pub host_public_key: String,
    pub partner_public_key: Option<String>,
    pub words: Option<[String; 4]>,
}

pub fn words_for_pair(
    host_public_key_hex: &str,
    own_public_key: &[u8],
    partner_public_key_hex: &str,
) -> Option<[String; 4]> {
    let host_key = from_hex(host_public_key_hex)?;
    let partner_key = from_hex(partner_public_key_hex)?;
    Some(verification_words(&host_key, own_public_key, &partner_key))
}

#[derive(Clone)]
pub struct NanaClient {
    base_url: String,
    http: reqwest::Client,
}

impl NanaClient {
    pub fn new(base_url: &str) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            http: shared_http_client(),
        }
    }

    pub async fn handshake(&self, keypair: &DeviceKeypair) -> Result<Session, ClientError> {
        let (status, body) = self
            .handshake_raw(PROTOCOL_VERSION, &keypair.public_key_hex())
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        let handshake: HandshakeResponse = serde_json::from_str(&body)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let nonce = from_hex(&handshake.challenge)
            .ok_or_else(|| ClientError::Protocol("invalid challenge".to_string()))?;
        let signature = keypair.sign_challenge(&nonce);
        let (status, body) = self
            .verify_raw(&keypair.public_key_hex(), &handshake.challenge, &signature)
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        let verify: VerifyResponse = serde_json::from_str(&body)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        Ok(Session {
            token: verify.session_token,
            expires_in_seconds: verify.expires_in_seconds,
        })
    }

    pub async fn ping(&self, session: &Session) -> Result<(), ClientError> {
        let (status, _) = self.ping_raw(&session.token).await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        Ok(())
    }

    pub async fn pair(
        &self,
        keypair: &DeviceKeypair,
        code: &str,
        username: &str,
        password: &str,
        display_name: &str,
    ) -> Result<PairOutcome, ClientError> {
        let request = PairRequest {
            protocol_version: PROTOCOL_VERSION,
            code: code.to_string(),
            device_public_key: keypair.public_key_hex(),
            username: username.to_string(),
            password: password.to_string(),
            display_name: display_name.to_string(),
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let (status, text) = self.post_raw("/pair", &body).await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        let response: PairResponse = serde_json::from_str(&text)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let words = response.partner_public_key.as_deref().and_then(|partner| {
            words_for_pair(
                &response.host_public_key,
                &keypair.public_key_bytes(),
                partner,
            )
        });
        Ok(PairOutcome {
            account_id: response.account_id,
            host_public_key: response.host_public_key,
            partner_public_key: response.partner_public_key,
            words,
        })
    }

    pub async fn login(
        &self,
        device_session: &Session,
        username: &str,
        password: &str,
    ) -> Result<AccountSession, ClientError> {
        let request = LoginRequest {
            username: username.to_string(),
            password: password.to_string(),
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let (status, text) = self
            .post_authed_raw("/login", Some(&device_session.token), &body)
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        let response: LoginResponse = serde_json::from_str(&text)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        Ok(AccountSession {
            token: response.session_token,
            expires_in_seconds: response.expires_in_seconds,
            account_id: response.account_id,
        })
    }

    pub async fn partner_info(
        &self,
        session: &AccountSession,
    ) -> Result<PartnerInfoResponse, ClientError> {
        let (status, text) = self
            .get_authed_raw("/account/partner", &session.token)
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        serde_json::from_str(&text).map_err(|error| ClientError::Protocol(error.to_string()))
    }

    pub async fn profile(&self, session: &AccountSession) -> Result<ProfileResponse, ClientError> {
        let (status, text) = self
            .get_authed_raw("/account/profile", &session.token)
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        serde_json::from_str(&text).map_err(|error| ClientError::Protocol(error.to_string()))
    }

    pub async fn update_profile(
        &self,
        session: &AccountSession,
        display_name: &str,
        avatar: &[u8],
    ) -> Result<(), ClientError> {
        let request = ProfileUpdateRequest {
            display_name: display_name.to_string(),
            avatar_hex: to_hex(avatar),
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let (status, _) = self
            .post_authed_raw("/account/profile", Some(&session.token), &body)
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        Ok(())
    }

    pub async fn request_password_reset(
        &self,
        session: &AccountSession,
    ) -> Result<ResetCodeResponse, ClientError> {
        let (status, text) = self
            .post_authed_raw("/account/reset/request", Some(&session.token), "{}")
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        serde_json::from_str(&text).map_err(|error| ClientError::Protocol(error.to_string()))
    }

    pub async fn complete_password_reset(
        &self,
        device_session: &Session,
        username: &str,
        code: &str,
        new_password: &str,
    ) -> Result<(), ClientError> {
        let request = PasswordResetCompleteRequest {
            username: username.to_string(),
            code: code.to_string(),
            new_password: new_password.to_string(),
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let (status, _) = self
            .post_authed_raw(
                "/account/reset/complete",
                Some(&device_session.token),
                &body,
            )
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        Ok(())
    }

    pub async fn request_pin_reset(
        &self,
        session: &AccountSession,
    ) -> Result<ResetCodeResponse, ClientError> {
        let (status, text) = self
            .post_authed_raw("/account/pin-reset/request", Some(&session.token), "{}")
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        serde_json::from_str(&text).map_err(|error| ClientError::Protocol(error.to_string()))
    }

    pub async fn complete_pin_reset(
        &self,
        device_session: &Session,
        code: &str,
    ) -> Result<(), ClientError> {
        let request = PinResetCompleteRequest {
            code: code.to_string(),
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let (status, _) = self
            .post_authed_raw(
                "/account/pin-reset/complete",
                Some(&device_session.token),
                &body,
            )
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        Ok(())
    }

    pub async fn upload_key_package(
        &self,
        session: &AccountSession,
        key_package: &[u8],
    ) -> Result<(), ClientError> {
        let request = KeyPackageUploadRequest {
            key_package_hex: to_hex(key_package),
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let (status, _) = self
            .post_authed_raw("/mls/key-package", Some(&session.token), &body)
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        Ok(())
    }

    pub async fn fetch_partner_key_package(
        &self,
        session: &AccountSession,
    ) -> Result<KeyPackageResponse, ClientError> {
        let (status, text) = self
            .get_authed_raw("/mls/key-package/partner", &session.token)
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        serde_json::from_str(&text).map_err(|error| ClientError::Protocol(error.to_string()))
    }

    pub async fn mls_send(
        &self,
        session: &AccountSession,
        kind: &str,
        payload: &[u8],
    ) -> Result<(), ClientError> {
        let request = MlsSendRequest {
            kind: kind.to_string(),
            payload_hex: to_hex(payload),
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let (status, _) = self
            .post_authed_raw("/mls/send", Some(&session.token), &body)
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        Ok(())
    }

    pub async fn mls_inbox(
        &self,
        session: &AccountSession,
    ) -> Result<MlsInboxResponse, ClientError> {
        let (status, text) = self.get_authed_raw("/mls/inbox", &session.token).await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        serde_json::from_str(&text).map_err(|error| ClientError::Protocol(error.to_string()))
    }

    pub async fn mls_ack(&self, session: &AccountSession, ids: &[i64]) -> Result<(), ClientError> {
        let request = MlsAckRequest { ids: ids.to_vec() };
        let body = serde_json::to_string(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let (status, _) = self
            .post_authed_raw("/mls/ack", Some(&session.token), &body)
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        Ok(())
    }

    pub async fn time(&self, session: &AccountSession) -> Result<TimeResponse, ClientError> {
        let (status, text) = self.get_authed_raw("/time", &session.token).await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        serde_json::from_str(&text).map_err(|error| ClientError::Protocol(error.to_string()))
    }

    pub async fn presence(
        &self,
        session: &AccountSession,
    ) -> Result<PresenceResponse, ClientError> {
        let (status, text) = self.get_authed_raw("/presence", &session.token).await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        serde_json::from_str(&text).map_err(|error| ClientError::Protocol(error.to_string()))
    }

    pub async fn upload_blob(
        &self,
        session: &AccountSession,
        blob_id: &str,
        bytes: &[u8],
    ) -> Result<(), ClientError> {
        let url = format!("{}/blob/{}", self.base_url, blob_id);
        let response = self
            .http
            .post(&url)
            .header("Authorization", format!("Bearer {}", session.token))
            .header("Content-Type", "application/octet-stream")
            .timeout(Duration::from_secs(180))
            .body(bytes.to_vec())
            .send()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        if response.status().as_u16() != 200 {
            return Err(ClientError::Rejected);
        }
        Ok(())
    }

    pub async fn download_blob(
        &self,
        session: &AccountSession,
        blob_id: &str,
    ) -> Result<Vec<u8>, ClientError> {
        let url = format!("{}/blob/{}", self.base_url, blob_id);
        let response = self
            .http
            .get(&url)
            .header("Authorization", format!("Bearer {}", session.token))
            .timeout(Duration::from_secs(180))
            .send()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        if response.status().as_u16() != 200 {
            return Err(ClientError::Rejected);
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        Ok(bytes.to_vec())
    }

    pub async fn delete_blob(
        &self,
        session: &AccountSession,
        blob_id: &str,
    ) -> Result<(), ClientError> {
        let url = format!("{}/blob/{}", self.base_url, blob_id);
        let response = self
            .http
            .delete(&url)
            .header("Authorization", format!("Bearer {}", session.token))
            .send()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        if response.status().as_u16() != 200 {
            return Err(ClientError::Rejected);
        }
        Ok(())
    }

    pub async fn library_list(
        &self,
        session: &AccountSession,
    ) -> Result<LibraryResponse, ClientError> {
        let (status, text) = self.get_authed_raw("/library", &session.token).await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        serde_json::from_str(&text).map_err(|error| ClientError::Protocol(error.to_string()))
    }

    pub async fn library_status(
        &self,
        session: &AccountSession,
    ) -> Result<LibraryStatusResponse, ClientError> {
        let (status, text) = self
            .get_authed_raw("/library/status", &session.token)
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        serde_json::from_str(&text).map_err(|error| ClientError::Protocol(error.to_string()))
    }

    pub async fn library_rescan(
        &self,
        session: &AccountSession,
    ) -> Result<RescanResponse, ClientError> {
        let (status, text) = self
            .post_authed_raw("/library/rescan", Some(&session.token), "{}")
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        serde_json::from_str(&text).map_err(|error| ClientError::Protocol(error.to_string()))
    }

    pub async fn library_add(
        &self,
        session: &AccountSession,
        source_path: &str,
        move_file: bool,
    ) -> Result<LibraryAddResponse, ClientError> {
        let request = LibraryAddRequest {
            source_path: source_path.to_string(),
            move_file,
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let (status, text) = self
            .post_authed_raw("/library/add", Some(&session.token), &body)
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        serde_json::from_str(&text).map_err(|error| ClientError::Protocol(error.to_string()))
    }

    pub async fn upload_library_key(
        &self,
        session: &AccountSession,
        key: &[u8],
    ) -> Result<(), ClientError> {
        let request = LibraryKeyRequest {
            key_hex: to_hex(key),
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let (status, _) = self
            .post_authed_raw("/library/key", Some(&session.token), &body)
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        Ok(())
    }

    pub async fn fetch_thumbnail_ciphertext(
        &self,
        session: &AccountSession,
        file_id: &str,
    ) -> Result<Vec<u8>, ClientError> {
        self.get_bytes_authed(&format!("/library/{}/thumbnail", file_id), &session.token)
            .await
    }

    pub async fn upload_media_key(
        &self,
        session: &AccountSession,
        session_id: &str,
        key: &[u8],
    ) -> Result<(), ClientError> {
        let request = MediaSessionKeyRequest {
            session_id: session_id.to_string(),
            key_hex: to_hex(key),
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let (status, _) = self
            .post_authed_raw("/media/session-key", Some(&session.token), &body)
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        Ok(())
    }

    pub async fn end_media_session(
        &self,
        session: &AccountSession,
        session_id: &str,
    ) -> Result<(), ClientError> {
        let request = MediaSessionEndRequest {
            session_id: session_id.to_string(),
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let url = format!("{}/media/session-key", self.base_url);
        let response = self
            .http
            .delete(&url)
            .header("Authorization", format!("Bearer {}", session.token))
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        if response.status().as_u16() != 200 {
            return Err(ClientError::Rejected);
        }
        Ok(())
    }

    pub async fn media_manifest(
        &self,
        session: &AccountSession,
        file_id: &str,
    ) -> Result<MediaManifest, ClientError> {
        let (status, text) = self
            .get_authed_raw(&format!("/media/{}/manifest", file_id), &session.token)
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        serde_json::from_str(&text).map_err(|error| ClientError::Protocol(error.to_string()))
    }

    pub async fn media_chunk(
        &self,
        session: &AccountSession,
        file_id: &str,
        chunk_index: u64,
    ) -> Result<Vec<u8>, ClientError> {
        self.get_bytes_authed(
            &format!("/media/{}/chunk/{}", file_id, chunk_index),
            &session.token,
        )
        .await
    }

    pub async fn youtube_search(
        &self,
        session: &AccountSession,
        query: &str,
        page_token: Option<&str>,
    ) -> Result<nana_core::youtube::YoutubeSearchResponse, YoutubeError> {
        let request = nana_core::youtube::YoutubeSearchRequest {
            query: query.to_string(),
            page_token: page_token.map(|token| token.to_string()),
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| YoutubeError::Protocol(error.to_string()))?;
        let (status, text) = self
            .post_authed_raw("/youtube/search", Some(&session.token), &body)
            .await
            .map_err(|error| YoutubeError::Transport(error.to_string()))?;
        if status != 200 {
            return Err(YoutubeError::Rejected);
        }
        if let Some(error) = parse_youtube_typed_error(&text) {
            return Err(error);
        }
        serde_json::from_str(&text).map_err(|error| YoutubeError::Protocol(error.to_string()))
    }

    pub async fn youtube_resolve(
        &self,
        session: &AccountSession,
        url_or_id: &str,
    ) -> Result<nana_core::youtube::YoutubeVideo, YoutubeError> {
        let request = nana_core::youtube::YoutubeResolveRequest {
            url_or_id: url_or_id.to_string(),
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| YoutubeError::Protocol(error.to_string()))?;
        let (status, text) = self
            .post_authed_raw("/youtube/resolve", Some(&session.token), &body)
            .await
            .map_err(|error| YoutubeError::Transport(error.to_string()))?;
        if status != 200 {
            return Err(YoutubeError::Rejected);
        }
        if let Some(error) = parse_youtube_typed_error(&text) {
            return Err(error);
        }
        let response: nana_core::youtube::YoutubeResolveResponse = serde_json::from_str(&text)
            .map_err(|error| YoutubeError::Protocol(error.to_string()))?;
        Ok(response.video)
    }

    pub async fn youtube_status(
        &self,
        session: &AccountSession,
    ) -> Result<nana_core::youtube::YoutubeStatusResponse, YoutubeError> {
        let (status, text) = self
            .get_authed_raw("/youtube/status", &session.token)
            .await
            .map_err(|error| YoutubeError::Transport(error.to_string()))?;
        if status != 200 {
            return Err(YoutubeError::Rejected);
        }
        serde_json::from_str(&text).map_err(|error| YoutubeError::Protocol(error.to_string()))
    }

    pub async fn fcm_register(
        &self,
        session: &AccountSession,
        fid: &str,
    ) -> Result<(), ClientError> {
        let request = nana_core::fcm::FcmRegisterRequest {
            fid: fid.to_string(),
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let (status, _) = self
            .post_authed_raw("/fcm/register", Some(&session.token), &body)
            .await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        Ok(())
    }

    pub async fn fcm_unregister(&self, session: &AccountSession) -> Result<(), ClientError> {
        let url = format!("{}/fcm/register", self.base_url);
        let response = self
            .http
            .delete(&url)
            .header("Authorization", format!("Bearer {}", session.token))
            .send()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        if response.status().as_u16() != 200 {
            return Err(ClientError::Rejected);
        }
        Ok(())
    }

    pub async fn fcm_status(
        &self,
        session: &AccountSession,
    ) -> Result<nana_core::fcm::FcmStatusResponse, ClientError> {
        let (status, text) = self.get_authed_raw("/fcm/status", &session.token).await?;
        if status != 200 {
            return Err(ClientError::Rejected);
        }
        serde_json::from_str(&text).map_err(|error| ClientError::Protocol(error.to_string()))
    }

    pub async fn get_bytes_authed(&self, path: &str, token: &str) -> Result<Vec<u8>, ClientError> {
        let url = format!("{}{}", self.base_url, path);
        let response = self
            .http
            .get(&url)
            .header("Authorization", format!("Bearer {}", token))
            .timeout(Duration::from_secs(180))
            .send()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        if response.status().as_u16() != 200 {
            return Err(ClientError::Rejected);
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        Ok(bytes.to_vec())
    }

    pub fn set_base_url(&mut self, base_url: &str) {
        self.base_url = base_url.trim_end_matches('/').to_string();
    }

    pub async fn handshake_raw(
        &self,
        protocol_version: u16,
        public_key_hex: &str,
    ) -> Result<(u16, String), ClientError> {
        let request = HandshakeRequest {
            protocol_version,
            device_public_key: public_key_hex.to_string(),
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        self.post_raw("/handshake", &body).await
    }

    pub async fn verify_raw(
        &self,
        public_key_hex: &str,
        challenge_hex: &str,
        signature_hex: &str,
    ) -> Result<(u16, String), ClientError> {
        let request = VerifyRequest {
            device_public_key: public_key_hex.to_string(),
            challenge: challenge_hex.to_string(),
            signature: signature_hex.to_string(),
        };
        let body = serde_json::to_string(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        self.post_raw("/handshake/verify", &body).await
    }

    pub async fn ping_raw(&self, token_hex: &str) -> Result<(u16, String), ClientError> {
        self.get_authed_raw("/session/ping", token_hex).await
    }

    pub async fn post_raw(&self, path: &str, body: &str) -> Result<(u16, String), ClientError> {
        self.post_authed_raw(path, None, body).await
    }

    pub async fn post_authed_raw(
        &self,
        path: &str,
        token: Option<&str>,
        body: &str,
    ) -> Result<(u16, String), ClientError> {
        let url = format!("{}{}", self.base_url, path);
        let mut request = self
            .http
            .post(&url)
            .header("Content-Type", "application/json")
            .body(body.to_string());
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {}", token));
        }
        let response = request
            .send()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        let status = response.status().as_u16();
        let text = response
            .text()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        Ok((status, text))
    }

    pub async fn get_authed_raw(
        &self,
        path: &str,
        token: &str,
    ) -> Result<(u16, String), ClientError> {
        let url = format!("{}{}", self.base_url, path);
        let response = self
            .http
            .get(&url)
            .header("Authorization", format!("Bearer {}", token))
            .timeout(Duration::from_secs(180))
            .send()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        let status = response.status().as_u16();
        let text = response
            .text()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        Ok((status, text))
    }
}
