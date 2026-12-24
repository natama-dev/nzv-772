use nana_client::{
    engine::SyncEngine,
    youtube::{OutOfLuckReason, PlayerState, VirtualPlayer, YoutubeAdapter, YoutubePlayer},
    AccountSession, DeviceKeypair, NanaClient, YoutubeError,
};
use nana_core::{
    youtube::{YoutubeSearchResponse, YoutubeVideo},
    GENERIC_ERROR_BODY,
};
use nana_host::{build_router, library::LibraryConfig, youtube::YoutubeConfig, HostConfig, HostState};
use std::{
    collections::HashMap,
    net::SocketAddr,
    path::PathBuf,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
};

const TEST_KEY: &str = "TESTKEY-nana-m4-secret-value-1234567890";
const WRONG_KEY: &str = "WRONGKEY-nana-m4-secret-value-0987654321";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MockMode {
    Normal,
    Quota,
    Fail500,
}

struct MockState {
    search_calls: AtomicU32,
    videos_calls: AtomicU32,
    mode: Mutex<MockMode>,
}

impl MockState {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            search_calls: AtomicU32::new(0),
            videos_calls: AtomicU32::new(0),
            mode: Mutex::new(MockMode::Normal),
        })
    }

    fn set_mode(&self, mode: MockMode) {
        *self.mode.lock().unwrap() = mode;
    }
}

fn fixture_video(id: &str) -> Option<serde_json::Value> {
    let (title, channel, duration, embeddable, live, restriction) = match id {
        "dQw4w9WgXcQ" => (
            "Never Gonna Give You Up",
            "Rick Astley",
            "PT3M33S",
            true,
            "none",
            None,
        ),
        "embedOff001" => ("Embed Disabled Song", "No Embed Channel", "PT4M5S", false, "none", None),
        "regionBlk01" => (
            "Region Blocked Video",
            "Regional Channel",
            "PT2M30S",
            true,
            "none",
            Some(serde_json::json!({"blocked": ["ID", "SG"]})),
        ),
        "liveStream1" => ("Live Now", "Live Channel", "PT0S", true, "live", None),
        "longVideo01" => ("Very Long Video", "Long Channel", "PT2H15M10S", true, "none", None),
        "allowedOnly" => (
            "Allowed Elsewhere",
            "Far Channel",
            "PT1M40S",
            true,
            "none",
            Some(serde_json::json!({"allowed": ["US", "CA"]})),
        ),
        _ => return None,
    };
    let mut details = serde_json::json!({"duration": duration});
    if let Some(restriction) = restriction {
        details["regionRestriction"] = restriction;
    }
    Some(serde_json::json!({
        "id": id,
        "snippet": {
            "title": title,
            "channelTitle": channel,
            "liveBroadcastContent": live,
            "thumbnails": {
                "default": {"url": format!("https://i.ytimg.com/vi/{}/default.jpg", id)},
                "high": {"url": format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", id)}
            }
        },
        "contentDetails": details,
        "status": {"embeddable": embeddable}
    }))
}

fn key_ok(params: &HashMap<String, String>) -> bool {
    params.get("key").map(|key| key == TEST_KEY).unwrap_or(false)
}

fn quota_body() -> String {
    serde_json::json!({
        "error": {
            "code": 403,
            "message": "quota",
            "errors": [{"domain": "youtube.quota", "reason": "quotaExceeded"}]
        }
    })
    .to_string()
}

async fn mock_search(
    axum::extract::State(state): axum::extract::State<Arc<MockState>>,
    axum::extract::Query(params): axum::extract::Query<HashMap<String, String>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    state.search_calls.fetch_add(1, Ordering::SeqCst);
    if !key_ok(&params) {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            serde_json::json!({"error": {"code": 400, "errors": [{"reason": "keyInvalid"}]}})
                .to_string(),
        )
            .into_response();
    }
    match *state.mode.lock().unwrap() {
        MockMode::Quota => {
            return (axum::http::StatusCode::FORBIDDEN, quota_body()).into_response();
        }
        MockMode::Fail500 => {
            return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response();
        }
        MockMode::Normal => {}
    }
    let query = params.get("q").cloned().unwrap_or_default();
    let page = params.get("pageToken").cloned().unwrap_or_default();
    let (ids, next): (Vec<&str>, Option<&str>) = if page == "page2" {
        (vec!["longVideo01", "allowedOnly"], None)
    } else if query.contains("jazz") {
        (vec!["longVideo01"], None)
    } else {
        (
            vec![
                "dQw4w9WgXcQ",
                "embedOff001",
                "regionBlk01",
                "liveStream1",
                "deletedVid1",
            ],
            Some("page2"),
        )
    };
    let items: Vec<serde_json::Value> = ids
        .iter()
        .map(|id| {
            serde_json::json!({
                "id": {"kind": "youtube#video", "videoId": id},
                "snippet": {"title": "search snippet", "channelTitle": "search channel"}
            })
        })
        .collect();
    let mut body = serde_json::json!({"items": items});
    if let Some(next) = next {
        body["nextPageToken"] = serde_json::Value::String(next.to_string());
    }
    (axum::http::StatusCode::OK, body.to_string()).into_response()
}

async fn mock_videos(
    axum::extract::State(state): axum::extract::State<Arc<MockState>>,
    axum::extract::Query(params): axum::extract::Query<HashMap<String, String>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    state.videos_calls.fetch_add(1, Ordering::SeqCst);
    if !key_ok(&params) {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            serde_json::json!({"error": {"code": 400, "errors": [{"reason": "keyInvalid"}]}})
                .to_string(),
        )
            .into_response();
    }
    match *state.mode.lock().unwrap() {
        MockMode::Quota => {
            return (axum::http::StatusCode::FORBIDDEN, quota_body()).into_response();
        }
        MockMode::Fail500 => {
            return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response();
        }
        MockMode::Normal => {}
    }
    let ids = params.get("id").cloned().unwrap_or_default();
    let items: Vec<serde_json::Value> = ids
        .split(',')
        .filter_map(|id| fixture_video(id.trim()))
        .collect();
    (
        axum::http::StatusCode::OK,
        serde_json::json!({"items": items}).to_string(),
    )
        .into_response()
}

async fn serve_mock(state: Arc<MockState>) -> String {
    let app = axum::Router::new()
        .route("/search", axum::routing::get(mock_search))
        .route("/videos", axum::routing::get(mock_videos))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{}", addr)
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nana-m4-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn test_config(dir: &std::path::Path, youtube: YoutubeConfig) -> HostConfig {
    let video_dir = dir.join("videos");
    let cache_dir = dir.join("cache");
    std::fs::create_dir_all(&video_dir).unwrap();
    HostConfig {
        rate_limit_max: 100_000,
        global_rate_limit_max: 1_000_000,
        media_rate_limit_max: 1_000_000,
        library: LibraryConfig::new(video_dir, cache_dir),
        youtube,
        ..HostConfig::default()
    }
}

fn youtube_config(base_url: &str, key: Option<&str>) -> YoutubeConfig {
    YoutubeConfig {
        api_key: key.map(|value| value.to_string()),
        base_url: base_url.to_string(),
        region_code: "ID".to_string(),
        ..YoutubeConfig::default()
    }
}

async fn serve(state: Arc<HostState>) -> (NanaClient, String) {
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
    let base = format!("http://{}", addr);
    (NanaClient::new(&base), base)
}

async fn pair_and_login(
    client: &NanaClient,
    state: &HostState,
    username: &str,
    password: &str,
    display_name: &str,
) -> AccountSession {
    let keypair = DeviceKeypair::generate();
    let code = state.open_pairing_window().unwrap();
    client
        .pair(&keypair, &code, username, password, display_name)
        .await
        .unwrap();
    let device_session = client.handshake(&keypair).await.unwrap();
    client
        .login(&device_session, username, password)
        .await
        .unwrap()
}

struct HostHarness {
    state: Arc<HostState>,
    client: NanaClient,
    base: String,
    session_a: AccountSession,
    mock: Arc<MockState>,
}

async fn setup_host(tag: &str, youtube: YoutubeConfig) -> HostHarness {
    let dir = temp_dir(tag);
    let config = test_config(&dir, youtube);
    let state = Arc::new(HostState::in_memory(config).unwrap());
    let (client, base) = serve(state.clone()).await;
    let session_a = pair_and_login(&client, &state, "mochi", "password-a-123", "Mochi").await;
    let _session_b =
        pair_and_login(&client, &state, "pudding", "password-b-123", "Pudding").await;
    HostHarness {
        state,
        client,
        base,
        session_a,
        mock: MockState::new(),
    }
}

async fn setup_with_mock(tag: &str, key: Option<&str>) -> HostHarness {
    let mock = MockState::new();
    let mock_base = serve_mock(mock.clone()).await;
    let mut harness = setup_host(tag, youtube_config(&mock_base, key)).await;
    harness.mock = mock;
    harness
}

#[tokio::test]
async fn search_parse_cache_and_paging() {
    let harness = setup_with_mock("search", Some(TEST_KEY)).await;
    let status = harness
        .client
        .youtube_status(&harness.session_a)
        .await
        .unwrap();
    assert!(status.configured);

    let first = harness
        .client
        .youtube_search(&harness.session_a, "  Lofi   Beats ", None)
        .await
        .unwrap();
    assert!(!first.stale);
    assert_eq!(first.next_page_token.as_deref(), Some("page2"));
    let ids: Vec<&str> = first.items.iter().map(|item| item.video_id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["dQw4w9WgXcQ", "embedOff001", "regionBlk01", "liveStream1"],
        "deleted video must be dropped from search results"
    );
    let by_id = |id: &str| first.items.iter().find(|item| item.video_id == id).unwrap();
    assert_eq!(by_id("dQw4w9WgXcQ").duration_ms, Some(213_000));
    assert_eq!(by_id("dQw4w9WgXcQ").title, "Never Gonna Give You Up");
    assert!(by_id("dQw4w9WgXcQ").embeddable);
    assert!(!by_id("dQw4w9WgXcQ").region_blocked);
    assert_eq!(
        by_id("dQw4w9WgXcQ").thumbnail_url,
        "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg"
    );
    assert_eq!(by_id("embedOff001").duration_ms, Some(245_000));
    assert!(!by_id("embedOff001").embeddable);
    assert!(by_id("regionBlk01").region_blocked);
    assert!(by_id("liveStream1").is_live);
    assert_eq!(by_id("liveStream1").duration_ms, None);
    assert_eq!(harness.mock.search_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.mock.videos_calls.load(Ordering::SeqCst), 1);

    let second = harness
        .client
        .youtube_search(&harness.session_a, "lofi beats", None)
        .await
        .unwrap();
    assert_eq!(second.items.len(), 4);
    assert_eq!(
        harness.mock.search_calls.load(Ordering::SeqCst),
        1,
        "normalized cache hit must make zero upstream calls"
    );
    assert_eq!(harness.mock.videos_calls.load(Ordering::SeqCst), 1);

    let page2 = harness
        .client
        .youtube_search(&harness.session_a, "lofi beats", Some("page2"))
        .await
        .unwrap();
    assert_eq!(page2.next_page_token, None);
    assert_eq!(page2.items.len(), 2);
    assert_eq!(page2.items[0].video_id, "longVideo01");
    assert_eq!(page2.items[0].duration_ms, Some(8_110_000));
    assert_eq!(page2.items[1].video_id, "allowedOnly");
    assert!(page2.items[1].region_blocked, "allowed-list without ID must block");
    assert_eq!(harness.mock.search_calls.load(Ordering::SeqCst), 2);

    let jazz = harness
        .client
        .youtube_search(&harness.session_a, "jazz piano", None)
        .await
        .unwrap();
    assert_eq!(jazz.items.len(), 1);
    assert_eq!(harness.mock.search_calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn resolve_forms_flags_and_not_found() {
    let harness = setup_with_mock("resolve", Some(TEST_KEY)).await;
    for form in [
        "dQw4w9WgXcQ",
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=3s",
        "https://youtu.be/dQw4w9WgXcQ?si=x",
        "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
        "https://www.youtube.com/shorts/dQw4w9WgXcQ",
        "https://www.youtube.com/live/dQw4w9WgXcQ",
        "https://www.youtube.com/embed/dQw4w9WgXcQ",
    ] {
        let video = harness
            .client
            .youtube_resolve(&harness.session_a, form)
            .await
            .unwrap_or_else(|error| panic!("form {} failed: {:?}", form, error));
        assert_eq!(video.video_id, "dQw4w9WgXcQ");
    }
    assert_eq!(
        harness.mock.videos_calls.load(Ordering::SeqCst),
        1,
        "video cache must serve repeat resolves"
    );

    let blocked = harness
        .client
        .youtube_resolve(&harness.session_a, "https://youtu.be/embedOff001")
        .await
        .unwrap();
    assert!(!blocked.embeddable);
    let regional = harness
        .client
        .youtube_resolve(&harness.session_a, "regionBlk01")
        .await
        .unwrap();
    assert!(regional.region_blocked);
    let live = harness
        .client
        .youtube_resolve(&harness.session_a, "liveStream1")
        .await
        .unwrap();
    assert!(live.is_live);
    assert_eq!(live.duration_ms, None);

    let missing = harness
        .client
        .youtube_resolve(&harness.session_a, "deletedVid1")
        .await;
    assert_eq!(missing, Err(YoutubeError::NotFound));
    let calls_after_missing = harness.mock.videos_calls.load(Ordering::SeqCst);
    let missing_again = harness
        .client
        .youtube_resolve(&harness.session_a, "https://youtu.be/deletedVid1")
        .await;
    assert_eq!(missing_again, Err(YoutubeError::NotFound));
    assert_eq!(
        harness.mock.videos_calls.load(Ordering::SeqCst),
        calls_after_missing,
        "negative cache must absorb repeat not-found resolves"
    );

    let (status, body) = harness
        .client
        .post_authed_raw(
            "/youtube/resolve",
            Some(&harness.session_a.token),
            &serde_json::json!({"url_or_id": "https://example.com/watch?v=dQw4w9WgXcQ"})
                .to_string(),
        )
        .await
        .unwrap();
    assert_eq!(status, 403, "malformed link must stay generic even when authenticated");
    assert_eq!(body, GENERIC_ERROR_BODY);

    let (status, body) = harness
        .client
        .post_authed_raw(
            "/youtube/resolve",
            Some(&harness.session_a.token),
            &serde_json::json!({"url_or_id": "deletedVid1"}).to_string(),
        )
        .await
        .unwrap();
    assert_eq!(status, 200);
    assert_eq!(body, "{\"error\":\"not_found\"}");
}

#[tokio::test]
async fn quota_stale_typed_and_generic_for_strangers() {
    let mock = MockState::new();
    let mock_base = serve_mock(mock.clone()).await;
    let mut config = youtube_config(&mock_base, Some(TEST_KEY));
    config.search_daily_limit = 1;
    config.search_cache_ttl_secs = 0;
    let mut harness = setup_host("quota", config).await;
    harness.mock = mock;

    let first = harness
        .client
        .youtube_search(&harness.session_a, "lofi beats", None)
        .await
        .unwrap();
    assert!(!first.stale);
    assert_eq!(harness.mock.search_calls.load(Ordering::SeqCst), 1);

    let stale = harness
        .client
        .youtube_search(&harness.session_a, "lofi beats", None)
        .await
        .unwrap();
    assert!(stale.stale, "exhausted bucket must serve stale cache marked stale");
    assert_eq!(stale.items.len(), first.items.len());
    assert_eq!(harness.mock.search_calls.load(Ordering::SeqCst), 1);

    let no_cache = harness
        .client
        .youtube_search(&harness.session_a, "jazz piano", None)
        .await;
    assert_eq!(no_cache, Err(YoutubeError::Quota));

    let (status, body) = harness
        .client
        .post_authed_raw(
            "/youtube/search",
            Some(&harness.session_a.token),
            &serde_json::json!({"query": "jazz piano", "page_token": null}).to_string(),
        )
        .await
        .unwrap();
    assert_eq!(status, 200);
    assert_eq!(body, "{\"error\":\"quota\"}");

    let stranger = NanaClient::new(&harness.base);
    let (status, body) = stranger
        .post_raw(
            "/youtube/search",
            &serde_json::json!({"query": "jazz piano", "page_token": null}).to_string(),
        )
        .await
        .unwrap();
    assert_eq!(status, 403);
    assert_eq!(body, GENERIC_ERROR_BODY);
    let (status, body) = stranger
        .post_authed_raw(
            "/youtube/search",
            Some(&nana_core::to_hex(&[7u8; 32])),
            &serde_json::json!({"query": "jazz piano", "page_token": null}).to_string(),
        )
        .await
        .unwrap();
    assert_eq!(status, 403);
    assert_eq!(body, GENERIC_ERROR_BODY);
}

#[tokio::test]
async fn upstream_quota_marks_bucket_exhausted() {
    let harness = setup_with_mock("upquota", Some(TEST_KEY)).await;
    harness.mock.set_mode(MockMode::Quota);
    let first = harness
        .client
        .youtube_search(&harness.session_a, "lofi beats", None)
        .await;
    assert_eq!(first, Err(YoutubeError::Quota));
    assert_eq!(harness.mock.search_calls.load(Ordering::SeqCst), 1);
    let second = harness
        .client
        .youtube_search(&harness.session_a, "another query", None)
        .await;
    assert_eq!(second, Err(YoutubeError::Quota));
    assert_eq!(
        harness.mock.search_calls.load(Ordering::SeqCst),
        1,
        "host must stop calling upstream once quota is known exhausted"
    );
    harness.mock.set_mode(MockMode::Normal);
    let cached_free = harness
        .client
        .youtube_resolve(&harness.session_a, "dQw4w9WgXcQ")
        .await
        .unwrap();
    assert_eq!(cached_free.video_id, "dQw4w9WgXcQ");
}

#[tokio::test]
async fn not_configured_upstream_and_key_secrecy() {
    let no_key = setup_with_mock("nokey", None).await;
    let status = no_key
        .client
        .youtube_status(&no_key.session_a)
        .await
        .unwrap();
    assert!(!status.configured);
    assert_eq!(
        no_key
            .client
            .youtube_search(&no_key.session_a, "lofi", None)
            .await,
        Err(YoutubeError::NotConfigured)
    );
    assert_eq!(
        no_key
            .client
            .youtube_resolve(&no_key.session_a, "dQw4w9WgXcQ")
            .await,
        Err(YoutubeError::NotConfigured)
    );
    assert_eq!(no_key.mock.search_calls.load(Ordering::SeqCst), 0);

    let wrong = setup_with_mock("wrongkey", Some(WRONG_KEY)).await;
    let (status, body) = wrong
        .client
        .post_authed_raw(
            "/youtube/search",
            Some(&wrong.session_a.token),
            &serde_json::json!({"query": "lofi", "page_token": null}).to_string(),
        )
        .await
        .unwrap();
    assert_eq!(status, 200);
    assert_eq!(body, "{\"error\":\"upstream\"}");
    assert!(!body.contains(WRONG_KEY));

    let failing = setup_with_mock("fail500", Some(TEST_KEY)).await;
    failing.mock.set_mode(MockMode::Fail500);
    assert_eq!(
        failing
            .client
            .youtube_search(&failing.session_a, "lofi", None)
            .await,
        Err(YoutubeError::Upstream)
    );
    assert_eq!(
        failing
            .client
            .youtube_resolve(&failing.session_a, "dQw4w9WgXcQ")
            .await,
        Err(YoutubeError::Upstream)
    );

    let dir = temp_dir("keyfile");
    let mock = MockState::new();
    let mock_base = serve_mock(mock.clone()).await;
    let config = test_config(&dir, youtube_config(&mock_base, None));
    let db_path = dir.join("host.db");
    let state = Arc::new(HostState::open(&db_path.to_string_lossy(), config).unwrap());
    assert!(!state.youtube_key_configured());
    assert!(state.set_youtube_api_key(TEST_KEY));
    assert!(state.youtube_key_configured());
    let key_file = dir.join("youtube-api-key");
    assert!(key_file.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&key_file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "key file must be owner-only");
    }
    let (client, _base) = serve(state.clone()).await;
    let session = pair_and_login(&client, &state, "mochi", "password-a-123", "Mochi").await;
    let _second = pair_and_login(&client, &state, "pudding", "password-b-123", "Pudding").await;
    let found: YoutubeSearchResponse = client
        .youtube_search(&session, "lofi beats", None)
        .await
        .unwrap();
    assert_eq!(found.items.len(), 4);
    let serialized = serde_json::to_string(&found).unwrap();
    assert!(!serialized.contains(TEST_KEY));
    let db_bytes = std::fs::read(&db_path).unwrap();
    assert!(
        !db_bytes
            .windows(TEST_KEY.len())
            .any(|window| window == TEST_KEY.as_bytes()),
        "api key must never reach the host database"
    );
    drop(state);
    let config2 = test_config(&dir, youtube_config(&mock_base, None));
    let reopened = HostState::open(&db_path.to_string_lossy(), config2).unwrap();
    assert!(
        reopened.youtube_key_configured(),
        "key must reload from the key file after restart"
    );
}

#[tokio::test]
async fn youtube_key_cli_reads_stdin_without_echo() {
    let dir = temp_dir("cli");
    let db_path = dir.join("host.db");
    let binary = env!("CARGO_BIN_EXE_nana-host");
    let run = |args: &[&str], stdin: &str| {
        let mut child = std::process::Command::new(binary)
            .args(args)
            .env("NANA_DB", &db_path)
            .env("NANA_VIDEO_DIR", dir.join("videos"))
            .env("NANA_CACHE_DIR", dir.join("cache"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let status_before = run(&["youtube-key", "status"], "");
    assert!(status_before.status.success());
    assert_eq!(
        String::from_utf8_lossy(&status_before.stdout).trim(),
        "not configured"
    );
    let set = run(&["youtube-key", "set"], TEST_KEY);
    assert!(set.status.success());
    let stdout = String::from_utf8_lossy(&set.stdout).to_string();
    assert_eq!(stdout.trim(), "youtube api key stored");
    assert!(!stdout.contains(TEST_KEY));
    assert!(!String::from_utf8_lossy(&set.stderr).contains(TEST_KEY));
    let status_after = run(&["youtube-key", "status"], "");
    assert_eq!(
        String::from_utf8_lossy(&status_after.stdout).trim(),
        "configured"
    );
    let bad = run(&["youtube-key", "set"], "has space");
    assert!(!bad.status.success());
}

#[tokio::test]
async fn unauthenticated_youtube_is_indistinguishable() {
    let harness = setup_with_mock("gate", Some(TEST_KEY)).await;
    let stranger = NanaClient::new(&harness.base);
    let mut bodies = Vec::new();
    for (path, body) in [
        (
            "/youtube/search",
            serde_json::json!({"query": "lofi", "page_token": null}).to_string(),
        ),
        (
            "/youtube/resolve",
            serde_json::json!({"url_or_id": "dQw4w9WgXcQ"}).to_string(),
        ),
    ] {
        let (status, text) = stranger.post_raw(path, &body).await.unwrap();
        assert_eq!(status, 403, "{} must be gated", path);
        bodies.push(text);
        let (status, text) = stranger
            .post_authed_raw(path, Some(&nana_core::to_hex(&[3u8; 32])), &body)
            .await
            .unwrap();
        assert_eq!(status, 403);
        bodies.push(text);
    }
    let (status, text) = stranger
        .get_authed_raw("/youtube/status", &nana_core::to_hex(&[3u8; 32]))
        .await
        .unwrap();
    assert_eq!(status, 403);
    bodies.push(text);
    let (status, text) = stranger
        .get_authed_raw("/library", &nana_core::to_hex(&[3u8; 32]))
        .await
        .unwrap();
    assert_eq!(status, 403);
    bodies.push(text);
    for body in &bodies {
        assert_eq!(body, GENERIC_ERROR_BODY);
    }

    let device_keypair = DeviceKeypair::generate();
    harness
        .state
        .add_paired_device(&device_keypair.public_key_bytes())
        .unwrap();
    let device_session = stranger.handshake(&device_keypair).await.unwrap();
    let (status, text) = stranger
        .post_authed_raw(
            "/youtube/search",
            Some(&device_session.token),
            &serde_json::json!({"query": "lofi", "page_token": null}).to_string(),
        )
        .await
        .unwrap();
    assert_eq!(status, 403, "device session without login must not search");
    assert_eq!(text, GENERIC_ERROR_BODY);
}

struct Side {
    engine: SyncEngine,
    adapter: YoutubeAdapter<VirtualPlayer>,
}

struct PairHarness {
    a: Side,
    b: Side,
    t: i64,
}

impl PairHarness {
    async fn pump(&mut self) {
        for _ in 0..8 {
            let t = self.t;
            let got_a = self.a.engine.poll(t).await.unwrap();
            let got_b = self.b.engine.poll(t).await.unwrap();
            if got_a.is_empty() && got_b.is_empty() {
                break;
            }
        }
    }

    fn sync_both(&mut self) {
        let t = self.t;
        self.a.adapter.sync_from_engine(&self.a.engine, t);
        self.b.adapter.sync_from_engine(&self.b.engine, t);
    }

    async fn step(&mut self, dt_ms: i64) {
        self.t += dt_ms;
        let t = self.t;
        self.a.adapter.player_mut().advance_time(dt_ms);
        self.b.adapter.player_mut().advance_time(dt_ms);
        self.a.adapter.poll_player(&mut self.a.engine, t).await;
        self.b.adapter.poll_player(&mut self.b.engine, t).await;
        self.pump().await;
        self.sync_both();
    }

    async fn steps(&mut self, total_ms: i64, step_ms: i64) {
        let mut remaining = total_ms;
        while remaining > 0 {
            let dt = remaining.min(step_ms);
            self.step(dt).await;
            remaining -= dt;
        }
    }

    async fn start_and_join(&mut self) {
        self.a.engine.start_session(self.t).await.unwrap();
        self.pump().await;
        assert!(self.b.engine.invited_session().is_some());
        self.b.engine.join_session(self.t).await.unwrap();
        self.pump().await;
        self.sync_both();
    }
}

fn yt_video(video_id: &str, duration_ms: i64) -> YoutubeVideo {
    YoutubeVideo {
        video_id: video_id.to_string(),
        title: format!("Video {}", video_id),
        channel_title: "Test Channel".to_string(),
        duration_ms: Some(duration_ms),
        is_live: false,
        thumbnail_url: format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", video_id),
        embeddable: true,
        region_blocked: false,
    }
}

async fn setup_pair(tag: &str, player_duration_ms: i64) -> PairHarness {
    setup_pair_with_rates(tag, player_duration_ms, None, None).await
}

async fn setup_pair_with_rates(
    tag: &str,
    player_duration_ms: i64,
    rates_a: Option<Vec<u32>>,
    rates_b: Option<Vec<u32>>,
) -> PairHarness {
    let mock = MockState::new();
    let mock_base = serve_mock(mock).await;
    let dir = temp_dir(tag);
    let config = test_config(&dir, youtube_config(&mock_base, Some(TEST_KEY)));
    let state = Arc::new(HostState::in_memory(config).unwrap());
    let (client, base) = serve(state.clone()).await;
    let session_a = pair_and_login(&client, &state, "mochi", "password-a-123", "Mochi").await;
    let session_b = pair_and_login(&client, &state, "pudding", "password-b-123", "Pudding").await;
    let mut a_engine = SyncEngine::open(
        NanaClient::new(&base),
        session_a,
        &dir.join("a.db").to_string_lossy(),
    )
    .unwrap();
    let mut b_engine = SyncEngine::open(
        NanaClient::new(&base),
        session_b,
        &dir.join("b.db").to_string_lossy(),
    )
    .unwrap();
    b_engine.upload_key_package().await.unwrap();
    a_engine.establish_group().await.unwrap();
    let player_a = match rates_a {
        Some(rates) => VirtualPlayer::with_rates(player_duration_ms, rates),
        None => VirtualPlayer::new(player_duration_ms),
    };
    let player_b = match rates_b {
        Some(rates) => VirtualPlayer::with_rates(player_duration_ms, rates),
        None => VirtualPlayer::new(player_duration_ms),
    };
    let mut harness = PairHarness {
        a: Side {
            engine: a_engine,
            adapter: YoutubeAdapter::new(player_a),
        },
        b: Side {
            engine: b_engine,
            adapter: YoutubeAdapter::new(player_b),
        },
        t: 1_700_000_000_000,
    };
    harness.pump().await;
    assert!(harness.a.engine.has_group() && harness.b.engine.has_group());
    harness
}

#[tokio::test]
async fn adapter_sync_both_ways() {
    let mut harness = setup_pair("sync", 30_000).await;
    let item1 = harness.a.engine.add_queue_youtube(&yt_video("video000001", 30_000)).await;
    let _item2 = harness.a.engine.add_queue_youtube(&yt_video("video000002", 30_000)).await;
    harness.pump().await;
    harness.start_and_join().await;
    assert_eq!(harness.a.adapter.loaded_item_id(), Some(item1.as_str()));
    assert_eq!(harness.b.adapter.loaded_item_id(), Some(item1.as_str()));
    assert_eq!(harness.a.adapter.player().state(), PlayerState::Paused);
    assert_eq!(harness.b.adapter.player().state(), PlayerState::Paused);

    harness.a.adapter.player_mut().user_play();
    harness.step(1_000).await;
    assert_eq!(harness.b.adapter.player().state(), PlayerState::Playing);
    harness.steps(2_000, 500).await;
    let pos_a = harness.a.adapter.player().position_ms();
    let pos_b = harness.b.adapter.player().position_ms();
    assert!(pos_a >= 2_500 && pos_a <= 3_500, "a position {}", pos_a);
    assert!((pos_a - pos_b).abs() <= 300, "positions {} vs {}", pos_a, pos_b);

    harness.b.adapter.player_mut().user_pause();
    harness.step(500).await;
    assert_eq!(harness.a.adapter.player().state(), PlayerState::Paused);
    assert_eq!(harness.b.adapter.player().state(), PlayerState::Paused);
    let paused_a = harness.a.adapter.player().position_ms();
    let paused_b = harness.b.adapter.player().position_ms();
    assert!((paused_a - paused_b).abs() <= 300);

    harness.a.adapter.player_mut().user_seek(20_000);
    harness.step(500).await;
    assert_eq!(harness.b.adapter.player().position_ms(), 20_000);
    assert_eq!(harness.b.adapter.player().state(), PlayerState::Paused);

    harness.a.adapter.player_mut().user_play();
    harness.step(1_000).await;
    assert_eq!(harness.b.adapter.player().state(), PlayerState::Playing);
    harness.steps(1_000, 500).await;
    let pos_a = harness.a.adapter.player().position_ms();
    let pos_b = harness.b.adapter.player().position_ms();
    assert!((pos_a - pos_b).abs() <= 300, "positions {} vs {}", pos_a, pos_b);
    assert!(pos_a >= 21_500 && pos_a <= 22_500, "a position {}", pos_a);
}

#[tokio::test]
async fn adapter_drift_rate_seek_and_fallback() {
    let fine = vec![900, 950, 1000, 1050, 1100];
    let mut harness = setup_pair_with_rates("drift", 120_000, None, Some(fine)).await;
    harness.a.engine.add_queue_youtube(&yt_video("video000001", 120_000)).await;
    harness.pump().await;
    harness.start_and_join().await;
    harness.a.adapter.player_mut().user_play();
    harness.steps(3_000, 500).await;

    let shared_pos = harness.b.engine.shared_position(harness.t).unwrap();
    harness.b.adapter.player_mut().seek_to(shared_pos + 800);
    harness.sync_both();
    assert_eq!(
        harness.b.adapter.player().rate_milli(),
        950,
        "800ms drift must rate-adjust"
    );
    assert_eq!(harness.a.adapter.player().rate_milli(), 1000);
    harness.steps(20_000, 1_000).await;
    let pos_a = harness.a.adapter.player().position_ms();
    let pos_b = harness.b.adapter.player().position_ms();
    assert!(
        (pos_a - pos_b).abs() <= 300,
        "rate correction must converge: {} vs {}",
        pos_a,
        pos_b
    );
    assert_eq!(harness.b.adapter.player().rate_milli(), 1000);

    let shared_pos = harness.b.engine.shared_position(harness.t).unwrap();
    harness.b.adapter.player_mut().seek_to(shared_pos + 3_000);
    harness.sync_both();
    let after = harness.b.adapter.player().position_ms();
    assert!(
        (after - shared_pos).abs() <= 300,
        "3s drift must seek: {} vs {}",
        after,
        shared_pos
    );
    assert_eq!(harness.a.adapter.player().state(), PlayerState::Playing);

    let mut coarse = setup_pair("driftcoarse", 120_000).await;
    coarse.a.engine.add_queue_youtube(&yt_video("video000001", 120_000)).await;
    coarse.pump().await;
    coarse.start_and_join().await;
    coarse.a.adapter.player_mut().user_play();
    coarse.steps(3_000, 500).await;
    let shared_pos = coarse.b.engine.shared_position(coarse.t).unwrap();
    coarse.b.adapter.player_mut().seek_to(shared_pos + 800);
    let seeks_before = coarse.b.adapter.player().seek_count;
    for _ in 0..10 {
        coarse.sync_both();
    }
    assert!(
        coarse.b.adapter.player().seek_count <= seeks_before + 1,
        "coarse-rate drift must not seek every tick"
    );
    let after = coarse.b.adapter.player().position_ms();
    assert!(
        (after - shared_pos).abs() <= 300,
        "one fallback seek aligns: {} vs {}",
        after,
        shared_pos
    );
}

#[tokio::test]
async fn adapter_buffering_catchup_partner_unaffected() {
    let mut harness = setup_pair("buffering", 120_000).await;
    harness.a.engine.add_queue_youtube(&yt_video("video000001", 120_000)).await;
    harness.pump().await;
    harness.start_and_join().await;
    harness.a.adapter.player_mut().user_play();
    harness.steps(3_000, 500).await;
    let frozen = harness.b.adapter.player().position_ms();

    harness.b.adapter.player_mut().set_buffering(true);
    harness.step(500).await;
    harness.steps(10_000, 1_000).await;
    assert_eq!(harness.b.adapter.player().position_ms(), frozen);
    assert_eq!(harness.b.adapter.player().state(), PlayerState::Buffering);
    let pos_a = harness.a.adapter.player().position_ms();
    assert!(pos_a >= frozen + 9_000, "partner must keep playing: {}", pos_a);
    assert!(harness.a.engine.shared().unwrap().playing);
    assert!(harness.b.engine.shared().unwrap().playing);

    harness.b.adapter.player_mut().set_buffering(false);
    harness.step(500).await;
    assert_eq!(harness.b.adapter.player().state(), PlayerState::Playing);
    let pos_a = harness.a.adapter.player().position_ms();
    let pos_b = harness.b.adapter.player().position_ms();
    assert!(
        (pos_a - pos_b).abs() <= 600,
        "buffering phone must catch up: {} vs {}",
        pos_a,
        pos_b
    );
}

#[tokio::test]
async fn adapter_ended_advances_once_and_stops_at_queue_end() {
    let mut harness = setup_pair("ended", 10_000).await;
    let item1 = harness.a.engine.add_queue_youtube(&yt_video("video000001", 10_000)).await;
    let item2 = harness.a.engine.add_queue_youtube(&yt_video("video000002", 10_000)).await;
    let item3 = harness.a.engine.add_queue_youtube(&yt_video("video000003", 10_000)).await;
    harness.pump().await;
    harness.start_and_join().await;
    harness.a.adapter.player_mut().user_play();
    harness.step(500).await;

    harness.steps(11_000, 500).await;
    assert_eq!(harness.a.adapter.loaded_item_id(), Some(item2.as_str()));
    assert_eq!(harness.b.adapter.loaded_item_id(), Some(item2.as_str()));
    assert_eq!(
        harness.a.engine.shared().unwrap().item_id.as_deref(),
        Some(item2.as_str()),
        "double-ended race must advance exactly once"
    );
    assert_eq!(
        harness.b.engine.shared().unwrap().item_id.as_deref(),
        Some(item2.as_str())
    );
    assert_eq!(harness.a.engine.resume_position(&item1), Some(0));

    harness.steps(11_000, 500).await;
    assert_eq!(harness.a.adapter.loaded_item_id(), Some(item3.as_str()));
    assert_eq!(harness.b.adapter.loaded_item_id(), Some(item3.as_str()));

    harness.steps(11_000, 500).await;
    assert_eq!(harness.a.engine.shared().unwrap().item_id, None);
    assert!(!harness.a.engine.shared().unwrap().playing);
    assert_eq!(harness.b.engine.shared().unwrap().item_id, None);
    assert!(harness.a.engine.in_session(), "session must stay alive at queue end");
    assert!(harness.b.engine.in_session());
    assert_eq!(harness.a.adapter.player().state(), PlayerState::Ended);
    assert_eq!(harness.b.adapter.player().state(), PlayerState::Ended);
    assert_eq!(harness.a.adapter.loaded_item_id(), None);
}

#[tokio::test]
async fn adapter_out_of_luck_and_skip_past_it() {
    let mut harness = setup_pair("luck", 30_000).await;
    let mut blocked_video = yt_video("embedOff001", 30_000);
    blocked_video.embeddable = false;
    let blocked = harness.a.engine.add_queue_youtube(&blocked_video).await;
    let good = harness.a.engine.add_queue_youtube(&yt_video("video000002", 30_000)).await;
    harness.pump().await;
    harness.start_and_join().await;

    for side in [&harness.a, &harness.b] {
        let luck = side.adapter.out_of_luck().expect("must surface out of luck");
        assert_eq!(luck.item_id, blocked);
        assert_eq!(luck.reason, OutOfLuckReason::EmbedDisabled);
        assert_eq!(luck.message(), "You're out of luck");
        assert_ne!(side.adapter.player().state(), PlayerState::Playing);
    }
    assert!(harness.a.engine.in_session());

    let request = harness.a.engine.request_skip(harness.t).await;
    assert!(request.is_some());
    harness.pump().await;
    assert!(harness.b.engine.approve_skip(harness.t).await);
    harness.pump().await;
    harness.sync_both();
    assert_eq!(harness.a.adapter.loaded_item_id(), Some(good.as_str()));
    assert_eq!(harness.b.adapter.loaded_item_id(), Some(good.as_str()));
    assert!(harness.a.adapter.out_of_luck().is_none());
    assert!(harness.b.adapter.out_of_luck().is_none());

    harness.b.adapter.player_mut().emit_error(150);
    harness.step(100).await;
    let luck = harness.b.adapter.out_of_luck().expect("error 150 must surface");
    assert_eq!(luck.reason, OutOfLuckReason::EmbedRestricted);
    assert_eq!(luck.message(), "You're out of luck");
    assert!(harness.a.adapter.out_of_luck().is_none());
    assert!(harness.b.engine.in_session());

    harness.a.adapter.player_mut().emit_error(100);
    harness.step(100).await;
    let luck = harness.a.adapter.out_of_luck().expect("error 100 must surface");
    assert_eq!(luck.reason, OutOfLuckReason::NotFound);
}

#[tokio::test]
async fn adapter_screen_off_catches_up_without_pause_broadcast() {
    let mut harness = setup_pair("screenoff", 120_000).await;
    harness.a.engine.add_queue_youtube(&yt_video("video000001", 120_000)).await;
    harness.pump().await;
    harness.start_and_join().await;
    harness.a.adapter.player_mut().user_play();
    harness.steps(5_000, 500).await;
    let hidden_at = harness.b.adapter.player().position_ms();

    harness.b.adapter.on_hidden();
    assert_eq!(harness.b.adapter.player().state(), PlayerState::Paused);
    harness.steps(20_000, 1_000).await;
    assert_eq!(harness.b.adapter.player().position_ms(), hidden_at);
    assert_eq!(harness.a.adapter.player().state(), PlayerState::Playing);
    assert!(
        harness.a.engine.shared().unwrap().playing,
        "hidden phone must not broadcast a pause"
    );
    assert!(harness.b.engine.shared().unwrap().playing);
    let pos_a = harness.a.adapter.player().position_ms();
    assert!(pos_a >= hidden_at + 19_000, "partner kept playing: {}", pos_a);

    harness.b.adapter.on_visible(&harness.b.engine, harness.t);
    harness.step(500).await;
    assert_eq!(harness.b.adapter.player().state(), PlayerState::Playing);
    let pos_a = harness.a.adapter.player().position_ms();
    let pos_b = harness.b.adapter.player().position_ms();
    assert!(
        (pos_a - pos_b).abs() <= 600,
        "visible phone must catch up to shared position: {} vs {}",
        pos_a,
        pos_b
    );
}

#[tokio::test]
async fn adapter_resumes_youtube_at_saved_position() {
    let mut harness = setup_pair("resume", 60_000).await;
    let item = harness.a.engine.add_queue_youtube(&yt_video("video000001", 60_000)).await;
    harness.pump().await;
    harness.start_and_join().await;
    harness.a.adapter.player_mut().user_play();
    harness.steps(6_000, 500).await;
    harness.a.adapter.player_mut().user_pause();
    harness.step(500).await;
    let paused_at = harness.b.engine.shared_position(harness.t).unwrap();
    assert!(paused_at >= 5_500 && paused_at <= 6_500, "paused at {}", paused_at);

    harness.a.engine.end_session(harness.t).await;
    harness.pump().await;
    assert_eq!(harness.b.engine.resume_position(&item), Some(paused_at));

    harness.a.engine.start_session(harness.t).await.unwrap();
    harness.pump().await;
    assert!(harness.b.engine.invited_session().is_some());
    harness.b.engine.join_session(harness.t).await.unwrap();
    harness.pump().await;
    harness.b.adapter = YoutubeAdapter::new(VirtualPlayer::new(60_000));
    harness.sync_both();
    assert_eq!(harness.b.adapter.player().last_load_start_ms, paused_at);
    assert_eq!(harness.b.adapter.player().position_ms(), paused_at);
    assert_eq!(harness.a.adapter.player().position_ms(), paused_at);
    assert_eq!(harness.b.adapter.player().state(), PlayerState::Paused);
}

#[tokio::test]
async fn search_result_flows_into_queue_snapshot() {
    let mut harness = setup_pair("snapshot", 213_000).await;
    let results = harness
        .a
        .engine
        .youtube_search("lofi beats", None)
        .await
        .unwrap();
    let video = results
        .items
        .iter()
        .find(|item| item.video_id == "dQw4w9WgXcQ")
        .unwrap()
        .clone();
    let item = harness.a.engine.add_queue_youtube(&video).await;
    harness.pump().await;
    let queued = harness.b.engine.queue().get(&item).unwrap().clone();
    assert_eq!(queued.title, "Never Gonna Give You Up");
    assert_eq!(queued.duration_ms, Some(213_000));
    match &queued.kind {
        nana_core::sync::ItemKind::Youtube {
            video_id,
            thumbnail_url,
            embeddable,
            ..
        } => {
            assert_eq!(video_id, "dQw4w9WgXcQ");
            assert_eq!(
                thumbnail_url,
                "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg"
            );
            assert!(*embeddable);
        }
        other => panic!("expected youtube item, got {:?}", other),
    }
    harness.start_and_join().await;
    assert_eq!(
        harness.b.adapter.player().last_load_video_id.as_deref(),
        Some("dQw4w9WgXcQ")
    );
}
