use base64::{engine::general_purpose::STANDARD, Engine};
use nana_core::media::{LibraryAddRequest, RescanResponse};
use nana_host::{
    library::LibraryConfig,
    runtime::{
        ensure_first_run_setup, HostRuntime, HostStatusSnapshot, LocalLibraryEntry, RuntimeError,
        RuntimeStatus,
    },
    HostConfig, HostState,
};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use crate::platform;

#[derive(Debug, Clone)]
pub struct ControllerStatus {
    pub host: HostStatusSnapshot,
    pub runtime: RuntimeStatus,
    pub battery_ok: Option<bool>,
}

pub struct HostController {
    state: Arc<HostState>,
    runtime: Arc<HostRuntime>,
    tokio_runtime: tokio::runtime::Runtime,
    bind: SocketAddr,
    data_dir: PathBuf,
    video_dir: PathBuf,
}

impl HostController {
    pub fn open_default() -> Result<Self, String> {
        platform::prepare_environment();
        Self::open(platform::data_dir(), platform::video_dir())
    }

    pub fn open(data_dir: PathBuf, video_dir: PathBuf) -> Result<Self, String> {
        std::fs::create_dir_all(&data_dir).map_err(|_| "data_dir".to_string())?;
        ensure_first_run_setup(&video_dir, Some(&data_dir));
        let cache_dir = data_dir.join("cache");
        let mut config = HostConfig::default();
        config.library = LibraryConfig::new(video_dir.clone(), cache_dir);
        let db_path = data_dir.join("nana-host.db");
        let state = HostState::open(
            db_path.to_str().ok_or_else(|| "data_dir".to_string())?,
            config,
        )
        .map_err(|_| "database".to_string())?;
        let state = Arc::new(state);
        let runtime = Arc::new(HostRuntime::new(Arc::clone(&state)));
        let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|_| "runtime".to_string())?;
        let bind = std::env::var("NANA_BIND")
            .ok()
            .and_then(|value| value.parse::<SocketAddr>().ok())
            .unwrap_or_else(|| "127.0.0.1:8788".parse().unwrap());
        Ok(Self {
            state,
            runtime,
            tokio_runtime,
            bind,
            data_dir,
            video_dir,
        })
    }

    pub fn status(&self) -> ControllerStatus {
        ControllerStatus {
            host: self.state.host_status(),
            runtime: self.runtime.status(),
            battery_ok: platform::battery_exemption_ok(),
        }
    }

    pub fn is_running(&self) -> bool {
        self.runtime.is_running()
    }

    pub async fn start(&self, override_guard: bool) -> Result<RuntimeStatus, RuntimeError> {
        let runtime = Arc::clone(&self.runtime);
        let bind = self.bind;
        let result = self
            .tokio_runtime
            .spawn(async move { runtime.start(bind, override_guard).await })
            .await;
        match result {
            Ok(Ok(status)) => {
                platform::set_foreground_service(true);
                Ok(status)
            }
            Ok(Err(error)) => Err(error),
            Err(_) => Err(RuntimeError::BindFailed),
        }
    }

    pub async fn stop(&self) {
        let runtime = Arc::clone(&self.runtime);
        let _ = self
            .tokio_runtime
            .spawn(async move { runtime.stop().await })
            .await;
        platform::set_foreground_service(false);
    }

    pub async fn connect_tunnel(&self, token: &str) -> Result<(), String> {
        if !self.state.set_tunnel_token(token) {
            return Err("token_invalid".to_string());
        }
        if self.runtime.is_running() {
            self.stop().await;
            self.start(false)
                .await
                .map_err(|error| error.code().to_string())?;
        }
        Ok(())
    }

    pub fn new_pairing_code(&self) -> Option<String> {
        self.state.open_pairing_window().ok()
    }

    pub fn reset_password(&self, username: &str) -> Option<String> {
        self.state.issue_password_reset_code(username)
    }

    pub fn set_youtube_key(&self, key: &str) -> bool {
        self.state.set_youtube_api_key(key)
    }

    pub fn import_firebase(&self, json: &str) -> bool {
        self.state.set_fcm_service_account(json)
    }

    pub fn clear_firebase(&self) -> bool {
        self.state.clear_fcm_service_account()
    }

    pub fn library_entries(&self) -> Vec<LocalLibraryEntry> {
        self.state.local_library_entries()
    }

    pub fn rescan(&self) -> RescanResponse {
        self.state.rescan_library()
    }

    pub fn add_video(&self, source: &Path, move_file: bool) -> Option<String> {
        let request = LibraryAddRequest {
            source_path: source.to_string_lossy().to_string(),
            move_file,
        };
        self.state.add_library_file(&request)
    }

    pub fn add_picked_video(&self, source: &Path, move_file: bool) -> Option<String> {
        let file_id = self.add_video(source, false)?;
        if move_file {
            platform::delete_picked_original();
            let _ = std::fs::remove_file(source);
        }
        Some(file_id)
    }

    pub fn thumbnail_data_uri(&self, file_id: &str) -> Option<String> {
        let bytes = self.state.local_thumbnail_bytes(file_id)?;
        Some(data_uri_jpeg(&bytes))
    }

    pub fn pending_thumbnail_data_uri(&self, source: &Path) -> Option<String> {
        if let Some(bytes) = platform::thumbnail_bytes_for(source) {
            return Some(data_uri_jpeg(&bytes));
        }
        let bytes = self.state.pending_thumbnail_bytes(source)?;
        Some(data_uri_jpeg(&bytes))
    }

    pub fn pick_document(&self, mime: &str) {
        platform::pick_document(mime);
    }

    pub fn take_picked_path(&self) -> Option<PathBuf> {
        platform::take_picked_path()
    }

    pub fn request_battery_exemption(&self) {
        platform::request_battery_exemption();
    }

    pub fn block_on<F: std::future::Future>(&self, future: F) -> F::Output {
        self.tokio_runtime.block_on(future)
    }

    pub async fn sleep_ms(&self, millis: u64) {
        let _ = self
            .tokio_runtime
            .spawn(async move {
                tokio::time::sleep(Duration::from_millis(millis)).await;
            })
            .await;
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn video_dir(&self) -> &Path {
        &self.video_dir
    }

    pub fn state(&self) -> Arc<HostState> {
        Arc::clone(&self.state)
    }
}

pub fn data_uri_jpeg(bytes: &[u8]) -> String {
    format!("data:image/jpeg;base64,{}", STANDARD.encode(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nana-host-app-{}-{}-{}",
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

    #[test]
    fn controller_opens_and_reports_status() {
        let dir = temp_dir("open");
        let controller =
            HostController::open(dir.join("data"), dir.join("videos")).unwrap();
        let status = controller.status();
        assert!(!status.runtime.running);
        assert_eq!(status.host.account_count, 0);
        assert!(status.host.folder_ok);
        assert!(controller.new_pairing_code().is_some());
        assert!(controller.status().host.pairing_remaining_secs.is_some());
        assert!(!controller.set_youtube_key("bad key with spaces"));
        assert!(controller.set_youtube_key("AIzaSyD1234567890abcdefghijklmnopqrstu"));
        assert!(controller.status().host.youtube_configured);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn controller_start_stop_roundtrip() {
        let dir = temp_dir("roundtrip");
        std::env::set_var("NANA_BIND", "127.0.0.1:0");
        let controller =
            HostController::open(dir.join("data"), dir.join("videos")).unwrap();
        std::env::remove_var("NANA_BIND");
        let started = controller.block_on(controller.start(true)).unwrap();
        assert!(started.running);
        assert!(controller.is_running());
        controller.block_on(controller.stop());
        assert!(!controller.is_running());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn data_uri_shape() {
        let uri = data_uri_jpeg(&[0xFF, 0xD8, 0xFF]);
        assert!(uri.starts_with("data:image/jpeg;base64,"));
    }
}
