use nana_client::{AccountSession, DeviceKeypair, NanaClient};
use nana_core::{update::UpdateManifest, GENERIC_ERROR_BODY};
use nana_host::{
    build_router,
    library::LibraryConfig,
    runtime::{
        classify_probe, execution_hold_needed, idle_expired, lid_policy_commands,
        probe_one_host, start_decision, HostRuntime, ProbeOutcome, RuntimeConfig, RuntimeError,
        StartDecision, HEALTH_HEADER_NAME, HEALTH_HEADER_VALUE,
    },
    strings::STRINGS_DE,
    update::UpdateConfig,
    HostConfig, HostState,
};
use sha2::{Digest, Sha256};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nana-m5host-{}-{}-{}",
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

fn test_config(dir: &Path) -> HostConfig {
    let video_dir = dir.join("videos");
    let cache_dir = dir.join("cache");
    let update_dir = dir.join("updates");
    std::fs::create_dir_all(&video_dir).unwrap();
    std::fs::create_dir_all(&update_dir).unwrap();
    HostConfig {
        rate_limit_max: 100_000,
        global_rate_limit_max: 1_000_000,
        media_rate_limit_max: 1_000_000,
        library: LibraryConfig::new(video_dir, cache_dir),
        update: UpdateConfig::new(update_dir, "1.0.0"),
        idle_timeout_secs: 1_800,
        ..HostConfig::default()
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

fn sha256_hex(bytes: &[u8]) -> String {
    nana_core::to_hex(&Sha256::digest(bytes))
}

#[tokio::test]
async fn update_manifest_and_gated_download() {
    let dir = temp_dir("update");
    let config = test_config(&dir);
    let update_dir = config.update.dir.clone().unwrap();
    let nana_apk: Vec<u8> = (0u32..5_000).map(|value| (value % 251) as u8).collect();
    let host_apk: Vec<u8> = b"host-apk-bytes".to_vec();
    std::fs::write(update_dir.join("nana.apk"), &nana_apk).unwrap();
    std::fs::write(update_dir.join("nana-host.apk"), &host_apk).unwrap();
    std::fs::write(update_dir.join("nana.version"), "1.0.1\n").unwrap();
    let state = Arc::new(HostState::in_memory(config).unwrap());
    let (client, base) = serve(Arc::clone(&state)).await;
    let http = reqwest::Client::new();

    let unauthenticated = http
        .get(format!("{}/update/manifest", base))
        .send()
        .await
        .unwrap();
    assert_eq!(unauthenticated.status().as_u16(), 403);
    assert_eq!(unauthenticated.text().await.unwrap(), GENERIC_ERROR_BODY);

    let unauthenticated_apk = http
        .get(format!("{}/update/apk/nana", base))
        .send()
        .await
        .unwrap();
    assert_eq!(unauthenticated_apk.status().as_u16(), 403);
    assert_eq!(unauthenticated_apk.text().await.unwrap(), GENERIC_ERROR_BODY);

    let session = pair_and_login(&client, &state, "mochi", "password-123", "Mochi").await;
    let bearer = format!("Bearer {}", session.token);

    let manifest_response = http
        .get(format!("{}/update/manifest", base))
        .header("Authorization", &bearer)
        .send()
        .await
        .unwrap();
    assert_eq!(manifest_response.status().as_u16(), 200);
    let manifest: UpdateManifest = manifest_response.json().await.unwrap();
    assert_eq!(manifest.version, "1.0.0");
    assert_eq!(manifest.apps.len(), 2);
    let nana = manifest.app("nana").unwrap();
    assert_eq!(nana.version, "1.0.1");
    assert_eq!(nana.size_bytes, nana_apk.len() as u64);
    assert_eq!(nana.sha256, sha256_hex(&nana_apk));
    let host = manifest.app("nana-host").unwrap();
    assert_eq!(host.version, "1.0.0");
    assert_eq!(host.sha256, sha256_hex(&host_apk));

    let download = http
        .get(format!("{}/update/apk/nana", base))
        .header("Authorization", &bearer)
        .send()
        .await
        .unwrap();
    assert_eq!(download.status().as_u16(), 200);
    assert_eq!(
        download
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap(),
        "application/vnd.android.package-archive"
    );
    assert_eq!(download.bytes().await.unwrap().as_ref(), nana_apk.as_slice());

    let ranged = http
        .get(format!("{}/update/apk/nana", base))
        .header("Authorization", &bearer)
        .header("Range", "bytes=100-199")
        .send()
        .await
        .unwrap();
    assert_eq!(ranged.status().as_u16(), 206);
    assert_eq!(
        ranged.headers().get("content-range").unwrap().to_str().unwrap(),
        format!("bytes 100-199/{}", nana_apk.len())
    );
    assert_eq!(ranged.bytes().await.unwrap().as_ref(), &nana_apk[100..200]);

    let unknown_app = http
        .get(format!("{}/update/apk/other", base))
        .header("Authorization", &bearer)
        .send()
        .await
        .unwrap();
    assert_eq!(unknown_app.status().as_u16(), 403);
    assert_eq!(unknown_app.text().await.unwrap(), GENERIC_ERROR_BODY);

    let traversal = http
        .get(format!("{}/update/apk/..%2Fnana", base))
        .header("Authorization", &bearer)
        .send()
        .await
        .unwrap();
    assert_eq!(traversal.status().as_u16(), 403);

    std::fs::remove_file(update_dir.join("nana-host.apk")).unwrap();
    let missing = http
        .get(format!("{}/update/apk/nana-host", base))
        .header("Authorization", &bearer)
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status().as_u16(), 403);
    let manifest_after: UpdateManifest = http
        .get(format!("{}/update/manifest", base))
        .header("Authorization", &bearer)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(manifest_after.apps.len(), 1);
    assert!(manifest_after.app("nana-host").is_none());

    let changed: Vec<u8> = b"changed-nana-apk".to_vec();
    std::fs::write(update_dir.join("nana.apk"), &changed).unwrap();
    let manifest_changed: UpdateManifest = http
        .get(format!("{}/update/manifest", base))
        .header("Authorization", &bearer)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        manifest_changed.app("nana").unwrap().sha256,
        sha256_hex(&changed)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn update_endpoints_reject_device_only_session() {
    let dir = temp_dir("device-only");
    let config = test_config(&dir);
    let update_dir = config.update.dir.clone().unwrap();
    std::fs::write(update_dir.join("nana.apk"), b"apk").unwrap();
    let state = Arc::new(HostState::in_memory(config).unwrap());
    let (client, base) = serve(Arc::clone(&state)).await;
    let keypair = DeviceKeypair::generate();
    state
        .add_paired_device(&keypair.public_key_bytes())
        .unwrap();
    let device_session = client.handshake(&keypair).await.unwrap();
    let http = reqwest::Client::new();
    let response = http
        .get(format!("{}/update/manifest", base))
        .header("Authorization", format!("Bearer {}", device_session.token))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 403);
    assert_eq!(response.text().await.unwrap(), GENERIC_ERROR_BODY);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn health_carries_nana_fingerprint_header() {
    let dir = temp_dir("health");
    let state = Arc::new(HostState::in_memory(test_config(&dir)).unwrap());
    let (_client, base) = serve(state).await;
    let response = reqwest::get(format!("{}/health", base)).await.unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(
        response
            .headers()
            .get(HEALTH_HEADER_NAME)
            .unwrap()
            .to_str()
            .unwrap(),
        HEALTH_HEADER_VALUE
    );
    let _ = std::fs::remove_dir_all(&dir);
}

async fn spawn_mock_health(mode: &str) -> String {
    use axum::response::IntoResponse;
    let app = match mode {
        "nana" => axum::Router::new().route(
            "/health",
            axum::routing::get(|| async {
                (
                    [(HEALTH_HEADER_NAME, HEALTH_HEADER_VALUE)],
                    axum::Json(serde_json::json!({"status": "ok"})),
                )
                    .into_response()
            }),
        ),
        "plain" => axum::Router::new().route(
            "/health",
            axum::routing::get(|| async { axum::Json(serde_json::json!({"status": "ok"})) }),
        ),
        _ => axum::Router::new().route(
            "/health",
            axum::routing::get(|| async {
                (
                    axum::http::StatusCode::BAD_GATEWAY,
                    axum::Json(serde_json::json!({"error": "tunnel"})),
                )
                    .into_response()
            }),
        ),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{}", addr)
}

#[tokio::test]
async fn one_host_guard_probe_against_mock_health() {
    let nana_base = spawn_mock_health("nana").await;
    assert_eq!(probe_one_host(&nana_base).await, ProbeOutcome::NanaHostRunning);

    let plain_base = spawn_mock_health("plain").await;
    assert_eq!(probe_one_host(&plain_base).await, ProbeOutcome::Unknown);

    let tunnel_error_base = spawn_mock_health("error").await;
    assert_eq!(probe_one_host(&tunnel_error_base).await, ProbeOutcome::Clear);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = listener.local_addr().unwrap();
    drop(listener);
    assert_eq!(
        probe_one_host(&format!("http://{}", closed_addr)).await,
        ProbeOutcome::Unknown
    );

    assert_eq!(
        classify_probe(Some(200), true, true),
        ProbeOutcome::NanaHostRunning
    );
    assert_eq!(
        start_decision(ProbeOutcome::NanaHostRunning, false),
        StartDecision::Refuse
    );
    assert_eq!(
        start_decision(ProbeOutcome::NanaHostRunning, true),
        StartDecision::AllowWithWarning
    );
    assert_eq!(start_decision(ProbeOutcome::Clear, false), StartDecision::Allow);
}

#[tokio::test]
async fn runtime_refuses_start_when_other_host_answers() {
    let dir = temp_dir("guard");
    let other_base = spawn_mock_health("nana").await;
    let mut config = test_config(&dir);
    config.public_base_url = other_base;
    let state = Arc::new(HostState::in_memory(config).unwrap());
    let runtime = HostRuntime::with_config(
        Arc::clone(&state),
        RuntimeConfig {
            tick_ms: 50,
            probe_enabled: true,
        },
    );
    let bind: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let refused = runtime.start(bind, false).await;
    assert_eq!(refused.unwrap_err(), RuntimeError::OtherHostRunning);
    assert!(!runtime.is_running());

    let started = runtime.start(bind, true).await.unwrap();
    assert!(started.running);
    assert!(started.guard_warning);
    runtime.stop().await;
    assert!(!runtime.is_running());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn runtime_idle_auto_stop() {
    let dir = temp_dir("idle");
    let mut config = test_config(&dir);
    config.idle_timeout_secs = 1;
    config.public_base_url = spawn_mock_health("error").await;
    let state = Arc::new(HostState::in_memory(config).unwrap());
    let runtime = HostRuntime::with_config(
        Arc::clone(&state),
        RuntimeConfig {
            tick_ms: 50,
            probe_enabled: true,
        },
    );
    let bind: SocketAddr = "127.0.0.1:0".parse().unwrap();
    runtime.start(bind, false).await.unwrap();
    assert!(runtime.is_running());

    let mut stopped = false;
    for _ in 0..200 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if !runtime.is_running() {
            stopped = true;
            break;
        }
    }
    assert!(stopped, "runtime did not auto-stop while idle");
    assert!(runtime.status().stopped_by_idle);

    let mut restarted = false;
    for _ in 0..1200 {
        match runtime.start(bind, false).await {
            Ok(_) => {
                restarted = true;
                break;
            }
            Err(RuntimeError::BindFailed) | Err(RuntimeError::OtherHostRunning) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(other) => panic!("unexpected restart error: {other:?}"),
        }
    }
    assert!(restarted);
    let activity_state = Arc::clone(&state);
    let activity_task = tokio::spawn(async move {
        for _ in 0..30 {
            activity_state.note_activity();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert!(runtime.is_running(), "runtime stopped despite activity");
    activity_task.abort();
    runtime.stop().await;
    assert!(!runtime.is_running());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn idle_and_execution_hold_logic() {
    assert!(idle_expired(61_000, 1_000, 60, false));
    assert!(!idle_expired(60_999, 1_000, 60, false));
    assert!(!idle_expired(9_999_999, 1_000, 60, true));
    assert!(!idle_expired(9_999_999, 1_000, 0, false));
    assert!(execution_hold_needed(true, true));
    assert!(!execution_hold_needed(true, false));
    assert!(!execution_hold_needed(false, true));
}

#[test]
fn lid_policy_sets_ac_do_nothing() {
    let commands = lid_policy_commands();
    assert_eq!(commands.len(), 2);
    assert_eq!(commands[0][0], "powercfg");
    assert!(commands[0].contains(&"/SETACVALUEINDEX".to_string()));
    assert!(commands[0].contains(&"LIDACTION".to_string()));
    assert_eq!(commands[0].last().map(String::as_str), Some("0"));
    assert_eq!(commands[1][1], "/SETACTIVE");
}

#[test]
fn tunnel_token_storage_roundtrip() {
    let dir = temp_dir("token");
    let db_path = dir.join("host.db");
    let state = HostState::open(db_path.to_str().unwrap(), test_config(&dir)).unwrap();
    assert!(!state.tunnel_token_configured());
    assert!(!state.set_tunnel_token("short"));
    assert!(!state.set_tunnel_token("has spaces in this token value"));
    let token = "eyJhIjoiY2YxMjM0NTY3ODkwYWJjZGVmZ2hpamtsbW5vcA";
    assert!(state.set_tunnel_token(token));
    assert!(state.tunnel_token_configured());
    let stored = dir.join("tunnel-token");
    assert_eq!(std::fs::read_to_string(&stored).unwrap(), token);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&stored).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    drop(state);
    let reopened = HostState::open(db_path.to_str().unwrap(), test_config(&dir)).unwrap();
    assert!(reopened.tunnel_token_configured());
    assert!(reopened.clear_tunnel_token());
    assert!(!reopened.tunnel_token_configured());
    assert!(!stored.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn host_status_snapshot_shape() {
    let dir = temp_dir("status");
    let state = HostState::in_memory(test_config(&dir)).unwrap();
    let status = state.host_status();
    assert_eq!(status.account_count, 0);
    assert_eq!(status.max_accounts, 2);
    assert_eq!(status.device_count, 0);
    assert_eq!(status.max_devices, 2);
    assert!(!status.session_active);
    assert!(!status.tunnel_configured);
    assert!(status.pairing_remaining_secs.is_none());
    state.open_pairing_window().unwrap();
    let remaining = state.pairing_window_remaining_secs().unwrap();
    assert!(remaining > 0 && remaining <= 300);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn german_ui_strings_cover_host_surface() {
    let all = STRINGS_DE.all();
    assert_eq!(all.len(), 90);
    for (name, value) in &all {
        assert!(!value.trim().is_empty(), "empty {}", name);
    }
    assert_eq!(STRINGS_DE.server_start, "Server starten");
    assert_eq!(STRINGS_DE.server_stop, "Server stoppen");
    assert_eq!(STRINGS_DE.tunnel_token_hint, "Token eingeben");
    assert_eq!(STRINGS_DE.tunnel_connect, "Verbinden");
    assert_eq!(STRINGS_DE.status_server, "Server");
    assert_eq!(STRINGS_DE.status_tunnel, "Tunnel");
    assert_eq!(STRINGS_DE.status_folder, "Ordner");
    assert_eq!(STRINGS_DE.status_devices, "Geräte");
    assert_eq!(STRINGS_DE.status_accounts, "Konten");
    assert_eq!(STRINGS_DE.status_session, "Sitzung");
    assert_eq!(STRINGS_DE.pairing_code, "Kopplungscode");
    assert_eq!(STRINGS_DE.count_of(2, 2), "2 von 2");
    assert_eq!(STRINGS_DE.password_reset, "Passwort zurücksetzen");
    assert_eq!(STRINGS_DE.video_add, "Video hinzufügen");
    assert_eq!(STRINGS_DE.video_move, "Nach /nanaimut verschieben");
    assert_eq!(STRINGS_DE.video_copy, "Nach /nanaimut kopieren");
    assert_eq!(STRINGS_DE.guard_override, "Trotzdem starten");
    assert_eq!(STRINGS_DE.tray_open, "Öffnen");
    assert_eq!(STRINGS_DE.tray_quit, "Beenden");
}

#[test]
fn host_app_ui_sources_have_no_english_leakage() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let app_src = manifest_dir.join("../../apps/nana-host-app/src");
    assert!(app_src.is_dir(), "host app sources missing at {:?}", app_src);
    let banned = [
        "start server",
        "stop server",
        "add video",
        "pairing code",
        "settings",
        "password",
        "accounts",
        "connect",
        "folder",
        "devices",
        "session",
        "reset password",
        "enter token",
        "move to",
        "copy to",
    ];
    let mut checked_files = 0usize;
    let mut stack = vec![app_src];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|value| value.to_str()) != Some("rs") {
                continue;
            }
            checked_files += 1;
            let content = std::fs::read_to_string(&path).unwrap();
            for literal in string_literals(&content) {
                if literal == "password" {
                    continue;
                }
                let lowered = strip_interpolations(&literal).to_lowercase();
                for phrase in banned {
                    assert!(
                        !lowered.contains(phrase),
                        "english leakage {:?} in {:?} literal {:?}",
                        phrase,
                        path,
                        literal
                    );
                }
            }
        }
    }
    assert!(checked_files > 0);
}

fn strip_interpolations(literal: &str) -> String {
    let mut out = String::new();
    let mut depth = 0i32;
    for ch in literal.chars() {
        match ch {
            '{' => depth += 1,
            '}' => depth = (depth - 1).max(0),
            _ => {
                if depth == 0 {
                    out.push(ch);
                }
            }
        }
    }
    out
}

fn string_literals(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = source.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'"' {
            let mut literal = String::new();
            index += 1;
            while index < bytes.len() {
                if bytes[index] == b'\\' {
                    if index + 1 < bytes.len() {
                        literal.push(bytes[index + 1] as char);
                        index += 2;
                        continue;
                    }
                    break;
                }
                if bytes[index] == b'"' {
                    break;
                }
                literal.push(bytes[index] as char);
                index += 1;
            }
            out.push(literal);
        }
        index += 1;
    }
    out
}
