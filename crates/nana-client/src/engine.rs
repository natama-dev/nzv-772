use crate::media::{MediaEngine, DEFAULT_CACHE_CAP_BYTES, PREFETCH_CHUNKS};
use crate::mls::{MlsParty, MlsReceived};
use crate::sync::{
    correction as compute_correction, decrypt_blob, encrypt_blob, ClockSync, Correction,
    LocalPlayer, PendingSkip, PlaybackSnapshot, QueueState, SkipMachine, SkipOutcome,
};
use crate::{AccountSession, ClientError, NanaClient};
use nana_core::{
    from_hex,
    media::{LIBRARY_EXPORTER_CONTEXT, LIBRARY_EXPORTER_LABEL, MEDIA_CHUNK_SIZE},
    sync::{
        decode_envelope, encode_envelope, valid_sync_body, AvatarRef, ItemKind, QueueItem,
        SyncBody, SyncEnvelope, BLOB_EXPORTER_LABEL, SESSION_EXPORTER_LABEL, SKIP_REQUEST_TTL_MS,
        SYNC_PAYLOAD_VERSION,
    },
    to_hex, MAX_AVATAR_BYTES, MEDIA_EXPORTER_LABEL,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};

const ENGINE_META_KEY: &str = "engine_v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatKind {
    Text(String),
    Voice { duration_ms: u32, audio: Vec<u8> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub client_msg_id: String,
    pub sender: i64,
    pub kind: ChatKind,
    pub host_ts_ms: i64,
    pub lamport: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YoutubeCurrent {
    pub item_id: String,
    pub video_id: String,
    pub duration_ms: Option<i64>,
    pub embeddable: bool,
    pub region_blocked: bool,
    pub is_live: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileData {
    pub display_name: String,
    pub avatar: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineEvent {
    Invite { session_id: String, from: i64 },
    Joined { session_id: String },
    Ended { session_id: String },
    Playback,
    QueueChanged,
    SkipRequested { request_id: String, from: i64 },
    SkipAdvanced,
    SkipDeclined,
    ItemEnded { item_id: String },
    Reaction { emote: String, from: i64 },
    ChatText { from: i64, text: String },
    ChatVoice { from: i64, duration_ms: u32 },
    ProfileUpdated { from: i64 },
    ResumeUpdated { item_id: String, position_ms: i64 },
    PresenceHeartbeat { from: i64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum PersistSession {
    Idle,
    Invited { session_id: String, inviter: i64 },
    Active { session_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ResumeEntry {
    position_ms: i64,
    version: (u64, i64),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum OutboxEntry {
    Envelope(Vec<u8>),
    BlobThenEnvelope {
        blob_id: String,
        ciphertext: Vec<u8>,
        envelope: Vec<u8>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum PendingDownloadKind {
    Voice {
        client_msg_id: String,
        sender: i64,
        duration_ms: u32,
        host_ts_ms: i64,
        lamport: u64,
    },
    Avatar {
        sender: i64,
        display_name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PendingDownload {
    kind: PendingDownloadKind,
    blob_id: String,
    nonce: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EnginePersist {
    seq: u64,
    lamport: u64,
    last_seq_by_sender: BTreeMap<i64, u64>,
    last_playback_key: (u64, i64),
    queue: QueueState,
    shared: Option<PlaybackSnapshot>,
    session: PersistSession,
    skip: SkipMachine,
    resume: BTreeMap<String, ResumeEntry>,
    chat: Vec<ChatMessage>,
    own_profile: ProfileData,
    partner_profile: Option<ProfileData>,
    outbox: VecDeque<OutboxEntry>,
    journal: Vec<(i64, Vec<u8>)>,
    watermark: i64,
    pending_downloads: Vec<PendingDownload>,
    partner_last_heartbeat_ms: Option<i64>,
    blob_root: Option<Vec<u8>>,
    ended_seen: Vec<(String, u64)>,
    install_item_id: Option<String>,
    install_lamport: u64,
}

impl Default for EnginePersist {
    fn default() -> Self {
        Self {
            seq: 0,
            lamport: 0,
            last_seq_by_sender: BTreeMap::new(),
            last_playback_key: (0, 0),
            queue: QueueState::new(),
            shared: None,
            session: PersistSession::Idle,
            skip: SkipMachine::new(),
            resume: BTreeMap::new(),
            chat: Vec::new(),
            own_profile: ProfileData {
                display_name: String::new(),
                avatar: Vec::new(),
            },
            partner_profile: None,
            outbox: VecDeque::new(),
            journal: Vec::new(),
            watermark: 0,
            pending_downloads: Vec::new(),
            partner_last_heartbeat_ms: None,
            blob_root: None,
            ended_seen: Vec::new(),
            install_item_id: None,
            install_lamport: 0,
        }
    }
}

pub struct SyncEngine {
    client: NanaClient,
    session: AccountSession,
    mls: MlsParty,
    account_id: i64,
    clock: ClockSync,
    state: EnginePersist,
    session_key: Option<Vec<u8>>,
    media: Option<MediaEngine>,
    media_cache_dir: std::path::PathBuf,
    media_cache_cap: u64,
    media_keys_uploaded: bool,
}

impl SyncEngine {
    pub fn open(
        client: NanaClient,
        session: AccountSession,
        db_path: &str,
    ) -> Result<Self, ClientError> {
        let cache_dir = std::path::PathBuf::from(format!("{}.media-cache", db_path));
        Self::open_with_media(client, session, db_path, &cache_dir, DEFAULT_CACHE_CAP_BYTES)
    }

    pub fn open_with_media(
        client: NanaClient,
        session: AccountSession,
        db_path: &str,
        media_cache_dir: &std::path::Path,
        media_cache_cap: u64,
    ) -> Result<Self, ClientError> {
        let account_id = session.account_id;
        let identity = format!("nana-imut-account-{}", account_id);
        let mls = MlsParty::open(db_path, identity.as_bytes())
            .map_err(|error| ClientError::Protocol(error))?;
        let state = match mls.storage().meta_get(ENGINE_META_KEY) {
            Ok(Some(bytes)) => postcard::from_bytes(&bytes).unwrap_or_default(),
            _ => EnginePersist::default(),
        };
        let mut engine = Self {
            client,
            session,
            mls,
            account_id,
            clock: ClockSync::new(),
            state,
            session_key: None,
            media: None,
            media_cache_dir: media_cache_dir.to_path_buf(),
            media_cache_cap,
            media_keys_uploaded: false,
        };
        engine.derive_session_key();
        let journal = engine.state.journal.clone();
        let watermark = engine.state.watermark;
        for (inbox_id, envelope_bytes) in journal {
            if inbox_id > watermark {
                if let Some(envelope) = decode_envelope(&envelope_bytes) {
                    let host_now = engine.host_now(now_ms());
                    engine.apply_envelope(&envelope, host_now);
                }
                engine.state.watermark = inbox_id;
            }
        }
        engine.state.journal.retain(|(id, _)| *id > engine.state.watermark);
        engine.persist();
        Ok(engine)
    }

    pub fn account_id(&self) -> i64 {
        self.account_id
    }

    pub fn has_group(&self) -> bool {
        self.mls.has_group()
    }

    pub fn host_now(&self, local_now_ms: i64) -> i64 {
        self.clock.host_now(local_now_ms)
    }

    pub fn set_clock_offset_ms(&mut self, offset_ms: i64) {
        self.clock.set_offset_ms(offset_ms);
    }

    pub async fn sync_clock(&mut self) -> Result<i64, ClientError> {
        for _ in 0..3 {
            let send = now_ms();
            let host = self.client.time(&self.session).await?;
            let recv = now_ms();
            self.clock.add_sample(send, host.host_unix_ms, recv);
        }
        Ok(self.clock.offset_ms())
    }

    pub async fn upload_key_package(&mut self) -> Result<(), ClientError> {
        let package = self
            .mls
            .create_key_package()
            .map_err(ClientError::Protocol)?;
        self.client.upload_key_package(&self.session, &package).await
    }

    pub async fn establish_group(&mut self) -> Result<(), ClientError> {
        let fetched = self.client.fetch_partner_key_package(&self.session).await?;
        let package = from_hex(&fetched.key_package_hex)
            .ok_or_else(|| ClientError::Protocol("invalid key package".to_string()))?;
        self.mls.create_group().map_err(ClientError::Protocol)?;
        let (welcome, _commit) = self.mls.add_partner(&package).map_err(ClientError::Protocol)?;
        self.ensure_blob_root();
        self.client.mls_send(&self.session, "welcome", &welcome).await?;
        self.upload_library_key_now().await;
        Ok(())
    }

    pub async fn upload_library_key_now(&mut self) {
        if let Some(key) = self.library_key() {
            let _ = self.client.upload_library_key(&self.session, &key).await;
        }
    }

    fn ensure_blob_root(&mut self) {
        if self.state.blob_root.is_none() && self.mls.has_group() {
            if let Ok(root) = self
                .mls
                .exporter_secret_label(BLOB_EXPORTER_LABEL, b"blob-root-v1")
            {
                self.state.blob_root = Some(root);
                self.persist();
            }
        }
    }

    fn blob_key(&mut self, blob_id: &str) -> Result<Vec<u8>, ClientError> {
        self.ensure_blob_root();
        let root = self
            .state
            .blob_root
            .clone()
            .ok_or_else(|| ClientError::Protocol("blob root unavailable".to_string()))?;
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(b"nana-imut blob key v1");
        hasher.update(&root);
        hasher.update(blob_id.as_bytes());
        Ok(hasher.finalize().to_vec())
    }

    fn derive_session_key(&mut self) {
        self.session_key = match &self.state.session {
            PersistSession::Active { session_id } => self
                .mls
                .exporter_secret_label(SESSION_EXPORTER_LABEL, session_id.as_bytes())
                .ok(),
            _ => None,
        };
    }

    pub fn session_key(&self) -> Option<&[u8]> {
        self.session_key.as_deref()
    }

    pub fn media_key(&self) -> Option<Vec<u8>> {
        let session_id = self.active_session_id()?;
        self.mls
            .exporter_secret_label(MEDIA_EXPORTER_LABEL, session_id.as_bytes())
            .ok()
    }

    pub fn library_key(&self) -> Option<Vec<u8>> {
        if !self.mls.has_group() {
            return None;
        }
        self.mls
            .exporter_secret_label(LIBRARY_EXPORTER_LABEL, LIBRARY_EXPORTER_CONTEXT)
            .ok()
    }

    pub fn media_engine(&self) -> Option<MediaEngine> {
        self.media.clone()
    }

    pub fn current_local_file(&self) -> Option<String> {
        let item_id = self.state.shared.as_ref()?.item_id.as_ref()?;
        match &self.state.queue.get(item_id)?.kind {
            ItemKind::Local { file_id } => Some(file_id.clone()),
            ItemKind::Youtube { .. } => None,
        }
    }

    fn build_media_engine(&mut self) -> Option<MediaEngine> {
        if let Some(media) = &self.media {
            if Some(media.session_id()) == self.active_session_id().as_deref() {
                return Some(media.clone());
            }
        }
        let session_id = self.active_session_id()?;
        let media_key = self.media_key()?;
        let library_key = self.library_key()?;
        let media = MediaEngine::new(
            self.client.clone(),
            self.session.clone(),
            session_id,
            media_key,
            library_key,
            &self.media_cache_dir,
            self.media_cache_cap,
        )
        .ok()?;
        self.media = Some(media.clone());
        self.media_keys_uploaded = false;
        Some(media)
    }

    async fn ensure_media_for_current(&mut self) {
        if !self.in_session() {
            if let Some(media) = self.media.take() {
                media.end().await;
            }
            self.media_keys_uploaded = false;
            return;
        }
        let media = match self.build_media_engine() {
            Some(media) => media,
            None => return,
        };
        if !self.media_keys_uploaded {
            if media.upload_keys().await.is_ok() {
                self.media_keys_uploaded = true;
            }
        }
        if let Some(file_id) = self.current_local_file() {
            if let Ok(manifest) = media.manifest(&file_id).await {
                if manifest.transcode_state == "ready" {
                    if let Some(shared) = &self.state.shared {
                        let position_ms = shared.shared_position(self.host_now(now_ms()));
                        let duration_ms = manifest.duration_ms.unwrap_or(0);
                        if duration_ms > 0 && manifest.total_size > 0 {
                            let offset = manifest.total_size
                                * position_ms.max(0) as u64
                                / duration_ms as u64;
                            let chunk = offset / MEDIA_CHUNK_SIZE;
                            media.prefetch(&file_id, chunk, PREFETCH_CHUNKS).await;
                        } else {
                            media.prefetch(&file_id, 0, PREFETCH_CHUNKS).await;
                        }
                    }
                }
            }
        }
    }

    pub fn in_session(&self) -> bool {
        matches!(self.state.session, PersistSession::Active { .. })
    }

    pub fn invited_session(&self) -> Option<&str> {
        match &self.state.session {
            PersistSession::Invited { session_id, .. } => Some(session_id),
            _ => None,
        }
    }

    fn active_session_id(&self) -> Option<String> {
        match &self.state.session {
            PersistSession::Active { session_id } => Some(session_id.clone()),
            _ => None,
        }
    }

    fn persist(&self) {
        if let Ok(bytes) = postcard::to_allocvec(&self.state) {
            let _ = self.mls.storage().meta_set(ENGINE_META_KEY, &bytes);
        }
    }

    fn next_counters(&self) -> (u64, u64) {
        (self.state.seq + 1, self.state.lamport + 1)
    }

    fn compose(&mut self, body: SyncBody) -> Vec<u8> {
        let (seq, lamport) = self.next_counters();
        self.state.seq = seq;
        self.state.lamport = lamport;
        let envelope = SyncEnvelope {
            version: SYNC_PAYLOAD_VERSION,
            sender_account_id: self.account_id,
            seq,
            lamport,
            body,
        };
        encode_envelope(&envelope)
    }

    async fn enqueue_and_flush(&mut self, entry: OutboxEntry) {
        self.state.outbox.push_back(entry);
        self.persist();
        self.flush_outbox().await;
    }

    pub async fn flush_outbox(&mut self) {
        loop {
            let entry = match self.state.outbox.front() {
                Some(entry) => entry.clone(),
                None => break,
            };
            let sent = match &entry {
                OutboxEntry::Envelope(bytes) => self.send_envelope_bytes(bytes).await,
                OutboxEntry::BlobThenEnvelope {
                    blob_id,
                    ciphertext,
                    envelope,
                } => match self
                    .client
                    .upload_blob(&self.session, blob_id, ciphertext)
                    .await
                {
                    Ok(_) => self.send_envelope_bytes(envelope).await,
                    Err(_) => false,
                },
            };
            if !sent {
                break;
            }
            self.state.outbox.pop_front();
            self.persist();
        }
    }

    async fn send_envelope_bytes(&mut self, bytes: &[u8]) -> bool {
        let ciphertext = match self.mls.encrypt(bytes) {
            Ok(ciphertext) => ciphertext,
            Err(_) => return false,
        };
        self.client
            .mls_send(&self.session, "application", &ciphertext)
            .await
            .is_ok()
    }

    pub fn outbox_len(&self) -> usize {
        self.state.outbox.len()
    }

    pub async fn poll(&mut self, local_now_ms: i64) -> Result<Vec<EngineEvent>, ClientError> {
        let inbox = self.client.mls_inbox(&self.session).await?;
        let mut ack_ids: Vec<i64> = Vec::new();
        for entry in &inbox.messages {
            let payload = match from_hex(&entry.payload_hex) {
                Some(payload) => payload,
                None => {
                    ack_ids.push(entry.id);
                    continue;
                }
            };
            match entry.kind.as_str() {
                "welcome" => {
                    if self.mls.has_group() {
                        ack_ids.push(entry.id);
                    } else if self.mls.join_group(&payload).is_ok() {
                        self.derive_session_key();
                        self.ensure_blob_root();
                        self.upload_library_key_now().await;
                        ack_ids.push(entry.id);
                    }
                }
                "application" => {
                    match self.mls.decrypt(&payload) {
                        Ok(MlsReceived::Application(plaintext)) => {
                            self.state.journal.push((entry.id, plaintext));
                            self.persist();
                        }
                        Ok(_) => {}
                        Err(_) => {}
                    }
                    ack_ids.push(entry.id);
                }
                "commit" | "proposal" => {
                    let _ = self.mls.decrypt(&payload);
                    ack_ids.push(entry.id);
                }
                _ => {
                    ack_ids.push(entry.id);
                }
            }
        }
        let host_now = self.host_now(local_now_ms);
        let mut events = Vec::new();
        let journal = self.state.journal.clone();
        for (inbox_id, envelope_bytes) in journal {
            if inbox_id > self.state.watermark {
                if let Some(envelope) = decode_envelope(&envelope_bytes) {
                    events.extend(self.apply_envelope(&envelope, host_now));
                }
                self.state.watermark = inbox_id;
            }
        }
        self.state.journal.retain(|(id, _)| *id > self.state.watermark);
        self.persist();
        if !ack_ids.is_empty() {
            let _ = self.client.mls_ack(&self.session, &ack_ids).await;
        }
        if events
            .iter()
            .any(|event| matches!(event, EngineEvent::Joined { .. }))
        {
            self.broadcast_playback().await;
        }
        events.extend(self.process_downloads().await);
        self.flush_outbox().await;
        self.ensure_media_for_current().await;
        Ok(events)
    }

    async fn process_downloads(&mut self) -> Vec<EngineEvent> {
        let mut events = Vec::new();
        let pending = self.state.pending_downloads.clone();
        let mut remaining = Vec::new();
        for download in pending {
            let applied = self.apply_download(&download).await;
            match applied {
                Some(event) => {
                    events.push(event);
                    self.persist();
                    let _ = self
                        .client
                        .delete_blob(&self.session, &download.blob_id)
                        .await;
                }
                None => remaining.push(download),
            }
        }
        self.state.pending_downloads = remaining;
        self.persist();
        events
    }

    async fn apply_download(&mut self, download: &PendingDownload) -> Option<EngineEvent> {
        let ciphertext = self
            .client
            .download_blob(&self.session, &download.blob_id)
            .await
            .ok()?;
        let key = self.blob_key(&download.blob_id).ok()?;
        let plaintext = decrypt_blob(&key, &download.nonce, &ciphertext).ok()?;
        match &download.kind {
            PendingDownloadKind::Voice {
                client_msg_id,
                sender,
                duration_ms,
                host_ts_ms,
                lamport,
            } => {
                if self.chat_contains(client_msg_id) {
                    return Some(EngineEvent::ChatVoice {
                        from: *sender,
                        duration_ms: *duration_ms,
                    });
                }
                self.state.chat.push(ChatMessage {
                    client_msg_id: client_msg_id.clone(),
                    sender: *sender,
                    kind: ChatKind::Voice {
                        duration_ms: *duration_ms,
                        audio: plaintext,
                    },
                    host_ts_ms: *host_ts_ms,
                    lamport: *lamport,
                });
                Some(EngineEvent::ChatVoice {
                    from: *sender,
                    duration_ms: *duration_ms,
                })
            }
            PendingDownloadKind::Avatar {
                sender,
                display_name,
            } => {
                self.state.partner_profile = Some(ProfileData {
                    display_name: display_name.clone(),
                    avatar: plaintext,
                });
                Some(EngineEvent::ProfileUpdated { from: *sender })
            }
        }
    }

    fn chat_contains(&self, client_msg_id: &str) -> bool {
        self.state
            .chat
            .iter()
            .any(|message| message.client_msg_id == client_msg_id)
    }

    fn apply_envelope(&mut self, envelope: &SyncEnvelope, host_now_ms: i64) -> Vec<EngineEvent> {
        let sender = envelope.sender_account_id;
        if sender == self.account_id {
            return Vec::new();
        }
        let last = self
            .state
            .last_seq_by_sender
            .get(&sender)
            .copied()
            .unwrap_or(0);
        if envelope.seq <= last {
            return Vec::new();
        }
        self.state.last_seq_by_sender.insert(sender, envelope.seq);
        if envelope.lamport > self.state.lamport {
            self.state.lamport = envelope.lamport;
        }
        if !valid_sync_body(&envelope.body) {
            return Vec::new();
        }
        let mut events = Vec::new();
        match &envelope.body {
            SyncBody::SessionInvite { session_id } => {
                let accept = match &self.state.session {
                    PersistSession::Idle => true,
                    PersistSession::Active {
                        session_id: mine,
                    } => session_id.as_str() < mine.as_str(),
                    PersistSession::Invited { .. } => false,
                };
                if accept {
                    self.state.session = PersistSession::Invited {
                        session_id: session_id.clone(),
                        inviter: sender,
                    };
                    self.session_key = None;
                    self.state.skip.clear();
                    events.push(EngineEvent::Invite {
                        session_id: session_id.clone(),
                        from: sender,
                    });
                }
            }
            SyncBody::SessionJoin { session_id } => {
                if self.active_session_id().as_deref() == Some(session_id.as_str()) {
                    events.push(EngineEvent::Joined {
                        session_id: session_id.clone(),
                    });
                }
            }
            SyncBody::SessionEnd { session_id } => {
                let matches_session = match &self.state.session {
                    PersistSession::Active { session_id: id } => id == session_id,
                    PersistSession::Invited { session_id: id, .. } => id == session_id,
                    PersistSession::Idle => false,
                };
                if matches_session {
                    self.save_resume(host_now_ms);
                    self.state.session = PersistSession::Idle;
                    self.session_key = None;
                    self.state.skip.clear();
                    events.push(EngineEvent::Ended {
                        session_id: session_id.clone(),
                    });
                }
            }
            SyncBody::PlaybackState {
                session_id,
                item_id,
                position_ms,
                playing,
                rate_milli,
                host_ts_ms,
            } => {
                if self.active_session_id().as_deref() == Some(session_id.as_str()) {
                    let key = (envelope.lamport, sender);
                    if key > self.state.last_playback_key {
                        self.state.last_playback_key = key;
                        self.state.shared = Some(PlaybackSnapshot {
                            item_id: item_id.clone(),
                            position_ms: *position_ms,
                            playing: *playing,
                            rate_milli: *rate_milli,
                            host_ts_ms: *host_ts_ms,
                        });
                        self.state.install_item_id = item_id.clone();
                        self.state.install_lamport = envelope.lamport;
                        if let Some(item_id) = item_id {
                            self.store_resume(item_id, *position_ms, key);
                        }
                        events.push(EngineEvent::Playback);
                    }
                }
            }
            SyncBody::QueueAdd { item } => {
                self.state.queue.apply_add(item.clone());
                events.push(EngineEvent::QueueChanged);
            }
            SyncBody::QueueRemove { item_id } => {
                self.state.queue.apply_remove(item_id);
                events.push(EngineEvent::QueueChanged);
            }
            SyncBody::QueueMove {
                item_id,
                order_key,
            } => {
                self.state
                    .queue
                    .apply_move(item_id, *order_key, (envelope.lamport, sender));
                events.push(EngineEvent::QueueChanged);
            }
            SyncBody::SkipRequest {
                session_id,
                request_id,
                from_item_id,
                expires_host_ms,
            } => {
                if self.active_session_id().as_deref() == Some(session_id.as_str()) {
                    let accepted = self.state.skip.request(
                        PendingSkip {
                            request_id: request_id.clone(),
                            from_item_id: from_item_id.clone(),
                            requester: sender,
                            expires_host_ms: *expires_host_ms,
                        },
                        host_now_ms,
                    );
                    if accepted {
                        events.push(EngineEvent::SkipRequested {
                            request_id: request_id.clone(),
                            from: sender,
                        });
                    }
                }
            }
            SyncBody::SkipApprove { request_id } => {
                let outcome = self.state.skip.approve(request_id, sender, host_now_ms);
                if outcome == SkipOutcome::Advanced {
                    self.advance_local(host_now_ms);
                    events.push(EngineEvent::SkipAdvanced);
                }
            }
            SyncBody::SkipDecline { request_id } => {
                let outcome = self.state.skip.decline(request_id, sender);
                if outcome == SkipOutcome::Declined {
                    events.push(EngineEvent::SkipDeclined);
                }
            }
            SyncBody::ItemEnded {
                session_id,
                item_id,
                ended_seq,
            } => {
                if self.active_session_id().as_deref() == Some(session_id.as_str())
                    && self.advance_from_ended(item_id, *ended_seq, host_now_ms)
                {
                    events.push(EngineEvent::ItemEnded {
                        item_id: item_id.clone(),
                    });
                    events.push(EngineEvent::Playback);
                }
            }
            SyncBody::Reaction { emote } => {
                events.push(EngineEvent::Reaction {
                    emote: emote.clone(),
                    from: sender,
                });
            }
            SyncBody::PresenceHeartbeat { host_ts_ms } => {
                self.state.partner_last_heartbeat_ms = Some(*host_ts_ms);
                events.push(EngineEvent::PresenceHeartbeat { from: sender });
            }
            SyncBody::ChatText {
                client_msg_id,
                text,
            } => {
                if !self.chat_contains(client_msg_id) {
                    self.state.chat.push(ChatMessage {
                        client_msg_id: client_msg_id.clone(),
                        sender,
                        kind: ChatKind::Text(text.clone()),
                        host_ts_ms: host_now_ms,
                        lamport: envelope.lamport,
                    });
                    events.push(EngineEvent::ChatText {
                        from: sender,
                        text: text.clone(),
                    });
                }
            }
            SyncBody::ChatVoiceNote {
                client_msg_id,
                blob_id,
                nonce,
                duration_ms,
            } => {
                if !self.chat_contains(client_msg_id)
                    && !self.state.pending_downloads.iter().any(|download| {
                        matches!(&download.kind, PendingDownloadKind::Voice { client_msg_id: id, .. } if id == client_msg_id)
                    })
                {
                    self.state.pending_downloads.push(PendingDownload {
                        kind: PendingDownloadKind::Voice {
                            client_msg_id: client_msg_id.clone(),
                            sender,
                            duration_ms: *duration_ms,
                            host_ts_ms: host_now_ms,
                            lamport: envelope.lamport,
                        },
                        blob_id: blob_id.clone(),
                        nonce: nonce.clone(),
                    });
                }
            }
            SyncBody::ProfileUpdate {
                display_name,
                avatar,
            } => match avatar {
                AvatarRef::Inline(bytes) => {
                    self.state.partner_profile = Some(ProfileData {
                        display_name: display_name.clone(),
                        avatar: bytes.clone(),
                    });
                    events.push(EngineEvent::ProfileUpdated { from: sender });
                }
                AvatarRef::Blob { blob_id, nonce } => {
                    self.state.pending_downloads.push(PendingDownload {
                        kind: PendingDownloadKind::Avatar {
                            sender,
                            display_name: display_name.clone(),
                        },
                        blob_id: blob_id.clone(),
                        nonce: nonce.clone(),
                    });
                }
            },
            SyncBody::ResumePoint {
                item_id,
                position_ms,
            } => {
                let key = (envelope.lamport, sender);
                if self.store_resume(item_id, *position_ms, key) {
                    events.push(EngineEvent::ResumeUpdated {
                        item_id: item_id.clone(),
                        position_ms: *position_ms,
                    });
                }
            }
        }
        events
    }

    fn store_resume(&mut self, item_id: &str, position_ms: i64, version: (u64, i64)) -> bool {
        match self.state.resume.get(item_id) {
            Some(existing) if existing.version >= version => false,
            _ => {
                self.state.resume.insert(
                    item_id.to_string(),
                    ResumeEntry {
                        position_ms,
                        version,
                    },
                );
                true
            }
        }
    }

    fn save_resume(&mut self, host_now_ms: i64) {
        if let Some(shared) = self.state.shared.clone() {
            if let Some(item_id) = &shared.item_id {
                let position = shared.shared_position(host_now_ms);
                self.state.lamport += 1;
                let version = (self.state.lamport, self.account_id);
                self.store_resume(item_id, position, version);
            }
        }
    }

    fn advance_local(&mut self, host_now_ms: i64) {
        let current = self
            .state
            .shared
            .as_ref()
            .and_then(|shared| shared.item_id.clone());
        let next = self.state.queue.next_after(current.as_deref());
        let playing = self.state.shared.as_ref().map(|s| s.playing).unwrap_or(false);
        let rate = self.state.shared.as_ref().map(|s| s.rate_milli).unwrap_or(1000);
        let position = next
            .as_ref()
            .and_then(|item_id| self.state.resume.get(item_id))
            .map(|entry| entry.position_ms)
            .unwrap_or(0);
        self.state.shared = Some(PlaybackSnapshot {
            item_id: next.clone(),
            position_ms: position,
            playing: playing && next.is_some(),
            rate_milli: rate,
            host_ts_ms: host_now_ms,
        });
        self.state.install_item_id = next.clone();
        self.state.install_lamport = self.state.lamport;
        if let Some(item_id) = &next {
            let version = (self.state.lamport, self.account_id);
            self.store_resume(item_id, position, version);
        }
    }

    fn advance_from_ended(&mut self, item_id: &str, ended_seq: u64, host_now_ms: i64) -> bool {
        let mark = (item_id.to_string(), ended_seq);
        if self.state.ended_seen.contains(&mark) {
            return false;
        }
        self.state.ended_seen.push(mark);
        if self.state.ended_seen.len() > 128 {
            let excess = self.state.ended_seen.len() - 128;
            self.state.ended_seen.drain(..excess);
        }
        let current = self
            .state
            .shared
            .as_ref()
            .and_then(|shared| shared.item_id.clone());
        if current.as_deref() != Some(item_id) {
            return false;
        }
        if ended_seq != self.state.install_lamport {
            return false;
        }
        let version = (self.state.lamport + 1, self.account_id);
        self.store_resume(item_id, 0, version);
        self.advance_local(host_now_ms);
        true
    }

    pub async fn report_item_ended(&mut self, local_now_ms: i64, item_id: &str) -> bool {
        let session_id = match self.active_session_id() {
            Some(session_id) => session_id,
            None => return false,
        };
        let host_now = self.host_now(local_now_ms);
        let ended_seq = self.state.install_lamport;
        if !self.advance_from_ended(item_id, ended_seq, host_now) {
            self.persist();
            return false;
        }
        let ended = self.compose(SyncBody::ItemEnded {
            session_id,
            item_id: item_id.to_string(),
            ended_seq,
        });
        self.enqueue_and_flush(OutboxEntry::Envelope(ended)).await;
        let resume = self.compose(SyncBody::ResumePoint {
            item_id: item_id.to_string(),
            position_ms: 0,
        });
        self.enqueue_and_flush(OutboxEntry::Envelope(resume)).await;
        self.broadcast_playback().await;
        self.ensure_media_for_current().await;
        true
    }

    pub fn install_lamport(&self) -> u64 {
        self.state.install_lamport
    }

    async fn broadcast_playback(&mut self) {
        let session_id = match self.active_session_id() {
            Some(session_id) => session_id,
            None => return,
        };
        let shared = match self.state.shared.clone() {
            Some(shared) => shared,
            None => return,
        };
        let envelope = self.compose(SyncBody::PlaybackState {
            session_id,
            item_id: shared.item_id.clone(),
            position_ms: shared.position_ms,
            playing: shared.playing,
            rate_milli: shared.rate_milli,
            host_ts_ms: shared.host_ts_ms,
        });
        self.state.last_playback_key = (self.state.lamport, self.account_id);
        self.state.install_item_id = shared.item_id.clone();
        self.state.install_lamport = self.state.lamport;
        self.enqueue_and_flush(OutboxEntry::Envelope(envelope)).await;
    }

    pub async fn start_session(&mut self, local_now_ms: i64) -> Result<String, ClientError> {
        if self.in_session() {
            return Err(ClientError::Protocol("session already active".to_string()));
        }
        if matches!(self.state.session, PersistSession::Invited { .. }) {
            return Err(ClientError::Protocol(
                "partner invite pending; join instead".to_string(),
            ));
        }
        let session_id = random_hex(16)?;
        let host_now = self.host_now(local_now_ms);
        self.state.session = PersistSession::Active {
            session_id: session_id.clone(),
        };
        self.derive_session_key();
        if self.state.shared.is_none() {
            let first = self.state.queue.next_after(None);
            let position = first
                .as_ref()
                .and_then(|item_id| self.state.resume.get(item_id))
                .map(|entry| entry.position_ms)
                .unwrap_or(0);
            self.state.shared = Some(PlaybackSnapshot {
                item_id: first,
                position_ms: position,
                playing: false,
                rate_milli: 1000,
                host_ts_ms: host_now,
            });
        } else if let Some(shared) = &mut self.state.shared {
            let position = shared.shared_position(host_now);
            shared.position_ms = position;
            shared.host_ts_ms = host_now;
            shared.playing = false;
        }
        let invite = self.compose(SyncBody::SessionInvite {
            session_id: session_id.clone(),
        });
        self.enqueue_and_flush(OutboxEntry::Envelope(invite)).await;
        self.send_resume_for_current().await;
        self.broadcast_playback().await;
        self.ensure_media_for_current().await;
        Ok(session_id)
    }

    pub async fn join_session(&mut self, local_now_ms: i64) -> Result<(), ClientError> {
        let session_id = match &self.state.session {
            PersistSession::Invited { session_id, .. } => session_id.clone(),
            _ => return Err(ClientError::Protocol("no pending invite".to_string())),
        };
        let _ = local_now_ms;
        self.state.session = PersistSession::Active {
            session_id: session_id.clone(),
        };
        self.derive_session_key();
        let join = self.compose(SyncBody::SessionJoin { session_id });
        self.enqueue_and_flush(OutboxEntry::Envelope(join)).await;
        self.send_resume_for_current().await;
        self.build_media_engine();
        Ok(())
    }

    async fn send_resume_for_current(&mut self) {
        let current = self
            .state
            .shared
            .as_ref()
            .and_then(|shared| shared.item_id.clone())
            .or_else(|| self.state.queue.next_after(None));
        if let Some(item_id) = current {
            if let Some(entry) = self.state.resume.get(&item_id).cloned() {
                let envelope = self.compose(SyncBody::ResumePoint {
                    item_id,
                    position_ms: entry.position_ms,
                });
                self.enqueue_and_flush(OutboxEntry::Envelope(envelope)).await;
            }
        }
    }

    pub async fn end_session(&mut self, local_now_ms: i64) {
        let session_id = match self.active_session_id() {
            Some(session_id) => session_id,
            None => return,
        };
        let host_now = self.host_now(local_now_ms);
        self.save_resume(host_now);
        let envelope = self.compose(SyncBody::SessionEnd { session_id });
        self.state.session = PersistSession::Idle;
        self.session_key = None;
        self.state.skip.clear();
        if let Some(media) = self.media.take() {
            media.end().await;
        }
        self.media_keys_uploaded = false;
        self.enqueue_and_flush(OutboxEntry::Envelope(envelope)).await;
    }

    pub async fn play(&mut self, local_now_ms: i64, position_ms: i64) {
        self.set_playback(local_now_ms, position_ms, true, None).await;
    }

    pub async fn pause(&mut self, local_now_ms: i64, position_ms: i64) {
        self.set_playback(local_now_ms, position_ms, false, None).await;
        let host_now = self.host_now(local_now_ms);
        self.save_resume(host_now);
        self.persist();
    }

    pub async fn seek(&mut self, local_now_ms: i64, position_ms: i64) {
        let playing = self.state.shared.as_ref().map(|s| s.playing).unwrap_or(false);
        self.set_playback(local_now_ms, position_ms, playing, None).await;
    }

    pub async fn set_rate(&mut self, local_now_ms: i64, position_ms: i64, rate_milli: u32) {
        let playing = self.state.shared.as_ref().map(|s| s.playing).unwrap_or(false);
        self.set_playback(local_now_ms, position_ms, playing, Some(rate_milli))
            .await;
    }

    pub async fn set_item(
        &mut self,
        local_now_ms: i64,
        item_id: Option<String>,
        position_ms: i64,
        playing: bool,
    ) {
        let host_now = self.host_now(local_now_ms);
        let rate = self.state.shared.as_ref().map(|s| s.rate_milli).unwrap_or(1000);
        self.state.shared = Some(PlaybackSnapshot {
            item_id,
            position_ms,
            playing,
            rate_milli: rate,
            host_ts_ms: host_now,
        });
        self.broadcast_playback().await;
        self.ensure_media_for_current().await;
    }

    async fn set_playback(
        &mut self,
        local_now_ms: i64,
        position_ms: i64,
        playing: bool,
        rate_milli: Option<u32>,
    ) {
        let host_now = self.host_now(local_now_ms);
        let current = self.state.shared.clone().unwrap_or(PlaybackSnapshot {
            item_id: self.state.queue.next_after(None),
            position_ms: 0,
            playing: false,
            rate_milli: 1000,
            host_ts_ms: host_now,
        });
        self.state.shared = Some(PlaybackSnapshot {
            item_id: current.item_id,
            position_ms,
            playing,
            rate_milli: rate_milli.unwrap_or(current.rate_milli),
            host_ts_ms: host_now,
        });
        self.broadcast_playback().await;
    }

    pub fn correction(&self, local: &LocalPlayer, local_now_ms: i64) -> Correction {
        if !self.in_session() {
            return Correction::None;
        }
        match &self.state.shared {
            Some(shared) => compute_correction(local, shared, self.host_now(local_now_ms)),
            None => Correction::None,
        }
    }

    pub fn shared(&self) -> Option<&PlaybackSnapshot> {
        self.state.shared.as_ref()
    }

    pub fn shared_position(&self, local_now_ms: i64) -> Option<i64> {
        self.state
            .shared
            .as_ref()
            .map(|shared| shared.shared_position(self.host_now(local_now_ms)))
    }

    pub async fn add_queue_item(
        &mut self,
        kind: ItemKind,
        title: &str,
        duration_ms: Option<i64>,
    ) -> String {
        let (seq, lamport) = self.next_counters();
        let item_id = format!("{}-{}", self.account_id, seq);
        let item = QueueItem {
            item_id: item_id.clone(),
            kind,
            title: title.to_string(),
            duration_ms,
            order_key: self.state.queue.order_key_for_append(lamport, self.account_id),
            order_version: (lamport, self.account_id),
        };
        self.state.queue.apply_add(item.clone());
        let envelope = self.compose(SyncBody::QueueAdd { item });
        self.enqueue_and_flush(OutboxEntry::Envelope(envelope)).await;
        item_id
    }

    pub async fn add_queue_youtube(
        &mut self,
        video: &nana_core::youtube::YoutubeVideo,
    ) -> String {
        self.add_queue_item(
            ItemKind::Youtube {
                video_id: video.video_id.clone(),
                channel_title: video.channel_title.clone(),
                thumbnail_url: video.thumbnail_url.clone(),
                embeddable: video.embeddable,
                region_blocked: video.region_blocked,
                is_live: video.is_live,
            },
            &video.title,
            video.duration_ms,
        )
        .await
    }

    pub fn current_youtube(&self) -> Option<YoutubeCurrent> {
        let item_id = self.state.shared.as_ref()?.item_id.as_ref()?;
        let item = self.state.queue.get(item_id)?;
        match &item.kind {
            ItemKind::Youtube {
                video_id,
                embeddable,
                region_blocked,
                is_live,
                ..
            } => Some(YoutubeCurrent {
                item_id: item_id.clone(),
                video_id: video_id.clone(),
                duration_ms: item.duration_ms,
                embeddable: *embeddable,
                region_blocked: *region_blocked,
                is_live: *is_live,
            }),
            ItemKind::Local { .. } => None,
        }
    }

    pub async fn youtube_search(
        &self,
        query: &str,
        page_token: Option<&str>,
    ) -> Result<nana_core::youtube::YoutubeSearchResponse, crate::YoutubeError> {
        self.client.youtube_search(&self.session, query, page_token).await
    }

    pub async fn youtube_resolve(
        &self,
        url_or_id: &str,
    ) -> Result<nana_core::youtube::YoutubeVideo, crate::YoutubeError> {
        self.client.youtube_resolve(&self.session, url_or_id).await
    }

    pub async fn remove_queue_item(&mut self, item_id: &str) {
        self.state.queue.apply_remove(item_id);
        let envelope = self.compose(SyncBody::QueueRemove {
            item_id: item_id.to_string(),
        });
        self.enqueue_and_flush(OutboxEntry::Envelope(envelope)).await;
    }

    pub async fn move_queue_item(&mut self, item_id: &str, target_index: usize) {
        let order_key = self.state.queue.order_key_for_move(item_id, target_index);
        let (_seq, lamport) = self.next_counters();
        self.state
            .queue
            .apply_move(item_id, order_key, (lamport, self.account_id));
        let envelope = self.compose(SyncBody::QueueMove {
            item_id: item_id.to_string(),
            order_key,
        });
        self.enqueue_and_flush(OutboxEntry::Envelope(envelope)).await;
    }

    pub fn queue(&self) -> &QueueState {
        &self.state.queue
    }

    pub async fn request_skip(&mut self, local_now_ms: i64) -> Option<String> {
        let session_id = self.active_session_id()?;
        let host_now = self.host_now(local_now_ms);
        let (seq, _lamport) = self.next_counters();
        let request_id = format!("skip-{}-{}", self.account_id, seq);
        let from_item_id = self
            .state
            .shared
            .as_ref()
            .and_then(|shared| shared.item_id.clone());
        let accepted = self.state.skip.request(
            PendingSkip {
                request_id: request_id.clone(),
                from_item_id: from_item_id.clone(),
                requester: self.account_id,
                expires_host_ms: host_now + SKIP_REQUEST_TTL_MS,
            },
            host_now,
        );
        if !accepted {
            return None;
        }
        let envelope = self.compose(SyncBody::SkipRequest {
            session_id,
            request_id: request_id.clone(),
            from_item_id,
            expires_host_ms: host_now + SKIP_REQUEST_TTL_MS,
        });
        self.enqueue_and_flush(OutboxEntry::Envelope(envelope)).await;
        Some(request_id)
    }

    pub async fn approve_skip(&mut self, local_now_ms: i64) -> bool {
        let host_now = self.host_now(local_now_ms);
        let request_id = match self.state.skip.pending() {
            Some(pending) if pending.requester != self.account_id => {
                pending.request_id.clone()
            }
            _ => return false,
        };
        let outcome = self.state.skip.approve(&request_id, self.account_id, host_now);
        if outcome != SkipOutcome::Advanced {
            return false;
        }
        let envelope = self.compose(SyncBody::SkipApprove { request_id });
        self.enqueue_and_flush(OutboxEntry::Envelope(envelope)).await;
        self.advance_local(host_now);
        self.broadcast_playback().await;
        true
    }

    pub async fn decline_skip(&mut self) -> bool {
        let request_id = match self.state.skip.pending() {
            Some(pending) if pending.requester != self.account_id => {
                pending.request_id.clone()
            }
            _ => return false,
        };
        let outcome = self.state.skip.decline(&request_id, self.account_id);
        if outcome != SkipOutcome::Declined {
            return false;
        }
        let envelope = self.compose(SyncBody::SkipDecline { request_id });
        self.enqueue_and_flush(OutboxEntry::Envelope(envelope)).await;
        true
    }

    pub fn pending_skip(&self) -> Option<&PendingSkip> {
        self.state.skip.pending()
    }

    pub fn tick(&mut self, local_now_ms: i64) {
        let host_now = self.host_now(local_now_ms);
        self.state.skip.expire(host_now);
    }

    pub async fn react(&mut self, emote: &str) {
        let envelope = self.compose(SyncBody::Reaction {
            emote: emote.to_string(),
        });
        self.enqueue_and_flush(OutboxEntry::Envelope(envelope)).await;
    }

    pub async fn heartbeat(&mut self, local_now_ms: i64) {
        let host_now = self.host_now(local_now_ms);
        let envelope = self.compose(SyncBody::PresenceHeartbeat {
            host_ts_ms: host_now,
        });
        self.enqueue_and_flush(OutboxEntry::Envelope(envelope)).await;
    }

    pub async fn presence(&self) -> Result<nana_core::PresenceResponse, ClientError> {
        self.client.presence(&self.session).await
    }

    pub fn partner_last_heartbeat_ms(&self) -> Option<i64> {
        self.state.partner_last_heartbeat_ms
    }

    pub async fn send_chat(&mut self, text: &str, local_now_ms: i64) {
        let (seq, lamport) = self.next_counters();
        let client_msg_id = format!("{}-{}", self.account_id, seq);
        let host_now = self.host_now(local_now_ms);
        self.state.chat.push(ChatMessage {
            client_msg_id: client_msg_id.clone(),
            sender: self.account_id,
            kind: ChatKind::Text(text.to_string()),
            host_ts_ms: host_now,
            lamport,
        });
        let envelope = self.compose(SyncBody::ChatText {
            client_msg_id,
            text: text.to_string(),
        });
        self.enqueue_and_flush(OutboxEntry::Envelope(envelope)).await;
    }

    pub async fn send_voice(
        &mut self,
        audio: &[u8],
        duration_ms: u32,
        local_now_ms: i64,
    ) -> Result<(), ClientError> {
        let blob_id = random_hex(16)?;
        let key = self.blob_key(&blob_id)?;
        let (nonce, ciphertext) = encrypt_blob(&key, audio).map_err(ClientError::Protocol)?;
        let (seq, lamport) = self.next_counters();
        let client_msg_id = format!("{}-{}", self.account_id, seq);
        let host_now = self.host_now(local_now_ms);
        self.state.chat.push(ChatMessage {
            client_msg_id: client_msg_id.clone(),
            sender: self.account_id,
            kind: ChatKind::Voice {
                duration_ms,
                audio: audio.to_vec(),
            },
            host_ts_ms: host_now,
            lamport,
        });
        let envelope = self.compose(SyncBody::ChatVoiceNote {
            client_msg_id,
            blob_id: blob_id.clone(),
            nonce,
            duration_ms,
        });
        self.enqueue_and_flush(OutboxEntry::BlobThenEnvelope {
            blob_id,
            ciphertext,
            envelope,
        })
        .await;
        Ok(())
    }

    pub fn chat(&self) -> Vec<ChatMessage> {
        let mut chat = self.state.chat.clone();
        chat.sort_by(|a, b| {
            a.lamport
                .cmp(&b.lamport)
                .then_with(|| a.sender.cmp(&b.sender))
                .then_with(|| a.client_msg_id.cmp(&b.client_msg_id))
        });
        chat
    }

    pub async fn update_profile(
        &mut self,
        display_name: &str,
        avatar: &[u8],
    ) -> Result<(), ClientError> {
        self.state.own_profile = ProfileData {
            display_name: display_name.to_string(),
            avatar: avatar.to_vec(),
        };
        if avatar.len() <= MAX_AVATAR_BYTES {
            let envelope = self.compose(SyncBody::ProfileUpdate {
                display_name: display_name.to_string(),
                avatar: AvatarRef::Inline(avatar.to_vec()),
            });
            self.enqueue_and_flush(OutboxEntry::Envelope(envelope)).await;
        } else {
            let blob_id = random_hex(16)?;
            let key = self.blob_key(&blob_id)?;
            let (nonce, ciphertext) =
                encrypt_blob(&key, avatar).map_err(ClientError::Protocol)?;
            let envelope = self.compose(SyncBody::ProfileUpdate {
                display_name: display_name.to_string(),
                avatar: AvatarRef::Blob {
                    blob_id: blob_id.clone(),
                    nonce,
                },
            });
            self.enqueue_and_flush(OutboxEntry::BlobThenEnvelope {
                blob_id,
                ciphertext,
                envelope,
            })
            .await;
        }
        Ok(())
    }

    pub fn own_profile(&self) -> &ProfileData {
        &self.state.own_profile
    }

    pub fn partner_profile(&self) -> Option<&ProfileData> {
        self.state.partner_profile.as_ref()
    }

    pub fn resume_position(&self, item_id: &str) -> Option<i64> {
        self.state.resume.get(item_id).map(|entry| entry.position_ms)
    }

    pub fn set_base_url(&mut self, base_url: &str) {
        self.client.set_base_url(base_url);
    }

    pub fn client(&self) -> &NanaClient {
        &self.client
    }

    pub fn session(&self) -> &AccountSession {
        &self.session
    }
}

fn random_hex(bytes: usize) -> Result<String, ClientError> {
    let mut buffer = vec![0u8; bytes];
    getrandom::fill(&mut buffer)
        .map_err(|_| ClientError::Protocol("randomness unavailable".to_string()))?;
    Ok(to_hex(&buffer))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

pub fn seen_chat_ids(chat: &[ChatMessage]) -> HashSet<String> {
    chat.iter()
        .map(|message| message.client_msg_id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offline_engine() -> (SyncEngine, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "nana-engine-unit-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let session = AccountSession {
            token: "00".repeat(32),
            expires_in_seconds: 3600,
            account_id: 1,
        };
        let engine = SyncEngine::open(
            NanaClient::new("http://127.0.0.1:9"),
            session,
            &dir.join("engine.db").to_string_lossy(),
        )
        .unwrap();
        (engine, dir)
    }

    fn playback_envelope(
        seq: u64,
        lamport: u64,
        session_id: &str,
        position_ms: i64,
    ) -> SyncEnvelope {
        SyncEnvelope {
            version: SYNC_PAYLOAD_VERSION,
            sender_account_id: 2,
            seq,
            lamport,
            body: SyncBody::PlaybackState {
                session_id: session_id.to_string(),
                item_id: Some("item-1".to_string()),
                position_ms,
                playing: true,
                rate_milli: 1000,
                host_ts_ms: 100_000,
            },
        }
    }

    #[tokio::test]
    async fn stale_playback_states_are_dropped() {
        let (mut engine, dir) = offline_engine();
        let session_id = engine.start_session(0).await.unwrap();
        engine.apply_envelope(&playback_envelope(5, 5, &session_id, 10_000), 100_000);
        assert_eq!(engine.shared().unwrap().position_ms, 10_000);
        engine.apply_envelope(&playback_envelope(3, 3, &session_id, 99_999), 100_000);
        assert_eq!(engine.shared().unwrap().position_ms, 10_000);
        engine.apply_envelope(&playback_envelope(6, 4, &session_id, 88_888), 100_000);
        assert_eq!(engine.shared().unwrap().position_ms, 10_000);
        engine.apply_envelope(&playback_envelope(7, 7, &session_id, 20_000), 100_000);
        assert_eq!(engine.shared().unwrap().position_ms, 20_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn outbox_persists_across_reopen() {
        let (mut engine, dir) = offline_engine();
        engine.send_chat("queued one", 0).await;
        engine.send_chat("queued two", 0).await;
        assert_eq!(engine.outbox_len(), 2);
        let session = AccountSession {
            token: "00".repeat(32),
            expires_in_seconds: 3600,
            account_id: 1,
        };
        let reopened = SyncEngine::open(
            NanaClient::new("http://127.0.0.1:9"),
            session,
            &dir.join("engine.db").to_string_lossy(),
        )
        .unwrap();
        assert_eq!(reopened.outbox_len(), 2);
        assert_eq!(reopened.chat().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
