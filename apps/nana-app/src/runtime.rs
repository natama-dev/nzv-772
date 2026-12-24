use crate::bridge::{self, BridgeEvent};
use crate::config::{self, AppConfig};
use crate::logbuf;
use crate::logic::server_change::{server_base_url, ConnectionTest};
use crate::logic::watch_logic::{skip_dialog, SkipDialog};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use nana_client::engine::{ChatKind, EngineEvent, SyncEngine};
use nana_client::media::{MediaEngine, MediaProxy, DEFAULT_CACHE_CAP_BYTES};
use nana_client::sync::{Correction, LocalPlayer};
use nana_client::youtube::{
    PlayerEvent, PlayerState, YoutubeAdapter, YoutubePlayer, DEFAULT_RATES_MILLI,
};
use nana_client::{AccountSession, ClientError, DeviceKeypair, NanaClient};
use nana_core::media::LibraryEntry;
use nana_core::sync::ItemKind;
use nana_core::youtube::YoutubeVideo;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

pub const APP_VERSION: &str = "1.0.2";
pub const NOTIF_CHAT: i32 = 1001;
pub const NOTIF_INVITE: i32 = 1002;
pub const NOTIF_PARTNER: i32 = 1003;

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

pub fn now_secs() -> i64 {
    now_ms() / 1000
}

#[derive(Debug, Clone, PartialEq)]
pub enum YtCommand {
    Load { video_id: String, start_ms: i64 },
    Play,
    Pause,
    Seek(i64),
    SetRate(u32),
    SetQuality(String),
    SetVolume(u32),
    SetMuted(bool),
}

#[derive(Debug, Clone)]
pub struct YtShared {
    pub commands: Vec<YtCommand>,
    pub state: PlayerState,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub rate_milli: u32,
    pub events: Vec<PlayerEvent>,
    pub qualities: Vec<String>,
    pub current_quality: String,
    pub loaded_video_id: String,
}

impl Default for YtShared {
    fn default() -> Self {
        Self {
            commands: Vec::new(),
            state: PlayerState::Idle,
            position_ms: 0,
            duration_ms: 0,
            rate_milli: 1000,
            events: Vec::new(),
            qualities: Vec::new(),
            current_quality: String::new(),
            loaded_video_id: String::new(),
        }
    }
}

pub struct JsYoutubePlayer {
    shared: Arc<Mutex<YtShared>>,
    rates: Vec<u32>,
}

impl JsYoutubePlayer {
    pub fn new(shared: Arc<Mutex<YtShared>>) -> Self {
        Self {
            shared,
            rates: DEFAULT_RATES_MILLI.to_vec(),
        }
    }

    fn push(&self, command: YtCommand) {
        if let Ok(mut shared) = self.shared.lock() {
            shared.commands.push(command);
        }
    }
}

impl YoutubePlayer for JsYoutubePlayer {
    fn load(&mut self, video_id: &str, start_ms: i64) {
        if let Ok(mut shared) = self.shared.lock() {
            shared.loaded_video_id = video_id.to_string();
            shared.state = PlayerState::Loading;
            shared.position_ms = start_ms.max(0);
            shared.commands.push(YtCommand::Load {
                video_id: video_id.to_string(),
                start_ms: start_ms.max(0),
            });
        }
    }

    fn play(&mut self) {
        self.push(YtCommand::Play);
    }

    fn pause(&mut self) {
        self.push(YtCommand::Pause);
    }

    fn seek_to(&mut self, position_ms: i64) {
        self.push(YtCommand::Seek(position_ms.max(0)));
    }

    fn set_rate_milli(&mut self, rate_milli: u32) {
        self.push(YtCommand::SetRate(rate_milli));
    }

    fn position_ms(&self) -> i64 {
        self.shared
            .lock()
            .map(|shared| shared.position_ms)
            .unwrap_or(0)
    }

    fn state(&self) -> PlayerState {
        self.shared
            .lock()
            .map(|shared| shared.state)
            .unwrap_or(PlayerState::Idle)
    }

    fn rate_milli(&self) -> u32 {
        self.shared
            .lock()
            .map(|shared| shared.rate_milli)
            .unwrap_or(1000)
    }

    fn supported_rates_milli(&self) -> &[u32] {
        &self.rates
    }

    fn drain_events(&mut self) -> Vec<PlayerEvent> {
        self.shared
            .lock()
            .map(|mut shared| std::mem::take(&mut shared.events))
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AuthState {
    LoggedOut,
    Busy(String),
    LoggedIn,
    PairWaiting,
    PairWords { words: [String; 4] },
    Error(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct QueueRow {
    pub item_id: String,
    pub title: String,
    pub is_youtube: bool,
    pub duration_ms: Option<i64>,
    pub added_by_me: bool,
    pub thumbnail: Option<String>,
    pub embeddable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatRow {
    pub id: String,
    pub mine: bool,
    pub text: Option<String>,
    pub voice_duration_ms: Option<u32>,
    pub host_ts_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LibraryRow {
    pub file_id: String,
    pub title: String,
    pub duration_ms: Option<i64>,
    pub thumbnail: Option<String>,
    pub needs_transcode: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct YtRow {
    pub video_id: String,
    pub title: String,
    pub channel_title: String,
    pub duration_ms: Option<i64>,
    pub thumbnail_url: String,
    pub embeddable: bool,
    pub region_blocked: bool,
    pub is_live: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReactionRow {
    pub seq: u64,
    pub emote: String,
    pub from_partner: bool,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResumeRow {
    pub item_id: String,
    pub title: String,
    pub position_ms: i64,
    pub duration_ms: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub auth: AuthState,
    pub server: String,
    pub username: String,
    pub own_name: String,
    pub own_avatar: Option<String>,
    pub partner_name: String,
    pub partner_avatar: Option<String>,
    pub partner_username: String,
    pub partner_online: bool,
    pub has_group: bool,
    pub in_session: bool,
    pub invited: bool,
    pub session_ended_seq: u64,
    pub queue: Vec<QueueRow>,
    pub current_item_id: Option<String>,
    pub current_title: String,
    pub current_is_youtube: bool,
    pub current_duration_ms: Option<i64>,
    pub shared_playing: bool,
    pub shared_position_ms: i64,
    pub shared_rate_milli: u32,
    pub local_position_ms: i64,
    pub local_duration_ms: i64,
    pub local_playing: bool,
    pub local_buffering: bool,
    pub skip_dialog: SkipDialog,
    pub chat: Vec<ChatRow>,
    pub reactions: Vec<ReactionRow>,
    pub library: Vec<LibraryRow>,
    pub library_busy: bool,
    pub yt_results: Vec<YtRow>,
    pub yt_busy: bool,
    pub yt_error: Option<String>,
    pub out_of_luck: Option<String>,
    pub toast: Option<(u64, String)>,
    pub connection_test: Option<ConnectionTest>,
    pub password_check: Option<(u64, bool)>,
    pub reset_code: Option<(u64, String)>,
    pub outbox_len: usize,
    pub cache_bytes: u64,
    pub resume: Vec<ResumeRow>,
    pub host_offline: bool,
    pub loop_enabled: bool,
    pub yt_qualities: Vec<String>,
    pub yt_current_quality: String,
    pub push_enabled: bool,
    pub in_pip: bool,
    pub paired: bool,
    pub pin_cleared_seq: u64,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            auth: AuthState::LoggedOut,
            server: crate::logic::server_change::DEFAULT_SERVER.to_string(),
            username: String::new(),
            own_name: String::new(),
            own_avatar: None,
            partner_name: "Partner".to_string(),
            partner_avatar: None,
            partner_username: String::new(),
            partner_online: false,
            has_group: false,
            in_session: false,
            invited: false,
            session_ended_seq: 0,
            queue: Vec::new(),
            current_item_id: None,
            current_title: String::new(),
            current_is_youtube: false,
            current_duration_ms: None,
            shared_playing: false,
            shared_position_ms: 0,
            shared_rate_milli: 1000,
            local_position_ms: 0,
            local_duration_ms: 0,
            local_playing: false,
            local_buffering: false,
            skip_dialog: SkipDialog::None,
            chat: Vec::new(),
            reactions: Vec::new(),
            library: Vec::new(),
            library_busy: false,
            yt_results: Vec::new(),
            yt_busy: false,
            yt_error: None,
            out_of_luck: None,
            toast: None,
            connection_test: None,
            password_check: None,
            reset_code: None,
            outbox_len: 0,
            cache_bytes: 0,
            resume: Vec::new(),
            host_offline: false,
            loop_enabled: false,
            yt_qualities: Vec::new(),
            yt_current_quality: String::new(),
            push_enabled: true,
            in_pip: false,
            paired: false,
            pin_cleared_seq: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub enum UiCommand {
    Login {
        username: String,
        password: String,
    },
    Pair {
        code: String,
        username: String,
        password: String,
        display_name: String,
    },
    ConfirmPairWords,
    Logout,
    StartSession,
    JoinSession,
    EndSession,
    Play,
    Pause,
    SeekTo(i64),
    SeekBy(i64),
    SetRate(u32),
    SetLoop(bool),
    SetItem(String),
    AddLocalToQueue {
        file_id: String,
    },
    AddYoutubeToQueue {
        video_id: String,
    },
    ResolveAndAddYoutube {
        url: String,
    },
    RemoveQueue(String),
    MoveQueue(String, usize),
    RequestSkip,
    ApproveSkip,
    DeclineSkip,
    SendChat(String),
    SendVoice {
        bytes: Vec<u8>,
        duration_ms: u32,
    },
    PlayVoice(String),
    React(String),
    FetchLibrary,
    RescanLibrary,
    YoutubeSearch(String),
    SetYtQuality(String),
    SetYtVolume(u32),
    SetYtMuted(bool),
    UpdateName(String),
    UpdateAvatar(Vec<u8>),
    TestConnection {
        server: String,
    },
    VerifyPassword {
        password: String,
    },
    ApplyServer {
        server: String,
    },
    ForceResync,
    ClearCache,
    SetPinJson(String),
    SetPushEnabled(bool),
    SetFcmToken(String),
    SetChatVisible(bool),
    SetForeground(bool),
    SetWatchVisible(bool),
    GeneratePasswordResetCode,
    CompletePasswordReset {
        username: String,
        code: String,
        new_password: String,
    },
    GeneratePinResetCode,
    CompletePinReset {
        code: String,
    },
    PlayerEvent(BridgeEvent),
}

pub struct RuntimeHandle {
    tx: UnboundedSender<UiCommand>,
    snapshot: Arc<Mutex<Snapshot>>,
    version: Arc<AtomicU64>,
}

impl RuntimeHandle {
    pub fn send(&self, command: UiCommand) {
        let _ = self.tx.send(command);
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::SeqCst)
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot
            .lock()
            .map(|snapshot| snapshot.clone())
            .unwrap_or_default()
    }
}

pub fn start(dir: PathBuf, config: AppConfig, yt_shared: Arc<Mutex<YtShared>>) -> RuntimeHandle {
    let (tx, rx) = unbounded_channel();
    let snapshot = Arc::new(Mutex::new(Snapshot::default()));
    let version = Arc::new(AtomicU64::new(0));
    let handle = RuntimeHandle {
        tx,
        snapshot: snapshot.clone(),
        version: version.clone(),
    };
    std::thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                logbuf::log_line(&format!("runtime build failed: {}", error));
                return;
            }
        };
        runtime.block_on(run_loop(dir, config, yt_shared, rx, snapshot, version));
    });
    handle
}

struct LocalCtl {
    loaded_item_id: Option<String>,
    position_ms: i64,
    duration_ms: i64,
    playing: bool,
    buffering: bool,
    rate_milli: u32,
    ended_for_item: Option<String>,
}

impl Default for LocalCtl {
    fn default() -> Self {
        Self {
            loaded_item_id: None,
            position_ms: 0,
            duration_ms: 0,
            playing: false,
            buffering: false,
            rate_milli: 1000,
            ended_for_item: None,
        }
    }
}

struct EngineCtx {
    engine: SyncEngine,
    proxy: Option<MediaProxy>,
    yt: YoutubeAdapter<JsYoutubePlayer>,
    local: LocalCtl,
    thumbnails: HashMap<String, String>,
    library_entries: Vec<LibraryEntry>,
    yt_videos: HashMap<String, YoutubeVideo>,
    own_avatar_bytes: Vec<u8>,
    partner_avatar_bytes: Vec<u8>,
}

struct LoopState {
    dir: PathBuf,
    config: AppConfig,
    snapshot: Arc<Mutex<Snapshot>>,
    version: Arc<AtomicU64>,
    ctx: Option<EngineCtx>,
    auth: AuthState,
    pending_pair: Option<PendingPair>,
    toast_seq: u64,
    reaction_seq: u64,
    session_ended_seq: u64,
    chat_visible: bool,
    foreground: bool,
    watch_visible: bool,
    in_pip: bool,
    loop_enabled: bool,
    partner_was_online: bool,
    last_poll_ms: i64,
    last_publish_ms: i64,
    last_cache_scan_ms: i64,
    cache_bytes_cached: u64,
    last_heartbeat_ms: i64,
    last_presence_ms: i64,
    last_clock_ms: i64,
    last_group_try_ms: i64,
    last_pair_poll_ms: i64,
    password_check_seq: u64,
    reset_code_seq: u64,
    pin_cleared_seq: u64,
    yt_shared: Arc<Mutex<YtShared>>,
}

struct PendingPair {
    username: String,
    password: String,
    host_public_key: String,
}

fn data_uri(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let mime = if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        "image/jpeg"
    } else if bytes.len() > 12 && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"GIF") {
        "image/gif"
    } else {
        "image/jpeg"
    };
    Some(format!("data:{};base64,{}", mime, STANDARD.encode(bytes)))
}

impl LoopState {
    fn toast(&mut self, text: &str) {
        self.toast_seq += 1;
        let seq = self.toast_seq;
        if let Ok(mut snapshot) = self.snapshot.lock() {
            snapshot.toast = Some((seq, text.to_string()));
        }
        self.bump();
    }

    fn bump(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
    }

    fn save_config(&self) {
        self.config.save(&self.dir);
    }

    fn device(&mut self) -> DeviceKeypair {
        let seed = self.config.ensure_device_seed();
        self.save_config();
        DeviceKeypair::from_seed(&seed)
    }

    fn client(&self) -> NanaClient {
        NanaClient::new(&server_base_url(&self.config.server_host()))
    }

    async fn open_engine_with_account(&mut self, account: AccountSession) -> Result<(), String> {
        let client = self.client();
        let db = config::db_path(&self.dir);
        let cache_dir = config::media_cache_dir(&self.dir);
        let _ = std::fs::create_dir_all(&cache_dir);
        let engine = SyncEngine::open_with_media(
            client,
            account,
            &db.to_string_lossy(),
            &cache_dir,
            DEFAULT_CACHE_CAP_BYTES,
        )
        .map_err(|error| error.to_string())?;
        let mut ctx = EngineCtx {
            engine,
            proxy: None,
            yt: YoutubeAdapter::new(JsYoutubePlayer::new(self.yt_shared.clone())),
            local: LocalCtl::default(),
            thumbnails: HashMap::new(),
            library_entries: Vec::new(),
            yt_videos: HashMap::new(),
            own_avatar_bytes: Vec::new(),
            partner_avatar_bytes: Vec::new(),
        };
        let _ = ctx.engine.sync_clock().await;
        let _ = ctx.engine.upload_key_package().await;
        if !ctx.engine.has_group() {
            let _ = ctx.engine.establish_group().await;
        }
        ctx.engine.upload_library_key_now().await;
        ctx.engine.heartbeat(now_ms()).await;
        self.ctx = Some(ctx);
        self.auth = AuthState::LoggedIn;
        if self.config.push_enabled {
            bridge::set_push_enabled(true);
            self.fcm_register_now().await;
        }
        self.last_clock_ms = now_ms();
        self.refresh_profile().await;
        logbuf::log_line("engine opened");
        Ok(())
    }

    async fn refresh_profile(&mut self) {
        let ctx = match &mut self.ctx {
            Some(ctx) => ctx,
            None => return,
        };
        if let Ok(profile) = ctx.engine.client().profile(ctx.engine.session()).await {
            if let Some(bytes) = nana_core::from_hex(&profile.own.avatar_hex) {
                ctx.own_avatar_bytes = bytes;
            }
            if let Some(partner) = &profile.partner {
                if let Some(bytes) = nana_core::from_hex(&partner.avatar_hex) {
                    ctx.partner_avatar_bytes = bytes;
                }
            }
            if let Ok(mut snapshot) = self.snapshot.lock() {
                snapshot.username = profile.own.username.clone();
                if snapshot.own_name.is_empty() {
                    snapshot.own_name = profile.own.display_name.clone();
                }
                if let Some(partner) = &profile.partner {
                    snapshot.partner_username = partner.username.clone();
                    if snapshot.partner_name == "Partner" || snapshot.partner_name.is_empty() {
                        snapshot.partner_name = partner.display_name.clone();
                    }
                }
            }
        }
    }

    async fn try_stored_session(&mut self) {
        if !self.config.has_valid_session(now_secs()) {
            return;
        }
        let account = AccountSession {
            token: self.config.account_token.clone(),
            expires_in_seconds: (self.config.account_token_expires_at - now_secs()).max(0) as u64,
            account_id: self.config.account_id,
        };
        let client = self.client();
        match client.presence(&account).await {
            Ok(_) => {
                if self.open_engine_with_account(account).await.is_err() {
                    self.auth = AuthState::Error("Could not restore your session".to_string());
                }
            }
            Err(ClientError::Transport(_)) => {
                self.auth = AuthState::Error("Host is offline".to_string());
                if let Ok(mut snapshot) = self.snapshot.lock() {
                    snapshot.host_offline = true;
                }
            }
            Err(_) => {
                self.config.clear_session();
                self.save_config();
                self.auth = AuthState::LoggedOut;
            }
        }
    }

    async fn do_login(&mut self, username: &str, password: &str) {
        self.auth = AuthState::Busy("Logging in…".to_string());
        self.publish();
        let device = self.device();
        let client = self.client();
        let device_session = match client.handshake(&device).await {
            Ok(session) => session,
            Err(ClientError::Transport(_)) => {
                self.auth = AuthState::Error("Host is offline".to_string());
                self.set_host_offline(true);
                self.publish();
                return;
            }
            Err(_) => {
                self.auth = AuthState::Error("This device is not paired yet".to_string());
                self.publish();
                return;
            }
        };
        match client.login(&device_session, username, password).await {
            Ok(account) => {
                self.config.username = username.to_string();
                self.config.account_token = account.token.clone();
                self.config.account_id = account.account_id;
                self.config.account_token_expires_at =
                    now_secs() + account.expires_in_seconds as i64;
                self.save_config();
                self.set_host_offline(false);
                if let Err(message) = self.open_engine_with_account(account).await {
                    self.auth = AuthState::Error(message);
                }
            }
            Err(ClientError::Transport(_)) => {
                self.auth = AuthState::Error("Host is offline".to_string());
                self.set_host_offline(true);
            }
            Err(_) => {
                self.auth = AuthState::Error("Wrong username or password".to_string());
            }
        }
        self.publish();
    }

    async fn fcm_register_now(&mut self) {
        if self.config.fcm_token.is_empty() {
            return;
        }
        if let Some(ctx) = &self.ctx {
            let token = self.config.fcm_token.clone();
            match ctx
                .engine
                .client()
                .fcm_register(ctx.engine.session(), &token)
                .await
            {
                Ok(()) => logbuf::log_line("push registered with host"),
                Err(error) => logbuf::log_line(&format!("push register failed: {}", error)),
            }
        }
    }

    async fn fcm_unregister_now(&mut self) {
        if let Some(ctx) = &self.ctx {
            let _ = ctx
                .engine
                .client()
                .fcm_unregister(ctx.engine.session())
                .await;
        }
    }

    fn set_foreground(&mut self, foreground: bool) {
        self.foreground = foreground;
        self.apply_visibility();
    }

    fn apply_visibility(&mut self) {
        let visible = self.foreground && (self.watch_visible || self.in_pip);
        let now = now_ms();
        if let Some(ctx) = &mut self.ctx {
            if visible {
                let engine_ref = &ctx.engine;
                ctx.yt.on_visible(engine_ref, now);
            } else {
                ctx.yt.on_hidden();
            }
        }
    }

    async fn handle_bridge_event(&mut self, event: BridgeEvent) {
        match event {
            BridgeEvent::Ready => {
                bridge::set_push_enabled(self.config.push_enabled);
            }
            BridgeEvent::FcmToken(token) => {
                self.handle_command(UiCommand::SetFcmToken(token)).await;
            }
            BridgeEvent::PhotoPicked { bytes } => {
                if !bytes.is_empty() {
                    self.handle_command(UiCommand::UpdateAvatar(bytes)).await;
                }
            }
            BridgeEvent::RecorderDone {
                ok,
                duration_ms,
                bytes,
            } => {
                if ok && !bytes.is_empty() {
                    self.handle_command(UiCommand::SendVoice { bytes, duration_ms })
                        .await;
                } else {
                    self.toast("Voice note could not be recorded");
                }
            }
            BridgeEvent::PipChanged(in_pip) => {
                self.in_pip = in_pip;
                self.apply_visibility();
                self.publish();
            }
            BridgeEvent::ForegroundChanged(foreground) => {
                self.set_foreground(foreground);
            }
            BridgeEvent::NotificationAction(action) => {
                self.handle_notification_action(&action).await;
            }
            other => {
                self.handle_player_event(other).await;
            }
        }
    }

    async fn handle_notification_action(&mut self, action: &str) {
        let now = now_ms();
        if let Some(rest) = action.strip_prefix("seek:") {
            if let Ok(position) = rest.parse::<i64>() {
                if let Some(ctx) = &mut self.ctx {
                    ctx.engine.seek(now, position.max(0)).await;
                }
            }
            return;
        }
        match action {
            "play" => {
                if let Some(ctx) = &mut self.ctx {
                    let position = Self::current_local_position(ctx);
                    ctx.engine.play(now, position).await;
                }
            }
            "pause" => {
                if let Some(ctx) = &mut self.ctx {
                    let position = Self::current_local_position(ctx);
                    ctx.engine.pause(now, position).await;
                }
            }
            "next" => {
                if let Some(ctx) = &mut self.ctx {
                    if ctx.engine.request_skip(now).await.is_none() {
                        self.toast("Skip is not available right now");
                    }
                }
            }
            _ => {}
        }
        self.publish();
    }

    fn set_host_offline(&mut self, offline: bool) {
        if let Ok(mut snapshot) = self.snapshot.lock() {
            snapshot.host_offline = offline;
        }
    }

    async fn do_pair(&mut self, code: &str, username: &str, password: &str, display_name: &str) {
        self.auth = AuthState::Busy("Pairing…".to_string());
        self.publish();
        let device = self.device();
        let client = self.client();
        match client
            .pair(&device, code, username, password, display_name)
            .await
        {
            Ok(outcome) => {
                self.config.username = username.to_string();
                self.save_config();
                self.set_host_offline(false);
                self.pending_pair = Some(PendingPair {
                    username: username.to_string(),
                    password: password.to_string(),
                    host_public_key: outcome.host_public_key.clone(),
                });
                match outcome.words {
                    Some(words) => {
                        self.auth = AuthState::PairWords { words };
                    }
                    None => {
                        self.auth = AuthState::PairWaiting;
                        self.last_pair_poll_ms = 0;
                    }
                }
            }
            Err(ClientError::Transport(_)) => {
                self.auth = AuthState::Error("Host is offline".to_string());
                self.set_host_offline(true);
            }
            Err(_) => {
                self.auth =
                    AuthState::Error("Pairing failed. Check the code and try again".to_string());
            }
        }
        self.publish();
    }

    async fn poll_pair_partner(&mut self) {
        let pending = match &self.pending_pair {
            Some(pending) => pending,
            None => return,
        };
        let username = pending.username.clone();
        let password = pending.password.clone();
        let host_key = pending.host_public_key.clone();
        let device = self.device();
        let client = self.client();
        let device_session = match client.handshake(&device).await {
            Ok(session) => session,
            Err(_) => return,
        };
        let account = match client.login(&device_session, &username, &password).await {
            Ok(account) => account,
            Err(_) => return,
        };
        if let Ok(info) = client.partner_info(&account).await {
            if let Some(partner_key) = &info.partner_public_key {
                if let Some(words) =
                    nana_client::words_for_pair(&host_key, &device.public_key_bytes(), partner_key)
                {
                    self.auth = AuthState::PairWords { words };
                    self.publish();
                }
            }
        }
    }

    async fn confirm_pair_words(&mut self) {
        let pending = match self.pending_pair.take() {
            Some(pending) => pending,
            None => return,
        };
        self.do_login(&pending.username, &pending.password).await;
    }

    async fn drop_engine(&mut self, wipe: bool) {
        if let Some(mut ctx) = self.ctx.take() {
            if let Some(proxy) = ctx.proxy.take() {
                proxy.stop();
            }
            bridge::player_stop();
            bridge::player_set_rect(0, 0, 0, 0, false);
        }
        if wipe {
            config::wipe_pairing_data(&self.dir);
        }
    }

    async fn handle_command(&mut self, command: UiCommand) {
        match command {
            UiCommand::Login { username, password } => {
                self.do_login(&username, &password).await;
            }
            UiCommand::Pair {
                code,
                username,
                password,
                display_name,
            } => {
                self.do_pair(&code, &username, &password, &display_name)
                    .await;
            }
            UiCommand::ConfirmPairWords => {
                self.confirm_pair_words().await;
            }
            UiCommand::Logout => {
                self.fcm_unregister_now().await;
                self.drop_engine(false).await;
                self.config.clear_session();
                self.save_config();
                self.auth = AuthState::LoggedOut;
                self.publish();
            }
            UiCommand::TestConnection { server } => {
                let test = self.test_connection(&server).await;
                if let Ok(mut snapshot) = self.snapshot.lock() {
                    snapshot.connection_test = Some(test);
                }
                self.bump();
            }
            UiCommand::VerifyPassword { password } => {
                let ok = self.verify_password(&password).await;
                self.password_check_seq += 1;
                let seq = self.password_check_seq;
                if let Ok(mut snapshot) = self.snapshot.lock() {
                    snapshot.password_check = Some((seq, ok));
                }
                self.bump();
            }
            UiCommand::ApplyServer { server } => {
                self.drop_engine(true).await;
                self.config.apply_server_change(&server);
                self.save_config();
                self.auth = AuthState::LoggedOut;
                logbuf::log_line(&format!("server changed to {}", server));
                self.publish();
                self.toast("Server changed. Pair this device again");
            }
            UiCommand::SetPinJson(json) => {
                self.config.pin_json = json;
                self.save_config();
            }
            UiCommand::SetPushEnabled(enabled) => {
                self.config.push_enabled = enabled;
                self.save_config();
                bridge::set_push_enabled(enabled);
                if enabled {
                    self.fcm_register_now().await;
                } else {
                    self.fcm_unregister_now().await;
                    self.config.fcm_token.clear();
                    self.save_config();
                }
                self.publish();
            }
            UiCommand::SetFcmToken(token) => {
                self.config.fcm_token = token;
                self.save_config();
                logbuf::log_line("push token received");
                if self.config.push_enabled {
                    self.fcm_register_now().await;
                }
            }
            UiCommand::SetChatVisible(visible) => {
                self.chat_visible = visible;
            }
            UiCommand::SetForeground(foreground) => {
                self.set_foreground(foreground);
            }
            UiCommand::SetWatchVisible(visible) => {
                self.watch_visible = visible;
                self.apply_visibility();
            }
            UiCommand::SetLoop(enabled) => {
                self.loop_enabled = enabled;
                self.publish();
            }
            UiCommand::GeneratePasswordResetCode => {
                self.generate_reset_code(false).await;
            }
            UiCommand::GeneratePinResetCode => {
                self.generate_reset_code(true).await;
            }
            UiCommand::CompletePasswordReset {
                username,
                code,
                new_password,
            } => {
                self.complete_password_reset(&username, &code, &new_password)
                    .await;
            }
            UiCommand::CompletePinReset { code } => {
                self.complete_pin_reset(&code).await;
            }
            UiCommand::ClearCache => {
                config::clear_media_cache(&self.dir);
                self.toast("Cache cleared");
                self.publish();
            }
            UiCommand::PlayerEvent(event) => {
                self.handle_player_event(event).await;
            }
            other => {
                self.handle_engine_command(other).await;
            }
        }
    }

    async fn test_connection(&mut self, server: &str) -> ConnectionTest {
        let host = match crate::logic::server_change::normalize_server(server) {
            Some(host) => host,
            None => return ConnectionTest::failure("invalid address"),
        };
        let device = self.device();
        let client = NanaClient::new(&server_base_url(&host));
        let started = std::time::Instant::now();
        match client
            .handshake_raw(nana_core::PROTOCOL_VERSION, &device.public_key_hex())
            .await
        {
            Ok(_) => ConnectionTest::success(started.elapsed().as_millis() as u64),
            Err(ClientError::Transport(_)) => ConnectionTest::failure("host unreachable"),
            Err(error) => ConnectionTest::failure(&error.to_string()),
        }
    }

    async fn verify_password(&mut self, password: &str) -> bool {
        if self.config.username.is_empty() {
            return false;
        }
        let device = self.device();
        let client = self.client();
        let device_session = match client.handshake(&device).await {
            Ok(session) => session,
            Err(_) => return false,
        };
        client
            .login(&device_session, &self.config.username.clone(), password)
            .await
            .is_ok()
    }

    async fn generate_reset_code(&mut self, pin: bool) {
        let ctx = match &mut self.ctx {
            Some(ctx) => ctx,
            None => return,
        };
        let result = if pin {
            ctx.engine
                .client()
                .request_pin_reset(ctx.engine.session())
                .await
        } else {
            ctx.engine
                .client()
                .request_password_reset(ctx.engine.session())
                .await
        };
        match result {
            Ok(response) => {
                self.reset_code_seq += 1;
                let seq = self.reset_code_seq;
                if let Ok(mut snapshot) = self.snapshot.lock() {
                    snapshot.reset_code = Some((seq, response.code));
                }
                self.bump();
            }
            Err(_) => {
                self.toast("Could not create a reset code");
            }
        }
    }

    async fn complete_password_reset(&mut self, username: &str, code: &str, new_password: &str) {
        let device = self.device();
        let client = self.client();
        let device_session = match client.handshake(&device).await {
            Ok(session) => session,
            Err(_) => {
                self.toast("Host is offline");
                return;
            }
        };
        match client
            .complete_password_reset(&device_session, username, code, new_password)
            .await
        {
            Ok(()) => {
                self.toast("Password changed. Log in with your new password");
                self.auth = AuthState::LoggedOut;
                self.publish();
            }
            Err(_) => {
                self.toast("Reset code did not work");
            }
        }
    }

    async fn complete_pin_reset(&mut self, code: &str) {
        let device = self.device();
        let client = self.client();
        let device_session = match client.handshake(&device).await {
            Ok(session) => session,
            Err(_) => {
                self.toast("Host is offline");
                return;
            }
        };
        match client.complete_pin_reset(&device_session, code).await {
            Ok(()) => {
                self.config.pin_json.clear();
                self.save_config();
                self.pin_cleared_seq += 1;
                self.publish();
                self.toast("PIN reset approved. Set a new PIN");
            }
            Err(_) => {
                self.toast("Reset code did not work");
            }
        }
    }

    async fn handle_engine_command(&mut self, command: UiCommand) {
        let now = now_ms();
        match command {
            UiCommand::StartSession => {
                if let Some(ctx) = &mut self.ctx {
                    match ctx.engine.start_session(now).await {
                        Ok(_) => {
                            self.toast("Invite sent");
                        }
                        Err(error) => {
                            self.toast(&format!("Could not start session: {}", error));
                        }
                    }
                }
            }
            UiCommand::JoinSession => {
                if let Some(ctx) = &mut self.ctx {
                    if ctx.engine.join_session(now).await.is_err() {
                        self.toast("Could not join the session");
                    }
                }
            }
            UiCommand::EndSession => {
                if let Some(ctx) = &mut self.ctx {
                    ctx.engine.end_session(now).await;
                    if let Some(proxy) = ctx.proxy.take() {
                        proxy.stop();
                    }
                    ctx.local = LocalCtl::default();
                    bridge::player_stop();
                    bridge::player_set_rect(0, 0, 0, 0, false);
                }
            }
            UiCommand::Play => {
                if let Some(ctx) = &mut self.ctx {
                    let position = Self::current_local_position(ctx);
                    ctx.engine.play(now, position).await;
                }
            }
            UiCommand::Pause => {
                if let Some(ctx) = &mut self.ctx {
                    let position = Self::current_local_position(ctx);
                    ctx.engine.pause(now, position).await;
                }
            }
            UiCommand::SeekTo(position) => {
                if let Some(ctx) = &mut self.ctx {
                    ctx.engine.seek(now, position.max(0)).await;
                }
            }
            UiCommand::SeekBy(delta) => {
                if let Some(ctx) = &mut self.ctx {
                    let position = (Self::current_local_position(ctx) + delta).max(0);
                    ctx.engine.seek(now, position).await;
                }
            }
            UiCommand::SetRate(rate) => {
                if let Some(ctx) = &mut self.ctx {
                    let position = Self::current_local_position(ctx);
                    ctx.engine.set_rate(now, position, rate).await;
                }
            }
            UiCommand::SetItem(item_id) => {
                if let Some(ctx) = &mut self.ctx {
                    let position = ctx.engine.resume_position(&item_id).unwrap_or(0);
                    ctx.engine
                        .set_item(now, Some(item_id), position, true)
                        .await;
                }
            }
            UiCommand::AddLocalToQueue { file_id } => {
                let mut added = false;
                if let Some(ctx) = &mut self.ctx {
                    let entry = ctx
                        .library_entries
                        .iter()
                        .find(|entry| entry.file_id == file_id)
                        .cloned();
                    if let Some(entry) = entry {
                        let item_id = ctx
                            .engine
                            .add_queue_item(
                                ItemKind::Local { file_id },
                                &entry.title,
                                entry.duration_ms,
                            )
                            .await;
                        added = true;
                        if ctx.engine.in_session()
                            && ctx
                                .engine
                                .shared()
                                .and_then(|s| s.item_id.clone())
                                .is_none()
                        {
                            ctx.engine.set_item(now, Some(item_id), 0, true).await;
                        }
                    }
                }
                if added {
                    self.toast("Added to queue");
                }
            }
            UiCommand::AddYoutubeToQueue { video_id } => {
                let mut added = false;
                if let Some(ctx) = &mut self.ctx {
                    if let Some(video) = ctx.yt_videos.get(&video_id).cloned() {
                        let item_id = ctx.engine.add_queue_youtube(&video).await;
                        added = true;
                        if ctx.engine.in_session()
                            && ctx
                                .engine
                                .shared()
                                .and_then(|s| s.item_id.clone())
                                .is_none()
                        {
                            ctx.engine.set_item(now, Some(item_id), 0, true).await;
                        }
                    }
                }
                if added {
                    self.toast("Added to queue");
                }
            }
            UiCommand::ResolveAndAddYoutube { url } => {
                self.set_yt_busy(true);
                let resolved = match &mut self.ctx {
                    Some(ctx) => ctx.engine.youtube_resolve(&url).await,
                    None => return,
                };
                match resolved {
                    Ok(video) => {
                        let mut added = false;
                        if let Some(ctx) = &mut self.ctx {
                            ctx.yt_videos.insert(video.video_id.clone(), video.clone());
                            let item_id = ctx.engine.add_queue_youtube(&video).await;
                            added = true;
                            if ctx.engine.in_session()
                                && ctx
                                    .engine
                                    .shared()
                                    .and_then(|s| s.item_id.clone())
                                    .is_none()
                            {
                                ctx.engine.set_item(now, Some(item_id), 0, true).await;
                            }
                        }
                        if added {
                            self.toast("Added to queue");
                        }
                    }
                    Err(error) => {
                        self.set_yt_error(Some(format!("Could not load that link: {}", error)));
                    }
                }
                self.set_yt_busy(false);
            }
            UiCommand::RemoveQueue(item_id) => {
                if let Some(ctx) = &mut self.ctx {
                    ctx.engine.remove_queue_item(&item_id).await;
                }
            }
            UiCommand::MoveQueue(item_id, index) => {
                if let Some(ctx) = &mut self.ctx {
                    ctx.engine.move_queue_item(&item_id, index).await;
                }
            }
            UiCommand::RequestSkip => {
                if let Some(ctx) = &mut self.ctx {
                    if ctx.engine.request_skip(now).await.is_none() {
                        self.toast("Skip is not available right now");
                    }
                }
            }
            UiCommand::ApproveSkip => {
                if let Some(ctx) = &mut self.ctx {
                    ctx.engine.approve_skip(now).await;
                }
            }
            UiCommand::DeclineSkip => {
                if let Some(ctx) = &mut self.ctx {
                    ctx.engine.decline_skip().await;
                }
            }
            UiCommand::SendChat(text) => {
                if let Some(ctx) = &mut self.ctx {
                    if !text.trim().is_empty() {
                        ctx.engine.send_chat(text.trim(), now).await;
                    }
                }
            }
            UiCommand::SendVoice { bytes, duration_ms } => {
                if let Some(ctx) = &mut self.ctx {
                    if ctx
                        .engine
                        .send_voice(&bytes, duration_ms, now)
                        .await
                        .is_err()
                    {
                        self.toast("Voice note could not be sent");
                    }
                }
            }
            UiCommand::PlayVoice(message_id) => {
                if let Some(ctx) = &mut self.ctx {
                    let audio = ctx
                        .engine
                        .chat()
                        .into_iter()
                        .find(|message| message.client_msg_id == message_id)
                        .and_then(|message| match message.kind {
                            ChatKind::Voice { audio, .. } => Some(audio),
                            ChatKind::Text(_) => None,
                        });
                    if let Some(audio) = audio {
                        bridge::play_voice(&audio);
                    }
                }
            }
            UiCommand::React(emote) => {
                if let Some(ctx) = &mut self.ctx {
                    ctx.engine.react(&emote).await;
                    self.push_reaction(&emote, false);
                }
            }
            UiCommand::FetchLibrary => {
                self.fetch_library(false).await;
            }
            UiCommand::RescanLibrary => {
                self.fetch_library(true).await;
            }
            UiCommand::YoutubeSearch(query) => {
                self.youtube_search(&query).await;
            }
            UiCommand::SetYtQuality(quality) => {
                if let Ok(mut shared) = self.yt_shared.lock() {
                    shared.commands.push(YtCommand::SetQuality(quality));
                }
            }
            UiCommand::SetYtVolume(volume) => {
                if let Ok(mut shared) = self.yt_shared.lock() {
                    shared.commands.push(YtCommand::SetVolume(volume));
                }
            }
            UiCommand::SetYtMuted(muted) => {
                if let Ok(mut shared) = self.yt_shared.lock() {
                    shared.commands.push(YtCommand::SetMuted(muted));
                }
            }
            UiCommand::UpdateName(name) => {
                self.update_profile(Some(name), None).await;
            }
            UiCommand::UpdateAvatar(bytes) => {
                self.update_profile(None, Some(bytes)).await;
            }
            UiCommand::ForceResync => {
                if let Some(ctx) = &mut self.ctx {
                    let _ = ctx.engine.sync_clock().await;
                    ctx.engine.flush_outbox().await;
                    self.poll_engine().await;
                    self.toast("Resynced");
                }
            }
            _ => {}
        }
        self.publish();
    }

    fn current_local_position(ctx: &EngineCtx) -> i64 {
        if ctx.engine.current_youtube().is_some() {
            ctx.yt.player().position_ms()
        } else {
            ctx.local.position_ms
        }
    }

    fn set_yt_busy(&mut self, busy: bool) {
        if let Ok(mut snapshot) = self.snapshot.lock() {
            snapshot.yt_busy = busy;
        }
        self.bump();
    }

    fn set_yt_error(&mut self, error: Option<String>) {
        if let Ok(mut snapshot) = self.snapshot.lock() {
            snapshot.yt_error = error;
        }
        self.bump();
    }

    async fn youtube_search(&mut self, query: &str) {
        self.set_yt_busy(true);
        self.set_yt_error(None);
        let result = match &mut self.ctx {
            Some(ctx) => ctx.engine.youtube_search(query, None).await,
            None => {
                self.set_yt_busy(false);
                return;
            }
        };
        match result {
            Ok(response) => {
                if let Some(ctx) = &mut self.ctx {
                    for video in &response.items {
                        ctx.yt_videos.insert(video.video_id.clone(), video.clone());
                    }
                }
                if let Ok(mut snapshot) = self.snapshot.lock() {
                    snapshot.yt_results = response
                        .items
                        .iter()
                        .map(|video| YtRow {
                            video_id: video.video_id.clone(),
                            title: video.title.clone(),
                            channel_title: video.channel_title.clone(),
                            duration_ms: video.duration_ms,
                            thumbnail_url: video.thumbnail_url.clone(),
                            embeddable: video.embeddable,
                            region_blocked: video.region_blocked,
                            is_live: video.is_live,
                        })
                        .collect();
                }
            }
            Err(error) => {
                self.set_yt_error(Some(format!("YouTube search failed: {}", error)));
            }
        }
        self.set_yt_busy(false);
        self.publish();
    }

    async fn fetch_library(&mut self, rescan: bool) {
        if let Ok(mut snapshot) = self.snapshot.lock() {
            snapshot.library_busy = true;
        }
        self.bump();
        let entries = match &mut self.ctx {
            Some(ctx) => {
                if rescan {
                    let _ = ctx
                        .engine
                        .client()
                        .library_rescan(ctx.engine.session())
                        .await;
                }
                match ctx.engine.client().library_list(ctx.engine.session()).await {
                    Ok(response) => Some(response.entries),
                    Err(_) => None,
                }
            }
            None => None,
        };
        match entries {
            Some(entries) => {
                if let Some(ctx) = &mut self.ctx {
                    ctx.library_entries = entries.clone();
                }
                self.load_thumbnails(&entries).await;
            }
            None => {
                self.toast("Could not load the library");
            }
        }
        if let Ok(mut snapshot) = self.snapshot.lock() {
            snapshot.library_busy = false;
        }
        self.publish();
    }

    async fn load_thumbnails(&mut self, entries: &[LibraryEntry]) {
        let media = match &self.ctx {
            Some(ctx) => match ctx.engine.media_engine() {
                Some(media) => Some(media),
                None => self.library_media_engine(ctx),
            },
            None => None,
        };
        let media = match media {
            Some(media) => media,
            None => return,
        };
        for entry in entries {
            if !entry.has_thumbnail {
                continue;
            }
            let known = self
                .ctx
                .as_ref()
                .map(|ctx| ctx.thumbnails.contains_key(&entry.file_id))
                .unwrap_or(false);
            if known {
                continue;
            }
            if let Ok(bytes) = media.thumbnail(&entry.file_id).await {
                if let Some(uri) = data_uri(&bytes) {
                    if let Some(ctx) = &mut self.ctx {
                        ctx.thumbnails.insert(entry.file_id.clone(), uri);
                    }
                }
            }
        }
    }

    fn library_media_engine(&self, ctx: &EngineCtx) -> Option<MediaEngine> {
        let library_key = ctx.engine.library_key()?;
        MediaEngine::new(
            ctx.engine.client().clone(),
            ctx.engine.session().clone(),
            "library".to_string(),
            library_key.clone(),
            library_key,
            &config::media_cache_dir(&self.dir),
            DEFAULT_CACHE_CAP_BYTES,
        )
        .ok()
    }

    async fn update_profile(&mut self, name: Option<String>, avatar: Option<Vec<u8>>) {
        let ctx = match &mut self.ctx {
            Some(ctx) => ctx,
            None => return,
        };
        let current = ctx.engine.own_profile().clone();
        let display_name = name.unwrap_or_else(|| {
            if current.display_name.is_empty() {
                self.snapshot
                    .lock()
                    .map(|snapshot| snapshot.own_name.clone())
                    .unwrap_or_default()
            } else {
                current.display_name.clone()
            }
        });
        let avatar_bytes = match avatar {
            Some(bytes) => {
                ctx.own_avatar_bytes = bytes.clone();
                bytes
            }
            None => {
                if !ctx.own_avatar_bytes.is_empty() {
                    ctx.own_avatar_bytes.clone()
                } else {
                    current.avatar.clone()
                }
            }
        };
        let _ = ctx
            .engine
            .client()
            .update_profile(ctx.engine.session(), &display_name, &avatar_bytes)
            .await;
        if ctx
            .engine
            .update_profile(&display_name, &avatar_bytes)
            .await
            .is_err()
        {
            self.toast("Profile could not be saved");
        } else {
            self.toast("Profile saved");
        }
        self.publish();
    }

    fn push_reaction(&mut self, emote: &str, from_partner: bool) {
        self.reaction_seq += 1;
        let seq = self.reaction_seq;
        if let Ok(mut snapshot) = self.snapshot.lock() {
            snapshot.reactions.push(ReactionRow {
                seq,
                emote: emote.to_string(),
                from_partner,
                at_ms: now_ms(),
            });
            if snapshot.reactions.len() > 30 {
                let excess = snapshot.reactions.len() - 30;
                snapshot.reactions.drain(0..excess);
            }
        }
        self.bump();
    }

    async fn handle_player_event(&mut self, event: BridgeEvent) {
        let now = now_ms();
        match event {
            BridgeEvent::PlayerTick {
                position_ms,
                duration_ms,
                playing,
                buffering,
                rate_milli,
            } => {
                if let Some(ctx) = &mut self.ctx {
                    ctx.local.position_ms = position_ms;
                    if duration_ms > 0 {
                        ctx.local.duration_ms = duration_ms;
                    }
                    ctx.local.playing = playing;
                    ctx.local.buffering = buffering;
                    if rate_milli > 0 {
                        ctx.local.rate_milli = rate_milli;
                    }
                }
            }
            BridgeEvent::PlayerEnded => {
                if let Some(ctx) = &mut self.ctx {
                    ctx.local.playing = false;
                    if let Some(item_id) = ctx.local.loaded_item_id.clone() {
                        if ctx.local.ended_for_item.as_deref() != Some(item_id.as_str()) {
                            ctx.local.ended_for_item = Some(item_id.clone());
                            if self.loop_enabled {
                                ctx.engine.seek(now, 0).await;
                                ctx.engine.play(now, 0).await;
                            } else {
                                ctx.engine.report_item_ended(now, &item_id).await;
                            }
                        }
                    }
                }
            }
            BridgeEvent::PlayerError { code } => {
                logbuf::log_line(&format!("player error {}", code));
                self.toast("This file could not be played");
            }
            _ => {}
        }
    }

    async fn poll_engine(&mut self) {
        let now = now_ms();
        let events = match &mut self.ctx {
            Some(ctx) => match ctx.engine.poll(now).await {
                Ok(events) => events,
                Err(ClientError::Transport(_)) => {
                    self.set_host_offline(true);
                    return;
                }
                Err(_) => return,
            },
            None => return,
        };
        self.set_host_offline(false);
        for event in events {
            self.handle_engine_event(event).await;
        }
        self.publish();
    }

    async fn handle_engine_event(&mut self, event: EngineEvent) {
        match event {
            EngineEvent::Invite { .. } => {
                if self.config.push_enabled {
                    bridge::show_notification(
                        NOTIF_INVITE,
                        "Nana Imut",
                        "Your partner started a watch session",
                    );
                }
                self.toast("Your partner invited you to watch");
            }
            EngineEvent::Ended { .. } => {
                self.session_ended_seq += 1;
                if let Some(ctx) = &mut self.ctx {
                    if let Some(proxy) = ctx.proxy.take() {
                        proxy.stop();
                    }
                    ctx.local = LocalCtl::default();
                }
                bridge::player_stop();
                bridge::player_set_rect(0, 0, 0, 0, false);
            }
            EngineEvent::Reaction { emote, .. } => {
                self.push_reaction(&emote, true);
            }
            EngineEvent::ChatText { .. } => {
                self.notify_chat();
            }
            EngineEvent::ChatVoice { .. } => {
                self.notify_chat();
            }
            EngineEvent::SkipRequested { .. } => {
                self.toast("Your partner wants to skip");
            }
            EngineEvent::SkipDeclined => {
                self.toast("Skip declined");
            }
            EngineEvent::ProfileUpdated { .. } => {
                self.refresh_profile().await;
            }
            _ => {}
        }
    }

    fn notify_chat(&mut self) {
        if !self.config.push_enabled {
            return;
        }
        if self.foreground && self.chat_visible {
            return;
        }
        let partner_name = self
            .snapshot
            .lock()
            .map(|snapshot| snapshot.partner_name.clone())
            .unwrap_or_else(|_| "Partner".to_string());
        bridge::show_notification(NOTIF_CHAT, &partner_name, "New message");
    }

    async fn player_tick(&mut self) {
        let now = now_ms();
        let ctx = match &mut self.ctx {
            Some(ctx) => ctx,
            None => return,
        };
        ctx.engine.tick(now);
        if !ctx.engine.in_session() {
            return;
        }
        if ctx.engine.current_youtube().is_some() {
            if ctx.local.loaded_item_id.is_some() {
                ctx.local.loaded_item_id = None;
                bridge::player_stop();
                bridge::player_set_rect(0, 0, 0, 0, false);
            }
            ctx.yt.sync_from_engine(&ctx.engine, now);
            ctx.yt.poll_player(&mut ctx.engine, now).await;
            return;
        }
        let local = LocalPlayer {
            item_id: ctx.local.loaded_item_id.clone(),
            position_ms: ctx.local.position_ms,
            playing: ctx.local.playing,
            rate_milli: ctx.local.rate_milli,
            buffering: ctx.local.buffering,
        };
        match ctx.engine.correction(&local, now) {
            Correction::None => {}
            Correction::RateAdjust(rate) => {
                bridge::player_set_rate(rate);
            }
            Correction::SeekTo(position) => {
                bridge::player_seek(position);
            }
            Correction::Play(position) => {
                if (ctx.local.position_ms - position).abs() > 1500 {
                    bridge::player_seek(position);
                }
                bridge::player_play();
            }
            Correction::Pause(position) => {
                bridge::player_pause();
                if (ctx.local.position_ms - position).abs() > 300 {
                    bridge::player_seek(position);
                }
            }
            Correction::LoadItem {
                item_id,
                position_ms,
                playing,
            } => {
                self.load_local_item(item_id, position_ms, playing).await;
            }
        }
    }

    async fn load_local_item(&mut self, item_id: Option<String>, position_ms: i64, playing: bool) {
        let item_id = match item_id {
            Some(item_id) => item_id,
            None => {
                if let Some(ctx) = &mut self.ctx {
                    ctx.local.loaded_item_id = None;
                }
                bridge::player_stop();
                bridge::player_set_rect(0, 0, 0, 0, false);
                return;
            }
        };
        let ctx = match &mut self.ctx {
            Some(ctx) => ctx,
            None => return,
        };
        let (file_id, title) = match ctx.engine.queue().get(&item_id) {
            Some(item) => match &item.kind {
                ItemKind::Local { file_id } => (file_id.clone(), item.title.clone()),
                ItemKind::Youtube { .. } => return,
            },
            None => return,
        };
        if ctx.proxy.is_none() {
            if let Some(media) = ctx.engine.media_engine() {
                match media.start_proxy().await {
                    Ok(proxy) => ctx.proxy = Some(proxy),
                    Err(error) => {
                        logbuf::log_line(&format!("proxy failed: {}", error));
                        return;
                    }
                }
            } else {
                return;
            }
        }
        let url = ctx
            .proxy
            .as_ref()
            .map(|proxy| proxy.url_for(&file_id))
            .unwrap_or_default();
        if url.is_empty() {
            return;
        }
        ctx.local.loaded_item_id = Some(item_id);
        ctx.local.position_ms = position_ms;
        ctx.local.ended_for_item = None;
        bridge::player_load(&url, &title, position_ms, playing);
        logbuf::log_line(&format!("local load {}", title));
    }

    fn publish(&mut self) {
        let now = now_ms();
        self.last_publish_ms = now;
        if now - self.last_cache_scan_ms >= 30_000 {
            self.last_cache_scan_ms = now;
            self.cache_bytes_cached = config::media_cache_bytes(&self.dir);
        }
        let mut snapshot = Snapshot {
            auth: self.auth.clone(),
            server: self.config.server_host(),
            username: self.config.username.clone(),
            loop_enabled: self.loop_enabled,
            push_enabled: self.config.push_enabled,
            in_pip: self.in_pip,
            paired: self.ctx.is_some(),
            pin_cleared_seq: self.pin_cleared_seq,
            cache_bytes: self.cache_bytes_cached,
            session_ended_seq: self.session_ended_seq,
            ..Snapshot::default()
        };
        if let Ok(old) = self.snapshot.lock() {
            snapshot.toast = old.toast.clone();
            snapshot.connection_test = old.connection_test.clone();
            snapshot.password_check = old.password_check.clone();
            snapshot.reset_code = old.reset_code.clone();
            snapshot.yt_results = old.yt_results.clone();
            snapshot.yt_busy = old.yt_busy;
            snapshot.yt_error = old.yt_error.clone();
            snapshot.library_busy = old.library_busy;
            snapshot.host_offline = old.host_offline;
            snapshot.reactions = old.reactions.clone();
            snapshot.partner_name = old.partner_name.clone();
            snapshot.partner_username = old.partner_username.clone();
            snapshot.own_name = old.own_name.clone();
        }
        if let Ok(shared) = self.yt_shared.lock() {
            snapshot.yt_qualities = shared.qualities.clone();
            snapshot.yt_current_quality = shared.current_quality.clone();
        }
        if let Some(ctx) = &self.ctx {
            let engine = &ctx.engine;
            snapshot.has_group = engine.has_group();
            snapshot.in_session = engine.in_session();
            snapshot.invited = engine.invited_session().is_some();
            snapshot.outbox_len = engine.outbox_len();
            snapshot.partner_online = self.partner_online(ctx, now);
            let own_profile = engine.own_profile();
            if !own_profile.display_name.is_empty() {
                snapshot.own_name = own_profile.display_name.clone();
            }
            let own_avatar = if !ctx.own_avatar_bytes.is_empty() {
                &ctx.own_avatar_bytes
            } else {
                &own_profile.avatar
            };
            snapshot.own_avatar = data_uri(own_avatar);
            if let Some(partner) = engine.partner_profile() {
                if !partner.display_name.is_empty() {
                    snapshot.partner_name = partner.display_name.clone();
                }
                let partner_avatar = if !ctx.partner_avatar_bytes.is_empty() {
                    &ctx.partner_avatar_bytes
                } else {
                    &partner.avatar
                };
                snapshot.partner_avatar = data_uri(partner_avatar);
            } else {
                snapshot.partner_avatar = data_uri(&ctx.partner_avatar_bytes);
            }
            snapshot.queue = engine
                .queue()
                .ordered()
                .iter()
                .map(|item| {
                    let (is_youtube, thumbnail, embeddable) = match &item.kind {
                        ItemKind::Local { file_id } => {
                            (false, ctx.thumbnails.get(file_id).cloned(), true)
                        }
                        ItemKind::Youtube {
                            thumbnail_url,
                            embeddable,
                            region_blocked,
                            ..
                        } => (
                            true,
                            Some(thumbnail_url.clone()),
                            *embeddable && !*region_blocked,
                        ),
                    };
                    QueueRow {
                        item_id: item.item_id.clone(),
                        title: item.title.clone(),
                        is_youtube,
                        duration_ms: item.duration_ms,
                        added_by_me: item.order_version.1 == engine.account_id(),
                        thumbnail,
                        embeddable,
                    }
                })
                .collect();
            if let Some(shared) = engine.shared() {
                snapshot.current_item_id = shared.item_id.clone();
                snapshot.shared_playing = shared.playing;
                snapshot.shared_rate_milli = shared.rate_milli;
                snapshot.shared_position_ms = engine.shared_position(now).unwrap_or(0);
                if let Some(item_id) = &shared.item_id {
                    if let Some(item) = engine.queue().get(item_id) {
                        snapshot.current_title = item.title.clone();
                        snapshot.current_duration_ms = item.duration_ms;
                        snapshot.current_is_youtube = matches!(item.kind, ItemKind::Youtube { .. });
                    }
                }
            }
            snapshot.skip_dialog = skip_dialog(
                engine.pending_skip().map(|pending| pending.requester),
                engine.account_id(),
            );
            snapshot.chat = engine
                .chat()
                .iter()
                .map(|message| match &message.kind {
                    ChatKind::Text(text) => ChatRow {
                        id: message.client_msg_id.clone(),
                        mine: message.sender == engine.account_id(),
                        text: Some(text.clone()),
                        voice_duration_ms: None,
                        host_ts_ms: message.host_ts_ms,
                    },
                    ChatKind::Voice { duration_ms, .. } => ChatRow {
                        id: message.client_msg_id.clone(),
                        mine: message.sender == engine.account_id(),
                        text: None,
                        voice_duration_ms: Some(*duration_ms),
                        host_ts_ms: message.host_ts_ms,
                    },
                })
                .collect();
            snapshot.library = ctx
                .library_entries
                .iter()
                .map(|entry| LibraryRow {
                    file_id: entry.file_id.clone(),
                    title: entry.title.clone(),
                    duration_ms: entry.duration_ms,
                    thumbnail: ctx.thumbnails.get(&entry.file_id).cloned(),
                    needs_transcode: entry.needs_transcode,
                })
                .collect();
            snapshot.resume = engine
                .queue()
                .ordered()
                .iter()
                .filter_map(|item| {
                    engine
                        .resume_position(&item.item_id)
                        .map(|position| ResumeRow {
                            item_id: item.item_id.clone(),
                            title: item.title.clone(),
                            position_ms: position,
                            duration_ms: item.duration_ms,
                        })
                })
                .collect();
            if engine.current_youtube().is_some() {
                snapshot.local_position_ms = ctx.yt.player().position_ms();
                snapshot.local_duration_ms = snapshot.current_duration_ms.unwrap_or(0);
                snapshot.local_playing = ctx.yt.player().state() == PlayerState::Playing;
                snapshot.local_buffering = ctx.yt.player().state() == PlayerState::Buffering;
                snapshot.out_of_luck = ctx.yt.out_of_luck().map(|luck| luck.message().to_string());
            } else {
                snapshot.local_position_ms = ctx.local.position_ms;
                snapshot.local_duration_ms = if ctx.local.duration_ms > 0 {
                    ctx.local.duration_ms
                } else {
                    snapshot.current_duration_ms.unwrap_or(0)
                };
                snapshot.local_playing = ctx.local.playing;
                snapshot.local_buffering = ctx.local.buffering;
                snapshot.out_of_luck = None;
            }
        }
        if let Ok(mut slot) = self.snapshot.lock() {
            *slot = snapshot;
        }
        self.bump();
    }

    fn partner_online(&self, ctx: &EngineCtx, now: i64) -> bool {
        match ctx.engine.partner_last_heartbeat_ms() {
            Some(last) => {
                let host_now = ctx.engine.host_now(now);
                host_now - last < 45_000
            }
            None => false,
        }
    }

    async fn presence_tick(&mut self) {
        let online = match &self.ctx {
            Some(ctx) => match ctx.engine.presence().await {
                Ok(presence) => presence.partner_online,
                Err(_) => self.partner_online(ctx, now_ms()),
            },
            None => false,
        };
        if online && !self.partner_was_online && !self.foreground && self.config.push_enabled {
            bridge::show_notification(NOTIF_PARTNER, "Nana Imut", "Your partner is online");
        }
        self.partner_was_online = online;
        if let Ok(mut snapshot) = self.snapshot.lock() {
            snapshot.partner_online = online;
        }
        self.bump();
    }
}

async fn run_loop(
    dir: PathBuf,
    config: AppConfig,
    yt_shared: Arc<Mutex<YtShared>>,
    mut rx: UnboundedReceiver<UiCommand>,
    snapshot: Arc<Mutex<Snapshot>>,
    version: Arc<AtomicU64>,
) {
    let mut state = LoopState {
        dir,
        config,
        snapshot,
        version,
        ctx: None,
        auth: AuthState::LoggedOut,
        pending_pair: None,
        toast_seq: 0,
        reaction_seq: 0,
        session_ended_seq: 0,
        chat_visible: false,
        foreground: true,
        watch_visible: false,
        in_pip: false,
        loop_enabled: false,
        partner_was_online: false,
        last_poll_ms: 0,
        last_publish_ms: 0,
        last_cache_scan_ms: 0,
        cache_bytes_cached: 0,
        last_heartbeat_ms: 0,
        last_presence_ms: 0,
        last_clock_ms: 0,
        last_group_try_ms: 0,
        last_pair_poll_ms: 0,
        password_check_seq: 0,
        reset_code_seq: 0,
        pin_cleared_seq: 0,
        yt_shared,
    };
    let _ = std::fs::create_dir_all(&state.dir);
    state.config.ensure_device_seed();
    state.save_config();
    bridge::set_push_enabled(state.config.push_enabled);
    state.try_stored_session().await;
    state.publish();
    let mut ticker = tokio::time::interval(Duration::from_millis(200));
    loop {
        tokio::select! {
            command = rx.recv() => {
                match command {
                    Some(command) => state.handle_command(command).await,
                    None => break,
                }
            }
            _ = ticker.tick() => {
                for event in bridge::drain_events() {
                    state.handle_bridge_event(event).await;
                }
                let now = now_ms();
                if state.ctx.is_some() {
                    if now - state.last_poll_ms >= 1000 {
                        state.last_poll_ms = now;
                        state.poll_engine().await;
                    }
                    state.player_tick().await;
                    if now - state.last_heartbeat_ms >= 15_000 {
                        state.last_heartbeat_ms = now;
                        if let Some(ctx) = &mut state.ctx {
                            ctx.engine.heartbeat(now).await;
                        }
                    }
                    if now - state.last_presence_ms >= 10_000 {
                        state.last_presence_ms = now;
                        state.presence_tick().await;
                    }
                    if now - state.last_clock_ms >= 60_000 {
                        state.last_clock_ms = now;
                        if let Some(ctx) = &mut state.ctx {
                            let _ = ctx.engine.sync_clock().await;
                        }
                    }
                    if now - state.last_group_try_ms >= 5_000 {
                        state.last_group_try_ms = now;
                        if let Some(ctx) = &mut state.ctx {
                            if !ctx.engine.has_group() {
                                let _ = ctx.engine.upload_key_package().await;
                                let _ = ctx.engine.establish_group().await;
                            }
                        }
                    }
                    if now - state.last_publish_ms >= 500 {
                        state.publish();
                    }
                } else if matches!(state.auth, AuthState::PairWaiting) && now - state.last_pair_poll_ms >= 3_000 {
                    state.last_pair_poll_ms = now;
                    state.poll_pair_partner().await;
                }
            }
        }
    }
}

pub fn sync_inbox_headless(dir: PathBuf, push_type: &str) -> i32 {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(_) => return 1,
    };
    runtime.block_on(async move {
        let mut config = AppConfig::load(&dir);
        if !config.has_valid_session(now_secs()) {
            return 2;
        }
        let account = AccountSession {
            token: config.account_token.clone(),
            expires_in_seconds: (config.account_token_expires_at - now_secs()).max(0) as u64,
            account_id: config.account_id,
        };
        let client = NanaClient::new(&server_base_url(&config.server_host()));
        let db = config::db_path(&dir);
        let cache_dir = config::media_cache_dir(&dir);
        let _ = std::fs::create_dir_all(&cache_dir);
        let mut engine = match SyncEngine::open_with_media(
            client,
            account,
            &db.to_string_lossy(),
            &cache_dir,
            DEFAULT_CACHE_CAP_BYTES,
        ) {
            Ok(engine) => engine,
            Err(_) => return 2,
        };
        let _ = engine.sync_clock().await;
        if push_type == "presence" {
            match engine.presence().await {
                Ok(presence) => {
                    if presence.partner_online && config.push_enabled {
                        bridge::show_notification(
                            NOTIF_PARTNER,
                            "Nana Imut",
                            "Your partner is online",
                        );
                    }
                    return 0;
                }
                Err(ClientError::Transport(_)) => return 1,
                Err(_) => return 2,
            }
        }
        let partner_name = engine
            .partner_profile()
            .map(|profile| profile.display_name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Partner".to_string());
        for _ in 0..20 {
            match engine.poll(now_ms()).await {
                Ok(events) => {
                    let mut saw_event = false;
                    for event in &events {
                        match event {
                            EngineEvent::ChatText { .. } | EngineEvent::ChatVoice { .. } => {
                                saw_event = true;
                                if config.push_enabled {
                                    bridge::show_notification(
                                        NOTIF_CHAT,
                                        &partner_name,
                                        "New message",
                                    );
                                }
                            }
                            EngineEvent::Invite { .. } => {
                                saw_event = true;
                                if config.push_enabled {
                                    bridge::show_notification(
                                        NOTIF_INVITE,
                                        "Nana Imut",
                                        "Your partner started a watch session",
                                    );
                                }
                            }
                            _ => {
                                saw_event = true;
                            }
                        }
                    }
                    if !saw_event {
                        break;
                    }
                }
                Err(ClientError::Transport(_)) => return 1,
                Err(_) => return 2,
            }
        }
        let _ = &mut config;
        0
    })
}
