use serde::{Deserialize, Serialize};

pub const SYNC_PAYLOAD_VERSION: u16 = 1;
pub const SESSION_EXPORTER_LABEL: &str = "nana-imut session key v1";
pub const BLOB_EXPORTER_LABEL: &str = "nana-imut blob key v1";
pub const SKIP_REQUEST_TTL_MS: i64 = 30_000;
pub const DRIFT_IGNORE_MS: i64 = 300;
pub const DRIFT_SEEK_MS: i64 = 1_500;
pub const MAX_BLOB_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_BLOBS_PER_RECIPIENT: i64 = 128;
pub const MAX_CHAT_TEXT_BYTES: usize = 16_384;
pub const MAX_EMOTE_BYTES: usize = 64;
pub const MAX_TITLE_BYTES: usize = 512;
pub const PRESENCE_HEARTBEAT_MS: i64 = 15_000;
pub const BLOB_NONCE_LEN: usize = 12;
pub const BLOB_ID_HEX_LEN: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemKind {
    Local {
        file_id: String,
    },
    Youtube {
        video_id: String,
        channel_title: String,
        thumbnail_url: String,
        embeddable: bool,
        region_blocked: bool,
        is_live: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueItem {
    pub item_id: String,
    pub kind: ItemKind,
    pub title: String,
    pub duration_ms: Option<i64>,
    pub order_key: u64,
    pub order_version: (u64, i64),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AvatarRef {
    Inline(Vec<u8>),
    Blob { blob_id: String, nonce: Vec<u8> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncBody {
    SessionInvite {
        session_id: String,
    },
    SessionJoin {
        session_id: String,
    },
    SessionEnd {
        session_id: String,
    },
    PlaybackState {
        session_id: String,
        item_id: Option<String>,
        position_ms: i64,
        playing: bool,
        rate_milli: u32,
        host_ts_ms: i64,
    },
    QueueAdd {
        item: QueueItem,
    },
    QueueRemove {
        item_id: String,
    },
    QueueMove {
        item_id: String,
        order_key: u64,
    },
    SkipRequest {
        session_id: String,
        request_id: String,
        from_item_id: Option<String>,
        expires_host_ms: i64,
    },
    SkipApprove {
        request_id: String,
    },
    SkipDecline {
        request_id: String,
    },
    ItemEnded {
        session_id: String,
        item_id: String,
        ended_seq: u64,
    },
    Reaction {
        emote: String,
    },
    PresenceHeartbeat {
        host_ts_ms: i64,
    },
    ChatText {
        client_msg_id: String,
        text: String,
    },
    ChatVoiceNote {
        client_msg_id: String,
        blob_id: String,
        nonce: Vec<u8>,
        duration_ms: u32,
    },
    ProfileUpdate {
        display_name: String,
        avatar: AvatarRef,
    },
    ResumePoint {
        item_id: String,
        position_ms: i64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncEnvelope {
    pub version: u16,
    pub sender_account_id: i64,
    pub seq: u64,
    pub lamport: u64,
    pub body: SyncBody,
}

pub fn encode_envelope(envelope: &SyncEnvelope) -> Vec<u8> {
    postcard::to_allocvec(envelope).unwrap_or_default()
}

pub fn decode_envelope(bytes: &[u8]) -> Option<SyncEnvelope> {
    let envelope: SyncEnvelope = postcard::from_bytes(bytes).ok()?;
    if envelope.version != SYNC_PAYLOAD_VERSION {
        return None;
    }
    Some(envelope)
}

pub fn valid_blob_id(blob_id: &str) -> bool {
    blob_id.len() == BLOB_ID_HEX_LEN && blob_id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn valid_sync_body(body: &SyncBody) -> bool {
    match body {
        SyncBody::ChatText { text, .. } => !text.is_empty() && text.len() <= MAX_CHAT_TEXT_BYTES,
        SyncBody::Reaction { emote } => !emote.is_empty() && emote.len() <= MAX_EMOTE_BYTES,
        SyncBody::ChatVoiceNote { blob_id, nonce, .. } => {
            valid_blob_id(blob_id) && nonce.len() == BLOB_NONCE_LEN
        }
        SyncBody::ProfileUpdate {
            display_name,
            avatar,
        } => {
            crate::valid_display_name(display_name)
                && match avatar {
                    AvatarRef::Inline(bytes) => bytes.len() <= crate::MAX_AVATAR_BYTES,
                    AvatarRef::Blob { blob_id, nonce } => {
                        valid_blob_id(blob_id) && nonce.len() == BLOB_NONCE_LEN
                    }
                }
        }
        SyncBody::QueueAdd { item } => {
            !item.item_id.is_empty()
                && item.title.len() <= MAX_TITLE_BYTES
                && item
                    .duration_ms
                    .map(|duration| duration >= 0)
                    .unwrap_or(true)
                && match &item.kind {
                    ItemKind::Local { file_id } => crate::media::valid_file_id(file_id),
                    ItemKind::Youtube {
                        video_id,
                        channel_title,
                        thumbnail_url,
                        ..
                    } => {
                        crate::youtube::valid_youtube_video_id(video_id)
                            && channel_title.len() <= crate::youtube::MAX_YOUTUBE_CHANNEL_BYTES
                            && thumbnail_url.len() <= crate::youtube::MAX_YOUTUBE_THUMBNAIL_BYTES
                    }
                }
        }
        SyncBody::ItemEnded { item_id, .. } => !item_id.is_empty(),
        SyncBody::PlaybackState {
            position_ms,
            rate_milli,
            ..
        } => *position_ms >= 0 && (100..=4_000).contains(rate_milli),
        SyncBody::ResumePoint { position_ms, .. } => *position_ms >= 0,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_envelope(body: SyncBody) -> SyncEnvelope {
        SyncEnvelope {
            version: SYNC_PAYLOAD_VERSION,
            sender_account_id: 7,
            seq: 42,
            lamport: 43,
            body,
        }
    }

    #[test]
    fn envelope_roundtrip_all_variants() {
        let bodies = vec![
            SyncBody::SessionInvite {
                session_id: "s1".to_string(),
            },
            SyncBody::SessionJoin {
                session_id: "s1".to_string(),
            },
            SyncBody::SessionEnd {
                session_id: "s1".to_string(),
            },
            SyncBody::PlaybackState {
                session_id: "s1".to_string(),
                item_id: Some("item-1".to_string()),
                position_ms: 754_000,
                playing: true,
                rate_milli: 1000,
                host_ts_ms: 1_700_000_000_000,
            },
            SyncBody::QueueAdd {
                item: QueueItem {
                    item_id: "item-1".to_string(),
                    kind: ItemKind::Youtube {
                        video_id: "dQw4w9WgXcQ".to_string(),
                        channel_title: "Channel".to_string(),
                        thumbnail_url: "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg"
                            .to_string(),
                        embeddable: true,
                        region_blocked: false,
                        is_live: false,
                    },
                    title: "Song".to_string(),
                    duration_ms: Some(213_000),
                    order_key: 5_000_001,
                    order_version: (5, 1),
                },
            },
            SyncBody::QueueRemove {
                item_id: "item-1".to_string(),
            },
            SyncBody::QueueMove {
                item_id: "item-1".to_string(),
                order_key: 9,
            },
            SyncBody::SkipRequest {
                session_id: "s1".to_string(),
                request_id: "skip-1-3".to_string(),
                from_item_id: Some("item-1".to_string()),
                expires_host_ms: 1_700_000_030_000,
            },
            SyncBody::SkipApprove {
                request_id: "skip-1-3".to_string(),
            },
            SyncBody::SkipDecline {
                request_id: "skip-1-3".to_string(),
            },
            SyncBody::ItemEnded {
                session_id: "s1".to_string(),
                item_id: "item-1".to_string(),
                ended_seq: 17,
            },
            SyncBody::Reaction {
                emote: "🥰".to_string(),
            },
            SyncBody::PresenceHeartbeat {
                host_ts_ms: 1_700_000_000_000,
            },
            SyncBody::ChatText {
                client_msg_id: "1-9".to_string(),
                text: "hello".to_string(),
            },
            SyncBody::ChatVoiceNote {
                client_msg_id: "1-10".to_string(),
                blob_id: "0123456789abcdef0123456789abcdef".to_string(),
                nonce: vec![3u8; BLOB_NONCE_LEN],
                duration_ms: 4_200,
            },
            SyncBody::ProfileUpdate {
                display_name: "Mochi".to_string(),
                avatar: AvatarRef::Inline(vec![1, 2, 3]),
            },
            SyncBody::ResumePoint {
                item_id: "item-1".to_string(),
                position_ms: 754_000,
            },
        ];
        for body in bodies {
            let envelope = sample_envelope(body);
            let encoded = encode_envelope(&envelope);
            assert_eq!(decode_envelope(&encoded), Some(envelope));
        }
    }

    #[test]
    fn envelope_rejects_wrong_version_and_garbage() {
        let mut envelope = sample_envelope(SyncBody::SessionEnd {
            session_id: "s1".to_string(),
        });
        envelope.version = SYNC_PAYLOAD_VERSION + 1;
        assert_eq!(decode_envelope(&encode_envelope(&envelope)), None);
        assert_eq!(decode_envelope(&[0xff, 0xff, 0xff]), None);
        assert_eq!(decode_envelope(&[]), None);
    }

    #[test]
    fn body_validation_caps() {
        assert!(valid_sync_body(&SyncBody::ChatText {
            client_msg_id: "1-1".to_string(),
            text: "ok".to_string(),
        }));
        assert!(!valid_sync_body(&SyncBody::ChatText {
            client_msg_id: "1-1".to_string(),
            text: "x".repeat(MAX_CHAT_TEXT_BYTES + 1),
        }));
        assert!(!valid_sync_body(&SyncBody::Reaction {
            emote: "x".repeat(MAX_EMOTE_BYTES + 1),
        }));
        assert!(!valid_sync_body(&SyncBody::PlaybackState {
            session_id: "s".to_string(),
            item_id: None,
            position_ms: -1,
            playing: false,
            rate_milli: 1000,
            host_ts_ms: 0,
        }));
        assert!(valid_blob_id("0123456789abcdef0123456789abcdef"));
        assert!(!valid_blob_id("xyz"));
        let youtube_item = |video_id: &str, thumbnail_url: String| QueueItem {
            item_id: "item-yt".to_string(),
            kind: ItemKind::Youtube {
                video_id: video_id.to_string(),
                channel_title: "Channel".to_string(),
                thumbnail_url,
                embeddable: true,
                region_blocked: false,
                is_live: false,
            },
            title: "Song".to_string(),
            duration_ms: Some(213_000),
            order_key: 1,
            order_version: (1, 1),
        };
        assert!(valid_sync_body(&SyncBody::QueueAdd {
            item: youtube_item("dQw4w9WgXcQ", "https://example.test/t.jpg".to_string()),
        }));
        assert!(!valid_sync_body(&SyncBody::QueueAdd {
            item: youtube_item("bad id!", "https://example.test/t.jpg".to_string()),
        }));
        assert!(!valid_sync_body(&SyncBody::QueueAdd {
            item: youtube_item("dQw4w9WgXcQ", "x".repeat(2_048)),
        }));
        assert!(!valid_sync_body(&SyncBody::ItemEnded {
            session_id: "s".to_string(),
            item_id: String::new(),
            ended_seq: 1,
        }));
    }
}
