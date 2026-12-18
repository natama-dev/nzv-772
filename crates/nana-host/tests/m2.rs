use nana_client::{
    engine::{ChatKind, EngineEvent, SyncEngine},
    sync::{Correction, LocalPlayer},
    AccountSession, DeviceKeypair, NanaClient,
};
use nana_core::{media::file_id_for, sync::ItemKind, GENERIC_ERROR_BODY};
use nana_host::{build_router, HostConfig, HostState};
use std::{net::SocketAddr, path::PathBuf, sync::Arc};

fn test_config() -> HostConfig {
    HostConfig {
        rate_limit_max: 100_000,
        global_rate_limit_max: 1_000_000,
        ..HostConfig::default()
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nana-m2-{}-{}-{}",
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

struct VPlayer {
    item_id: Option<String>,
    position_ms: i64,
    playing: bool,
    rate_milli: u32,
    buffering: bool,
}

impl VPlayer {
    fn new() -> Self {
        Self {
            item_id: None,
            position_ms: 0,
            playing: false,
            rate_milli: 1000,
            buffering: false,
        }
    }

    fn advance(&mut self, dt_ms: i64) {
        if self.playing && !self.buffering {
            self.position_ms += dt_ms * self.rate_milli as i64 / 1000;
        }
    }

    fn local(&self) -> LocalPlayer {
        LocalPlayer {
            item_id: self.item_id.clone(),
            position_ms: self.position_ms,
            playing: self.playing,
            rate_milli: self.rate_milli,
            buffering: self.buffering,
        }
    }

    fn apply(&mut self, correction: Correction) {
        match correction {
            Correction::None => {}
            Correction::RateAdjust(rate) => self.rate_milli = rate,
            Correction::SeekTo(position) => self.position_ms = position,
            Correction::Play(position) => {
                self.position_ms = position;
                self.playing = true;
            }
            Correction::Pause(position) => {
                self.position_ms = position;
                self.playing = false;
            }
            Correction::LoadItem {
                item_id,
                position_ms,
                playing,
            } => {
                self.item_id = item_id;
                self.position_ms = position_ms;
                self.playing = playing;
            }
        }
    }
}

struct Harness {
    #[allow(dead_code)]
    state: Arc<HostState>,
    base_url: String,
    a: SyncEngine,
    b: SyncEngine,
    session_a: AccountSession,
    session_b: AccountSession,
    player_a: VPlayer,
    player_b: VPlayer,
    t0: i64,
    t: i64,
    dir: PathBuf,
    host_db: Option<PathBuf>,
}

const SKEW_B: i64 = 2_000;

impl Harness {
    fn local_a(&self) -> i64 {
        self.t0 + self.t
    }

    fn local_b(&self) -> i64 {
        self.t0 + self.t + SKEW_B
    }

    async fn pump(&mut self) -> (Vec<EngineEvent>, Vec<EngineEvent>) {
        let mut events_a = Vec::new();
        let mut events_b = Vec::new();
        for _ in 0..8 {
            let local_a = self.local_a();
            let local_b = self.local_b();
            let got_a = self.a.poll(local_a).await.unwrap();
            let got_b = self.b.poll(local_b).await.unwrap();
            let quiet = got_a.is_empty() && got_b.is_empty();
            events_a.extend(got_a);
            events_b.extend(got_b);
            if quiet {
                break;
            }
        }
        (events_a, events_b)
    }

    fn sync_players(&mut self) {
        let local_a = self.local_a();
        let correction_a = self.a.correction(&self.player_a.local(), local_a);
        self.player_a.apply(correction_a);
        let local_b = self.local_b();
        let correction_b = self.b.correction(&self.player_b.local(), local_b);
        self.player_b.apply(correction_b);
    }

    async fn step(&mut self, dt_ms: i64) {
        self.t += dt_ms;
        self.player_a.advance(dt_ms);
        self.player_b.advance(dt_ms);
        self.pump().await;
        self.sync_players();
    }

    async fn start_and_join(&mut self) {
        let local_a = self.local_a();
        self.a.start_session(local_a).await.unwrap();
        let (_events_a, events_b) = self.pump().await;
        assert!(
            events_b
                .iter()
                .any(|event| matches!(event, EngineEvent::Invite { .. })),
            "partner must receive an invite"
        );
        let local_b = self.local_b();
        self.b.join_session(local_b).await.unwrap();
        let (events_a, _events_b) = self.pump().await;
        assert!(
            events_a
                .iter()
                .any(|event| matches!(event, EngineEvent::Joined { .. })),
            "inviter must see the join"
        );
        assert!(self.a.in_session() && self.b.in_session());
    }
}

async fn setup(tag: &str, config: HostConfig, file_host_db: bool) -> Harness {
    let dir = temp_dir(tag);
    let (state, host_db) = if file_host_db {
        let path = dir.join("host.db");
        (
            Arc::new(HostState::open(&path.to_string_lossy(), config).unwrap()),
            Some(path),
        )
    } else {
        (Arc::new(HostState::in_memory(config).unwrap()), None)
    };
    let (client, base_url) = serve(state.clone()).await;
    let session_a = pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let session_b =
        pair_and_login(&client, &state, "pudding", "correct-horse-2", "Pudding").await;
    let mut a = SyncEngine::open(
        NanaClient::new(&base_url),
        session_a.clone(),
        &dir.join("a.db").to_string_lossy(),
    )
    .unwrap();
    let mut b = SyncEngine::open(
        NanaClient::new(&base_url),
        session_b.clone(),
        &dir.join("b.db").to_string_lossy(),
    )
    .unwrap();
    b.upload_key_package().await.unwrap();
    a.establish_group().await.unwrap();
    let t0 = client.time(&session_a).await.unwrap().host_unix_ms;
    a.set_clock_offset_ms(0);
    b.set_clock_offset_ms(-SKEW_B);
    let mut harness = Harness {
        state,
        base_url,
        a,
        b,
        session_a,
        session_b,
        player_a: VPlayer::new(),
        player_b: VPlayer::new(),
        t0,
        t: 0,
        dir,
        host_db,
    };
    harness.pump().await;
    assert!(harness.a.has_group() && harness.b.has_group());
    harness
}

fn generic() -> (u16, String) {
    (403, GENERIC_ERROR_BODY.to_string())
}

#[tokio::test]
async fn play_pause_seek_reflected_on_partner() {
    let mut h = setup("play", test_config(), false).await;
    let item = h
        .a
        .add_queue_item(
            ItemKind::Local {
                file_id: file_id_for("movie-1.mp4", 1, 1),
            },
            "Movie One",
            Some(7_200_000),
        )
        .await;
    h.pump().await;
    h.start_and_join().await;
    let local_a = h.local_a();
    h.a.set_item(local_a, Some(item.clone()), 0, true).await;
    h.player_a.item_id = Some(item.clone());
    h.player_a.playing = true;
    h.pump().await;
    h.sync_players();
    assert_eq!(h.player_b.item_id.as_deref(), Some(item.as_str()));
    assert!(h.player_b.playing);
    h.step(2_000).await;
    assert!(
        (h.player_a.position_ms - h.player_b.position_ms).abs() < 300,
        "positions diverged: a={} b={}",
        h.player_a.position_ms,
        h.player_b.position_ms
    );
    let pause_position = h.player_a.position_ms;
    let local_a = h.local_a();
    h.a.pause(local_a, pause_position).await;
    h.player_a.playing = false;
    h.pump().await;
    h.sync_players();
    assert!(!h.player_b.playing);
    assert_eq!(h.player_b.position_ms, pause_position);
    let local_a = h.local_a();
    h.a.seek(local_a, 600_000).await;
    h.player_a.position_ms = 600_000;
    h.pump().await;
    h.sync_players();
    assert_eq!(h.player_b.position_ms, 600_000);
    let local_b = h.local_b();
    h.b.play(local_b, 600_000).await;
    h.player_b.playing = true;
    h.pump().await;
    h.sync_players();
    assert!(h.player_a.playing);
    h.step(1_000).await;
    assert!((h.player_a.position_ms - h.player_b.position_ms).abs() < 300);
}

#[tokio::test]
async fn drift_correction_and_clock_skew_compensation() {
    let mut h = setup("drift", test_config(), false).await;
    let item = h
        .a
        .add_queue_item(
            ItemKind::Youtube {
                video_id: "abc123XYZ09".to_string(),
                channel_title: "Channel".to_string(),
                thumbnail_url: String::new(),
                embeddable: true,
                region_blocked: false,
                is_live: false,
            },
            "Clip",
            Some(300_000),
        )
        .await;
    h.pump().await;
    h.start_and_join().await;
    let local_a = h.local_a();
    h.a.set_item(local_a, Some(item.clone()), 0, true).await;
    h.player_a.item_id = Some(item.clone());
    h.player_a.playing = true;
    h.pump().await;
    h.sync_players();
    for _ in 0..6 {
        h.step(500).await;
    }
    assert!(
        (h.player_a.position_ms - h.player_b.position_ms).abs() < 300,
        "skewed clock not compensated: a={} b={}",
        h.player_a.position_ms,
        h.player_b.position_ms
    );
    h.player_b.position_ms += 800;
    let local_b = h.local_b();
    let correction = h.b.correction(&h.player_b.local(), local_b);
    assert!(
        matches!(correction, Correction::RateAdjust(rate) if rate < 1000),
        "800ms drift must slow the ahead player, got {:?}",
        correction
    );
    let mut previous_drift = (h.player_a.position_ms - h.player_b.position_ms).abs();
    for _ in 0..90 {
        h.step(500).await;
        let drift = (h.player_a.position_ms - h.player_b.position_ms).abs();
        assert!(
            drift <= previous_drift,
            "drift grew from {} to {}",
            previous_drift,
            drift
        );
        previous_drift = drift;
    }
    assert!(
        (h.player_a.position_ms - h.player_b.position_ms).abs() < 300,
        "rate correction did not converge: a={} b={}",
        h.player_a.position_ms,
        h.player_b.position_ms
    );
    h.player_b.position_ms += 3_000;
    let local_b = h.local_b();
    let correction = h.b.correction(&h.player_b.local(), local_b);
    assert!(
        matches!(correction, Correction::SeekTo(_)),
        "3s drift must hard seek, got {:?}",
        correction
    );
    h.player_b.apply(correction);
    assert!((h.player_a.position_ms - h.player_b.position_ms).abs() < 300);
    h.player_b.position_ms += 200;
    let local_b = h.local_b();
    let correction = h.b.correction(&h.player_b.local(), local_b);
    assert_eq!(correction, Correction::None);
}

#[tokio::test]
async fn buffering_partner_catches_up_without_pausing_other() {
    let mut h = setup("buffer", test_config(), false).await;
    let item = h
        .a
        .add_queue_item(
            ItemKind::Local {
                file_id: file_id_for("movie-1.mp4", 1, 1),
            },
            "Movie One",
            Some(7_200_000),
        )
        .await;
    h.pump().await;
    h.start_and_join().await;
    let local_a = h.local_a();
    h.a.set_item(local_a, Some(item.clone()), 0, true).await;
    h.player_a.item_id = Some(item.clone());
    h.player_a.playing = true;
    h.pump().await;
    h.sync_players();
    h.step(1_000).await;
    h.player_b.buffering = true;
    let frozen = h.player_b.position_ms;
    for _ in 0..5 {
        h.step(1_000).await;
        assert!(h.player_a.playing, "partner must never pause for buffering");
        assert_eq!(h.player_b.position_ms, frozen);
    }
    assert!(h.player_a.position_ms >= frozen + 5_000);
    h.player_b.buffering = false;
    h.sync_players();
    assert!(
        (h.player_a.position_ms - h.player_b.position_ms).abs() < 300,
        "buffering partner did not catch up: a={} b={}",
        h.player_a.position_ms,
        h.player_b.position_ms
    );
}

#[tokio::test]
async fn queue_replicates_and_cross_removes_converge() {
    let mut h = setup("queue", test_config(), false).await;
    let x = h
        .a
        .add_queue_item(
            ItemKind::Local {
                file_id: file_id_for("x.mp4", 1, 1),
            },
            "X",
            None,
        )
        .await;
    let y = h
        .a
        .add_queue_item(
            ItemKind::Local {
                file_id: file_id_for("y.mp4", 1, 1),
            },
            "Y",
            None,
        )
        .await;
    let z = h
        .b
        .add_queue_item(
            ItemKind::Youtube {
                video_id: "z9000000001".to_string(),
                channel_title: "Channel".to_string(),
                thumbnail_url: String::new(),
                embeddable: true,
                region_blocked: false,
                is_live: false,
            },
            "Z",
            None,
        )
        .await;
    h.pump().await;
    assert_eq!(h.a.queue().ordered_ids(), h.b.queue().ordered_ids());
    assert_eq!(h.a.queue().len(), 3);
    h.b.remove_queue_item(&x).await;
    h.a.remove_queue_item(&z).await;
    h.pump().await;
    assert_eq!(h.a.queue().ordered_ids(), vec![y.clone()]);
    assert_eq!(h.b.queue().ordered_ids(), vec![y.clone()]);
    let w = h
        .b
        .add_queue_item(
            ItemKind::Local {
                file_id: file_id_for("w.mp4", 1, 1),
            },
            "W",
            None,
        )
        .await;
    h.pump().await;
    h.b.move_queue_item(&w, 0).await;
    h.pump().await;
    assert_eq!(h.a.queue().ordered_ids(), vec![w.clone(), y.clone()]);
    assert_eq!(h.a.queue().ordered_ids(), h.b.queue().ordered_ids());
}

#[tokio::test]
async fn skip_requires_partner_approval_and_expires() {
    let mut h = setup("skip", test_config(), false).await;
    let mut items = Vec::new();
    for name in ["one", "two", "three"] {
        items.push(
            h.a.add_queue_item(
                ItemKind::Local {
                    file_id: file_id_for(&format!("{}.mp4", name), 1, 1),
                },
                name,
                Some(600_000),
            )
            .await,
        );
    }
    h.pump().await;
    h.start_and_join().await;
    let local_a = h.local_a();
    h.a.set_item(local_a, Some(items[0].clone()), 0, true).await;
    h.pump().await;
    let local_a = h.local_a();
    let request = h.a.request_skip(local_a).await;
    assert!(request.is_some());
    let (_events_a, events_b) = h.pump().await;
    assert!(events_b
        .iter()
        .any(|event| matches!(event, EngineEvent::SkipRequested { .. })));
    let local_b = h.local_b();
    assert!(h.b.approve_skip(local_b).await);
    let (events_a, _events_b) = h.pump().await;
    assert!(events_a
        .iter()
        .any(|event| matches!(event, EngineEvent::SkipAdvanced)));
    assert_eq!(
        h.a.shared().and_then(|s| s.item_id.clone()),
        Some(items[1].clone())
    );
    assert_eq!(
        h.b.shared().and_then(|s| s.item_id.clone()),
        Some(items[1].clone())
    );
    let local_b = h.local_b();
    assert!(!h.b.approve_skip(local_b).await);
    let local_a = h.local_a();
    assert!(h.a.request_skip(local_a).await.is_some());
    h.pump().await;
    assert!(h.b.decline_skip().await);
    let (events_a, _events_b) = h.pump().await;
    assert!(events_a
        .iter()
        .any(|event| matches!(event, EngineEvent::SkipDeclined)));
    assert_eq!(
        h.a.shared().and_then(|s| s.item_id.clone()),
        Some(items[1].clone())
    );
    let local_a = h.local_a();
    assert!(h.a.request_skip(local_a).await.is_some());
    h.pump().await;
    h.t += 31_000;
    let local_b = h.local_b();
    assert!(!h.b.approve_skip(local_b).await);
    h.pump().await;
    assert_eq!(
        h.a.shared().and_then(|s| s.item_id.clone()),
        Some(items[1].clone())
    );
    assert_eq!(
        h.b.shared().and_then(|s| s.item_id.clone()),
        Some(items[1].clone())
    );
}

#[tokio::test]
async fn session_lifecycle_keys_and_resume() {
    let mut h = setup("session", test_config(), false).await;
    let item = h
        .a
        .add_queue_item(
            ItemKind::Local {
                file_id: file_id_for("movie-1.mp4", 1, 1),
            },
            "Movie One",
            Some(7_200_000),
        )
        .await;
    h.pump().await;
    h.start_and_join().await;
    let key_a = h.a.session_key().unwrap().to_vec();
    let key_b = h.b.session_key().unwrap().to_vec();
    assert_eq!(key_a, key_b);
    let local_a = h.local_a();
    h.a.set_item(local_a, Some(item.clone()), 754_000, false)
        .await;
    h.pump().await;
    let local_b = h.local_b();
    h.b.end_session(local_b).await;
    let (events_a, _events_b) = h.pump().await;
    assert!(events_a
        .iter()
        .any(|event| matches!(event, EngineEvent::Ended { .. })));
    assert!(!h.a.in_session() && !h.b.in_session());
    assert!(h.a.session_key().is_none() && h.b.session_key().is_none());
    assert_eq!(h.a.resume_position(&item), Some(754_000));
    assert_eq!(h.b.resume_position(&item), Some(754_000));
    h.start_and_join().await;
    let key_a2 = h.a.session_key().unwrap().to_vec();
    assert_ne!(key_a, key_a2);
    h.pump().await;
    h.sync_players();
    assert_eq!(h.player_b.item_id.as_deref(), Some(item.as_str()));
    assert_eq!(h.player_b.position_ms, 754_000);
}

#[tokio::test]
async fn reactions_heartbeats_and_presence() {
    let config = HostConfig {
        presence_window_secs: 1,
        ..test_config()
    };
    let mut h = setup("presence", config, false).await;
    h.a.react("🥰").await;
    let (_events_a, events_b) = h.pump().await;
    assert!(events_b.iter().any(|event| matches!(
        event,
        EngineEvent::Reaction { emote, .. } if emote == "🥰"
    )));
    let local_b = h.local_b();
    h.b.heartbeat(local_b).await;
    let (events_a, _events_b) = h.pump().await;
    assert!(events_a
        .iter()
        .any(|event| matches!(event, EngineEvent::PresenceHeartbeat { .. })));
    assert!(h.a.partner_last_heartbeat_ms().is_some());
    let presence = h.a.presence().await.unwrap();
    assert!(presence.partner_online);
    tokio::time::sleep(std::time::Duration::from_millis(1_300)).await;
    let presence = h.a.presence().await.unwrap();
    assert!(!presence.partner_online);
    assert!(presence.partner_last_seen_ms > 0);
}

#[tokio::test]
async fn chat_text_voice_roundtrip_and_host_blindness() {
    let mut h = setup("chat", test_config(), true).await;
    h.a.send_chat("halo ayang, mulai ya", h.local_a()).await;
    let (_events_a, events_b) = h.pump().await;
    assert!(events_b.iter().any(|event| matches!(
        event,
        EngineEvent::ChatText { text, .. } if text == "halo ayang, mulai ya"
    )));
    let marker: &[u8] = b"VOICE-AUDIO-MARKER-nana-imut-m2";
    let mut audio = marker.to_vec();
    audio.extend_from_slice(&[7u8; 4096]);
    h.b.send_voice(&audio, 4_200, h.local_b()).await.unwrap();
    let (events_a, _events_b) = h.pump().await;
    assert!(events_a
        .iter()
        .any(|event| matches!(event, EngineEvent::ChatVoice { duration_ms: 4_200, .. })));
    let received = h.a.chat().iter().find_map(|message| match &message.kind {
        ChatKind::Voice { audio, .. } => Some(audio.clone()),
        _ => None,
    });
    assert_eq!(received.as_deref(), Some(audio.as_slice()));
    let db_bytes = std::fs::read(h.host_db.as_ref().unwrap()).unwrap();
    assert!(
        !db_bytes.windows(marker.len()).any(|w| w == marker),
        "voice plaintext leaked into host database"
    );
    assert!(
        !db_bytes
            .windows("halo ayang".len())
            .any(|w| w == b"halo ayang"),
        "chat plaintext leaked into host database"
    );
}

#[tokio::test]
async fn outbox_queues_while_host_unreachable_then_flushes_in_order() {
    let mut h = setup("outbox", test_config(), false).await;
    h.a.set_base_url("http://127.0.0.1:9");
    for text in ["satu", "dua", "tiga"] {
        h.a.send_chat(text, h.local_a()).await;
    }
    assert_eq!(h.a.outbox_len(), 3);
    let local_b = h.local_b();
    h.b.poll(local_b).await.unwrap();
    assert!(h.b.chat().is_empty());
    let good = h.base_url.clone();
    h.a.set_base_url(&good);
    h.a.flush_outbox().await;
    assert_eq!(h.a.outbox_len(), 0);
    h.pump().await;
    let texts: Vec<String> = h
        .b
        .chat()
        .iter()
        .filter_map(|message| match &message.kind {
            ChatKind::Text(text) => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["satu", "dua", "tiga"]);
}

#[tokio::test]
async fn ack_redelivery_and_wrong_account_ack() {
    let state = Arc::new(HostState::in_memory(test_config()).unwrap());
    let (client, _base) = serve(state.clone()).await;
    let session_a = pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let session_b =
        pair_and_login(&client, &state, "pudding", "correct-horse-2", "Pudding").await;
    client
        .mls_send(&session_a, "application", b"cipher-bytes-1")
        .await
        .unwrap();
    let first = client.mls_inbox(&session_b).await.unwrap();
    assert_eq!(first.messages.len(), 1);
    let second = client.mls_inbox(&session_b).await.unwrap();
    assert_eq!(second.messages.len(), 1);
    assert_eq!(first.messages[0].id, second.messages[0].id);
    client
        .mls_ack(&session_a, &[first.messages[0].id])
        .await
        .unwrap();
    let third = client.mls_inbox(&session_b).await.unwrap();
    assert_eq!(third.messages.len(), 1);
    client
        .mls_ack(&session_b, &[first.messages[0].id])
        .await
        .unwrap();
    let fourth = client.mls_inbox(&session_b).await.unwrap();
    assert!(fourth.messages.is_empty());
}

#[tokio::test]
async fn blob_relay_recipient_only_and_capped() {
    let state = Arc::new(HostState::in_memory(test_config()).unwrap());
    let (client, _base) = serve(state.clone()).await;
    let session_a = pair_and_login(&client, &state, "mochi", "correct-horse-1", "Mochi").await;
    let session_b =
        pair_and_login(&client, &state, "pudding", "correct-horse-2", "Pudding").await;
    let blob_id = "0123456789abcdef0123456789abcdef";
    client
        .upload_blob(&session_a, blob_id, b"ciphertext-bytes")
        .await
        .unwrap();
    let downloaded = client.download_blob(&session_b, blob_id).await.unwrap();
    assert_eq!(downloaded, b"ciphertext-bytes");
    assert!(client.download_blob(&session_a, blob_id).await.is_err());
    assert!(client
        .upload_blob(&session_a, blob_id, b"duplicate")
        .await
        .is_err());
    assert!(client
        .upload_blob(&session_a, "not-hex", b"bytes")
        .await
        .is_err());
    let oversized = vec![0u8; 8 * 1024 * 1024 + 1];
    assert!(client
        .upload_blob(&session_a, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", &oversized)
        .await
        .is_err());
    let forged = nana_core::to_hex(&[7u8; 32]);
    let result = client
        .get_authed_raw(&format!("/blob/{}", blob_id), &forged)
        .await
        .unwrap();
    assert_eq!(result, generic());
    assert!(client.delete_blob(&session_a, blob_id).await.is_err());
    client.delete_blob(&session_b, blob_id).await.unwrap();
    assert!(client.download_blob(&session_b, blob_id).await.is_err());
    assert!(client.delete_blob(&session_b, blob_id).await.is_err());
}

#[tokio::test]
async fn engine_restart_keeps_group_chat_and_sync() {
    let mut h = setup("restart", test_config(), false).await;
    h.a.send_chat("sebelum restart", h.local_a()).await;
    h.pump().await;
    assert_eq!(h.b.chat().len(), 1);
    let session_b = h.session_b.clone();
    let base = h.base_url.clone();
    let db_path = h.dir.join("b.db").to_string_lossy().to_string();
    let mut b = SyncEngine::open(NanaClient::new(&base), session_b, &db_path).unwrap();
    b.set_clock_offset_ms(-SKEW_B);
    assert!(b.has_group());
    assert_eq!(b.chat().len(), 1);
    h.b = b;
    h.a.send_chat("sesudah restart", h.local_a()).await;
    h.pump().await;
    assert_eq!(h.b.chat().len(), 2);
    h.b.send_chat("balasan sesudah restart", h.local_b()).await;
    h.pump().await;
    assert_eq!(h.a.chat().len(), 3);
}

#[tokio::test]
async fn profile_syncs_via_mls_only() {
    let mut h = setup("profile", test_config(), true).await;
    let avatar_marker: &[u8] = b"AVATAR-MARKER-BYTES";
    let mut avatar = avatar_marker.to_vec();
    avatar.extend_from_slice(&[3u8; 128]);
    h.a.update_profile("MarkerNameXYZ", &avatar).await.unwrap();
    let (_events_a, events_b) = h.pump().await;
    assert!(events_b
        .iter()
        .any(|event| matches!(event, EngineEvent::ProfileUpdated { .. })));
    let partner = h.b.partner_profile().unwrap();
    assert_eq!(partner.display_name, "MarkerNameXYZ");
    assert_eq!(partner.avatar, avatar);
    let db_bytes = std::fs::read(h.host_db.as_ref().unwrap()).unwrap();
    assert!(
        !db_bytes
            .windows("MarkerNameXYZ".len())
            .any(|w| w == b"MarkerNameXYZ"),
        "MLS profile name leaked into host database"
    );
    assert!(
        !db_bytes
            .windows(avatar_marker.len())
            .any(|w| w == avatar_marker),
        "MLS avatar leaked into host database"
    );
    let client = NanaClient::new(&h.base_url);
    let host_profile = client.profile(&h.session_a).await.unwrap();
    assert_eq!(host_profile.own.display_name, "Mochi");
    let big_avatar = vec![7u8; 300_000];
    h.a.update_profile("BigAvatarName", &big_avatar)
        .await
        .unwrap();
    h.pump().await;
    let partner = h.b.partner_profile().unwrap();
    assert_eq!(partner.display_name, "BigAvatarName");
    assert_eq!(partner.avatar.len(), 300_000);
}

#[tokio::test]
async fn simultaneous_session_starts_converge_to_one() {
    let mut h = setup("simul", test_config(), false).await;
    let item = h
        .a
        .add_queue_item(
            ItemKind::Local {
                file_id: file_id_for("movie-1.mp4", 1, 1),
            },
            "Movie One",
            Some(600_000),
        )
        .await;
    h.pump().await;
    let local_a = h.local_a();
    h.a.start_session(local_a).await.unwrap();
    let local_b = h.local_b();
    h.b.start_session(local_b).await.unwrap();
    h.pump().await;
    let a_invited = h.a.invited_session().is_some();
    let b_invited = h.b.invited_session().is_some();
    assert!(
        a_invited ^ b_invited,
        "exactly one side must yield: a_invited={} b_invited={}",
        a_invited,
        b_invited
    );
    if a_invited {
        let local_a = h.local_a();
        h.a.join_session(local_a).await.unwrap();
    } else {
        let local_b = h.local_b();
        h.b.join_session(local_b).await.unwrap();
    }
    h.pump().await;
    assert!(h.a.in_session() && h.b.in_session());
    assert_eq!(h.a.session_key(), h.b.session_key());
    let local_a = h.local_a();
    h.a.set_item(local_a, Some(item.clone()), 1_000, true).await;
    h.pump().await;
    assert_eq!(
        h.b.shared().and_then(|s| s.item_id.clone()),
        Some(item.clone())
    );
}

#[tokio::test]
async fn joiner_receives_current_playback_on_join() {
    let mut h = setup("joinplay", test_config(), false).await;
    let item = h
        .a
        .add_queue_item(
            ItemKind::Local {
                file_id: file_id_for("movie-1.mp4", 1, 1),
            },
            "Movie One",
            Some(600_000),
        )
        .await;
    h.pump().await;
    let local_a = h.local_a();
    h.a.start_session(local_a).await.unwrap();
    h.pump().await;
    let local_a = h.local_a();
    h.a.set_item(local_a, Some(item.clone()), 5_000, true).await;
    h.pump().await;
    assert!(h.b.shared().is_none() || h.b.shared().unwrap().position_ms != 5_000);
    let local_b = h.local_b();
    h.b.join_session(local_b).await.unwrap();
    h.pump().await;
    let shared = h.b.shared().unwrap();
    assert_eq!(shared.item_id.as_deref(), Some(item.as_str()));
    assert!(shared.playing);
    h.sync_players();
    assert_eq!(h.player_b.item_id.as_deref(), Some(item.as_str()));
    assert!(h.player_b.playing);
    assert!((h.player_b.position_ms - 5_000).abs() < 300);
}

#[tokio::test]
async fn time_endpoint_and_clock_sync() {
    let mut h = setup("time", test_config(), false).await;
    let offset = h.a.sync_clock().await.unwrap();
    assert!(offset.abs() < 1_000, "offset {} too large", offset);
    let forged = nana_core::to_hex(&[7u8; 32]);
    let result = h
        .a
        .client()
        .get_authed_raw("/time", &forged)
        .await
        .unwrap();
    assert_eq!(result, generic());
    let result = h
        .a
        .client()
        .get_authed_raw("/presence", &forged)
        .await
        .unwrap();
    assert_eq!(result, generic());
    let result = h
        .a
        .client()
        .post_authed_raw(
            "/mls/ack",
            Some(&forged),
            &serde_json::json!({"ids": [1]}).to_string(),
        )
        .await
        .unwrap();
    assert_eq!(result, generic());
}
