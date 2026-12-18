use nana_client::{AccountSession, DeviceKeypair, NanaClient};
use nana_core::{fcm::FCM_PROJECT_ID, GENERIC_ERROR_BODY};
use nana_host::{
    build_router,
    fcm::{
        base64_url_decode, build_service_account_jwt, parse_service_account, FcmConfig,
        FcmHttpRequest, FcmHttpResponse, FcmPushReport, FcmSkip, FcmTransport, FCM_SCOPE,
    },
    HostConfig, HostState,
};
use rsa::pkcs8::{EncodePrivateKey, LineEnding};
use rsa::{Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey};
use std::{
    future::Future,
    net::SocketAddr,
    pin::Pin,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
};

const TEST_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const TEST_FCM_BASE_URL: &str = "https://fcm.googleapis.com";
const TEST_BIND_ADDR: &str = "127.0.0.1:8788";
const TEST_HOST_BASE: &str = "http://127.0.0.1:8788";
static TEST_PORT_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
    let pem = private.to_pkcs8_pem(LineEnding::LF).unwrap().to_string();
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

impl FcmTransport for MockFcm {
    fn post<'a>(
        &'a self,
        request: FcmHttpRequest,
    ) -> Pin<Box<dyn Future<Output = Option<FcmHttpResponse>> + Send + 'a>> {
        Box::pin(async move {
            if request.url.ends_with("/token") {
                self.token_calls.fetch_add(1, Ordering::SeqCst);
                self.token_bodies.lock().unwrap().push(request.body);
                if *self.mode.lock().unwrap() == MockMode::TokenFail {
                    return Some(FcmHttpResponse {
                        status: 500,
                        body: "boom".to_string(),
                    });
                }
                return Some(FcmHttpResponse {
                    status: 200,
                    body: serde_json::json!({
                        "access_token": "mock-access-token-1",
                        "expires_in": 3600,
                        "token_type": "Bearer"
                    })
                    .to_string(),
                });
            }
            if !request.url.contains("/messages:send") {
                return Some(FcmHttpResponse {
                    status: 404,
                    body: "{}".to_string(),
                });
            }
            self.send_calls.fetch_add(1, Ordering::SeqCst);
            let parsed: serde_json::Value =
                serde_json::from_str(&request.body).unwrap_or(serde_json::Value::Null);
            self.sends.lock().unwrap().push(CapturedSend {
                authorization: request.authorization.unwrap_or_default(),
                body: parsed,
            });
            let mode = *self.mode.lock().unwrap();
            let response = match mode {
                MockMode::Normal => FcmHttpResponse {
                    status: 200,
                    body: serde_json::json!({
                        "name": format!("projects/{}/messages/1", FCM_PROJECT_ID)
                    })
                    .to_string(),
                },
                MockMode::Unregistered => FcmHttpResponse {
                    status: 404,
                    body: serde_json::json!({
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
                },
                MockMode::Fail500 => FcmHttpResponse {
                    status: 500,
                    body: "boom".to_string(),
                },
                MockMode::UnauthorizedOnce => {
                    let mut served = self.unauthorized_served.lock().unwrap();
                    if *served {
                        FcmHttpResponse {
                            status: 200,
                            body: serde_json::json!({
                                "name": format!("projects/{}/messages/2", FCM_PROJECT_ID)
                            })
                            .to_string(),
                        }
                    } else {
                        *served = true;
                        FcmHttpResponse {
                            status: 401,
                            body: serde_json::json!({"error": {"code": 401, "status": "UNAUTHENTICATED"}})
                                .to_string(),
                        }
                    }
                }
                MockMode::TokenFail => FcmHttpResponse {
                    status: 500,
                    body: "token endpoint down".to_string(),
                },
            };
            Some(response)
        })
    }
}

fn test_config() -> HostConfig {
    HostConfig {
        rate_limit_max: 1000,
        global_rate_limit_max: 10000,
        presence_window_secs: 1,
        fcm: FcmConfig {
            project_id: FCM_PROJECT_ID.to_string(),
            token_url: TEST_TOKEN_URL.to_string(),
            base_url: TEST_FCM_BASE_URL.to_string(),
            scope: FCM_SCOPE.to_string(),
            request_timeout_secs: 10,
            min_interval_secs: 0,
        },
        ..HostConfig::default()
    }
}

async fn bind_test_port() -> tokio::net::TcpListener {
    for _ in 0..200 {
        match tokio::net::TcpListener::bind(TEST_BIND_ADDR).await {
            Ok(listener) => return listener,
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(10)).await,
        }
    }
    tokio::net::TcpListener::bind(TEST_BIND_ADDR).await.unwrap()
}

struct TestServer {
    client: NanaClient,
    state: Arc<HostState>,
    mock: Arc<MockFcm>,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
    _guard: tokio::sync::MutexGuard<'static, ()>,
}

impl TestServer {
    async fn start(config: HostConfig) -> Self {
        let guard = TEST_PORT_LOCK.lock().await;
        let mock = MockFcm::new();
        let state = Arc::new(HostState::in_memory(config).unwrap());
        state.set_fcm_transport(mock.clone());
        let app = build_router(state.clone());
        let listener = bind_test_port().await;
        let (shutdown, receiver) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                let _ = receiver.await;
            })
            .await
            .unwrap();
        });
        Self {
            client: NanaClient::new(TEST_HOST_BASE),
            state,
            mock,
            shutdown: Some(shutdown),
            task: Some(task),
            _guard: guard,
        }
    }

    async fn start_pair() -> (Self, AccountSession, AccountSession) {
        let env = Self::start(test_config()).await;
        let (_, mochi) =
            pair_and_login(&env.client, &env.state, "mochi", "correct-horse-1", "Mochi").await;
        let (_, nana) =
            pair_and_login(&env.client, &env.state, "nana", "correct-horse-2", "Nana").await;
        (env, mochi, nana)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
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

#[test]
fn jwt_claims_shape_and_signature() {
    let (private, public) = test_keypair();
    let token_url = "https://oauth2.googleapis.com/token";
    let json = service_account_json(&private, token_url);
    let account = parse_service_account(&json, FCM_PROJECT_ID).unwrap();
    let jwt =
        build_service_account_jwt(&account, token_url, FCM_SCOPE, 1_700_000_000, 3600).unwrap();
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
    bad_key["private_key"] =
        serde_json::json!("-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n");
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
    let (env, _mochi, nana) = TestServer::start_pair().await;
    let client = &env.client;
    let state = &env.state;
    let mock = &env.mock;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(&private, TEST_TOKEN_URL)));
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
    assert_eq!(claims["aud"], TEST_TOKEN_URL);
    assert_eq!(claims["scope"], FCM_SCOPE);
}

#[tokio::test]
async fn push_targets_only_recipient_account() {
    let (env, mochi, nana) = TestServer::start_pair().await;
    let client = &env.client;
    let state = &env.state;
    let mock = &env.mock;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(&private, TEST_TOKEN_URL)));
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
    let (env, _mochi, nana) = TestServer::start_pair().await;
    let client = &env.client;
    let state = &env.state;
    let mock = &env.mock;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(&private, TEST_TOKEN_URL)));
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
    let (env, _mochi, nana) = TestServer::start_pair().await;
    let client = &env.client;
    let state = &env.state;
    let mock = &env.mock;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(&private, TEST_TOKEN_URL)));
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
    let (env, _mochi, nana) = TestServer::start_pair().await;
    let client = &env.client;
    let state = &env.state;
    let mock = &env.mock;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(&private, TEST_TOKEN_URL)));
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
    let (env, _mochi, nana) = TestServer::start_pair().await;
    let client = &env.client;
    let state = &env.state;
    let mock = &env.mock;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(&private, TEST_TOKEN_URL)));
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
    let (env, _mochi, nana) = TestServer::start_pair().await;
    let client = &env.client;
    let state = &env.state;
    let mock = &env.mock;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(&private, TEST_TOKEN_URL)));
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
    let (env, _mochi, nana) = TestServer::start_pair().await;
    let client = &env.client;
    let state = &env.state;
    let mock = &env.mock;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(&private, TEST_TOKEN_URL)));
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
    let (env, _mochi, nana) = TestServer::start_pair().await;
    let client = &env.client;
    let state = &env.state;
    let mock = &env.mock;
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
    let mut config = test_config();
    config.fcm.min_interval_secs = 60;
    let env = TestServer::start(config).await;
    let client = &env.client;
    let state = &env.state;
    let mock = &env.mock;
    let (_, _mochi) = pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let (_, nana) = pair_and_login(&client, &state, "nana", "correct-horse-2", "Nana").await;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(&private, TEST_TOKEN_URL)));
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
    let (env, mochi, nana) = TestServer::start_pair().await;
    let client = &env.client;
    let state = &env.state;
    let mock = &env.mock;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(&private, TEST_TOKEN_URL)));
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
    let (env, mochi, nana) = TestServer::start_pair().await;
    let client = &env.client;
    let state = &env.state;
    let mock = &env.mock;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(&private, TEST_TOKEN_URL)));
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
    let mut config = test_config();
    config.presence_window_secs = 1;
    let env = TestServer::start(config).await;
    let client = &env.client;
    let state = &env.state;
    let mock = &env.mock;
    let (_, mochi) = pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let (_, nana) = pair_and_login(&client, &state, "nana", "correct-horse-2", "Nana").await;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(&private, TEST_TOKEN_URL)));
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
    let env = TestServer::start(test_config()).await;
    let client = &env.client;
    let state = &env.state;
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
    let (env, _mochi, nana) = TestServer::start_pair().await;
    let client = &env.client;
    let state = &env.state;
    let mock = &env.mock;
    let (private, _) = test_keypair();
    assert!(state.set_fcm_service_account(&service_account_json(&private, TEST_TOKEN_URL)));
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
    let dir = std::env::temp_dir().join(format!("nana-m5-fcm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("nana-host.db");
    let (private, _) = test_keypair();
    let json = service_account_json(&private, TEST_TOKEN_URL);
    {
        let state = HostState::open(db_path.to_str().unwrap(), test_config()).unwrap();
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
        let mode = std::fs::metadata(&stored_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
    let stored = std::fs::read_to_string(&stored_path).unwrap();
    assert_eq!(stored.trim(), json.trim());
    {
        let state = HostState::open(db_path.to_str().unwrap(), test_config()).unwrap();
        assert!(state.fcm_configured());
        assert!(state.clear_fcm_service_account());
        assert!(!state.fcm_configured());
    }
    assert!(!stored_path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
