use nana_client::engine::ChatMessage;
use std::collections::HashSet;

pub const CONTROLS_AUTO_HIDE_MS: i64 = 3_500;
pub const DOUBLE_TAP_WINDOW_MS: i64 = 300;
pub const REACTION_LIFETIME_MS: i64 = 2_200;

#[derive(Debug, Clone)]
pub struct ControlsState {
    visible_until_ms: i64,
    locked: bool,
}

impl Default for ControlsState {
    fn default() -> Self {
        Self::new()
    }
}

impl ControlsState {
    pub fn new() -> Self {
        Self {
            visible_until_ms: i64::MAX,
            locked: false,
        }
    }

    pub fn locked(&self) -> bool {
        self.locked
    }

    pub fn set_locked(&mut self, locked: bool, now_ms: i64) {
        self.locked = locked;
        if !locked {
            self.visible_until_ms = now_ms + CONTROLS_AUTO_HIDE_MS;
        }
    }

    pub fn visible(&self, now_ms: i64, playing: bool) -> bool {
        if self.locked {
            return false;
        }
        if !playing {
            return true;
        }
        now_ms <= self.visible_until_ms
    }

    pub fn on_tap(&mut self, now_ms: i64, playing: bool) {
        if self.locked {
            return;
        }
        if self.visible(now_ms, playing) && playing {
            self.visible_until_ms = now_ms - 1;
        } else {
            self.visible_until_ms = now_ms + CONTROLS_AUTO_HIDE_MS;
        }
    }

    pub fn on_interact(&mut self, now_ms: i64) {
        if !self.locked {
            self.visible_until_ms = now_ms + CONTROLS_AUTO_HIDE_MS;
        }
    }

    pub fn show(&mut self, now_ms: i64) {
        self.visible_until_ms = now_ms + CONTROLS_AUTO_HIDE_MS;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapSide {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapOutcome {
    Single,
    DoubleSeek { side: TapSide, delta_ms: i64 },
}

#[derive(Debug, Clone, Default)]
pub struct TapTracker {
    last_side: Option<TapSide>,
    last_ms: i64,
}

impl TapTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_tap(&mut self, side: TapSide, now_ms: i64) -> TapOutcome {
        let double = self.last_side == Some(side) && now_ms - self.last_ms <= DOUBLE_TAP_WINDOW_MS;
        if double {
            self.last_side = None;
            self.last_ms = 0;
            let delta_ms = match side {
                TapSide::Left => -10_000,
                TapSide::Right => 10_000,
            };
            TapOutcome::DoubleSeek { side, delta_ms }
        } else {
            self.last_side = Some(side);
            self.last_ms = now_ms;
            TapOutcome::Single
        }
    }

    pub fn reset(&mut self) {
        self.last_side = None;
        self.last_ms = 0;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipDialog {
    None,
    WaitingForPartner,
    PartnerRequested,
}

pub fn skip_dialog(pending_requester: Option<i64>, own_account_id: i64) -> SkipDialog {
    match pending_requester {
        None => SkipDialog::None,
        Some(requester) if requester == own_account_id => SkipDialog::WaitingForPartner,
        Some(_) => SkipDialog::PartnerRequested,
    }
}

#[derive(Debug, Clone, Default)]
pub struct ChatReadState {
    seen_ids: HashSet<String>,
}

impl ChatReadState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mark_all_seen(&mut self, chat: &[ChatMessage]) {
        for message in chat {
            self.seen_ids.insert(message.client_msg_id.clone());
        }
    }

    pub fn unread_count(&self, chat: &[ChatMessage], own_account_id: i64) -> u32 {
        chat.iter()
            .filter(|message| {
                message.sender != own_account_id && !self.seen_ids.contains(&message.client_msg_id)
            })
            .count() as u32
    }

    pub fn unseen_partner_messages<'a>(
        &self,
        chat: &'a [ChatMessage],
        own_account_id: i64,
    ) -> Vec<&'a ChatMessage> {
        chat.iter()
            .filter(|message| {
                message.sender != own_account_id && !self.seen_ids.contains(&message.client_msg_id)
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FloatingReaction {
    pub id: u64,
    pub emote: String,
    pub from_partner: bool,
    pub started_ms: i64,
    pub x_percent: f64,
}

#[derive(Debug, Clone, Default)]
pub struct ReactionFeed {
    items: Vec<FloatingReaction>,
    next_id: u64,
    spread_counter: u64,
}

impl ReactionFeed {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, emote: &str, from_partner: bool, now_ms: i64) -> u64 {
        self.prune(now_ms);
        self.next_id += 1;
        self.spread_counter += 1;
        let x_percent = 12.0 + ((self.spread_counter * 37) % 70) as f64;
        let id = self.next_id;
        self.items.push(FloatingReaction {
            id,
            emote: emote.to_string(),
            from_partner,
            started_ms: now_ms,
            x_percent,
        });
        id
    }

    fn prune(&mut self, now_ms: i64) {
        self.items
            .retain(|item| now_ms - item.started_ms < REACTION_LIFETIME_MS);
    }

    pub fn active(&mut self, now_ms: i64) -> Vec<FloatingReaction> {
        self.prune(now_ms);
        self.items.clone()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nana_client::engine::ChatKind;

    fn message(id: &str, sender: i64) -> ChatMessage {
        ChatMessage {
            client_msg_id: id.to_string(),
            sender,
            kind: ChatKind::Text("hi".to_string()),
            host_ts_ms: 0,
            lamport: 1,
        }
    }

    #[test]
    fn controls_auto_hide_while_playing() {
        let mut controls = ControlsState::new();
        controls.show(0);
        assert!(controls.visible(3_000, true));
        assert!(!controls.visible(3_600, true));
        assert!(controls.visible(3_600, false));
    }

    #[test]
    fn tap_toggles_controls() {
        let mut controls = ControlsState::new();
        controls.show(0);
        controls.on_tap(100, true);
        assert!(!controls.visible(100, true));
        controls.on_tap(200, true);
        assert!(controls.visible(200, true));
    }

    #[test]
    fn locked_controls_stay_hidden() {
        let mut controls = ControlsState::new();
        controls.set_locked(true, 0);
        assert!(!controls.visible(0, false));
        controls.on_tap(100, false);
        assert!(!controls.visible(100, false));
        controls.set_locked(false, 200);
        assert!(controls.visible(200, true));
    }

    #[test]
    fn double_tap_seeks_ten_seconds() {
        let mut tracker = TapTracker::new();
        assert_eq!(tracker.register_tap(TapSide::Right, 0), TapOutcome::Single);
        assert_eq!(
            tracker.register_tap(TapSide::Right, 200),
            TapOutcome::DoubleSeek {
                side: TapSide::Right,
                delta_ms: 10_000
            }
        );
        assert_eq!(tracker.register_tap(TapSide::Left, 400), TapOutcome::Single);
        assert_eq!(
            tracker.register_tap(TapSide::Left, 600),
            TapOutcome::DoubleSeek {
                side: TapSide::Left,
                delta_ms: -10_000
            }
        );
    }

    #[test]
    fn slow_or_cross_side_taps_stay_single() {
        let mut tracker = TapTracker::new();
        assert_eq!(tracker.register_tap(TapSide::Right, 0), TapOutcome::Single);
        assert_eq!(
            tracker.register_tap(TapSide::Right, 1_000),
            TapOutcome::Single
        );
        assert_eq!(
            tracker.register_tap(TapSide::Left, 1_100),
            TapOutcome::Single
        );
    }

    #[test]
    fn skip_dialog_states() {
        assert_eq!(skip_dialog(None, 1), SkipDialog::None);
        assert_eq!(skip_dialog(Some(1), 1), SkipDialog::WaitingForPartner);
        assert_eq!(skip_dialog(Some(2), 1), SkipDialog::PartnerRequested);
    }

    #[test]
    fn unread_counts_only_partner_messages() {
        let chat = vec![message("a", 2), message("b", 1), message("c", 2)];
        let mut read = ChatReadState::new();
        assert_eq!(read.unread_count(&chat, 1), 2);
        read.mark_all_seen(&chat[..1]);
        assert_eq!(read.unread_count(&chat, 1), 1);
        read.mark_all_seen(&chat);
        assert_eq!(read.unread_count(&chat, 1), 0);
    }

    #[test]
    fn reactions_expire() {
        let mut feed = ReactionFeed::new();
        feed.push("🔥", true, 0);
        feed.push("😂", false, 100);
        assert_eq!(feed.active(100).len(), 2);
        assert_eq!(feed.active(REACTION_LIFETIME_MS).len(), 1);
        assert_eq!(feed.active(REACTION_LIFETIME_MS + 100).len(), 0);
    }
}
