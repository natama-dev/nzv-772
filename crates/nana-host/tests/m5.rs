use nana_client::{AccountSession, DeviceKeypair, NanaClient};
use nana_core::{fcm::FCM_PROJECT_ID, GENERIC_ERROR_BODY};
use nana_host::{
    build_router,
    fcm::{
        base64_url_decode, build_service_account_jwt, parse_service_account, FcmConfig, FcmPushReport,
        FcmSkip, FCM_SCOPE,
    },
    HostConfig, HostState,
};
use rsa::pkcs8::{EncodePrivateKey, LineEnding};
use rsa::{Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey};
use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
};

struct TestRng;

impl rsa::rand_core::RngCore for TestRng {
    fn next_u32(&mut self) -> u32 {
        let mut bytes = [0u8; 4];
        getrandom::fill(&mut bytes).unwrap();
        u32::from_le_bytes(bytes)
    }

    fn next_u64(&mut self) -> u64 {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).unwrap();
        u64::from_le_bytes(bytes)
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        getrandom::fill(dest).unwrap();
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rsa::rand_core::Error> {
        getrandom::fill(dest).map_err(|_| {
            rsa::rand_core::Error::new(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "getrandom failed",
            ))
        })
    }
}

impl rsa::rand_core::CryptoRng for TestRng {}

fn test_keypair() -> (RsaPrivateKey, RsaPublicKey) {
    let private = RsaPrivateKey::new(&mut TestRng, 2048).unwrap();
    let public = RsaPublicKey::from(&private);
    (private, public)
}

fn service_account_json(private: &RsaPrivateKey, token_url: &str) -> String {
    let pem = private
        .to_pkcs8_pem(LineEnding::LF)
        .unwrap()
        .to_string();
    serde_json::json!({
        "type": "service_account",
        "project_id": FCM_PROJECT_ID,
        "private_key_id": "test-key-id-0001",
        "private_key": pem,
        "client_email": "fcm-sender@nana-imut-37a2b.iam.gserviceaccount.com",
        "client_id": "1045781718698",
        "auth_uri": "https://accounts.google.com/o/oauth2/auth",
        "token_uri": token_url,
    })
    .to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MockMode {
    Normal,
    Unregistered,
    Fail500,
    UnauthorizedOnce,
    TokenFail,
}

struct CapturedSend {
    authorization: String,
    body: serde_json::Value,
}

struct MockFcm {
    token_calls: AtomicU32,
    send_calls: AtomicU32,
    mode: Mutex<MockMode>,
    token_bodies: Mutex<Vec<String>>,
    sends: Mutex<Vec<CapturedSend>>,
    unauthorized_served: Mutex<bool>,
}

impl MockFcm {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            token_calls: AtomicU32::new(0),
            send_calls: AtomicU32::new(0),
            mode: Mutex::new(MockMode::Normal),
            token_bodies: Mutex::new(Vec::new()),
            sends: Mutex::new(Vec::new()),
            unauthorized_served: Mutex::new(false),
        })
    }

    fn set_mode(&self, mode: MockMode) {
        *self.mode.lock().unwrap() = mode;
        *self.unauthorized_served.lock().unwrap() = false;
    }

    fn sends(&self) -> Vec<(String, serde_json::Value)> {
        self.sends
            .lock()
            .unwrap()
            .iter()
            .map(|send| (send.authorization.clone(), send.body.clone()))
            .collect()
    }

    fn clear_sends(&self) {
        self.sends.lock().unwrap().clear();
        self.send_calls.store(0, Ordering::SeqCst);
    }
}

async fn mock_token(
    axum::extract::State(state): axum::extract::State<Arc<MockFcm>>,
    body: axum::body::Bytes,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    state.token_calls.fetch_add(1, Ordering::SeqCst);
    state
        .token_bodies
        .lock()
        .unwrap()
        .push(String::from_utf8_lossy(&body).to_string());
    if *state.mode.lock().unwrap() == MockMode::TokenFail {
        return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response();
    }
    axum::Json(serde_json::json!({
        "access_token": "mock-access-token-1",
        "expires_in": 3600,
        "token_type": "Bearer"
    }))
    .into_response()
}

async fn mock_send(
    axum::extract::State(state): axum::extract::State<Arc<MockFcm>>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    state.send_calls.fetch_add(1, Ordering::SeqCst);
    let authorization = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let parsed: serde_json::Value =
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
    state.sends.lock().unwrap().push(CapturedSend {
        authorization,
        body: parsed,
    });
    let mode = *state.mode.lock().unwrap();
    match mode {
        MockMode::Normal => axum::Json(serde_json::json!({
            "name": format!("projects/{}/messages/1", FCM_PROJECT_ID)
        }))
        .into_response(),
        MockMode::Unregistered => (
            axum::http::StatusCode::NOT_FOUND,
            serde_json::json!({
                "error": {
                    "code": 404,
                    "message": "Requested entity was not found.",
                    "status": "NOT_FOUND",
                    "details": [{
                        "@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError",
                        "errorCode": "UNREGISTERED"
                    }]
                }
            })
            .to_string(),
        )
            .into_response(),
        MockMode::Fail500 => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response(),
        MockMode::UnauthorizedOnce => {
            let mut served = state.unauthorized_served.lock().unwrap();
            if *served {
                axum::Json(serde_json::json!({
                    "name": format!("projects/{}/messages/2", FCM_PROJECT_ID)
                }))
                .into_response()
            } else {
                *served = true;
                (
                    axum::http::StatusCode::UNAUTHORIZED,
                    serde_json::json!({"error": {"code": 401, "status": "UNAUTHENTICATED"}})
                        .to_string(),
                )
                    .into_response()
            }
        }
        MockMode::TokenFail => (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "token endpoint down",
        )
            .into_response(),
    }
}

async fn spawn_mock_fcm() -> (String, Arc<MockFcm>) {
    let mock = MockFcm::new();
    let app = axum::Router::new()
        .route("/token", axum::routing::post(mock_token))
        .route(
            "/v1/projects/{project}/messages:send",
            axum::routing::post(mock_send),
        )
        .with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{}", addr), mock)
}

fn test_config(mock_base: &str) -> HostConfig {
    HostConfig {
        rate_limit_max: 1000,
        global_rate_limit_max: 10000,
        presence_window_secs: 1,
        fcm: FcmConfig {
            project_id: FCM_PROJECT_ID.to_string(),
            token_url: format!("{}/token", mock_base),
            base_url: mock_base.to_string(),
            scope: FCM_SCOPE.to_string(),
            request_timeout_secs: 10,
            min_interval_secs: 0,
        },
        ..HostConfig::default()
    }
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

async fn spawn_server(config: HostConfig) -> (NanaClient, Arc<HostState>) {
    let state = Arc::new(HostState::in_memory(config).unwrap());
    let client = serve(state.clone()).await;
    (client, state)
}

fn generic() -> (u16, String) {
    (403, GENERIC_ERROR_BODY.to_string())
}

async fn settle_offline() {
    tokio::time::sleep(std::time::Duration::from_millis(1150)).await;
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

async fn setup_pair(mock_base: &str) -> (NanaClient, Arc<HostState>, AccountSession, AccountSession) {
    let (client, state) = spawn_server(test_config(mock_base)).await;
    let (_, mochi) = pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let (_, nana) = pair_and_login(&client, &state, "nana", "correct-horse-2", "Nana").await;
    (client, state, mochi, nana)
}

#[test]
fn jwt_claims_shape_and_signature() {
    let (private, public) = test_keypair();
    let token_url = "https://oauth2.googleapis.com/token";
    let json = service_account_json(&private, token_url);
    let account = parse_service_account(&json, FCM_PROJECT_ID).unwrap();
    let jwt = build_service_account_jwt(&account, token_url, FCM_SCOPE, 1_700_000_000, 3600).unwrap();
    let parts: Vec<&str> = jwt.split('.').collect();
    assert_eq!(parts.len(), 3);
    let header: serde_json::Value =
        serde_json::from_slice(&base64_url_decode(parts[0]).unwrap()).unwrap();
    assert_eq!(header["alg"], "RS256");
    assert_eq!(header["typ"], "JWT");
    assert_eq!(header["kid"], "test-key-id-0001");
    let claims: serde_json::Value =
        serde_json::from_slice(&base64_url_decode(parts[1]).unwrap()).unwrap();
    assert_eq!(
        claims["iss"],
        "fcm-sender@nana-imut-37a2b.iam.gserviceaccount.com"
    );
    assert_eq!(claims["scope"], FCM_SCOPE);
    assert_eq!(claims["aud"], token_url);
    assert_eq!(claims["iat"], 1_700_000_000);
    assert_eq!(claims["exp"], 1_700_003_600);
    let signing_input = format!("{}.{}", parts[0], parts[1]);
    let prefixed = nana_host::fcm::sha256_digest_info(signing_input.as_bytes());
    let signature = base64_url_decode(parts[2]).unwrap();
    public
        .verify(Pkcs1v15Sign::new_unprefixed(), &prefixed, &signature)
        .unwrap();
}

#[test]
fn service_account_validation() {
    let (private, _) = test_keypair();
    let json = service_account_json(&private, "https://oauth2.googleapis.com/token");
    assert!(parse_service_account(&json, FCM_PROJECT_ID).is_some());
    assert!(parse_service_account(&json, "other-project").is_none());
    let mut wrong_project: serde_json::Value = serde_json::from_str(&json).unwrap();
    wrong_project["project_id"] = serde_json::json!("someone-elses-project");
    assert!(parse_service_account(&wrong_project.to_string(), FCM_PROJECT_ID).is_none());
    let mut bad_key: serde_json::Value = serde_json::from_str(&json).unwrap();
    bad_key["private_key"] = serde_json::json!("-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n");
    assert!(parse_service_account(&bad_key.to_string(), FCM_PROJECT_ID).is_none());
    let mut bad_email: serde_json::Value = serde_json::from_str(&json).unwrap();
    bad_email["client_email"] = serde_json::json!("not-an-email");
    assert!(parse_service_account(&bad_email.to_string(), FCM_PROJECT_ID).is_none());
    let mut bad_token_uri: serde_json::Value = serde_json::from_str(&json).unwrap();
    bad_token_uri["token_uri"] = serde_json::json!("http://evil.example.com/token");
    assert!(parse_service_account(&bad_token_uri.to_string(), FCM_PROJECT_ID).is_none());
}

#[tokio::test]
async fn push_sends_data_only_payload_to_registered_fid() {
    let (mock_base, mock) = spawn_mock_fcm().await;
    let (client, state, _mochi, nana) = setup_pair(&mock_base).await;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(
        &private,
        &format!("{}/token", mock_base)
    )));
    assert!(state.fcm_configured());
    client
        .fcm_register(&nana, "nanaFidExample1234567890")
        .await
        .unwrap();
    assert_eq!(state.fcm_registration_count(nana.account_id), 1);
    settle_offline().await;
    let report = state.notify_mls_queued(nana.account_id).await;
    assert_eq!(
        report,
        FcmPushReport {
            sent: 1,
            cleaned: 0,
            failed: 0,
            skipped: None,
        }
    );
    let sends = mock.sends();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].0, "Bearer mock-access-token-1");
    let message = &sends[0].1["message"];
    assert_eq!(message["fid"], "nanaFidExample1234567890");
    assert!(message.get("notification").is_none());
    assert!(message.get("token").is_none());
    assert!(message.get("topic").is_none());
    let data = message["data"].as_object().unwrap();
    assert_eq!(data.len(), 2);
    assert_eq!(data["type"], "mls");
    assert_eq!(data["v"], "1");
    assert_eq!(message["android"]["priority"], "HIGH");
    assert_eq!(mock.token_calls.load(Ordering::SeqCst), 1);
    let token_body = mock.token_bodies.lock().unwrap()[0].clone();
    assert!(token_body.starts_with(
        "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion="
    ));
    let assertion = token_body.split("assertion=").nth(1).unwrap();
    let claims: serde_json::Value =
        serde_json::from_slice(&base64_url_decode(assertion.split('.').nth(1).unwrap()).unwrap())
            .unwrap();
    assert_eq!(claims["aud"], format!("{}/token", mock_base));
    assert_eq!(claims["scope"], FCM_SCOPE);
}

#[tokio::test]
async fn push_targets_only_recipient_account() {
    let (mock_base, mock) = spawn_mock_fcm().await;
    let (client, state, mochi, nana) = setup_pair(&mock_base).await;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(
        &private,
        &format!("{}/token", mock_base)
    )));
    client
        .fcm_register(&mochi, "mochiFidExample123456789")
        .await
        .unwrap();
    client
        .fcm_register(&nana, "nanaFidExample1234567890")
        .await
        .unwrap();
    settle_offline().await;
    let report = state.notify_mls_queued(mochi.account_id).await;
    assert_eq!(report.sent, 1);
    let sends = mock.sends();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].1["message"]["fid"], "mochiFidExample123456789");
}

#[tokio::test]
async fn unregistered_fid_is_cleaned_up() {
    let (mock_base, mock) = spawn_mock_fcm().await;
    let (client, state, _mochi, nana) = setup_pair(&mock_base).await;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(
        &private,
        &format!("{}/token", mock_base)
    )));
    client
        .fcm_register(&nana, "staleFidExample123456789")
        .await
        .unwrap();
    settle_offline().await;
    mock.set_mode(MockMode::Unregistered);
    let report = state.notify_mls_queued(nana.account_id).await;
    assert_eq!(report.cleaned, 1);
    assert_eq!(report.sent, 0);
    assert_eq!(state.fcm_registration_count(nana.account_id), 0);
    mock.set_mode(MockMode::Normal);
    mock.clear_sends();
    let report = state.notify_mls_queued(nana.account_id).await;
    assert_eq!(report.skipped, Some(FcmSkip::NoRegistrations));
    assert_eq!(mock.send_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn upstream_failure_keeps_registration() {
    let (mock_base, mock) = spawn_mock_fcm().await;
    let (client, state, _mochi, nana) = setup_pair(&mock_base).await;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(
        &private,
        &format!("{}/token", mock_base)
    )));
    client
        .fcm_register(&nana, "nanaFidExample1234567890")
        .await
        .unwrap();
    settle_offline().await;
    mock.set_mode(MockMode::Fail500);
    let report = state.notify_mls_queued(nana.account_id).await;
    assert_eq!(report.failed, 1);
    assert_eq!(report.cleaned, 0);
    assert_eq!(state.fcm_registration_count(nana.account_id), 1);
    mock.set_mode(MockMode::Normal);
    let report = state.notify_mls_queued(nana.account_id).await;
    assert_eq!(report.sent, 1);
}

#[tokio::test]
async fn token_failure_sends_nothing() {
    let (mock_base, mock) = spawn_mock_fcm().await;
    let (client, state, _mochi, nana) = setup_pair(&mock_base).await;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(
        &private,
        &format!("{}/token", mock_base)
    )));
    client
        .fcm_register(&nana, "nanaFidExample1234567890")
        .await
        .unwrap();
    settle_offline().await;
    mock.set_mode(MockMode::TokenFail);
    let report = state.notify_mls_queued(nana.account_id).await;
    assert_eq!(report.failed, 1);
    assert_eq!(report.sent, 0);
    assert_eq!(mock.send_calls.load(Ordering::SeqCst), 0);
    assert_eq!(state.fcm_registration_count(nana.account_id), 1);
}

#[tokio::test]
async fn unauthorized_refreshes_token_and_retries_once() {
    let (mock_base, mock) = spawn_mock_fcm().await;
    let (client, state, _mochi, nana) = setup_pair(&mock_base).await;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(
        &private,
        &format!("{}/token", mock_base)
    )));
    client
        .fcm_register(&nana, "nanaFidExample1234567890")
        .await
        .unwrap();
    settle_offline().await;
    mock.set_mode(MockMode::UnauthorizedOnce);
    let report = state.notify_mls_queued(nana.account_id).await;
    assert_eq!(report.sent, 1);
    assert_eq!(report.failed, 0);
    assert_eq!(mock.send_calls.load(Ordering::SeqCst), 2);
    assert_eq!(mock.token_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn access_token_is_cached_across_pushes() {
    let (mock_base, mock) = spawn_mock_fcm().await;
    let (client, state, _mochi, nana) = setup_pair(&mock_base).await;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(
        &private,
        &format!("{}/token", mock_base)
    )));
    client
        .fcm_register(&nana, "nanaFidExample1234567890")
        .await
        .unwrap();
    settle_offline().await;
    assert_eq!(state.notify_mls_queued(nana.account_id).await.sent, 1);
    assert_eq!(state.notify_mls_queued(nana.account_id).await.sent, 1);
    assert_eq!(mock.send_calls.load(Ordering::SeqCst), 2);
    assert_eq!(mock.token_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn online_recipient_gets_no_push() {
    let (mock_base, mock) = spawn_mock_fcm().await;
    let (client, state, _mochi, nana) = setup_pair(&mock_base).await;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(
        &private,
        &format!("{}/token", mock_base)
    )));
    client
        .fcm_register(&nana, "nanaFidExample1234567890")
        .await
        .unwrap();
    client.presence(&nana).await.unwrap();
    let report = state.notify_mls_queued(nana.account_id).await;
    assert_eq!(report.skipped, Some(FcmSkip::RecipientOnline));
    assert_eq!(mock.send_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn not_configured_skips_without_calls() {
    let (mock_base, mock) = spawn_mock_fcm().await;
    let (client, state, _mochi, nana) = setup_pair(&mock_base).await;
    client
        .fcm_register(&nana, "nanaFidExample1234567890")
        .await
        .unwrap();
    let status = client.fcm_status(&nana).await.unwrap();
    assert!(!status.configured);
    let report = state.notify_mls_queued(nana.account_id).await;
    assert_eq!(report.skipped, Some(FcmSkip::NotConfigured));
    assert_eq!(mock.token_calls.load(Ordering::SeqCst), 0);
    assert_eq!(mock.send_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn debounce_coalesces_rapid_pushes() {
    let (mock_base, mock) = spawn_mock_fcm().await;
    let mut config = test_config(&mock_base);
    config.fcm.min_interval_secs = 60;
    let (client, state) = spawn_server(config).await;
    let (_, _mochi) = pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let (_, nana) = pair_and_login(&client, &state, "nana", "correct-horse-2", "Nana").await;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(
        &private,
        &format!("{}/token", mock_base)
    )));
    client
        .fcm_register(&nana, "nanaFidExample1234567890")
        .await
        .unwrap();
    settle_offline().await;
    assert_eq!(state.notify_mls_queued(nana.account_id).await.sent, 1);
    let second = state.notify_mls_queued(nana.account_id).await;
    assert_eq!(second.skipped, Some(FcmSkip::Debounced));
    assert_eq!(mock.send_calls.load(Ordering::SeqCst), 1);
    let presence = state.notify_presence_online(_mochi.account_id).await;
    assert_eq!(presence.sent, 1);
    let sends = mock.sends();
    assert_eq!(sends[1].1["message"]["data"]["type"], "presence");
}

#[tokio::test]
async fn mls_send_pushes_to_offline_partner() {
    let (mock_base, mock) = spawn_mock_fcm().await;
    let (client, state, mochi, nana) = setup_pair(&mock_base).await;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(
        &private,
        &format!("{}/token", mock_base)
    )));
    client
        .fcm_register(&nana, "nanaFidExample1234567890")
        .await
        .unwrap();
    settle_offline().await;
    client
        .mls_send(&mochi, "application", &[7u8; 32])
        .await
        .unwrap();
    let mut found = false;
    for _ in 0..50 {
        let sends = mock.sends();
        if sends
            .iter()
            .any(|send| send.1["message"]["data"]["type"] == "mls")
        {
            found = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(found, "offline partner push did not arrive");
    let sends = mock.sends();
    let mls_sends: Vec<_> = sends
        .iter()
        .filter(|send| send.1["message"]["data"]["type"] == "mls")
        .collect();
    assert_eq!(mls_sends.len(), 1);
    assert_eq!(mls_sends[0].1["message"]["fid"], "nanaFidExample1234567890");
}

#[tokio::test]
async fn mls_send_skips_push_for_online_partner() {
    let (mock_base, mock) = spawn_mock_fcm().await;
    let (client, state, mochi, nana) = setup_pair(&mock_base).await;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(
        &private,
        &format!("{}/token", mock_base)
    )));
    client
        .fcm_register(&nana, "nanaFidExample1234567890")
        .await
        .unwrap();
    client.presence(&nana).await.unwrap();
    client
        .mls_send(&mochi, "application", &[7u8; 32])
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(mock.send_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn presence_transition_pushes_to_offline_partner() {
    let (mock_base, mock) = spawn_mock_fcm().await;
    let mut config = test_config(&mock_base);
    config.presence_window_secs = 1;
    let (client, state) = spawn_server(config).await;
    let (_, mochi) = pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let (_, nana) = pair_and_login(&client, &state, "nana", "correct-horse-2", "Nana").await;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(
        &private,
        &format!("{}/token", mock_base)
    )));
    client
        .fcm_register(&nana, "nanaFidExample1234567890")
        .await
        .unwrap();
    client
        .fcm_register(&mochi, "mochiFidExample123456789")
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    mock.clear_sends();
    client.presence(&mochi).await.unwrap();
    let mut found = false;
    for _ in 0..50 {
        let sends = mock.sends();
        if sends
            .iter()
            .any(|send| send.1["message"]["data"]["type"] == "presence")
        {
            found = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(found, "presence push did not arrive");
    let sends = mock.sends();
    let presence_sends: Vec<_> = sends
        .iter()
        .filter(|send| send.1["message"]["data"]["type"] == "presence")
        .collect();
    assert_eq!(presence_sends.len(), 1);
    assert_eq!(
        presence_sends[0].1["message"]["fid"],
        "nanaFidExample1234567890"
    );
    mock.clear_sends();
    client.presence(&mochi).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(mock.send_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn registration_requires_account_session() {
    let (mock_base, _mock) = spawn_mock_fcm().await;
    let (client, state) = spawn_server(test_config(&mock_base)).await;
    let (_, mochi) = pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let (nana_keypair, nana) =
        pair_and_login(&client, &state, "nana", "correct-horse-2", "Nana").await;
    let body = serde_json::json!({"fid": "nanaFidExample1234567890"}).to_string();
    let unauthenticated = client.post_raw("/fcm/register", &body).await.unwrap();
    assert_eq!(unauthenticated, generic());
    let forged = client
        .post_authed_raw("/fcm/register", Some("00".repeat(32).as_str()), &body)
        .await
        .unwrap();
    assert_eq!(forged, generic());
    let device_session = client.handshake(&nana_keypair).await.unwrap();
    let device_only = client
        .post_authed_raw("/fcm/register", Some(&device_session.token), &body)
        .await
        .unwrap();
    assert_eq!(device_only, generic());
    assert_eq!(state.fcm_registration_count(nana.account_id), 0);
    let invalid_fid = serde_json::json!({"fid": "bad fid!"}).to_string();
    let rejected = client
        .post_authed_raw("/fcm/register", Some(&nana.token), &invalid_fid)
        .await
        .unwrap();
    assert_eq!(rejected, generic());
    client
        .fcm_register(&nana, "nanaFidExample1234567890")
        .await
        .unwrap();
    assert_eq!(state.fcm_registration_count(nana.account_id), 1);
    assert_eq!(state.fcm_registration_count(mochi.account_id), 0);
    client.fcm_unregister(&mochi).await.unwrap();
    assert_eq!(state.fcm_registration_count(nana.account_id), 1);
    client.fcm_unregister(&nana).await.unwrap();
    assert_eq!(state.fcm_registration_count(nana.account_id), 0);
    let status_unauthenticated = client
        .get_authed_raw("/fcm/status", &"00".repeat(32))
        .await
        .unwrap();
    assert_eq!(status_unauthenticated, generic());
}

#[tokio::test]
async fn reregistration_replaces_device_fid() {
    let (mock_base, mock) = spawn_mock_fcm().await;
    let (client, state, _mochi, nana) = setup_pair(&mock_base).await;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(
        &private,
        &format!("{}/token", mock_base)
    )));
    client
        .fcm_register(&nana, "firstFidExample123456789")
        .await
        .unwrap();
    client
        .fcm_register(&nana, "secondFidExample12345678")
        .await
        .unwrap();
    assert_eq!(state.fcm_registration_count(nana.account_id), 1);
    settle_offline().await;
    let report = state.notify_mls_queued(nana.account_id).await;
    assert_eq!(report.sent, 1);
    let sends = mock.sends();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].1["message"]["fid"], "secondFidExample12345678");
}

#[tokio::test]
async fn service_account_import_persists_with_restricted_permissions() {
    let (mock_base, _mock) = spawn_mock_fcm().await;
    let dir = std::env::temp_dir().join(format!("nana-m5-fcm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("nana-host.db");
    let (private, _) = test_keypair();
    let json = service_account_json(&private, &format!("{}/token", mock_base));
    {
        let state = HostState::open(db_path.to_str().unwrap(), test_config(&mock_base)).unwrap();
        assert!(!state.fcm_configured());
        assert!(!state.set_fcm_service_account("not json"));
        assert!(!state.fcm_configured());
        assert!(state.set_fcm_service_account(&json));
        assert!(state.fcm_configured());
    }
    let stored_path = dir.join("fcm-service-account.json");
    assert!(stored_path.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&stored_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let stored = std::fs::read_to_string(&stored_path).unwrap();
    assert_eq!(stored.trim(), json.trim());
    {
        let state = HostState::open(db_path.to_str().unwrap(), test_config(&mock_base)).unwrap();
        assert!(state.fcm_configured());
        assert!(state.clear_fcm_service_account());
        assert!(!state.fcm_configured());
    }
    assert!(!stored_path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
