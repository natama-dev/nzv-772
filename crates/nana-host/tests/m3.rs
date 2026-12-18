use nana_client::{engine::SyncEngine, AccountSession, DeviceKeypair, NanaClient};
use nana_core::{
    media::{
        decrypt_media_chunk, decrypt_thumbnail, LibraryAddRequest, MEDIA_CHUNK_SIZE,
    },
    sync::ItemKind,
    GENERIC_ERROR_BODY,
};
use nana_host::{build_router, library::LibraryConfig, HostConfig, HostState};
use sha2::{Digest, Sha256};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
};

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn encoder_available(name: &str) -> bool {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output();
    match output {
        Ok(output) => String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.split_whitespace().nth(1) == Some(name)),
        Err(_) => false,
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nana-m3-{}-{}-{}",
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

fn gen_video(path: &Path, video_codec: &str, audio_codec: &str, duration_secs: u32, crf: &str) {
    let mut command = Command::new("ffmpeg");
    command.args(["-v", "error", "-f", "lavfi", "-i"]);
    command.arg(format!(
        "testsrc2=size=640x360:rate=30:duration={}",
        duration_secs
    ));
    command.args(["-f", "lavfi", "-i"]);
    command.arg(format!("sine=frequency=440:duration={}", duration_secs));
    command.args(["-c:v", video_codec]);
    if video_codec == "libx264" || video_codec == "libx265" {
        command.args(["-preset", "veryfast", "-crf", crf]);
    }
    if video_codec == "libvpx-vp9" {
        command.args(["-b:v", "400k", "-deadline", "realtime", "-cpu-used", "8"]);
    }
    command.args(["-c:a", audio_codec, "-shortest", "-y"]);
    command.arg(path);
    let status = command.status().unwrap();
    assert!(status.success(), "ffmpeg generation failed for {:?}", path);
}

fn sha256_hex(bytes: &[u8]) -> String {
    nana_core::to_hex(&Sha256::digest(bytes))
}

fn test_config(dir: &Path) -> HostConfig {
    let video_dir = dir.join("videos");
    let cache_dir = dir.join("cache");
    std::fs::create_dir_all(&video_dir).unwrap();
    HostConfig {
        rate_limit_max: 100_000,
        global_rate_limit_max: 1_000_000,
        media_rate_limit_max: 1_000_000,
        library: LibraryConfig::new(video_dir, cache_dir),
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

struct Harness {
    state: Arc<HostState>,
    base: String,
    client: NanaClient,
    a: SyncEngine,
    b: SyncEngine,
    session_a: AccountSession,
    session_b: AccountSession,
    dir: PathBuf,
    video_dir: PathBuf,
    t: i64,
}

impl Harness {
    async fn pump(&mut self) {
        for _ in 0..8 {
            let t = self.t;
            let got_a = self.a.poll(t).await.unwrap();
            let got_b = self.b.poll(t).await.unwrap();
            if got_a.is_empty() && got_b.is_empty() {
                break;
            }
        }
    }

    async fn start_and_join(&mut self) -> String {
        let session_id = self.a.start_session(self.t).await.unwrap();
        self.pump().await;
        assert!(self.b.invited_session().is_some(), "partner must be invited");
        self.b.join_session(self.t).await.unwrap();
        self.pump().await;
        session_id
    }
}

async fn setup(tag: &str, cache_cap: u64) -> Harness {
    let dir = temp_dir(tag);
    let config = test_config(&dir);
    let video_dir = config.library.video_dir.clone();
    let state = Arc::new(HostState::in_memory(config).unwrap());
    let (client, base) = serve(state.clone()).await;
    let session_a = pair_and_login(&client, &state, "mochi", "password-a-123", "Mochi").await;
    let session_b = pair_and_login(&client, &state, "pudding", "password-b-123", "Pudding").await;
    let mut a = SyncEngine::open_with_media(
        NanaClient::new(&base),
        session_a.clone(),
        &dir.join("a.db").to_string_lossy(),
        &dir.join("a-cache"),
        cache_cap,
    )
    .unwrap();
    let mut b = SyncEngine::open_with_media(
        NanaClient::new(&base),
        session_b.clone(),
        &dir.join("b.db").to_string_lossy(),
        &dir.join("b-cache"),
        cache_cap,
    )
    .unwrap();
    b.upload_key_package().await.unwrap();
    a.establish_group().await.unwrap();
    let mut harness = Harness {
        state,
        base,
        client,
        a,
        b,
        session_a,
        session_b,
        dir,
        video_dir,
        t: 1_700_000_000_000,
    };
    harness.pump().await;
    assert!(harness.a.has_group() && harness.b.has_group());
    harness
}

#[tokio::test]
async fn scan_metadata_thumbnails_and_rescan() {
    if !ffmpeg_available() {
        return;
    }
    let harness = setup("scan", 64 * 1024 * 1024).await;
    gen_video(&harness.video_dir.join("movie.mp4"), "libx264", "aac", 6, "20");
    gen_video(&harness.video_dir.join("clip.mkv"), "libx264", "aac", 5, "20");
    let sub = harness.video_dir.join("nested");
    std::fs::create_dir_all(&sub).unwrap();
    gen_video(&sub.join("deep.webm"), "libvpx-vp9", "libopus", 4, "0");
    std::fs::write(harness.video_dir.join("notes.txt"), b"not a video").unwrap();

    let rescan = harness.client.library_rescan(&harness.session_a).await.unwrap();
    assert_eq!(rescan.added, 3);
    assert_eq!(rescan.total, 3);

    let library = harness.client.library_list(&harness.session_a).await.unwrap();
    assert_eq!(library.entries.len(), 3);
    let by_title = |title: &str| {
        library
            .entries
            .iter()
            .find(|entry| entry.title == title)
            .unwrap_or_else(|| panic!("missing entry {}", title))
            .clone()
    };
    let movie = by_title("movie");
    assert_eq!(movie.video_codec.as_deref(), Some("h264"));
    assert_eq!(movie.audio_codec.as_deref(), Some("aac"));
    assert!(!movie.needs_transcode);
    assert!(movie.duration_ms.unwrap() > 5_000 && movie.duration_ms.unwrap() < 7_000);
    assert_eq!(movie.width, Some(640));
    assert!(movie.has_thumbnail);
    let clip = by_title("clip");
    assert_eq!(clip.video_codec.as_deref(), Some("h264"));
    assert!(clip.needs_transcode, "mkv container must need remux");
    let deep = by_title("deep");
    assert_eq!(deep.video_codec.as_deref(), Some("vp9"));
    assert!(deep.needs_transcode);

    let status = harness.client.library_status(&harness.session_a).await.unwrap();
    assert!(status.folder_ok);
    assert_eq!(status.video_count, 3);
    assert!(status.ffmpeg_available && status.ffprobe_available);

    let library_key = harness.a.library_key().unwrap();
    assert_eq!(library_key, harness.b.library_key().unwrap());
    let wire = harness
        .client
        .fetch_thumbnail_ciphertext(&harness.session_b, &movie.file_id)
        .await
        .unwrap();
    let jpeg = decrypt_thumbnail(&library_key, &movie.file_id, &wire).unwrap();
    assert_eq!(&jpeg[..2], &[0xFF, 0xD8], "thumbnail must be a jpeg");
    assert!(decrypt_thumbnail(&[9u8; 32], &movie.file_id, &wire).is_err());

    let again = harness.client.library_rescan(&harness.session_a).await.unwrap();
    assert_eq!(again.added, 0);
    assert_eq!(again.removed, 0);
    let relisted = harness.client.library_list(&harness.session_a).await.unwrap();
    assert_eq!(
        relisted.entries.iter().map(|e| e.file_id.clone()).collect::<Vec<_>>(),
        library.entries.iter().map(|e| e.file_id.clone()).collect::<Vec<_>>(),
        "file ids must be stable across rescans"
    );

    std::fs::remove_file(harness.video_dir.join("clip.mkv")).unwrap();
    let after_remove = harness.client.library_rescan(&harness.session_a).await.unwrap();
    assert_eq!(after_remove.removed, 1);
    let final_list = harness.client.library_list(&harness.session_a).await.unwrap();
    assert_eq!(final_list.entries.len(), 2);
    assert!(final_list.entries.iter().all(|entry| entry.title != "clip"));
}

#[tokio::test]
async fn chunk_roundtrip_tamper_and_key_lifecycle() {
    if !ffmpeg_available() {
        return;
    }
    let mut harness = setup("chunks", 64 * 1024 * 1024).await;
    let movie_path = harness.video_dir.join("movie.mp4");
    gen_video(&movie_path, "libx264", "aac", 10, "14");
    let original = std::fs::read(&movie_path).unwrap();
    assert!(original.len() as u64 > MEDIA_CHUNK_SIZE, "test video must span chunks");
    harness.client.library_rescan(&harness.session_a).await.unwrap();
    let library = harness.client.library_list(&harness.session_a).await.unwrap();
    let file_id = library.entries[0].file_id.clone();

    let early = harness.client.media_manifest(&harness.session_a, &file_id).await;
    assert!(early.is_err(), "manifest must fail before media key upload");

    let item_id = harness
        .a
        .add_queue_item(
            ItemKind::Local {
                file_id: file_id.clone(),
            },
            "movie",
            library.entries[0].duration_ms,
        )
        .await;
    harness.pump().await;
    let session_id = harness.start_and_join().await;
    harness.a.set_item(harness.t, Some(item_id), 0, false).await;
    harness.pump().await;

    let key_a = harness.a.media_key().unwrap();
    let key_b = harness.b.media_key().unwrap();
    assert_eq!(key_a, key_b, "both phones must derive the same media key");

    let manifest = harness.client.media_manifest(&harness.session_b, &file_id).await.unwrap();
    assert_eq!(manifest.session_id, session_id);
    assert_eq!(manifest.transcode_state, "ready");
    assert_eq!(manifest.stream_format, "original");
    assert_eq!(manifest.total_size, original.len() as u64);
    assert!(manifest.chunk_count >= 2);

    let mut reassembled = Vec::new();
    for index in 0..manifest.chunk_count {
        let ciphertext = harness
            .client
            .media_chunk(&harness.session_b, &file_id, index)
            .await
            .unwrap();
        let plaintext =
            decrypt_media_chunk(&key_b, &session_id, &file_id, index, &ciphertext).unwrap();
        reassembled.extend_from_slice(&plaintext);
    }
    assert_eq!(sha256_hex(&reassembled), sha256_hex(&original));

    let chunk0 = harness.client.media_chunk(&harness.session_a, &file_id, 0).await.unwrap();
    assert!(decrypt_media_chunk(&[5u8; 32], &session_id, &file_id, 0, &chunk0).is_err());
    assert!(decrypt_media_chunk(&key_a, "deadbeef", &file_id, 0, &chunk0).is_err());
    let mut tampered = chunk0.clone();
    tampered[10] ^= 0x40;
    assert!(decrypt_media_chunk(&key_a, &session_id, &file_id, 0, &tampered).is_err());
    assert!(harness
        .client
        .media_chunk(&harness.session_a, &file_id, manifest.chunk_count)
        .await
        .is_err());
    assert!(harness
        .client
        .media_chunk(&harness.session_a, &file_id, u64::MAX)
        .await
        .is_err());

    harness.a.end_session(harness.t).await;
    harness.pump().await;
    assert!(harness
        .client
        .media_chunk(&harness.session_a, &file_id, 0)
        .await
        .is_err());
    assert!(harness.client.media_manifest(&harness.session_a, &file_id).await.is_err());
}

#[tokio::test]
async fn host_restart_drops_media_key_but_keeps_library() {
    if !ffmpeg_available() {
        return;
    }
    let dir = temp_dir("restart");
    let config = test_config(&dir);
    let video_dir = config.library.video_dir.clone();
    gen_video(&video_dir.join("movie.mp4"), "libx264", "aac", 5, "20");
    let db_path = dir.join("host.db");
    let state = Arc::new(HostState::open(&db_path.to_string_lossy(), config).unwrap());
    let (client, base) = serve(state.clone()).await;
    let session_a = pair_and_login(&client, &state, "mochi", "password-a-123", "Mochi").await;
    let session_b = pair_and_login(&client, &state, "pudding", "password-b-123", "Pudding").await;
    let mut a = SyncEngine::open(
        NanaClient::new(&base),
        session_a.clone(),
        &dir.join("a.db").to_string_lossy(),
    )
    .unwrap();
    let mut b = SyncEngine::open(
        NanaClient::new(&base),
        session_b.clone(),
        &dir.join("b.db").to_string_lossy(),
    )
    .unwrap();
    b.upload_key_package().await.unwrap();
    a.establish_group().await.unwrap();
    let t = 1_700_000_000_000i64;
    for _ in 0..6 {
        let _ = a.poll(t).await.unwrap();
        let _ = b.poll(t).await.unwrap();
    }
    client.library_rescan(&session_a).await.unwrap();
    let library = client.library_list(&session_a).await.unwrap();
    let file_id = library.entries[0].file_id.clone();
    let item_id = a
        .add_queue_item(
            ItemKind::Local {
                file_id: file_id.clone(),
            },
            "movie",
            library.entries[0].duration_ms,
        )
        .await;
    let _ = b.poll(t).await.unwrap();
    a.start_session(t).await.unwrap();
    let _ = b.poll(t).await.unwrap();
    b.join_session(t).await.unwrap();
    a.set_item(t, Some(item_id), 0, false).await;
    assert!(client.media_chunk(&session_a, &file_id, 0).await.is_ok());

    drop(a);
    drop(b);
    drop(state);
    let config2 = test_config(&dir);
    let state2 = Arc::new(HostState::open(&db_path.to_string_lossy(), config2).unwrap());
    let (client2, _base2) = serve(state2).await;
    let library_after = client2.library_list(&session_a).await.unwrap();
    assert_eq!(library_after.entries.len(), 1);
    assert_eq!(library_after.entries[0].file_id, file_id);
    assert!(
        client2.media_chunk(&session_a, &file_id, 0).await.is_err(),
        "media key must be gone after host restart"
    );
    assert!(client2.media_manifest(&session_a, &file_id).await.is_err());
}

#[tokio::test]
async fn unpaired_and_device_only_get_generic_errors() {
    if !ffmpeg_available() {
        return;
    }
    let harness = setup("gate", 64 * 1024 * 1024).await;
    gen_video(&harness.video_dir.join("movie.mp4"), "libx264", "aac", 4, "20");
    harness.client.library_rescan(&harness.session_a).await.unwrap();
    let library = harness.client.library_list(&harness.session_a).await.unwrap();
    let file_id = library.entries[0].file_id.clone();

    let stranger = NanaClient::new(&harness.base);
    for path in [
        "/library".to_string(),
        "/library/status".to_string(),
        format!("/library/{}/thumbnail", file_id),
        format!("/media/{}/manifest", file_id),
        format!("/media/{}/chunk/0", file_id),
    ] {
        let (status, body) = stranger
            .get_authed_raw(&path, &nana_core::to_hex(&[1u8; 32]))
            .await
            .unwrap();
        assert_eq!(status, 403, "{} must be gated", path);
        assert_eq!(body, GENERIC_ERROR_BODY);
    }
    let (status, body) = stranger.post_raw("/library/rescan", "{}").await.unwrap();
    assert_eq!(status, 403);
    assert_eq!(body, GENERIC_ERROR_BODY);
    let (status, body) = stranger
        .post_raw(
            "/media/session-key",
            &serde_json::json!({"session_id": "abcd", "key_hex": nana_core::to_hex(&[2u8; 32])})
                .to_string(),
        )
        .await
        .unwrap();
    assert_eq!(status, 403);
    assert_eq!(body, GENERIC_ERROR_BODY);

    let device_keypair = DeviceKeypair::generate();
    harness
        .state
        .add_paired_device(&device_keypair.public_key_bytes())
        .unwrap();
    let device_session = stranger.handshake(&device_keypair).await.unwrap();
    let (status, body) = stranger
        .get_authed_raw("/library", &device_session.token)
        .await
        .unwrap();
    assert_eq!(status, 403, "device session without login must not list");
    assert_eq!(body, GENERIC_ERROR_BODY);
    let (status, _) = stranger
        .get_authed_raw(&format!("/media/{}/chunk/0", file_id), &device_session.token)
        .await
        .unwrap();
    assert_eq!(status, 403);
}

#[tokio::test]
async fn transcode_remux_and_full() {
    if !ffmpeg_available() {
        return;
    }
    let mut harness = setup("transcode", 64 * 1024 * 1024).await;
    gen_video(&harness.video_dir.join("remux.mkv"), "libx264", "aac", 5, "20");
    gen_video(&harness.video_dir.join("full.avi"), "mpeg4", "libmp3lame", 5, "0");
    if encoder_available("libx265") {
        gen_video(&harness.video_dir.join("hevc.mkv"), "libx265", "aac", 4, "28");
    }
    harness.client.library_rescan(&harness.session_a).await.unwrap();
    let library = harness.client.library_list(&harness.session_a).await.unwrap();
    let find = |title: &str| {
        library
            .entries
            .iter()
            .find(|entry| entry.title == title)
            .unwrap()
            .file_id
            .clone()
    };
    let session_id = harness.start_and_join().await;
    let media = harness.a.media_engine().unwrap();
    let key = harness.a.media_key().unwrap();

    for title in ["remux", "full"] {
        let file_id = find(title);
        let manifest = media.wait_ready(&file_id, 300).await.unwrap();
        assert_eq!(manifest.transcode_state, "ready", "{} must transcode", title);
        assert_eq!(manifest.stream_format, "mp4");
        assert_eq!(manifest.video_codec.as_deref(), Some("h264"));
        assert_eq!(manifest.audio_codec.as_deref(), Some("aac"));
        let mut served = Vec::new();
        for index in 0..manifest.chunk_count {
            served.extend_from_slice(&media.chunk_plaintext(&file_id, index).await.unwrap());
        }
        let on_disk = std::fs::read(
            harness
                .dir
                .join("cache")
                .join("transcoded")
                .join(format!("{}.mp4", file_id)),
        )
        .unwrap();
        assert_eq!(sha256_hex(&served), sha256_hex(&on_disk));
        let probe_path = harness.dir.join(format!("served-{}.mp4", title));
        std::fs::write(&probe_path, &served).unwrap();
        let probe = nana_host::library::probe_file(
            Path::new("ffprobe"),
            &probe_path,
        )
        .unwrap();
        assert_eq!(probe.video_codec.as_deref(), Some("h264"));
        assert_eq!(probe.audio_codec.as_deref(), Some("aac"));
        assert_eq!(
            decrypt_media_chunk(
                &key,
                &session_id,
                &file_id,
                0,
                &harness.client.media_chunk(&harness.session_a, &file_id, 0).await.unwrap()
            )
            .unwrap(),
            &served[..served.len().min(MEDIA_CHUNK_SIZE as usize)]
        );
    }

    if encoder_available("libx265") {
        let file_id = find("hevc");
        let manifest = media.wait_ready(&file_id, 300).await.unwrap();
        assert_eq!(manifest.transcode_state, "ready");
        assert_eq!(manifest.video_codec.as_deref(), Some("h264"));
    }
}

#[tokio::test]
async fn proxy_ranges_seek_and_token_guard() {
    if !ffmpeg_available() {
        return;
    }
    let mut harness = setup("proxy", 64 * 1024 * 1024).await;
    let movie_path = harness.video_dir.join("movie.mp4");
    gen_video(&movie_path, "libx264", "aac", 10, "14");
    let original = std::fs::read(&movie_path).unwrap();
    harness.client.library_rescan(&harness.session_a).await.unwrap();
    let library = harness.client.library_list(&harness.session_a).await.unwrap();
    let file_id = library.entries[0].file_id.clone();
    let item_id = harness
        .a
        .add_queue_item(
            ItemKind::Local {
                file_id: file_id.clone(),
            },
            "movie",
            library.entries[0].duration_ms,
        )
        .await;
    harness.pump().await;
    harness.start_and_join().await;
    harness.a.set_item(harness.t, Some(item_id), 0, false).await;
    harness.pump().await;

    let media = harness.b.media_engine().unwrap();
    let proxy = media.start_proxy().await.unwrap();
    let http = reqwest::Client::new();
    let url = proxy.url_for(&file_id);
    let total = original.len() as u64;

    let tail_start = total - 5000;
    let tail = http
        .get(&url)
        .header("Range", format!("bytes={}-", tail_start))
        .send()
        .await
        .unwrap();
    assert_eq!(tail.status().as_u16(), 206);
    assert_eq!(
        tail.headers().get("content-range").unwrap().to_str().unwrap(),
        format!("bytes {}-{}/{}", tail_start, total - 1, total)
    );
    assert_eq!(tail.bytes().await.unwrap().as_ref(), &original[tail_start as usize..]);

    let crossing_start = MEDIA_CHUNK_SIZE - 100;
    let crossing_end = MEDIA_CHUNK_SIZE + 100;
    let crossing = http
        .get(&url)
        .header("Range", format!("bytes={}-{}", crossing_start, crossing_end))
        .send()
        .await
        .unwrap();
    assert_eq!(crossing.status().as_u16(), 206);
    assert_eq!(
        crossing.bytes().await.unwrap().as_ref(),
        &original[crossing_start as usize..=crossing_end as usize]
    );

    let suffix = http
        .get(&url)
        .header("Range", "bytes=-1234")
        .send()
        .await
        .unwrap();
    assert_eq!(suffix.status().as_u16(), 206);
    assert_eq!(suffix.bytes().await.unwrap().as_ref(), &original[original.len() - 1234..]);

    let full = http.get(&url).send().await.unwrap();
    assert_eq!(full.status().as_u16(), 200);
    assert_eq!(sha256_hex(&full.bytes().await.unwrap()), sha256_hex(&original));

    let head = http.head(&url).send().await.unwrap();
    assert_eq!(head.status().as_u16(), 200);
    assert_eq!(
        head.headers().get("content-length").unwrap().to_str().unwrap(),
        total.to_string()
    );

    let wrong_token = format!(
        "http://127.0.0.1:{}/deadbeefdeadbeef/{}",
        proxy.port(),
        file_id
    );
    let rejected = http.get(&wrong_token).send().await.unwrap();
    assert_eq!(rejected.status().as_u16(), 404);
    let wrong_file = format!(
        "http://127.0.0.1:{}/{}/{}",
        proxy.port(),
        proxy.token(),
        nana_core::media::file_id_for("nope.mp4", 1, 1)
    );
    let missing = http.get(&wrong_file).send().await.unwrap();
    assert_eq!(missing.status().as_u16(), 404);
    proxy.stop();
}

#[tokio::test]
async fn cache_cap_lru_and_reuse() {
    if !ffmpeg_available() {
        return;
    }
    let cap = MEDIA_CHUNK_SIZE * 2 + 100_000;
    let mut harness = setup("cache", cap).await;
    let movie_path = harness.video_dir.join("movie.mp4");
    gen_video(&movie_path, "libx264", "aac", 20, "8");
    let original = std::fs::read(&movie_path).unwrap();
    assert!(original.len() as u64 > MEDIA_CHUNK_SIZE * 3);
    harness.client.library_rescan(&harness.session_a).await.unwrap();
    let library = harness.client.library_list(&harness.session_a).await.unwrap();
    let file_id = library.entries[0].file_id.clone();
    let item_id = harness
        .a
        .add_queue_item(
            ItemKind::Local {
                file_id: file_id.clone(),
            },
            "movie",
            library.entries[0].duration_ms,
        )
        .await;
    harness.pump().await;
    harness.start_and_join().await;
    harness.a.set_item(harness.t, Some(item_id), 0, false).await;
    harness.pump().await;

    let media = harness.b.media_engine().unwrap();
    media.chunk_plaintext(&file_id, 0).await.unwrap();
    media.chunk_plaintext(&file_id, 1).await.unwrap();
    let fetches_after_two = media.host_fetch_count();
    media.chunk_plaintext(&file_id, 0).await.unwrap();
    assert_eq!(
        media.host_fetch_count(),
        fetches_after_two,
        "cached chunk must not refetch from host"
    );
    media.chunk_plaintext(&file_id, 2).await.unwrap();
    assert!(media.cache_total_bytes() <= cap + MEDIA_CHUNK_SIZE);
    assert!(media.cache_contains(&file_id, 0), "recently used chunk survives");
    assert!(!media.cache_contains(&file_id, 1), "least recently used chunk evicted");
    assert!(media.cache_contains(&file_id, 2));
    let fetches_before = media.host_fetch_count();
    let again = media.chunk_plaintext(&file_id, 1).await.unwrap();
    assert!(media.host_fetch_count() > fetches_before);
    assert_eq!(
        again,
        &original[MEDIA_CHUNK_SIZE as usize..(MEDIA_CHUNK_SIZE as usize * 2).min(original.len())]
    );
}

#[tokio::test]
async fn e2e_resume_and_mid_join_proxy() {
    if !ffmpeg_available() {
        return;
    }
    let mut harness = setup("e2e", 64 * 1024 * 1024).await;
    let movie_path = harness.video_dir.join("movie.mp4");
    gen_video(&movie_path, "libx264", "aac", 12, "14");
    let original = std::fs::read(&movie_path).unwrap();
    harness.client.library_rescan(&harness.session_a).await.unwrap();
    let library = harness.client.library_list(&harness.session_a).await.unwrap();
    let entry = library.entries[0].clone();
    let file_id = entry.file_id.clone();
    let duration_ms = entry.duration_ms.unwrap();
    let item_id = harness
        .a
        .add_queue_item(
            ItemKind::Local {
                file_id: file_id.clone(),
            },
            "movie",
            entry.duration_ms,
        )
        .await;
    harness.pump().await;

    harness.a.start_session(harness.t).await.unwrap();
    harness.pump().await;
    harness
        .a
        .set_item(harness.t, Some(item_id.clone()), 4_000, false)
        .await;
    harness.pump().await;
    assert!(harness.b.invited_session().is_some());
    harness.b.join_session(harness.t).await.unwrap();
    harness.pump().await;

    let shared_b = harness.b.shared_position(harness.t).unwrap();
    assert_eq!(shared_b, 4_000, "joiner must land on the shared position");
    assert_eq!(harness.b.current_local_file().as_deref(), Some(file_id.as_str()));

    let media_b = harness.b.media_engine().unwrap();
    let manifest = media_b.wait_ready(&file_id, 100).await.unwrap();
    let offset = manifest.total_size * 4_000 / duration_ms as u64;
    let chunk_at_resume = offset / MEDIA_CHUNK_SIZE;
    assert!(
        media_b.cache_contains(&file_id, chunk_at_resume),
        "resume chunk must be prefetched"
    );
    let proxy = media_b.start_proxy().await.unwrap();
    let http = reqwest::Client::new();
    let response = http
        .get(proxy.url_for(&file_id))
        .header("Range", format!("bytes={}-{}", offset, offset + 999))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 206);
    assert_eq!(
        response.bytes().await.unwrap().as_ref(),
        &original[offset as usize..offset as usize + 1000]
    );
    proxy.stop();

    harness.a.pause(harness.t, 6_500).await;
    harness.pump().await;
    harness.a.end_session(harness.t).await;
    harness.pump().await;
    assert_eq!(harness.b.resume_position(&item_id), Some(6_500));

    harness.a.start_session(harness.t).await.unwrap();
    let shared_a = harness.a.shared_position(harness.t).unwrap();
    assert_eq!(shared_a, 6_500, "new session must resume from saved position");
}

#[tokio::test]
async fn library_add_copy_move_and_rejections() {
    if !ffmpeg_available() {
        return;
    }
    let harness = setup("add", 64 * 1024 * 1024).await;
    let outside = harness.dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let source = outside.join("picked.mp4");
    gen_video(&source, "libx264", "aac", 3, "24");

    let added = harness
        .client
        .library_add(&harness.session_a, &source.to_string_lossy(), false)
        .await
        .unwrap();
    assert!(source.exists(), "copy must keep the source");
    assert!(harness.video_dir.join("picked.mp4").exists());
    let library = harness.client.library_list(&harness.session_a).await.unwrap();
    assert!(library.entries.iter().any(|entry| entry.file_id == added.file_id));

    let duplicate = harness
        .client
        .library_add(&harness.session_a, &source.to_string_lossy(), false)
        .await;
    assert!(duplicate.is_err(), "existing destination must be rejected");

    let second = outside.join("moved.mkv");
    gen_video(&second, "libx264", "aac", 3, "24");
    harness
        .client
        .library_add(&harness.session_a, &second.to_string_lossy(), true)
        .await
        .unwrap();
    assert!(!second.exists(), "move must remove the source");
    assert!(harness.video_dir.join("moved.mkv").exists());

    let missing = harness
        .client
        .library_add(
            &harness.session_a,
            &outside.join("ghost.mp4").to_string_lossy(),
            false,
        )
        .await;
    assert!(missing.is_err());
    let text_file = outside.join("note.txt");
    std::fs::write(&text_file, b"hello").unwrap();
    let wrong_type = harness
        .client
        .library_add(&harness.session_a, &text_file.to_string_lossy(), false)
        .await;
    assert!(wrong_type.is_err());
    let traversal = harness
        .client
        .post_authed_raw(
            "/library/add",
            Some(&harness.session_a.token),
            &serde_json::to_string(&LibraryAddRequest {
                source_path: harness
                    .video_dir
                    .join("picked.mp4")
                    .to_string_lossy()
                    .to_string(),
                move_file: true,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(traversal.0, 403);
    assert_eq!(traversal.1, GENERIC_ERROR_BODY);
}
