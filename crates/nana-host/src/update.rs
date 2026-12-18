use axum::{
    body::Body,
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use nana_core::update::{
    valid_update_app, valid_update_version, UpdateApp, UpdateManifest, UPDATE_APPS,
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
    sync::Arc,
};

use crate::{account_session, generic_error, HostState};

pub const UPDATE_DIR_NAME: &str = "updates";
pub const APK_CONTENT_TYPE: &str = "application/vnd.android.package-archive";

#[derive(Debug, Clone)]
pub struct UpdateConfig {
    pub dir: Option<PathBuf>,
    pub version: String,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

impl UpdateConfig {
    pub fn from_env() -> Self {
        let dir = std::env::var("NANA_UPDATE_DIR").ok().map(PathBuf::from);
        let version = std::env::var("NANA_UPDATE_VERSION")
            .ok()
            .filter(|value| valid_update_version(value))
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
        Self { dir, version }
    }

    pub fn new(dir: PathBuf, version: &str) -> Self {
        Self {
            dir: Some(dir),
            version: version.to_string(),
        }
    }
}

impl HostState {
    pub fn update_dir(&self) -> PathBuf {
        if let Some(dir) = &self.config.update.dir {
            return dir.clone();
        }
        match &self.data_dir {
            Some(data_dir) => data_dir.join(UPDATE_DIR_NAME),
            None => PathBuf::from(UPDATE_DIR_NAME),
        }
    }

    pub fn update_file_path(&self, app: &str) -> Option<PathBuf> {
        if !valid_update_app(app) {
            return None;
        }
        let path = self.update_dir().join(format!("{}.apk", app));
        if path.is_file() {
            Some(path)
        } else {
            None
        }
    }

    pub fn update_app_info(&self, app: &str) -> Option<UpdateApp> {
        let path = self.update_file_path(app)?;
        let metadata = std::fs::metadata(&path).ok()?;
        let size_bytes = metadata.len();
        let mtime_secs = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0);
        let sha256 = self.cached_sha256(app, &path, size_bytes, mtime_secs)?;
        Some(UpdateApp {
            app: app.to_string(),
            version: self.update_app_version(app),
            sha256,
            size_bytes,
        })
    }

    pub fn update_manifest(&self) -> UpdateManifest {
        let apps = UPDATE_APPS
            .iter()
            .filter_map(|app| self.update_app_info(app))
            .collect();
        UpdateManifest {
            version: self.config.update.version.clone(),
            apps,
        }
    }

    fn update_app_version(&self, app: &str) -> String {
        let version_path = self.update_dir().join(format!("{}.version", app));
        if let Ok(content) = std::fs::read_to_string(&version_path) {
            let trimmed = content.trim();
            if valid_update_version(trimmed) {
                return trimmed.to_string();
            }
        }
        self.config.update.version.clone()
    }

    fn cached_sha256(
        &self,
        app: &str,
        path: &std::path::Path,
        size_bytes: u64,
        mtime_secs: i64,
    ) -> Option<String> {
        {
            let cache = self
                .update_hash_cache
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some((cached_size, cached_mtime, cached_hash)) = cache.get(app) {
                if *cached_size == size_bytes && *cached_mtime == mtime_secs {
                    return Some(cached_hash.clone());
                }
            }
        }
        let hash = sha256_file(path)?;
        let mut cache = self
            .update_hash_cache
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        cache.insert(app.to_string(), (size_bytes, mtime_secs, hash.clone()));
        Some(hash)
    }

    fn read_update_range(&self, app: &str, start: u64, end: u64) -> Option<Vec<u8>> {
        let path = self.update_file_path(app)?;
        let mut file = File::open(&path).ok()?;
        file.seek(SeekFrom::Start(start)).ok()?;
        let len = end.checked_sub(start)?.checked_add(1)? as usize;
        let mut bytes = vec![0u8; len];
        file.read_exact(&mut bytes).ok()?;
        Some(bytes)
    }
}

pub fn sha256_file(path: &std::path::Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 65_536];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Some(nana_core::to_hex(&hasher.finalize()))
}

pub fn parse_range_header(value: &str, total_len: u64) -> Option<(u64, u64)> {
    if total_len == 0 {
        return None;
    }
    let spec = value.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None;
    }
    let (start_text, end_text) = spec.split_once('-')?;
    let start_text = start_text.trim();
    let end_text = end_text.trim();
    if start_text.is_empty() {
        let suffix: u64 = end_text.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total_len.saturating_sub(suffix);
        return Some((start, total_len - 1));
    }
    let start: u64 = start_text.parse().ok()?;
    if start >= total_len {
        return None;
    }
    if end_text.is_empty() {
        return Some((start, total_len - 1));
    }
    let end: u64 = end_text.parse().ok()?;
    if end < start {
        return None;
    }
    Some((start, end.min(total_len - 1)))
}

pub async fn update_manifest_handler(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
) -> Response {
    if account_session(&state, &headers).is_none() {
        return generic_error();
    }
    Json(state.update_manifest()).into_response()
}

pub async fn update_apk_handler(
    State(state): State<Arc<HostState>>,
    headers: HeaderMap,
    Path(app): Path<String>,
) -> Response {
    if account_session(&state, &headers).is_none() {
        return generic_error();
    }
    let info = match state.update_app_info(&app) {
        Some(info) => info,
        None => return generic_error(),
    };
    let total = info.size_bytes;
    let range_value = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.to_string());
    let (start, end, partial) = match range_value {
        Some(value) => match parse_range_header(&value, total) {
            Some((start, end)) => (start, end, true),
            None => return generic_error(),
        },
        None => {
            if total == 0 {
                return generic_error();
            }
            (0, total - 1, false)
        }
    };
    let bytes = match state.read_update_range(&app, start, end) {
        Some(bytes) => bytes,
        None => return generic_error(),
    };
    let mut response = Response::new(Body::from(bytes));
    let status = if partial {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    *response.status_mut() = status;
    let headers_out = response.headers_mut();
    headers_out.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static(APK_CONTENT_TYPE),
    );
    headers_out.insert(
        header::ACCEPT_RANGES,
        header::HeaderValue::from_static("bytes"),
    );
    if let Ok(value) = header::HeaderValue::from_str(&format!("\"{}\"", info.sha256)) {
        headers_out.insert(header::ETAG, value);
    }
    if let Ok(value) =
        header::HeaderValue::from_str(&format!("attachment; filename=\"{}.apk\"", app))
    {
        headers_out.insert(header::CONTENT_DISPOSITION, value);
    }
    if partial {
        if let Ok(value) =
            header::HeaderValue::from_str(&format!("bytes {}-{}/{}", start, end, total))
        {
            headers_out.insert(header::CONTENT_RANGE, value);
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_parsing() {
        assert_eq!(parse_range_header("bytes=0-9", 100), Some((0, 9)));
        assert_eq!(parse_range_header("bytes=10-", 100), Some((10, 99)));
        assert_eq!(parse_range_header("bytes=-10", 100), Some((90, 99)));
        assert_eq!(parse_range_header("bytes=90-999", 100), Some((90, 99)));
        assert_eq!(parse_range_header("bytes=100-", 100), None);
        assert_eq!(parse_range_header("bytes=50-40", 100), None);
        assert_eq!(parse_range_header("bytes=0-1,3-4", 100), None);
        assert_eq!(parse_range_header("items=0-9", 100), None);
        assert_eq!(parse_range_header("bytes=-0", 100), None);
        assert_eq!(parse_range_header("bytes=0-", 0), None);
    }

    #[test]
    fn sha256_file_matches_known_digest() {
        let dir = std::env::temp_dir().join(format!(
            "nana-update-sha-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.bin");
        std::fs::write(&path, b"nana").unwrap();
        let digest = sha256_file(&path).unwrap();
        let expected = nana_core::to_hex(&Sha256::digest(b"nana"));
        assert_eq!(digest, expected);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
