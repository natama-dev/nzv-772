use nana_client::{DeviceKeypair, NanaClient};
use nana_host::{
    build_router,
    runtime::{HostRuntime, RuntimeConfig, TunnelState},
    HostConfig, HostState,
};
use std::{net::SocketAddr, sync::Arc, time::Duration};

#[tokio::test]
async fn pairing_completes_against_local_host() {
    let state = Arc::new(HostState::in_memory(HostConfig::default()).unwrap());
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
    let client = NanaClient::new(&format!("http://{}", addr));
    let keypair = DeviceKeypair::generate();
    let code = state.open_pairing_window().unwrap();
    let outcome = tokio::time::timeout(
        Duration::from_secs(15),
        client.pair(&keypair, &code, "tama", "correct-horse-1", "Tama"),
    )
    .await
    .expect("pairing must not hang")
    .unwrap();
    assert!(outcome.account_id > 0);
    assert_eq!(state.account_count(), 1);
    let device_session = client.handshake(&keypair).await.unwrap();
    let account = client
        .login(&device_session, "tama", "correct-horse-1")
        .await
        .unwrap();
    assert_eq!(account.account_id, outcome.account_id);
}

#[cfg(unix)]
#[tokio::test]
async fn tunnel_spawn_uses_valid_flag_order_and_surfaces_errors() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("nana-device-gate-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let args_file = dir.join("args.txt");
    let script = dir.join("cloudflared");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho \"$@\" > {}\necho \"registered fake tunnel\" >&2\nsleep 30\n",
            args_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("NANA_CLOUDFLARED", &script);

    let state = Arc::new(HostState::in_memory(HostConfig::default()).unwrap());
    assert!(state.set_tunnel_token("eyJhIjoiZmFrZS10b2tlbi1mb3ItdGVzdHMifQ=="));
    let runtime = HostRuntime::with_config(
        state.clone(),
        RuntimeConfig {
            tick_ms: 60_000,
            probe_enabled: false,
        },
    );
    let status = runtime
        .start("127.0.0.1:0".parse().unwrap(), true)
        .await
        .unwrap();
    assert!(status.running);
    tokio::time::sleep(Duration::from_millis(400)).await;
    let args = std::fs::read_to_string(&args_file).unwrap();
    assert_eq!(args.trim(), "tunnel --no-autoupdate run");
    assert_eq!(runtime.status().tunnel, TunnelState::Running);
    runtime.stop().await;

    std::fs::write(
        &script,
        "#!/bin/sh\necho \"flag provided but not defined\" >&2\nexit 1\n",
    )
    .unwrap();
    let runtime = HostRuntime::with_config(
        state,
        RuntimeConfig {
            tick_ms: 60_000,
            probe_enabled: false,
        },
    );
    runtime
        .start("127.0.0.1:0".parse().unwrap(), true)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let status = runtime.status();
    assert_eq!(status.tunnel, TunnelState::Exited);
    assert_eq!(
        status.tunnel_error.as_deref(),
        Some("flag provided but not defined")
    );
    runtime.stop().await;
    std::env::remove_var("NANA_CLOUDFLARED");
    let _ = std::fs::remove_dir_all(&dir);
}
