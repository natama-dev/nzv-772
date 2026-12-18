use nana_client::{DeviceKeypair, NanaClient};
use nana_core::{from_hex, HandshakeResponse, GENERIC_ERROR_BODY, PROTOCOL_VERSION};
use nana_host::{build_router, HostConfig, HostState};
use std::{net::SocketAddr, sync::Arc};

async fn spawn_server(config: HostConfig) -> (NanaClient, Arc<HostState>) {
    let state = Arc::new(HostState::in_memory(config).unwrap());
    let app = build_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    (NanaClient::new(&format!("http://{}", addr)), state)
}

fn generic() -> (u16, String) {
    (403, GENERIC_ERROR_BODY.to_string())
}

async fn request_challenge(client: &NanaClient, keypair: &DeviceKeypair) -> HandshakeResponse {
    let (status, body) = client
        .handshake_raw(PROTOCOL_VERSION, &keypair.public_key_hex())
        .await
        .unwrap();
    assert_eq!(status, 200);
    serde_json::from_str(&body).unwrap()
}

#[tokio::test]
async fn paired_device_completes_handshake_and_ping() {
    let (client, state) = spawn_server(HostConfig::default()).await;
    let keypair = DeviceKeypair::generate();
    state.add_paired_device(&keypair.public_key_bytes()).unwrap();
    let session = client.handshake(&keypair).await.unwrap();
    assert!(!session.token.is_empty());
    client.ping(&session).await.unwrap();
}

#[tokio::test]
async fn unpaired_device_gets_generic_error() {
    let (client, _state) = spawn_server(HostConfig::default()).await;
    let keypair = DeviceKeypair::generate();
    let result = client
        .handshake_raw(PROTOCOL_VERSION, &keypair.public_key_hex())
        .await
        .unwrap();
    assert_eq!(result, generic());
}

#[tokio::test]
async fn bad_signature_rejected_generically() {
    let (client, state) = spawn_server(HostConfig::default()).await;
    let keypair = DeviceKeypair::generate();
    let attacker = DeviceKeypair::generate();
    state.add_paired_device(&keypair.public_key_bytes()).unwrap();
    let challenge = request_challenge(&client, &keypair).await;
    let nonce = from_hex(&challenge.challenge).unwrap();
    let forged = attacker.sign_challenge(&nonce);
    let result = client
        .verify_raw(&keypair.public_key_hex(), &challenge.challenge, &forged)
        .await
        .unwrap();
    assert_eq!(result, generic());
}

#[tokio::test]
async fn replayed_challenge_rejected() {
    let (client, state) = spawn_server(HostConfig::default()).await;
    let keypair = DeviceKeypair::generate();
    state.add_paired_device(&keypair.public_key_bytes()).unwrap();
    let challenge = request_challenge(&client, &keypair).await;
    let nonce = from_hex(&challenge.challenge).unwrap();
    let signature = keypair.sign_challenge(&nonce);
    let first = client
        .verify_raw(&keypair.public_key_hex(), &challenge.challenge, &signature)
        .await
        .unwrap();
    assert_eq!(first.0, 200);
    let replay = client
        .verify_raw(&keypair.public_key_hex(), &challenge.challenge, &signature)
        .await
        .unwrap();
    assert_eq!(replay, generic());
}

#[tokio::test]
async fn expired_challenge_rejected() {
    let config = HostConfig {
        challenge_ttl_secs: 0,
        ..HostConfig::default()
    };
    let (client, state) = spawn_server(config).await;
    let keypair = DeviceKeypair::generate();
    state.add_paired_device(&keypair.public_key_bytes()).unwrap();
    let challenge = request_challenge(&client, &keypair).await;
    let nonce = from_hex(&challenge.challenge).unwrap();
    let signature = keypair.sign_challenge(&nonce);
    let result = client
        .verify_raw(&keypair.public_key_hex(), &challenge.challenge, &signature)
        .await
        .unwrap();
    assert_eq!(result, generic());
}

#[tokio::test]
async fn protocol_version_mismatch_rejected_generically() {
    let (client, state) = spawn_server(HostConfig::default()).await;
    let keypair = DeviceKeypair::generate();
    state.add_paired_device(&keypair.public_key_bytes()).unwrap();
    let result = client
        .handshake_raw(PROTOCOL_VERSION + 1, &keypair.public_key_hex())
        .await
        .unwrap();
    assert_eq!(result, generic());
}

#[tokio::test]
async fn malformed_body_rejected_generically() {
    let (client, _state) = spawn_server(HostConfig::default()).await;
    let result = client.post_raw("/handshake", "not json").await.unwrap();
    assert_eq!(result, generic());
    let result = client.post_raw("/handshake", "{}").await.unwrap();
    assert_eq!(result, generic());
    let result = client.post_raw("/no-such-route", "{}").await.unwrap();
    assert_eq!(result, generic());
}

#[tokio::test]
async fn failure_modes_are_indistinguishable() {
    let (client, state) = spawn_server(HostConfig::default()).await;
    let paired = DeviceKeypair::generate();
    let unpaired = DeviceKeypair::generate();
    state.add_paired_device(&paired.public_key_bytes()).unwrap();
    let unpaired_result = client
        .handshake_raw(PROTOCOL_VERSION, &unpaired.public_key_hex())
        .await
        .unwrap();
    let version_result = client
        .handshake_raw(PROTOCOL_VERSION + 1, &paired.public_key_hex())
        .await
        .unwrap();
    let challenge = request_challenge(&client, &paired).await;
    let nonce = from_hex(&challenge.challenge).unwrap();
    let forged = unpaired.sign_challenge(&nonce);
    let signature_result = client
        .verify_raw(&paired.public_key_hex(), &challenge.challenge, &forged)
        .await
        .unwrap();
    let malformed_result = client.post_raw("/handshake", "junk").await.unwrap();
    assert_eq!(unpaired_result, generic());
    assert_eq!(version_result, unpaired_result);
    assert_eq!(signature_result, unpaired_result);
    assert_eq!(malformed_result, unpaired_result);
}

#[tokio::test]
async fn rate_limit_triggers_after_threshold() {
    let config = HostConfig {
        rate_limit_max: 3,
        rate_limit_window_secs: 60,
        ..HostConfig::default()
    };
    let (client, state) = spawn_server(config).await;
    let keypair = DeviceKeypair::generate();
    state.add_paired_device(&keypair.public_key_bytes()).unwrap();
    for _ in 0..3 {
        let (status, _) = client
            .handshake_raw(PROTOCOL_VERSION, &keypair.public_key_hex())
            .await
            .unwrap();
        assert_eq!(status, 200);
    }
    let blocked = client
        .handshake_raw(PROTOCOL_VERSION, &keypair.public_key_hex())
        .await
        .unwrap();
    assert_eq!(blocked, generic());
}

#[tokio::test]
async fn session_token_expiry_enforced() {
    let config = HostConfig {
        session_ttl_secs: 0,
        ..HostConfig::default()
    };
    let (client, state) = spawn_server(config).await;
    let keypair = DeviceKeypair::generate();
    state.add_paired_device(&keypair.public_key_bytes()).unwrap();
    let session = client.handshake(&keypair).await.unwrap();
    let result = client.ping_raw(&session.token).await.unwrap();
    assert_eq!(result, generic());
}

#[tokio::test]
async fn ping_requires_valid_session_token() {
    let (client, _state) = spawn_server(HostConfig::default()).await;
    let forged_token = "00".repeat(32);
    let result = client.ping_raw(&forged_token).await.unwrap();
    assert_eq!(result, generic());
    let result = client.ping_raw("garbage").await.unwrap();
    assert_eq!(result, generic());
}
