use chacha20poly1305::{
    aead::{Aead, KeyInit},
    ChaCha20Poly1305, Nonce,
};
use nana_core::sync::{QueueItem, BLOB_NONCE_LEN, DRIFT_IGNORE_MS, DRIFT_SEEK_MS};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, Default)]
pub struct ClockSync {
    offset_ms: i64,
    best_rtt_ms: Option<i64>,
}

impl ClockSync {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_sample(&mut self, local_send_ms: i64, host_ms: i64, local_recv_ms: i64) {
        let rtt = (local_recv_ms - local_send_ms).max(0);
        let midpoint = local_send_ms + rtt / 2;
        let offset = host_ms - midpoint;
        let better = match self.best_rtt_ms {
            Some(best) => rtt <= best,
            None => true,
        };
        if better {
            self.best_rtt_ms = Some(rtt);
            self.offset_ms = offset;
        }
    }

    pub fn set_offset_ms(&mut self, offset_ms: i64) {
        self.offset_ms = offset_ms;
        self.best_rtt_ms = Some(0);
    }

    pub fn offset_ms(&self) -> i64 {
        self.offset_ms
    }

    pub fn host_now(&self, local_now_ms: i64) -> i64 {
        local_now_ms + self.offset_ms
    }

    pub fn synced(&self) -> bool {
        self.best_rtt_ms.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackSnapshot {
    pub item_id: Option<String>,
    pub position_ms: i64,
    pub playing: bool,
    pub rate_milli: u32,
    pub host_ts_ms: i64,
}

impl PlaybackSnapshot {
    pub fn shared_position(&self, host_now_ms: i64) -> i64 {
        if !self.playing {
            return self.position_ms.max(0);
        }
        let elapsed = (host_now_ms - self.host_ts_ms).max(0);
        (self.position_ms + elapsed * self.rate_milli as i64 / 1000).max(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPlayer {
    pub item_id: Option<String>,
    pub position_ms: i64,
    pub playing: bool,
    pub rate_milli: u32,
    pub buffering: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Correction {
    None,
    RateAdjust(u32),
    SeekTo(i64),
    Play(i64),
    Pause(i64),
    LoadItem {
        item_id: Option<String>,
        position_ms: i64,
        playing: bool,
    },
}

pub fn correction(local: &LocalPlayer, shared: &PlaybackSnapshot, host_now_ms: i64) -> Correction {
    let shared_position = shared.shared_position(host_now_ms);
    if local.item_id != shared.item_id {
        return Correction::LoadItem {
            item_id: shared.item_id.clone(),
            position_ms: shared_position,
            playing: shared.playing,
        };
    }
    if !shared.playing {
        if local.playing {
            return Correction::Pause(shared_position);
        }
        let drift = (local.position_ms - shared_position).abs();
        if drift > DRIFT_IGNORE_MS {
            return Correction::SeekTo(shared_position);
        }
        return Correction::None;
    }
    if local.buffering {
        return Correction::None;
    }
    if !local.playing {
        return Correction::Play(shared_position);
    }
    let drift = local.position_ms - shared_position;
    let magnitude = drift.abs();
    if magnitude > DRIFT_SEEK_MS {
        return Correction::SeekTo(shared_position);
    }
    if magnitude < DRIFT_IGNORE_MS {
        if local.rate_milli != shared.rate_milli {
            return Correction::RateAdjust(shared.rate_milli);
        }
        return Correction::None;
    }
    let factor_milli = (1000 - drift * 1000 / 15_000).clamp(950, 1050);
    let target = (shared.rate_milli as i64 * factor_milli / 1000).max(100) as u32;
    if target == local.rate_milli {
        Correction::None
    } else {
        Correction::RateAdjust(target)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QueueState {
    items: BTreeMap<String, QueueItem>,
    tombstones: HashSet<String>,
}

impl QueueState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn apply_add(&mut self, item: QueueItem) {
        if self.tombstones.contains(&item.item_id) {
            return;
        }
        match self.items.get(&item.item_id) {
            Some(existing) if existing.order_version >= item.order_version => {}
            _ => {
                self.items.insert(item.item_id.clone(), item);
            }
        }
    }

    pub fn apply_remove(&mut self, item_id: &str) {
        self.tombstones.insert(item_id.to_string());
        self.items.remove(item_id);
    }

    pub fn apply_move(&mut self, item_id: &str, order_key: u64, version: (u64, i64)) {
        if let Some(item) = self.items.get_mut(item_id) {
            if version > item.order_version {
                item.order_key = order_key;
                item.order_version = version;
            }
        }
    }

    pub fn ordered(&self) -> Vec<&QueueItem> {
        let mut items: Vec<&QueueItem> = self.items.values().collect();
        items.sort_by(|a, b| {
            a.order_key
                .cmp(&b.order_key)
                .then_with(|| a.item_id.cmp(&b.item_id))
        });
        items
    }

    pub fn ordered_ids(&self) -> Vec<String> {
        self.ordered()
            .iter()
            .map(|item| item.item_id.clone())
            .collect()
    }

    pub fn get(&self, item_id: &str) -> Option<&QueueItem> {
        self.items.get(item_id)
    }

    pub fn contains(&self, item_id: &str) -> bool {
        self.items.contains_key(item_id)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn next_after(&self, item_id: Option<&str>) -> Option<String> {
        let ordered = self.ordered();
        match item_id {
            None => ordered.first().map(|item| item.item_id.clone()),
            Some(current) => {
                let position = ordered.iter().position(|item| item.item_id == current)?;
                ordered
                    .get(position + 1)
                    .map(|item| item.item_id.clone())
            }
        }
    }

    pub fn order_key_for_append(&self, lamport: u64, sender_account_id: i64) -> u64 {
        lamport
            .saturating_mul(1_000_000)
            .saturating_add(sender_account_id.max(0) as u64)
    }

    pub fn order_key_for_move(&self, item_id: &str, target_index: usize) -> u64 {
        let ordered: Vec<&QueueItem> = self
            .ordered()
            .into_iter()
            .filter(|item| item.item_id != item_id)
            .collect();
        if ordered.is_empty() {
            return 1_000_000;
        }
        if target_index == 0 {
            return ordered[0].order_key / 2;
        }
        if target_index >= ordered.len() {
            return ordered[ordered.len() - 1].order_key.saturating_add(1_000_000);
        }
        let before = ordered[target_index - 1].order_key;
        let after = ordered[target_index].order_key;
        if after > before + 1 {
            before + (after - before) / 2
        } else {
            before
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSkip {
    pub request_id: String,
    pub from_item_id: Option<String>,
    pub requester: i64,
    pub expires_host_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipOutcome {
    Advanced,
    Declined,
    Ignored,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SkipMachine {
    pending: Option<PendingSkip>,
}

impl SkipMachine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pending(&self) -> Option<&PendingSkip> {
        self.pending.as_ref()
    }

    pub fn request(&mut self, pending: PendingSkip, host_now_ms: i64) -> bool {
        if let Some(existing) = &self.pending {
            if host_now_ms <= existing.expires_host_ms {
                return false;
            }
        }
        self.pending = Some(pending);
        true
    }

    pub fn approve(&mut self, request_id: &str, approver: i64, host_now_ms: i64) -> SkipOutcome {
        let pending = match &self.pending {
            Some(pending) => pending.clone(),
            None => return SkipOutcome::Ignored,
        };
        if pending.request_id != request_id
            || approver == pending.requester
            || host_now_ms > pending.expires_host_ms
        {
            if host_now_ms > pending.expires_host_ms {
                self.pending = None;
            }
            return SkipOutcome::Ignored;
        }
        self.pending = None;
        SkipOutcome::Advanced
    }

    pub fn decline(&mut self, request_id: &str, decliner: i64) -> SkipOutcome {
        let pending = match &self.pending {
            Some(pending) => pending.clone(),
            None => return SkipOutcome::Ignored,
        };
        if pending.request_id != request_id || decliner == pending.requester {
            return SkipOutcome::Ignored;
        }
        self.pending = None;
        SkipOutcome::Declined
    }

    pub fn expire(&mut self, host_now_ms: i64) {
        if let Some(pending) = &self.pending {
            if host_now_ms > pending.expires_host_ms {
                self.pending = None;
            }
        }
    }

    pub fn clear(&mut self) {
        self.pending = None;
    }
}

pub fn encrypt_blob(key: &[u8], plaintext: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    if key.len() != 32 {
        return Err("invalid blob key length".to_string());
    }
    let mut nonce_bytes = [0u8; BLOB_NONCE_LEN];
    getrandom::fill(&mut nonce_bytes).map_err(|_| "randomness unavailable".to_string())?;
    let cipher = ChaCha20Poly1305::new_from_slice(key).map_err(|error| error.to_string())?;
    let nonce = Nonce::try_from(nonce_bytes.as_slice()).map_err(|error| error.to_string())?;
    let ciphertext = cipher
        .encrypt(&nonce, plaintext)
        .map_err(|error| error.to_string())?;
    Ok((nonce_bytes.to_vec(), ciphertext))
}

pub fn decrypt_blob(key: &[u8], nonce: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    if key.len() != 32 || nonce.len() != BLOB_NONCE_LEN {
        return Err("invalid blob key or nonce".to_string());
    }
    let cipher = ChaCha20Poly1305::new_from_slice(key).map_err(|error| error.to_string())?;
    let nonce = Nonce::try_from(nonce).map_err(|error| error.to_string())?;
    cipher
        .decrypt(&nonce, ciphertext)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nana_core::sync::ItemKind;

    fn snapshot(position_ms: i64, playing: bool, host_ts_ms: i64) -> PlaybackSnapshot {
        PlaybackSnapshot {
            item_id: Some("item-1".to_string()),
            position_ms,
            playing,
            rate_milli: 1000,
            host_ts_ms,
        }
    }

    fn local(position_ms: i64, playing: bool) -> LocalPlayer {
        LocalPlayer {
            item_id: Some("item-1".to_string()),
            position_ms,
            playing,
            rate_milli: 1000,
            buffering: false,
        }
    }

    #[test]
    fn clock_offset_uses_best_rtt_sample() {
        let mut clock = ClockSync::new();
        clock.add_sample(1000, 5000, 1100);
        assert_eq!(clock.offset_ms(), 3950);
        clock.add_sample(2000, 6000, 2100);
        assert_eq!(clock.offset_ms(), 3950);
        clock.add_sample(3000, 7020, 3040);
        assert_eq!(clock.offset_ms(), 4000);
        assert_eq!(clock.host_now(10_000), 14_000);
    }

    #[test]
    fn drift_thresholds() {
        let shared = snapshot(10_000, true, 100_000);
        assert_eq!(
            correction(&local(10_200, true), &shared, 100_000),
            Correction::None
        );
        assert_eq!(
            correction(&local(9_800, true), &shared, 100_000),
            Correction::None
        );
        assert_eq!(
            correction(&local(10_800, true), &shared, 100_000),
            Correction::RateAdjust(950)
        );
        assert_eq!(
            correction(&local(9_200, true), &shared, 100_000),
            Correction::RateAdjust(1050)
        );
        assert_eq!(
            correction(&local(13_000, true), &shared, 100_000),
            Correction::SeekTo(10_000)
        );
        assert_eq!(
            correction(&local(7_000, true), &shared, 100_000),
            Correction::SeekTo(10_000)
        );
    }

    #[test]
    fn rate_correction_converges() {
        let shared = snapshot(0, true, 0);
        let mut player = local(800, true);
        let mut host_now = 0i64;
        for _ in 0..40 {
            match correction(&player, &shared, host_now) {
                Correction::RateAdjust(rate) => player.rate_milli = rate,
                Correction::None => {}
                other => panic!("unexpected correction {:?}", other),
            }
            host_now += 1000;
            player.position_ms += player.rate_milli as i64;
        }
        let drift = (player.position_ms - shared.shared_position(host_now)).abs();
        assert!(drift < DRIFT_IGNORE_MS, "drift {} did not converge", drift);
    }

    #[test]
    fn buffering_waits_then_catches_up() {
        let shared = snapshot(10_000, true, 100_000);
        let mut player = local(10_000, true);
        player.buffering = true;
        assert_eq!(correction(&player, &shared, 105_000), Correction::None);
        player.buffering = false;
        assert_eq!(
            correction(&player, &shared, 105_000),
            Correction::SeekTo(15_000)
        );
    }

    #[test]
    fn paused_shared_pauses_local() {
        let shared = snapshot(10_000, false, 100_000);
        assert_eq!(
            correction(&local(10_050, true), &shared, 200_000),
            Correction::Pause(10_000)
        );
        assert_eq!(
            correction(&local(11_000, false), &shared, 200_000),
            Correction::SeekTo(10_000)
        );
        assert_eq!(
            correction(&local(10_100, false), &shared, 200_000),
            Correction::None
        );
    }

    #[test]
    fn item_mismatch_loads_shared_item() {
        let shared = snapshot(5_000, true, 100_000);
        let mut player = local(0, false);
        player.item_id = Some("other".to_string());
        assert_eq!(
            correction(&player, &shared, 102_000),
            Correction::LoadItem {
                item_id: Some("item-1".to_string()),
                position_ms: 7_000,
                playing: true,
            }
        );
    }

    fn item(item_id: &str, order_key: u64, version: (u64, i64)) -> QueueItem {
        QueueItem {
            item_id: item_id.to_string(),
            kind: ItemKind::Local {
                file_id: item_id.to_string(),
            },
            title: item_id.to_string(),
            duration_ms: None,
            order_key,
            order_version: version,
        }
    }

    #[test]
    fn queue_converges_under_reordering() {
        let a1 = item("a1", 1_000_001, (1, 1));
        let b1 = item("b1", 1_000_002, (1, 2));
        let a2 = item("a2", 2_000_001, (2, 1));
        let mut left = QueueState::new();
        left.apply_add(a1.clone());
        left.apply_add(b1.clone());
        left.apply_add(a2.clone());
        left.apply_remove("b1");
        let mut right = QueueState::new();
        right.apply_remove("b1");
        right.apply_add(a2);
        right.apply_add(b1);
        right.apply_add(a1);
        assert_eq!(left.ordered_ids(), vec!["a1", "a2"]);
        assert_eq!(left.ordered_ids(), right.ordered_ids());
        assert_eq!(left.next_after(Some("a1")).as_deref(), Some("a2"));
        assert_eq!(left.next_after(Some("a2")), None);
        assert_eq!(left.next_after(None).as_deref(), Some("a1"));
    }

    #[test]
    fn queue_move_uses_last_writer_wins() {
        let mut queue = QueueState::new();
        queue.apply_add(item("a", 1_000_000, (1, 1)));
        queue.apply_add(item("b", 2_000_000, (2, 1)));
        queue.apply_add(item("c", 3_000_000, (3, 1)));
        let key = queue.order_key_for_move("c", 0);
        queue.apply_move("c", key, (4, 2));
        assert_eq!(queue.ordered_ids(), vec!["c", "a", "b"]);
        queue.apply_move("c", 9_000_000, (3, 1));
        assert_eq!(queue.ordered_ids(), vec!["c", "a", "b"]);
    }

    #[test]
    fn skip_machine_rules() {
        let mut machine = SkipMachine::new();
        let pending = PendingSkip {
            request_id: "skip-1-1".to_string(),
            from_item_id: Some("a".to_string()),
            requester: 1,
            expires_host_ms: 30_000,
        };
        assert!(machine.request(pending.clone(), 0));
        assert!(!machine.request(pending.clone(), 1_000));
        assert_eq!(machine.approve("skip-1-1", 1, 2_000), SkipOutcome::Ignored);
        assert_eq!(machine.approve("skip-1-1", 2, 2_000), SkipOutcome::Advanced);
        assert_eq!(machine.approve("skip-1-1", 2, 2_000), SkipOutcome::Ignored);
        assert!(machine.request(pending.clone(), 3_000));
        assert_eq!(machine.decline("skip-1-1", 2), SkipOutcome::Declined);
        assert_eq!(machine.approve("skip-1-1", 2, 4_000), SkipOutcome::Ignored);
        assert!(machine.request(pending, 5_000));
        assert_eq!(machine.approve("skip-1-1", 2, 31_000), SkipOutcome::Ignored);
        assert!(machine.pending().is_none());
    }

    #[test]
    fn blob_crypto_roundtrip_and_tamper() {
        let key = [9u8; 32];
        let (nonce, ciphertext) = encrypt_blob(&key, b"voice note audio bytes").unwrap();
        assert_eq!(
            decrypt_blob(&key, &nonce, &ciphertext).unwrap(),
            b"voice note audio bytes"
        );
        let mut tampered = ciphertext.clone();
        tampered[0] ^= 1;
        assert!(decrypt_blob(&key, &nonce, &tampered).is_err());
        assert!(decrypt_blob(&[1u8; 32], &nonce, &ciphertext).is_err());
    }
}
