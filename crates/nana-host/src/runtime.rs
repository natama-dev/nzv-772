use nana_core::{media::LibraryEntry, StatusResponse, MAX_ACCOUNTS, MAX_DEVICES};
use rusqlite::params;
use serde::Serialize;
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader},
    net::SocketAddr,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use crate::{build_router, library::generate_thumbnail, now_ms, now_seconds, HostState};

pub const DEFAULT_PUBLIC_BASE_URL: &str = "https://6gs819xgsurr3.ouralink.cloud";
pub const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 1_800;
pub const HEALTH_HEADER_NAME: &str = "x-nana-imut-host";
pub const HEALTH_HEADER_VALUE: &str = "1";
pub const TUNNEL_TOKEN_FILE_NAME: &str = "tunnel-token";
pub const SESSION_RECENT_WINDOW_SECS: i64 = 300;
pub const HOST_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize)]
pub struct AccountSummary {
    pub account_id: i64,
    pub username: String,
    pub display_name: String,
    pub device_active: bool,
    pub last_seen_ms: i64,
    pub online: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostStatusSnapshot {
    pub version: String,
    pub started_at_ms: i64,
    pub last_activity_ms: i64,
    pub account_count: u64,
    pub max_accounts: u64,
    pub device_count: u64,
    pub max_devices: u64,
    pub accounts: Vec<AccountSummary>,
    pub session_active: bool,
    pub media_session_active: bool,
    pub folder_ok: bool,
    pub video_count: u64,
    pub video_dir: String,
    pub ffmpeg_available: bool,
    pub ffprobe_available: bool,
    pub youtube_configured: bool,
    pub fcm_configured: bool,
    pub tunnel_configured: bool,
    pub pairing_remaining_secs: Option<u64>,
    pub update_apps: Vec<String>,
    pub update_dir: String,
}

#[derive(Debug, Clone)]
pub struct LocalLibraryEntry {
    pub entry: LibraryEntry,
    pub source_path: PathBuf,
    pub thumbnail_path: Option<PathBuf>,
}

impl HostState {
    pub fn note_activity(&self) {
        self.last_activity_ms.store(now_ms(), Ordering::Relaxed);
    }

    pub fn last_activity_ms(&self) -> i64 {
        self.last_activity_ms.load(Ordering::Relaxed)
    }

    pub fn started_at_ms(&self) -> i64 {
        self.started_at_ms
    }

    pub fn data_dir(&self) -> Option<PathBuf> {
        self.data_dir.clone()
    }

    pub fn media_session_active(&self) -> bool {
        self.active_media_session().is_some()
    }

    pub fn account_count(&self) -> u64 {
        let db = self.lock_db();
        db.query_row("SELECT COUNT(*) FROM accounts", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap_or(0) as u64
    }

    pub fn active_device_count(&self) -> u64 {
        let db = self.lock_db();
        db.query_row(
            "SELECT COUNT(*) FROM devices WHERE revoked_at IS NULL AND account_id IS NOT NULL",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap_or(0) as u64
    }

    pub fn account_summaries(&self) -> Vec<AccountSummary> {
        let now = now_ms();
        let window_ms = self.config.presence_window_secs as i64 * 1000;
        let db = self.lock_db();
        let mut out = Vec::new();
        if let Ok(mut statement) = db.prepare(
            "SELECT a.id, a.username, a.display_name, a.last_seen_ms,
                    EXISTS(SELECT 1 FROM devices d WHERE d.account_id = a.id AND d.revoked_at IS NULL)
             FROM accounts a ORDER BY a.id",
        ) {
            if let Ok(rows) = statement.query_map([], |row| {
                Ok(AccountSummary {
                    account_id: row.get::<_, i64>(0)?,
                    username: row.get::<_, String>(1)?,
                    display_name: row.get::<_, String>(2)?,
                    last_seen_ms: row.get::<_, i64>(3)?,
                    device_active: row.get::<_, i64>(4)? != 0,
                    online: false,
                })
            }) {
                for mut summary in rows.flatten() {
                    summary.online =
                        summary.last_seen_ms > 0 && now - summary.last_seen_ms <= window_ms;
                    out.push(summary);
                }
            }
        }
        out
    }

    pub fn any_account_recent(&self, window_secs: i64) -> bool {
        let cutoff = now_ms() - window_secs * 1000;
        let db = self.lock_db();
        db.query_row(
            "SELECT COUNT(*) FROM accounts WHERE last_seen_ms >= ?1",
            params![cutoff],
            |row| row.get::<_, i64>(0),
        )
        .unwrap_or(0)
            > 0
    }

    pub fn session_active(&self) -> bool {
        self.media_session_active() || self.any_account_recent(SESSION_RECENT_WINDOW_SECS)
    }

    pub fn idle_expired_now(&self) -> bool {
        idle_expired(
            now_ms(),
            self.last_activity_ms(),
            self.config.idle_timeout_secs,
            self.media_session_active(),
        )
    }

    pub fn pairing_window_remaining_secs(&self) -> Option<u64> {
        let db = self.lock_db();
        let expires_at = db
            .query_row(
                "SELECT expires_at FROM pairing_windows WHERE consumed = 0
                 ORDER BY id DESC LIMIT 1",
                [],
                |row| row.get::<_, i64>(0),
            )
            .ok()?;
        let remaining = expires_at - now_seconds();
        if remaining > 0 {
            Some(remaining as u64)
        } else {
            None
        }
    }

    pub fn host_status(&self) -> HostStatusSnapshot {
        let library = self.library_status();
        HostStatusSnapshot {
            version: HOST_VERSION.to_string(),
            started_at_ms: self.started_at_ms,
            last_activity_ms: self.last_activity_ms(),
            account_count: self.account_count(),
            max_accounts: MAX_ACCOUNTS as u64,
            device_count: self.active_device_count(),
            max_devices: MAX_DEVICES as u64,
            accounts: self.account_summaries(),
            session_active: self.session_active(),
            media_session_active: self.media_session_active(),
            folder_ok: library.folder_ok,
            video_count: library.video_count,
            video_dir: self.config.library.video_dir.to_string_lossy().to_string(),
            ffmpeg_available: library.ffmpeg_available,
            ffprobe_available: library.ffprobe_available,
            youtube_configured: self.youtube_key_configured(),
            fcm_configured: self.fcm_configured(),
            tunnel_configured: self.tunnel_token_configured(),
            pairing_remaining_secs: self.pairing_window_remaining_secs(),
            update_apps: self
                .update_manifest()
                .apps
                .into_iter()
                .map(|app| app.app)
                .collect(),
            update_dir: self.update_dir().to_string_lossy().to_string(),
        }
    }

    pub fn local_library_entries(&self) -> Vec<LocalLibraryEntry> {
        self.library_entries()
            .into_iter()
            .map(|entry| {
                let source_path = self
                    .library_row(&entry.file_id)
                    .map(|row| self.config.library.video_dir.join(&row.relative_path))
                    .unwrap_or_default();
                let thumbnail_path = self.config.library.thumbnail_path(&entry.file_id);
                LocalLibraryEntry {
                    thumbnail_path: if thumbnail_path.is_file() {
                        Some(thumbnail_path)
                    } else {
                        None
                    },
                    source_path,
                    entry,
                }
            })
            .collect()
    }

    pub fn local_thumbnail_bytes(&self, file_id: &str) -> Option<Vec<u8>> {
        let row = self.library_row(file_id)?;
        let source = self.config.library.video_dir.join(&row.relative_path);
        self.ensure_thumbnail(file_id, &source, row.duration_ms);
        std::fs::read(self.config.library.thumbnail_path(file_id)).ok()
    }

    pub fn pending_thumbnail_bytes(&self, source: &std::path::Path) -> Option<Vec<u8>> {
        let ffmpeg = self.config.library.ffmpeg.as_ref()?;
        let destination = self.config.library.cache_dir.join("pending-thumb.jpg");
        if !generate_thumbnail(ffmpeg, source, &destination, None) {
            return None;
        }
        std::fs::read(&destination).ok()
    }

    pub fn tunnel_token_configured(&self) -> bool {
        self.tunnel_token
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
    }

    pub fn tunnel_token_value(&self) -> Option<String> {
        self.tunnel_token
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    pub fn set_tunnel_token(&self, token: &str) -> bool {
        let token = token.trim();
        if !valid_tunnel_token(token) {
            return false;
        }
        if let Some(path) = &self.tunnel_token_path {
            if !write_secret_file(path, token) {
                return false;
            }
        }
        let mut guard = self
            .tunnel_token
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *guard = Some(token.to_string());
        true
    }

    pub fn clear_tunnel_token(&self) -> bool {
        if let Some(path) = &self.tunnel_token_path {
            if path.exists() && std::fs::remove_file(path).is_err() {
                return false;
            }
        }
        let mut guard = self
            .tunnel_token
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *guard = None;
        true
    }
}

pub fn valid_tunnel_token(token: &str) -> bool {
    token.len() >= 20
        && token.len() <= 4096
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-' | '.'))
}

pub fn load_tunnel_token(path: Option<&std::path::Path>) -> Option<String> {
    let content = std::fs::read_to_string(path?).ok()?;
    let token = content.trim().to_string();
    if valid_tunnel_token(&token) {
        Some(token)
    } else {
        None
    }
}

pub fn write_secret_file(path: &std::path::Path, content: &str) -> bool {
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    if std::fs::write(path, content).is_err() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).is_err() {
            return false;
        }
    }
    true
}

pub fn idle_expired(
    now_ms_value: i64,
    last_activity_ms: i64,
    timeout_secs: u64,
    session_active: bool,
) -> bool {
    if timeout_secs == 0 || session_active {
        return false;
    }
    now_ms_value - last_activity_ms >= timeout_secs as i64 * 1000
}

pub fn execution_hold_needed(running: bool, session_active: bool) -> bool {
    running && session_active
}

#[cfg(windows)]
pub fn apply_execution_hold(hold: bool) {
    const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
    const ES_AWAYMODE_REQUIRED: u32 = 0x0000_0040;
    const ES_CONTINUOUS: u32 = 0x8000_0000;
    extern "system" {
        fn SetThreadExecutionState(flags: u32) -> u32;
    }
    let flags = if hold {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_AWAYMODE_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    unsafe {
        SetThreadExecutionState(flags);
    }
}

#[cfg(not(windows))]
pub fn apply_execution_hold(_hold: bool) {}

pub fn lid_policy_commands() -> Vec<Vec<String>> {
    vec![
        vec![
            "powercfg".to_string(),
            "/SETACVALUEINDEX".to_string(),
            "SCHEME_CURRENT".to_string(),
            "SUB_BUTTONS".to_string(),
            "LIDACTION".to_string(),
            "0".to_string(),
        ],
        vec![
            "powercfg".to_string(),
            "/SETACTIVE".to_string(),
            "SCHEME_CURRENT".to_string(),
        ],
    ]
}

pub fn apply_lid_policy() -> bool {
    #[cfg(windows)]
    {
        let mut ok = true;
        for command in lid_policy_commands() {
            let status = Command::new(&command[0])
                .args(&command[1..])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if !matches!(status, Ok(status) if status.success()) {
                ok = false;
            }
        }
        ok
    }
    #[cfg(not(windows))]
    {
        true
    }
}

pub fn ensure_first_run_setup(
    video_dir: &std::path::Path,
    data_dir: Option<&std::path::Path>,
) -> bool {
    let mut ok = std::fs::create_dir_all(video_dir).is_ok();
    if let Some(data_dir) = data_dir {
        ok = std::fs::create_dir_all(data_dir).is_ok() && ok;
        ok = std::fs::create_dir_all(data_dir.join(crate::update::UPDATE_DIR_NAME)).is_ok() && ok;
    }
    ok = apply_lid_policy() && ok;
    ok
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOutcome {
    NanaHostRunning,
    Clear,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartDecision {
    Allow,
    AllowWithWarning,
    Refuse,
}

pub fn classify_probe(
    status: Option<u16>,
    nana_header: bool,
    body_status_ok: bool,
) -> ProbeOutcome {
    match status {
        Some(200) => {
            if nana_header && body_status_ok {
                ProbeOutcome::NanaHostRunning
            } else {
                ProbeOutcome::Unknown
            }
        }
        Some(_) => ProbeOutcome::Clear,
        None => ProbeOutcome::Unknown,
    }
}

pub fn start_decision(outcome: ProbeOutcome, override_guard: bool) -> StartDecision {
    match outcome {
        ProbeOutcome::NanaHostRunning => {
            if override_guard {
                StartDecision::AllowWithWarning
            } else {
                StartDecision::Refuse
            }
        }
        ProbeOutcome::Clear => StartDecision::Allow,
        ProbeOutcome::Unknown => StartDecision::AllowWithWarning,
    }
}

pub async fn probe_one_host(base_url: &str) -> ProbeOutcome {
    let client = match reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(5))
        .tls_backend_preconfigured(probe_tls_config())
        .build()
    {
        Ok(client) => client,
        Err(_) => return ProbeOutcome::Unknown,
    };
    probe_one_host_with_client(&client, base_url).await
}

pub async fn probe_one_host_with_client(client: &reqwest::Client, base_url: &str) -> ProbeOutcome {
    let url = format!("{}/health", base_url.trim_end_matches('/'));
    let response = match client.get(&url).send().await {
        Ok(response) => response,
        Err(_) => return classify_probe(None, false, false),
    };
    let status = response.status().as_u16();
    let nana_header = response
        .headers()
        .get(HEALTH_HEADER_NAME)
        .and_then(|value| value.to_str().ok())
        .map(|value| value == HEALTH_HEADER_VALUE)
        .unwrap_or(false);
    let body_status_ok = if status == 200 {
        match response.text().await {
            Ok(text) => serde_json::from_str::<StatusResponse>(&text)
                .map(|parsed| parsed.status == "ok")
                .unwrap_or(false),
            Err(_) => false,
        }
    } else {
        false
    };
    classify_probe(Some(status), nana_header, body_status_ok)
}

pub fn probe_tls_config() -> rustls::ClientConfig {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("tls protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config
}

pub fn cloudflared_args() -> [&'static str; 3] {
    ["tunnel", "--no-autoupdate", "run"]
}

pub fn sanitize_tunnel_line(line: &str, token: &str) -> String {
    let cleaned = if token.is_empty() {
        line.to_string()
    } else {
        line.replace(token, "***")
    };
    let trimmed = cleaned.trim();
    let mut out: String = trimmed.chars().take(240).collect();
    if trimmed.chars().count() > 240 {
        out.push_str("...");
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelState {
    NotConfigured,
    Running,
    Exited,
    NotStarted,
    Failed,
}

impl TunnelState {
    pub fn code(&self) -> &'static str {
        match self {
            TunnelState::NotConfigured => "not_configured",
            TunnelState::Running => "running",
            TunnelState::Exited => "exited",
            TunnelState::NotStarted => "not_started",
            TunnelState::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RuntimeStatus {
    pub running: bool,
    pub tunnel: TunnelState,
    pub started_at_ms: Option<i64>,
    pub stopped_by_idle: bool,
    pub guard_warning: bool,
    pub tunnel_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeError {
    AlreadyRunning,
    OtherHostRunning,
    BindFailed,
}

impl RuntimeError {
    pub fn code(&self) -> &'static str {
        match self {
            RuntimeError::AlreadyRunning => "already_running",
            RuntimeError::OtherHostRunning => "other_host_running",
            RuntimeError::BindFailed => "bind_failed",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    pub tick_ms: u64,
    pub probe_enabled: bool,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            tick_ms: 10_000,
            probe_enabled: true,
        }
    }
}

struct RuntimeInner {
    server_task: Option<tokio::task::JoinHandle<()>>,
    watcher_task: Option<tokio::task::JoinHandle<()>>,
    started_at_ms: Option<i64>,
    guard_warning: bool,
}

pub struct HostRuntime {
    state: Arc<HostState>,
    config: RuntimeConfig,
    running: Arc<AtomicBool>,
    stopped_by_idle: Arc<AtomicBool>,
    cloudflared: Arc<Mutex<Option<Child>>>,
    tunnel_failed: Arc<AtomicBool>,
    tunnel_log: Arc<Mutex<VecDeque<String>>>,
    shutdown: Arc<Mutex<Option<tokio::sync::oneshot::Sender<()>>>>,
    inner: Mutex<RuntimeInner>,
}

impl HostRuntime {
    pub fn new(state: Arc<HostState>) -> Self {
        Self::with_config(state, RuntimeConfig::default())
    }

    pub fn with_config(state: Arc<HostState>, config: RuntimeConfig) -> Self {
        Self {
            state,
            config,
            running: Arc::new(AtomicBool::new(false)),
            stopped_by_idle: Arc::new(AtomicBool::new(false)),
            cloudflared: Arc::new(Mutex::new(None)),
            tunnel_failed: Arc::new(AtomicBool::new(false)),
            tunnel_log: Arc::new(Mutex::new(VecDeque::new())),
            shutdown: Arc::new(Mutex::new(None)),
            inner: Mutex::new(RuntimeInner {
                server_task: None,
                watcher_task: None,
                started_at_ms: None,
                guard_warning: false,
            }),
        }
    }

    pub fn state(&self) -> Arc<HostState> {
        Arc::clone(&self.state)
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub async fn start(
        &self,
        bind: SocketAddr,
        override_guard: bool,
    ) -> Result<RuntimeStatus, RuntimeError> {
        if self.is_running() {
            return Err(RuntimeError::AlreadyRunning);
        }
        let mut guard_warning = false;
        if self.config.probe_enabled {
            let outcome = probe_one_host(&self.state.config.public_base_url).await;
            match start_decision(outcome, override_guard) {
                StartDecision::Refuse => return Err(RuntimeError::OtherHostRunning),
                StartDecision::AllowWithWarning => guard_warning = true,
                StartDecision::Allow => {}
            }
        }
        let listener = tokio::net::TcpListener::bind(bind)
            .await
            .map_err(|_| RuntimeError::BindFailed)?;
        self.state.note_activity();
        self.stopped_by_idle.store(false, Ordering::Relaxed);
        self.tunnel_failed.store(false, Ordering::Relaxed);
        self.tunnel_log
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let app = build_router(Arc::clone(&self.state))
            .into_make_service_with_connect_info::<SocketAddr>();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = shutdown_rx.await;
                })
                .await;
        });
        self.running.store(true, Ordering::Relaxed);
        {
            let mut guard = self
                .shutdown
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            *guard = Some(shutdown_tx);
        }
        self.spawn_cloudflared();
        let watcher_task = self.spawn_watcher();
        {
            let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
            inner.server_task = Some(server_task);
            inner.watcher_task = Some(watcher_task);
            inner.started_at_ms = Some(now_ms());
            inner.guard_warning = guard_warning;
        }
        Ok(self.status())
    }

    pub async fn stop(&self) {
        self.stop_inner(false).await;
    }

    async fn stop_inner(&self, by_idle: bool) {
        if !self.running.swap(false, Ordering::Relaxed) {
            return;
        }
        if by_idle {
            self.stopped_by_idle.store(true, Ordering::Relaxed);
        }
        apply_execution_hold(false);
        self.kill_cloudflared();
        let shutdown = {
            let mut guard = self
                .shutdown
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            guard.take()
        };
        if let Some(shutdown) = shutdown {
            let _ = shutdown.send(());
        }
        let (server_task, watcher_task) = {
            let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
            inner.started_at_ms = None;
            (inner.server_task.take(), inner.watcher_task.take())
        };
        if let Some(watcher_task) = watcher_task {
            watcher_task.abort();
        }
        if let Some(server_task) = server_task {
            let _ = tokio::time::timeout(Duration::from_secs(5), server_task).await;
        }
    }

    pub fn status(&self) -> RuntimeStatus {
        let inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        let running = self.is_running();
        RuntimeStatus {
            running,
            tunnel: self.tunnel_state(),
            started_at_ms: if running { inner.started_at_ms } else { None },
            stopped_by_idle: self.stopped_by_idle.load(Ordering::Relaxed),
            guard_warning: inner.guard_warning,
            tunnel_error: self.tunnel_error(),
        }
    }

    fn tunnel_state(&self) -> TunnelState {
        if !self.state.tunnel_token_configured() {
            return TunnelState::NotConfigured;
        }
        if self.tunnel_failed.load(Ordering::Relaxed) {
            return TunnelState::Failed;
        }
        if !self.is_running() {
            return TunnelState::NotStarted;
        }
        let mut guard = self
            .cloudflared
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        match guard.as_mut() {
            Some(child) => match child.try_wait() {
                Ok(Some(_)) => TunnelState::Exited,
                Ok(None) => TunnelState::Running,
                Err(_) => TunnelState::Failed,
            },
            None => TunnelState::NotStarted,
        }
    }

    fn tunnel_error(&self) -> Option<String> {
        match self.tunnel_state() {
            TunnelState::Failed | TunnelState::Exited => {
                let guard = self
                    .tunnel_log
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                guard.back().cloned()
            }
            _ => None,
        }
    }

    fn note_tunnel_line(&self, line: String) {
        let mut guard = self
            .tunnel_log
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        guard.push_back(line);
        while guard.len() > 8 {
            guard.pop_front();
        }
    }

    fn spawn_cloudflared(&self) {
        let token = match self.state.tunnel_token_value() {
            Some(token) => token,
            None => return,
        };
        let binary = match locate_cloudflared() {
            Some(binary) => binary,
            None => {
                self.note_tunnel_line("cloudflared nicht gefunden".to_string());
                self.tunnel_failed.store(true, Ordering::Relaxed);
                return;
            }
        };
        let mut command = Command::new(&binary);
        command
            .args(cloudflared_args())
            .env("TUNNEL_TOKEN", &token)
            .env("NO_AUTOUPDATE", "true")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        match command.spawn() {
            Ok(mut child) => {
                if let Some(stderr) = child.stderr.take() {
                    let log = Arc::clone(&self.tunnel_log);
                    let secret = token.clone();
                    std::thread::spawn(move || {
                        let reader = BufReader::new(stderr);
                        for line in reader.lines() {
                            let line = match line {
                                Ok(line) => line,
                                Err(_) => break,
                            };
                            let cleaned = sanitize_tunnel_line(&line, &secret);
                            if cleaned.is_empty() {
                                continue;
                            }
                            let mut guard = log.lock().unwrap_or_else(|error| error.into_inner());
                            guard.push_back(cleaned);
                            while guard.len() > 8 {
                                guard.pop_front();
                            }
                        }
                    });
                }
                let mut guard = self
                    .cloudflared
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                *guard = Some(child);
            }
            Err(error) => {
                self.note_tunnel_line(sanitize_tunnel_line(
                    &format!("Start fehlgeschlagen: {}", error),
                    &token,
                ));
                self.tunnel_failed.store(true, Ordering::Relaxed);
            }
        }
    }

    fn kill_cloudflared(&self) {
        let mut guard = self
            .cloudflared
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn spawn_watcher(&self) -> tokio::task::JoinHandle<()> {
        let state = Arc::clone(&self.state);
        let running = Arc::clone(&self.running);
        let stopped_by_idle = Arc::clone(&self.stopped_by_idle);
        let cloudflared = Arc::clone(&self.cloudflared);
        let shutdown = Arc::clone(&self.shutdown);
        let tick_ms = self.config.tick_ms.max(10);
        tokio::spawn(async move {
            let mut hold_applied = false;
            loop {
                tokio::time::sleep(Duration::from_millis(tick_ms)).await;
                if !running.load(Ordering::Relaxed) {
                    break;
                }
                let session_active = state.session_active();
                let hold = execution_hold_needed(true, session_active);
                if hold != hold_applied {
                    apply_execution_hold(hold);
                    hold_applied = hold;
                }
                if state.idle_expired_now() {
                    running.store(false, Ordering::Relaxed);
                    stopped_by_idle.store(true, Ordering::Relaxed);
                    apply_execution_hold(false);
                    {
                        let mut guard = cloudflared
                            .lock()
                            .unwrap_or_else(|error| error.into_inner());
                        if let Some(mut child) = guard.take() {
                            let _ = child.kill();
                            let _ = child.wait();
                        }
                    }
                    let sender = {
                        let mut guard = shutdown.lock().unwrap_or_else(|error| error.into_inner());
                        guard.take()
                    };
                    if let Some(sender) = sender {
                        let _ = sender.send(());
                    }
                    break;
                }
            }
        })
    }
}

pub fn locate_cloudflared() -> Option<PathBuf> {
    crate::library::locate_tool("cloudflared", "NANA_CLOUDFLARED")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_logic() {
        assert!(!idle_expired(1_000, 1_000, 60, false));
        assert!(!idle_expired(60_999, 1_000, 60, false));
        assert!(idle_expired(61_000, 1_000, 60, false));
        assert!(!idle_expired(10_000_000, 1_000, 60, true));
        assert!(!idle_expired(10_000_000, 1_000, 0, false));
    }

    #[test]
    fn execution_hold_logic() {
        assert!(execution_hold_needed(true, true));
        assert!(!execution_hold_needed(true, false));
        assert!(!execution_hold_needed(false, true));
        assert!(!execution_hold_needed(false, false));
    }

    #[test]
    fn probe_classification() {
        assert_eq!(
            classify_probe(Some(200), true, true),
            ProbeOutcome::NanaHostRunning
        );
        assert_eq!(
            classify_probe(Some(200), false, true),
            ProbeOutcome::Unknown
        );
        assert_eq!(
            classify_probe(Some(200), true, false),
            ProbeOutcome::Unknown
        );
        assert_eq!(classify_probe(Some(502), false, false), ProbeOutcome::Clear);
        assert_eq!(classify_probe(Some(530), false, false), ProbeOutcome::Clear);
        assert_eq!(classify_probe(Some(404), false, false), ProbeOutcome::Clear);
        assert_eq!(classify_probe(None, false, false), ProbeOutcome::Unknown);
    }

    #[test]
    fn guard_decisions() {
        assert_eq!(
            start_decision(ProbeOutcome::NanaHostRunning, false),
            StartDecision::Refuse
        );
        assert_eq!(
            start_decision(ProbeOutcome::NanaHostRunning, true),
            StartDecision::AllowWithWarning
        );
        assert_eq!(
            start_decision(ProbeOutcome::Clear, false),
            StartDecision::Allow
        );
        assert_eq!(
            start_decision(ProbeOutcome::Unknown, false),
            StartDecision::AllowWithWarning
        );
    }

    #[test]
    fn tunnel_token_validation() {
        assert!(valid_tunnel_token("eyJhIjoi1234567890abcdef-_.+/="));
        assert!(!valid_tunnel_token("short"));
        assert!(!valid_tunnel_token("has space in the token value!!"));
        assert!(!valid_tunnel_token(""));
        assert!(!valid_tunnel_token(&"a".repeat(4097)));
    }

    #[test]
    fn cloudflared_flag_order() {
        assert_eq!(cloudflared_args(), ["tunnel", "--no-autoupdate", "run"]);
    }

    #[test]
    fn tunnel_line_sanitizes_token() {
        let line = sanitize_tunnel_line("  failed token=SECRETVALUE here  ", "SECRETVALUE");
        assert_eq!(line, "failed token=*** here");
        assert_eq!(sanitize_tunnel_line(&"x".repeat(300), "").len(), 243);
    }

    #[test]
    fn lid_policy_commands_shape() {
        let commands = lid_policy_commands();
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0][0], "powercfg");
        assert!(commands[0].contains(&"LIDACTION".to_string()));
        assert_eq!(commands[0].last().map(String::as_str), Some("0"));
        assert_eq!(commands[1][1], "/SETACTIVE");
    }
}
