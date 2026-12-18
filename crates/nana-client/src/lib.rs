use ed25519_dalek::{Signer, SigningKey};
use nana_core::{
    challenge_message, from_hex, to_hex, HandshakeRequest, HandshakeResponse, VerifyRequest,
    VerifyResponse, PROTOCOL_VERSION, PUBLIC_KEY_LEN,
};
use std::fmt;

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

pub struct NanaClient {
    base_url: String,
    http: reqwest::Client,
}

impl NanaClient {
    pub fn new(base_url: &str) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            http: reqwest::Client::new(),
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
        let url = format!("{}/session/ping", self.base_url);
        let response = self
            .http
            .get(&url)
            .header("Authorization", format!("Bearer {}", token_hex))
            .send()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        let status = response.status().as_u16();
        let body = response
            .text()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        Ok((status, body))
    }

    pub async fn post_raw(&self, path: &str, body: &str) -> Result<(u16, String), ClientError> {
        let url = format!("{}{}", self.base_url, path);
        let response = self
            .http
            .post(&url)
            .header("Content-Type", "application/json")
            .body(body.to_string())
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
