use crate::{AccountSession, ClientError, NanaClient};
use nana_core::media::{
    decrypt_media_chunk, decrypt_thumbnail, MediaManifest, MEDIA_CHUNK_SIZE,
};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::UNIX_EPOCH,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const DEFAULT_CACHE_CAP_BYTES: u64 = 512 * 1024 * 1024;
pub const PREFETCH_CHUNKS: u64 = 8;

pub struct ChunkCache {
    dir: PathBuf,
    cap_bytes: u64,
    entries: HashMap<(String, u64), CacheEntry>,
    total_bytes: u64,
    access_counter: u64,
}

#[derive(Clone, Copy)]
struct CacheEntry {
    size: u64,
    last_access_seq: u64,
}

impl ChunkCache {
    pub fn open(dir: &Path, cap_bytes: u64) -> Result<Self, ClientError> {
        fs::create_dir_all(dir)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let mut found: Vec<((String, u64), u64, i64)> = Vec::new();
        let mut total_bytes = 0u64;
        if let Ok(read) = fs::read_dir(dir) {
            for entry in read.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if let Some((file_id, index)) = parse_cache_name(&name) {
                    if let Ok(metadata) = entry.metadata() {
                        let size = metadata.len();
                        total_bytes += size;
                        let modified_ms = metadata
                            .modified()
                            .ok()
                            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                            .map(|duration| duration.as_millis() as i64)
                            .unwrap_or(0);
                        found.push(((file_id, index), size, modified_ms));
                    }
                }
            }
        }
        found.sort_by_key(|(_, _, modified_ms)| *modified_ms);
        let mut entries = HashMap::new();
        let mut access_counter = 0u64;
        for (key, size, _) in found {
            access_counter += 1;
            entries.insert(
                key,
                CacheEntry {
                    size,
                    last_access_seq: access_counter,
                },
            );
        }
        let mut cache = Self {
            dir: dir.to_path_buf(),
            cap_bytes,
            entries,
            total_bytes,
            access_counter,
        };
        cache.evict_to_cap();
        Ok(cache)
    }

    fn path_for(&self, file_id: &str, chunk_index: u64) -> PathBuf {
        self.dir.join(format!("{}_{}.chunk", file_id, chunk_index))
    }

    pub fn get(&mut self, file_id: &str, chunk_index: u64) -> Option<Vec<u8>> {
        let key = (file_id.to_string(), chunk_index);
        if !self.entries.contains_key(&key) {
            return None;
        }
        let bytes = fs::read(self.path_for(file_id, chunk_index)).ok()?;
        self.access_counter += 1;
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.last_access_seq = self.access_counter;
        }
        Some(bytes)
    }

    pub fn contains(&self, file_id: &str, chunk_index: u64) -> bool {
        self.entries
            .contains_key(&(file_id.to_string(), chunk_index))
    }

    pub fn put(&mut self, file_id: &str, chunk_index: u64, ciphertext: &[u8]) {
        let key = (file_id.to_string(), chunk_index);
        if let Some(old) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(old.size);
        }
        let path = self.path_for(file_id, chunk_index);
        let temporary = path.with_extension("tmp");
        if fs::write(&temporary, ciphertext).is_err() {
            return;
        }
        if fs::rename(&temporary, &path).is_err() {
            let _ = fs::remove_file(&temporary);
            return;
        }
        let size = ciphertext.len() as u64;
        self.total_bytes += size;
        self.access_counter += 1;
        self.entries.insert(
            key,
            CacheEntry {
                size,
                last_access_seq: self.access_counter,
            },
        );
        self.evict_to_cap();
    }

    pub fn remove(&mut self, file_id: &str, chunk_index: u64) {
        let key = (file_id.to_string(), chunk_index);
        if let Some(old) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(old.size);
            let _ = fs::remove_file(self.path_for(file_id, chunk_index));
        }
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    fn evict_to_cap(&mut self) {
        while self.total_bytes > self.cap_bytes {
            let victim = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_access_seq)
                .map(|(key, _)| key.clone());
            match victim {
                Some((file_id, chunk_index)) => self.remove(&file_id, chunk_index),
                None => break,
            }
        }
    }
}

fn parse_cache_name(name: &str) -> Option<(String, u64)> {
    let stem = name.strip_suffix(".chunk")?;
    let (file_id, index) = stem.rsplit_once('_')?;
    if !nana_core::media::valid_file_id(file_id) {
        return None;
    }
    Some((file_id.to_string(), index.parse().ok()?))
}

struct MediaInner {
    client: NanaClient,
    session: AccountSession,
    session_id: String,
    media_key: Vec<u8>,
    library_key: Vec<u8>,
    cache: Mutex<ChunkCache>,
    manifests: Mutex<HashMap<String, MediaManifest>>,
    thumbnails: Mutex<HashMap<String, Vec<u8>>>,
    host_fetches: AtomicU64,
}

#[derive(Clone)]
pub struct MediaEngine {
    inner: Arc<MediaInner>,
}

impl MediaEngine {
    pub fn new(
        client: NanaClient,
        session: AccountSession,
        session_id: String,
        media_key: Vec<u8>,
        library_key: Vec<u8>,
        cache_dir: &Path,
        cache_cap_bytes: u64,
    ) -> Result<Self, ClientError> {
        let cache = ChunkCache::open(cache_dir, cache_cap_bytes)?;
        Ok(Self {
            inner: Arc::new(MediaInner {
                client,
                session,
                session_id,
                media_key,
                library_key,
                cache: Mutex::new(cache),
                manifests: Mutex::new(HashMap::new()),
                thumbnails: Mutex::new(HashMap::new()),
                host_fetches: AtomicU64::new(0),
            }),
        })
    }

    pub fn session_id(&self) -> &str {
        &self.inner.session_id
    }

    pub fn host_fetch_count(&self) -> u64 {
        self.inner.host_fetches.load(Ordering::SeqCst)
    }

    pub fn cache_total_bytes(&self) -> u64 {
        self.inner
            .cache
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .total_bytes()
    }

    pub fn cache_contains(&self, file_id: &str, chunk_index: u64) -> bool {
        self.inner
            .cache
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains(file_id, chunk_index)
    }

    pub async fn upload_keys(&self) -> Result<(), ClientError> {
        self.inner
            .client
            .upload_media_key(&self.inner.session, &self.inner.session_id, &self.inner.media_key)
            .await?;
        self.inner
            .client
            .upload_library_key(&self.inner.session, &self.inner.library_key)
            .await
    }

    pub async fn end(&self) {
        let _ = self
            .inner
            .client
            .end_media_session(&self.inner.session, &self.inner.session_id)
            .await;
    }

    pub async fn manifest(&self, file_id: &str) -> Result<MediaManifest, ClientError> {
        match self.inner.client.media_manifest(&self.inner.session, file_id).await {
            Ok(manifest) => {
                self.store_manifest(&manifest);
                Ok(manifest)
            }
            Err(ClientError::Rejected) => {
                self.upload_keys().await?;
                let manifest = self
                    .inner
                    .client
                    .media_manifest(&self.inner.session, file_id)
                    .await?;
                self.store_manifest(&manifest);
                Ok(manifest)
            }
            Err(error) => Err(error),
        }
    }

    fn store_manifest(&self, manifest: &MediaManifest) {
        let mut manifests = self
            .inner
            .manifests
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        manifests.insert(manifest.file_id.clone(), manifest.clone());
    }

    pub fn cached_manifest(&self, file_id: &str) -> Option<MediaManifest> {
        self.inner
            .manifests
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(file_id)
            .cloned()
    }

    pub async fn wait_ready(&self, file_id: &str, max_polls: u32) -> Result<MediaManifest, ClientError> {
        let mut manifest = self.manifest(file_id).await?;
        let mut polls = 0;
        while manifest.transcode_state == "transcoding" || manifest.transcode_state == "needed" {
            if polls >= max_polls {
                return Ok(manifest);
            }
            polls += 1;
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            manifest = self.manifest(file_id).await?;
        }
        Ok(manifest)
    }

    pub async fn thumbnail(&self, file_id: &str) -> Result<Vec<u8>, ClientError> {
        {
            let thumbnails = self
                .inner
                .thumbnails
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(bytes) = thumbnails.get(file_id) {
                return Ok(bytes.clone());
            }
        }
        let wire = match self
            .inner
            .client
            .fetch_thumbnail_ciphertext(&self.inner.session, file_id)
            .await
        {
            Ok(wire) => wire,
            Err(ClientError::Rejected) => {
                self.inner
                    .client
                    .upload_library_key(&self.inner.session, &self.inner.library_key)
                    .await?;
                self.inner
                    .client
                    .fetch_thumbnail_ciphertext(&self.inner.session, file_id)
                    .await?
            }
            Err(error) => return Err(error),
        };
        let plaintext = decrypt_thumbnail(&self.inner.library_key, file_id, &wire)
            .map_err(ClientError::Protocol)?;
        let mut thumbnails = self
            .inner
            .thumbnails
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        thumbnails.insert(file_id.to_string(), plaintext.clone());
        Ok(plaintext)
    }

    pub async fn chunk_plaintext(
        &self,
        file_id: &str,
        chunk_index: u64,
    ) -> Result<Vec<u8>, ClientError> {
        {
            let mut cache = self
                .inner
                .cache
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(ciphertext) = cache.get(file_id, chunk_index) {
                if let Ok(plaintext) = decrypt_media_chunk(
                    &self.inner.media_key,
                    &self.inner.session_id,
                    file_id,
                    chunk_index,
                    &ciphertext,
                ) {
                    return Ok(plaintext);
                }
                cache.remove(file_id, chunk_index);
            }
        }
        let mut last_error = ClientError::Rejected;
        for _ in 0..2 {
            match self.fetch_chunk(file_id, chunk_index).await {
                Ok(ciphertext) => {
                    match decrypt_media_chunk(
                        &self.inner.media_key,
                        &self.inner.session_id,
                        file_id,
                        chunk_index,
                        &ciphertext,
                    ) {
                        Ok(plaintext) => {
                            let mut cache = self
                                .inner
                                .cache
                                .lock()
                                .unwrap_or_else(|error| error.into_inner());
                            cache.put(file_id, chunk_index, &ciphertext);
                            return Ok(plaintext);
                        }
                        Err(error) => {
                            last_error = ClientError::Protocol(error);
                        }
                    }
                }
                Err(error) => {
                    last_error = error;
                }
            }
        }
        Err(last_error)
    }

    async fn fetch_chunk(&self, file_id: &str, chunk_index: u64) -> Result<Vec<u8>, ClientError> {
        self.inner.host_fetches.fetch_add(1, Ordering::SeqCst);
        match self
            .inner
            .client
            .media_chunk(&self.inner.session, file_id, chunk_index)
            .await
        {
            Ok(bytes) => Ok(bytes),
            Err(ClientError::Rejected) => {
                self.upload_keys().await?;
                self.inner.host_fetches.fetch_add(1, Ordering::SeqCst);
                self.inner
                    .client
                    .media_chunk(&self.inner.session, file_id, chunk_index)
                    .await
            }
            Err(error) => Err(error),
        }
    }

    pub async fn prefetch(&self, file_id: &str, from_chunk: u64, count: u64) {
        let manifest = match self.cached_manifest(file_id) {
            Some(manifest) => manifest,
            None => match self.manifest(file_id).await {
                Ok(manifest) => manifest,
                Err(_) => return,
            },
        };
        if manifest.transcode_state != "ready" {
            return;
        }
        for offset in 0..count {
            let index = from_chunk + offset;
            if index >= manifest.chunk_count {
                break;
            }
            let _ = self.chunk_plaintext(file_id, index).await;
        }
    }

    pub async fn read_range(
        &self,
        file_id: &str,
        start: u64,
        end_inclusive: u64,
    ) -> Result<Vec<u8>, ClientError> {
        let manifest = match self.cached_manifest(file_id) {
            Some(manifest) if manifest.transcode_state == "ready" => manifest,
            _ => self.wait_ready(file_id, 150).await?,
        };
        if manifest.transcode_state != "ready" || manifest.total_size == 0 {
            return Err(ClientError::Rejected);
        }
        if start >= manifest.total_size {
            return Err(ClientError::Rejected);
        }
        let end = end_inclusive.min(manifest.total_size - 1);
        let first_chunk = start / MEDIA_CHUNK_SIZE;
        let last_chunk = end / MEDIA_CHUNK_SIZE;
        let mut out = Vec::with_capacity((end - start + 1) as usize);
        for index in first_chunk..=last_chunk {
            let plaintext = self.chunk_plaintext(file_id, index).await?;
            let chunk_start = index * MEDIA_CHUNK_SIZE;
            let from = if index == first_chunk {
                (start - chunk_start) as usize
            } else {
                0
            };
            let to = if index == last_chunk {
                (end - chunk_start) as usize + 1
            } else {
                plaintext.len()
            };
            out.extend_from_slice(&plaintext[from..to]);
        }
        Ok(out)
    }

    pub async fn start_proxy(&self) -> Result<MediaProxy, ClientError> {
        MediaProxy::start(self.clone()).await
    }
}

pub struct MediaProxy {
    port: u16,
    token: String,
    task: tokio::task::JoinHandle<()>,
}

impl MediaProxy {
    async fn start(engine: MediaEngine) -> Result<Self, ClientError> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        let port = listener
            .local_addr()
            .map_err(|error| ClientError::Transport(error.to_string()))?
            .port();
        let mut token_bytes = [0u8; 16];
        getrandom::fill(&mut token_bytes)
            .map_err(|_| ClientError::Protocol("randomness unavailable".to_string()))?;
        let token = nana_core::to_hex(&token_bytes);
        let task_token = token.clone();
        let task = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let engine = engine.clone();
                        let token = task_token.clone();
                        tokio::spawn(async move {
                            handle_proxy_connection(stream, engine, token).await;
                        });
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self { port, token, task })
    }

    pub fn url_for(&self, file_id: &str) -> String {
        format!("http://127.0.0.1:{}/{}/{}", self.port, self.token, file_id)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn stop(self) {
        self.task.abort();
    }
}

async fn handle_proxy_connection(
    mut stream: tokio::net::TcpStream,
    engine: MediaEngine,
    token: String,
) {
    let request = match read_request_head(&mut stream).await {
        Some(request) => request,
        None => return,
    };
    let mut lines = request.lines();
    let request_line = match lines.next() {
        Some(line) => line.to_string(),
        None => return,
    };
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        write_status(&mut stream, 404, "Not Found").await;
        return;
    }
    let method = parts[0].to_string();
    let path = parts[1].to_string();
    let mut range_header: Option<String> = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("range") {
                range_header = Some(value.trim().to_string());
            }
        }
    }
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    if segments.len() != 2 || segments[0] != token || !nana_core::media::valid_file_id(segments[1])
    {
        write_status(&mut stream, 404, "Not Found").await;
        return;
    }
    let file_id = segments[1].to_string();
    if method != "GET" && method != "HEAD" {
        write_status(&mut stream, 404, "Not Found").await;
        return;
    }
    let manifest = match engine.wait_ready(&file_id, 150).await {
        Ok(manifest) if manifest.transcode_state == "ready" && manifest.total_size > 0 => manifest,
        _ => {
            write_status(&mut stream, 404, "Not Found").await;
            return;
        }
    };
    let total = manifest.total_size;
    let (start, end, partial) = match range_header.as_deref().and_then(|value| parse_range(value, total)) {
        Some((start, end)) => (start, end, true),
        None => (0, total - 1, false),
    };
    if start >= total {
        let response = format!(
            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            total
        );
        let _ = stream.write_all(response.as_bytes()).await;
        return;
    }
    let length = end - start + 1;
    let mut head = if partial {
        format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\n",
            start, end, total
        )
    } else {
        "HTTP/1.1 200 OK\r\n".to_string()
    };
    head.push_str(&format!(
        "Content-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        length
    ));
    if stream.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    if method == "HEAD" {
        return;
    }
    let first_chunk = start / MEDIA_CHUNK_SIZE;
    let last_chunk = end / MEDIA_CHUNK_SIZE;
    for index in first_chunk..=last_chunk {
        let plaintext = match engine.chunk_plaintext(&file_id, index).await {
            Ok(plaintext) => plaintext,
            Err(_) => return,
        };
        let chunk_start = index * MEDIA_CHUNK_SIZE;
        let from = if index == first_chunk {
            (start - chunk_start) as usize
        } else {
            0
        };
        let to = if index == last_chunk {
            (end - chunk_start) as usize + 1
        } else {
            plaintext.len()
        };
        if stream.write_all(&plaintext[from..to]).await.is_err() {
            return;
        }
        if index + 1 <= last_chunk {
            let engine = engine.clone();
            let file_id = file_id.clone();
            tokio::spawn(async move {
                engine.prefetch(&file_id, index + 1, PREFETCH_CHUNKS).await;
            });
        }
    }
}

async fn read_request_head(stream: &mut tokio::net::TcpStream) -> Option<String> {
    let mut buffer = Vec::with_capacity(4096);
    let mut chunk = [0u8; 1024];
    loop {
        if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
        if buffer.len() > 16_384 {
            return None;
        }
        match stream.read(&mut chunk).await {
            Ok(0) => break,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            Err(_) => return None,
        }
    }
    String::from_utf8(buffer).ok()
}

fn parse_range(value: &str, total: u64) -> Option<(u64, u64)> {
    let spec = value.strip_prefix("bytes=")?;
    let first = spec.split(',').next()?;
    let (start_text, end_text) = first.split_once('-')?;
    if start_text.is_empty() {
        let suffix: u64 = end_text.parse().ok()?;
        if suffix == 0 || total == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let start: u64 = start_text.parse().ok()?;
    if end_text.is_empty() {
        if start >= total {
            return Some((start, total.saturating_sub(1)));
        }
        return Some((start, total - 1));
    }
    let end: u64 = end_text.parse().ok()?;
    if end < start {
        return None;
    }
    Some((start, end.min(total - 1)))
}

async fn write_status(stream: &mut tokio::net::TcpStream, code: u16, text: &str) {
    let response = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        code, text
    );
    let _ = stream.write_all(response.as_bytes()).await;
}

#[cfg(test)]
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_lru_eviction_and_cap() {
        let dir = std::env::temp_dir().join(format!(
            "nana-cache-test-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let file_id = nana_core::media::file_id_for("a.mp4", 1, 1);
        let mut cache = ChunkCache::open(&dir, 250).unwrap();
        cache.put(&file_id, 0, &[1u8; 100]);
        cache.put(&file_id, 1, &[2u8; 100]);
        assert!(cache.get(&file_id, 0).is_some());
        cache.put(&file_id, 2, &[3u8; 100]);
        assert!(cache.total_bytes() <= 250);
        assert!(cache.contains(&file_id, 0));
        assert!(!cache.contains(&file_id, 1));
        assert!(cache.contains(&file_id, 2));
        let reopened = ChunkCache::open(&dir, 250).unwrap();
        assert!(reopened.contains(&file_id, 0));
        assert!(reopened.contains(&file_id, 2));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn range_parsing() {
        assert_eq!(parse_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(parse_range("bytes=500-", 1000), Some((500, 999)));
        assert_eq!(parse_range("bytes=-100", 1000), Some((900, 999)));
        assert_eq!(parse_range("bytes=0-9999", 1000), Some((0, 999)));
        assert_eq!(parse_range("bytes=200-100", 1000), None);
        assert_eq!(parse_range("items=0-1", 1000), None);
    }
}
