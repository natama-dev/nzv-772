use nana_client::{
    mls::{MlsParty, MlsReceived},
    pin::{PinGuard, PinResult},
    words_for_pair, AccountSession, DeviceKeypair, NanaClient,
};
use nana_core::{from_hex, to_hex, GENERIC_ERROR_BODY, PROTOCOL_VERSION};
use nana_host::{build_router, HostConfig, HostState};
use std::{net::SocketAddr, sync::Arc};

fn test_config() -> HostConfig {
    HostConfig {
        rate_limit_max: 1000,
        global_rate_limit_max: 10000,
        ..HostConfig::default()
    }
}

async fn spawn_server(config: HostConfig) -> (NanaClient, Arc<HostState>) {
    let state = Arc::new(HostState::in_memory(config).unwrap());
    let client = serve(state.clone()).await;
    (client, state)
}

async fn serve(state: Arc<HostState>) -> NanaClient {
    let app = build_router(state);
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
    NanaClient::new(&format!("http://{}", addr))
}

fn generic() -> (u16, String) {
    (403, GENERIC_ERROR_BODY.to_string())
}

async fn pair_and_login(
    client: &NanaClient,
    state: &HostState,
    username: &str,
    password: &str,
    display_name: &str,
) -> (DeviceKeypair, AccountSession) {
    let keypair = DeviceKeypair::generate();
    let code = state.open_pairing_window().unwrap();
    client
        .pair(&keypair, &code, username, password, display_name)
        .await
        .unwrap();
    let device_session = client.handshake(&keypair).await.unwrap();
    let account_session = client
        .login(&device_session, username, password)
        .await
        .unwrap();
    (keypair, account_session)
}

#[tokio::test]
async fn pairing_creates_account_and_login_works() {
    let (client, state) = spawn_server(test_config()).await;
    let keypair = DeviceKeypair::generate();
    let code = state.open_pairing_window().unwrap();
    let outcome = client
        .pair(&keypair, &code, "mochi", "correct-horse-1", "Mochi")
        .await
        .unwrap();
    assert!(outcome.account_id > 0);
    assert!(outcome.partner_public_key.is_none());
    let device_session = client.handshake(&keypair).await.unwrap();
    let account_session = client
        .login(&device_session, "mochi", "correct-horse-1")
        .await
        .unwrap();
    assert_eq!(account_session.account_id, outcome.account_id);
    let profile = client.profile(&account_session).await.unwrap();
    assert_eq!(profile.own.username, "mochi");
    assert_eq!(profile.own.display_name, "Mochi");
    assert!(profile.partner.is_none());
    client
        .update_profile(&account_session, "Mochi Chan", &[1, 2, 3])
        .await
        .unwrap();
    let profile = client.profile(&account_session).await.unwrap();
    assert_eq!(profile.own.display_name, "Mochi Chan");
    assert_eq!(profile.own.avatar_hex, "010203");
}

#[tokio::test]
async fn wrong_pairing_code_rejected_generically() {
    let (client, state) = spawn_server(test_config()).await;
    let keypair = DeviceKeypair::generate();
    let code = state.open_pairing_window().unwrap();
    let wrong = if code == "000000" { "111111" } else { "000000" };
    let body = serde_json::json!({
        "protocol_version": PROTOCOL_VERSION,
        "code": wrong,
        "device_public_key": keypair.public_key_hex(),
        "username": "mochi",
        "password": "correct-horse-1",
        "display_name": "Mochi"
    })
    .to_string();
    let result = client.post_raw("/pair", &body).await.unwrap();
    assert_eq!(result, generic());
    let handshake = client
        .handshake_raw(PROTOCOL_VERSION, &keypair.public_key_hex())
        .await
        .unwrap();
    assert_eq!(handshake, generic());
}

#[tokio::test]
async fn pairing_attempt_limit_invalidates_window() {
    let (client, state) = spawn_server(test_config()).await;
    let keypair = DeviceKeypair::generate();
    let code = state.open_pairing_window().unwrap();
    let wrong = if code == "000000" { "111111" } else { "000000" };
    for _ in 0..5 {
        let result = client
            .pair(&keypair, wrong, "mochi", "correct-horse-1", "Mochi")
            .await;
        assert!(result.is_err());
    }
    let result = client
        .pair(&keypair, &code, "mochi", "correct-horse-1", "Mochi")
        .await;
    assert!(result.is_err());
    let fresh = state.open_pairing_window().unwrap();
    client
        .pair(&keypair, &fresh, "mochi", "correct-horse-1", "Mochi")
        .await
        .unwrap();
}

#[tokio::test]
async fn expired_pairing_window_rejected() {
    let config = HostConfig {
        pairing_window_ttl_secs: 0,
        ..test_config()
    };
    let (client, state) = spawn_server(config).await;
    let keypair = DeviceKeypair::generate();
    let code = state.open_pairing_window().unwrap();
    let result = client
        .pair(&keypair, &code, "mochi", "correct-horse-1", "Mochi")
        .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn third_account_rejected() {
    let (client, state) = spawn_server(test_config()).await;
    let _a = pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let _b = pair_and_login(&client, &state, "pudding", "correct-horse-2", "Pudding").await;
    let third = DeviceKeypair::generate();
    let code = state.open_pairing_window().unwrap();
    let result = client
        .pair(&third, &code, "third", "correct-horse-3", "Third")
        .await;
    assert!(result.is_err());
    let handshake = client
        .handshake_raw(PROTOCOL_VERSION, &third.public_key_hex())
        .await
        .unwrap();
    assert_eq!(handshake, generic());
}

#[tokio::test]
async fn paired_device_key_cannot_register_second_account() {
    let (client, state) = spawn_server(test_config()).await;
    let (keypair_a, _session_a) =
        pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let code = state.open_pairing_window().unwrap();
    let result = client
        .pair(&keypair_a, &code, "pudding", "correct-horse-2", "Pudding")
        .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn verification_words_match_on_both_sides() {
    let (client, state) = spawn_server(test_config()).await;
    let (keypair_a, session_a) =
        pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let keypair_b = DeviceKeypair::generate();
    let code = state.open_pairing_window().unwrap();
    let outcome_b = client
        .pair(&keypair_b, &code, "pudding", "correct-horse-2", "Pudding")
        .await
        .unwrap();
    let words_b = outcome_b.words.unwrap();
    let info = client.partner_info(&session_a).await.unwrap();
    let words_a = words_for_pair(
        &info.host_public_key,
        &keypair_a.public_key_bytes(),
        info.partner_public_key.as_deref().unwrap(),
    )
    .unwrap();
    assert_eq!(words_a, words_b);
    assert_eq!(info.partner_username.as_deref(), Some("pudding"));
}

#[tokio::test]
async fn login_failures_are_indistinguishable() {
    let (client, state) = spawn_server(test_config()).await;
    let (keypair, _session) =
        pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let device_session = client.handshake(&keypair).await.unwrap();
    let wrong_password = client
        .post_authed_raw(
            "/login",
            Some(&device_session.token),
            &serde_json::json!({"username": "mochi", "password": "wrong-password"}).to_string(),
        )
        .await
        .unwrap();
    let unknown_user = client
        .post_authed_raw(
            "/login",
            Some(&device_session.token),
            &serde_json::json!({"username": "nobody", "password": "wrong-password"}).to_string(),
        )
        .await
        .unwrap();
    assert_eq!(wrong_password, generic());
    assert_eq!(unknown_user, wrong_password);
}

#[tokio::test]
async fn login_is_bound_to_device_account() {
    let (client, state) = spawn_server(test_config()).await;
    let (_keypair_a, _session_a) =
        pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let (keypair_b, _session_b) =
        pair_and_login(&client, &state, "pudding", "correct-horse-2", "Pudding").await;
    let device_session_b = client.handshake(&keypair_b).await.unwrap();
    let result = client
        .login(&device_session_b, "mochi", "correct-horse-1")
        .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn repair_revokes_old_device_and_sessions() {
    let (client, state) = spawn_server(test_config()).await;
    let (old_keypair, old_session) =
        pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let new_keypair = DeviceKeypair::generate();
    let code = state.open_pairing_window().unwrap();
    client
        .pair(&new_keypair, &code, "mochi", "correct-horse-1", "Mochi")
        .await
        .unwrap();
    let old_handshake = client
        .handshake_raw(PROTOCOL_VERSION, &old_keypair.public_key_hex())
        .await
        .unwrap();
    assert_eq!(old_handshake, generic());
    let old_ping = client.ping_raw(&old_session.token).await.unwrap();
    assert_eq!(old_ping, generic());
    let device_session = client.handshake(&new_keypair).await.unwrap();
    client
        .login(&device_session, "mochi", "correct-horse-1")
        .await
        .unwrap();
}

#[tokio::test]
async fn repair_with_wrong_password_rejected() {
    let (client, state) = spawn_server(test_config()).await;
    let (_keypair, _session) =
        pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let attacker = DeviceKeypair::generate();
    let code = state.open_pairing_window().unwrap();
    let result = client
        .pair(&attacker, &code, "mochi", "wrong-password", "Mochi")
        .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn partner_password_reset_works_once() {
    let (client, state) = spawn_server(test_config()).await;
    let (keypair_a, session_a) =
        pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let (_keypair_b, session_b) =
        pair_and_login(&client, &state, "pudding", "correct-horse-2", "Pudding").await;
    let reset = client.request_password_reset(&session_b).await.unwrap();
    let device_session_a = client.handshake(&keypair_a).await.unwrap();
    client
        .complete_password_reset(&device_session_a, "mochi", &reset.code, "new-password-9")
        .await
        .unwrap();
    let old_ping = client.ping_raw(&session_a.token).await.unwrap();
    assert_eq!(old_ping, generic());
    let device_session_a2 = client.handshake(&keypair_a).await.unwrap();
    let reuse = client
        .complete_password_reset(&device_session_a2, "mochi", &reset.code, "another-pass-1")
        .await;
    assert!(reuse.is_err());
    let device_session_a3 = client.handshake(&keypair_a).await.unwrap();
    client
        .login(&device_session_a3, "mochi", "new-password-9")
        .await
        .unwrap();
}

#[tokio::test]
async fn expired_reset_code_rejected() {
    let config = HostConfig {
        reset_code_ttl_secs: 0,
        ..test_config()
    };
    let (client, state) = spawn_server(config).await;
    let (keypair_a, _session_a) =
        pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let (_keypair_b, session_b) =
        pair_and_login(&client, &state, "pudding", "correct-horse-2", "Pudding").await;
    let reset = client.request_password_reset(&session_b).await.unwrap();
    let device_session_a = client.handshake(&keypair_a).await.unwrap();
    let result = client
        .complete_password_reset(&device_session_a, "mochi", &reset.code, "new-password-9")
        .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn host_local_password_reset_code_works() {
    let (client, state) = spawn_server(test_config()).await;
    let (keypair_a, _session_a) =
        pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let code = state.issue_password_reset_code("mochi").unwrap();
    let device_session_a = client.handshake(&keypair_a).await.unwrap();
    client
        .complete_password_reset(&device_session_a, "mochi", &code, "new-password-9")
        .await
        .unwrap();
}

#[tokio::test]
async fn partner_pin_reset_sets_new_pin() {
    let (client, state) = spawn_server(test_config()).await;
    let (keypair_a, _session_a) =
        pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let (_keypair_b, session_b) =
        pair_and_login(&client, &state, "pudding", "correct-horse-2", "Pudding").await;
    let mut guard = PinGuard::new();
    assert!(guard.set_pin("1234"));
    for _ in 0..5 {
        let _ = guard.verify("9999", 10_000);
    }
    assert!(matches!(
        guard.verify("1234", 10_100),
        PinResult::Locked { .. }
    ));
    let reset = client.request_pin_reset(&session_b).await.unwrap();
    let device_session_a = client.handshake(&keypair_a).await.unwrap();
    client
        .complete_pin_reset(&device_session_a, &reset.code)
        .await
        .unwrap();
    assert!(guard.set_pin("5678"));
    assert_eq!(guard.verify("5678", 10_200), PinResult::Ok);
    let reuse = client
        .complete_pin_reset(&device_session_a, &reset.code)
        .await;
    assert!(reuse.is_err());
}

#[tokio::test]
async fn rate_limit_is_keyed_by_device_not_shared() {
    let config = HostConfig {
        rate_limit_max: 2,
        rate_limit_window_secs: 60,
        global_rate_limit_max: 1000,
        ..HostConfig::default()
    };
    let (client, state) = spawn_server(config).await;
    let keypair_a = DeviceKeypair::generate();
    let keypair_b = DeviceKeypair::generate();
    state.add_paired_device(&keypair_a.public_key_bytes()).unwrap();
    state.add_paired_device(&keypair_b.public_key_bytes()).unwrap();
    for _ in 0..2 {
        let (status, _) = client
            .handshake_raw(PROTOCOL_VERSION, &keypair_a.public_key_hex())
            .await
            .unwrap();
        assert_eq!(status, 200);
    }
    let blocked = client
        .handshake_raw(PROTOCOL_VERSION, &keypair_a.public_key_hex())
        .await
        .unwrap();
    assert_eq!(blocked, generic());
    let (status, _) = client
        .handshake_raw(PROTOCOL_VERSION, &keypair_b.public_key_hex())
        .await
        .unwrap();
    assert_eq!(status, 200);
}

#[tokio::test]
async fn mls_roundtrip_through_host_without_plaintext_in_db() {
    let db_path = std::env::temp_dir().join(format!(
        "nana-m1-mls-{}-{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let db_path_string = db_path.to_string_lossy().to_string();
    let state = Arc::new(HostState::open(&db_path_string, test_config()).unwrap());
    let client = serve(state.clone()).await;
    let (_keypair_a, session_a) =
        pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let (_keypair_b, session_b) =
        pair_and_login(&client, &state, "pudding", "correct-horse-2", "Pudding").await;

    let mut alice = MlsParty::new(b"nana-imut-account-mochi").unwrap();
    let mut bob = MlsParty::new(b"nana-imut-account-pudding").unwrap();
    let bob_package = bob.create_key_package().unwrap();
    client.upload_key_package(&session_b, &bob_package).await.unwrap();
    let fetched = client.fetch_partner_key_package(&session_a).await.unwrap();
    assert_eq!(fetched.partner_account_id, session_b.account_id);
    let fetched_bytes = from_hex(&fetched.key_package_hex).unwrap();
    assert_eq!(fetched_bytes, bob_package);
    let second_fetch = client.fetch_partner_key_package(&session_a).await;
    assert!(second_fetch.is_err());

    alice.create_group().unwrap();
    let (welcome, _commit) = alice.add_partner(&fetched_bytes).unwrap();
    client.mls_send(&session_a, "welcome", &welcome).await.unwrap();
    let inbox_b = client.mls_inbox(&session_b).await.unwrap();
    assert_eq!(inbox_b.messages.len(), 1);
    assert_eq!(inbox_b.messages[0].kind, "welcome");
    let welcome_bytes = from_hex(&inbox_b.messages[0].payload_hex).unwrap();
    bob.join_group(&welcome_bytes).unwrap();
    client
        .mls_ack(&session_b, &[inbox_b.messages[0].id])
        .await
        .unwrap();

    let marker = b"PLAINTEXT-MARKER-nana-imut-m1-secret";
    let ciphertext_a = alice.encrypt(marker).unwrap();
    client
        .mls_send(&session_a, "application", &ciphertext_a)
        .await
        .unwrap();
    let inbox_b = client.mls_inbox(&session_b).await.unwrap();
    let received = bob
        .decrypt(&from_hex(&inbox_b.messages[0].payload_hex).unwrap())
        .unwrap();
    assert_eq!(received, MlsReceived::Application(marker.to_vec()));
    client
        .mls_ack(&session_b, &[inbox_b.messages[0].id])
        .await
        .unwrap();

    let reply = b"reply-marker-pudding-to-mochi";
    let ciphertext_b = bob.encrypt(reply).unwrap();
    client
        .mls_send(&session_b, "application", &ciphertext_b)
        .await
        .unwrap();
    let inbox_a = client.mls_inbox(&session_a).await.unwrap();
    let received = alice
        .decrypt(&from_hex(&inbox_a.messages[0].payload_hex).unwrap())
        .unwrap();
    assert_eq!(received, MlsReceived::Application(reply.to_vec()));
    client
        .mls_ack(&session_a, &[inbox_a.messages[0].id])
        .await
        .unwrap();

    assert_eq!(
        alice.exporter_secret(b"room-42").unwrap(),
        bob.exporter_secret(b"room-42").unwrap()
    );

    let third = DeviceKeypair::generate();
    let third_handshake = client
        .handshake_raw(PROTOCOL_VERSION, &third.public_key_hex())
        .await
        .unwrap();
    assert_eq!(third_handshake, generic());
    let forged = to_hex(&[7u8; 32]);
    let third_inbox = client.get_authed_raw("/mls/inbox", &forged).await.unwrap();
    assert_eq!(third_inbox, generic());
    let third_fetch = client
        .get_authed_raw("/mls/key-package/partner", &forged)
        .await
        .unwrap();
    assert_eq!(third_fetch, generic());
    let third_send = client
        .post_authed_raw(
            "/mls/send",
            Some(&forged),
            &serde_json::json!({"kind": "application", "payload_hex": "abcd"}).to_string(),
        )
        .await
        .unwrap();
    assert_eq!(third_send, generic());

    let marker_cipher = alice.encrypt(marker).unwrap();
    client
        .mls_send(&session_a, "application", &marker_cipher)
        .await
        .unwrap();
    let db_bytes = std::fs::read(&db_path).unwrap();
    assert!(
        !db_bytes
            .windows(marker.len())
            .any(|window| window == marker.as_slice()),
        "plaintext marker leaked into host database"
    );
    assert!(
        !db_bytes
            .windows(reply.len())
            .any(|window| window == reply.as_slice()),
        "reply plaintext leaked into host database"
    );
    let _ = std::fs::remove_file(&db_path);
}

#[tokio::test]
async fn account_endpoints_require_account_session() {
    let (client, state) = spawn_server(test_config()).await;
    let (keypair, _session) =
        pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let device_session = client.handshake(&keypair).await.unwrap();
    let profile = client
        .get_authed_raw("/account/profile", &device_session.token)
        .await
        .unwrap();
    assert_eq!(profile, generic());
    let inbox = client
        .get_authed_raw("/mls/inbox", &device_session.token)
        .await
        .unwrap();
    assert_eq!(inbox, generic());
}
