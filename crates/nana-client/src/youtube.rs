use crate::engine::{SyncEngine, YoutubeCurrent};
use crate::sync::{Correction, LocalPlayer};
use nana_core::sync::DRIFT_IGNORE_MS;
use nana_core::youtube::OUT_OF_LUCK_MESSAGE;

pub const DEFAULT_RATES_MILLI: [u32; 8] = [250, 500, 750, 1000, 1250, 1500, 1750, 2000];
pub const SEEK_DETECT_THRESHOLD_MS: i64 = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerState {
    Idle,
    Loading,
    Playing,
    Paused,
    Buffering,
    Ended,
    Error(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerEvent {
    Ready,
    Playing,
    Paused,
    Buffering,
    Ended,
    Error(i32),
}

pub trait YoutubePlayer {
    fn load(&mut self, video_id: &str, start_ms: i64);
    fn play(&mut self);
    fn pause(&mut self);
    fn seek_to(&mut self, position_ms: i64);
    fn set_rate_milli(&mut self, rate_milli: u32);
    fn position_ms(&self) -> i64;
    fn state(&self) -> PlayerState;
    fn rate_milli(&self) -> u32;
    fn supported_rates_milli(&self) -> &[u32];
    fn drain_events(&mut self) -> Vec<PlayerEvent>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutOfLuckReason {
    EmbedDisabled,
    EmbedRestricted,
    NotFound,
    RegionBlocked,
    PlayerError(i32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutOfLuck {
    pub item_id: String,
    pub reason: OutOfLuckReason,
}

impl OutOfLuck {
    pub fn message(&self) -> &'static str {
        OUT_OF_LUCK_MESSAGE
    }
}

pub struct YoutubeAdapter<P: YoutubePlayer> {
    player: P,
    loaded_item_id: Option<String>,
    loaded_video_id: Option<String>,
    hidden: bool,
    out_of_luck: Option<OutOfLuck>,
    expect_playing: bool,
    buffering: bool,
    last_position_ms: i64,
    last_poll_host_ms: i64,
    last_rate_seek_ms: i64,
}

impl<P: YoutubePlayer> YoutubeAdapter<P> {
    pub fn new(player: P) -> Self {
        Self {
            player,
            loaded_item_id: None,
            loaded_video_id: None,
            hidden: false,
            out_of_luck: None,
            expect_playing: false,
            buffering: false,
            last_position_ms: 0,
            last_poll_host_ms: 0,
            last_rate_seek_ms: i64::MIN / 2,
        }
    }

    pub fn player(&self) -> &P {
        &self.player
    }

    pub fn player_mut(&mut self) -> &mut P {
        &mut self.player
    }

    pub fn out_of_luck(&self) -> Option<&OutOfLuck> {
        self.out_of_luck.as_ref()
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    pub fn loaded_item_id(&self) -> Option<&str> {
        self.loaded_item_id.as_deref()
    }

    pub fn on_hidden(&mut self) {
        self.hidden = true;
        if self.player.state() == PlayerState::Playing {
            self.player.pause();
        }
        self.expect_playing = false;
    }

    pub fn on_visible(&mut self, engine: &SyncEngine, local_now_ms: i64) {
        self.hidden = false;
        self.sync_from_engine(engine, local_now_ms);
    }

    fn nearest_rate(&self, target_milli: u32) -> u32 {
        let rates = self.player.supported_rates_milli();
        let mut best = rates.first().copied().unwrap_or(1000);
        let mut best_distance = (best as i64 - target_milli as i64).abs();
        for rate in rates {
            let distance = (*rate as i64 - target_milli as i64).abs();
            if distance < best_distance {
                best = *rate;
                best_distance = distance;
            }
        }
        best
    }

    fn load_current(&mut self, current: &YoutubeCurrent, position_ms: i64, playing: bool) {
        self.player.load(&current.video_id, position_ms.max(0));
        self.loaded_item_id = Some(current.item_id.clone());
        self.loaded_video_id = Some(current.video_id.clone());
        self.buffering = false;
        self.last_position_ms = position_ms.max(0);
        if playing && !self.hidden {
            self.player.play();
            self.expect_playing = true;
        } else {
            self.expect_playing = false;
        }
    }

    pub fn sync_from_engine(&mut self, engine: &SyncEngine, local_now_ms: i64) {
        let host_now = engine.host_now(local_now_ms);
        let current = match engine.current_youtube() {
            Some(current) => current,
            None => {
                if self.loaded_item_id.is_some() {
                    self.player.pause();
                    self.loaded_item_id = None;
                    self.loaded_video_id = None;
                }
                self.out_of_luck = None;
                self.expect_playing = false;
                return;
            }
        };
        if let Some(blocked) = &self.out_of_luck {
            if blocked.item_id != current.item_id {
                self.out_of_luck = None;
            }
        }
        if !current.embeddable {
            self.out_of_luck = Some(OutOfLuck {
                item_id: current.item_id.clone(),
                reason: OutOfLuckReason::EmbedDisabled,
            });
            if self.loaded_item_id.as_deref() == Some(current.item_id.as_str()) {
                self.player.pause();
                self.expect_playing = false;
            }
            return;
        }
        if current.region_blocked {
            self.out_of_luck = Some(OutOfLuck {
                item_id: current.item_id.clone(),
                reason: OutOfLuckReason::RegionBlocked,
            });
            if self.loaded_item_id.as_deref() == Some(current.item_id.as_str()) {
                self.player.pause();
                self.expect_playing = false;
            }
            return;
        }
        if self
            .out_of_luck
            .as_ref()
            .map(|blocked| blocked.item_id == current.item_id)
            .unwrap_or(false)
        {
            return;
        }
        if self.hidden {
            if self.player.state() == PlayerState::Playing {
                self.player.pause();
            }
            self.expect_playing = false;
            return;
        }
        if self.player.state() == PlayerState::Ended
            && self.loaded_item_id.as_deref() == Some(current.item_id.as_str())
        {
            return;
        }
        let local = LocalPlayer {
            item_id: self.loaded_item_id.clone(),
            position_ms: self.player.position_ms(),
            playing: self.player.state() == PlayerState::Playing,
            rate_milli: self.player.rate_milli(),
            buffering: self.buffering || self.player.state() == PlayerState::Buffering,
        };
        match engine.correction(&local, local_now_ms) {
            Correction::LoadItem {
                item_id,
                position_ms,
                playing,
            } => {
                if item_id.as_deref() == Some(current.item_id.as_str()) {
                    self.load_current(&current, position_ms, playing);
                    if let Some(shared) = engine.shared() {
                        let rate = self.nearest_rate(shared.rate_milli);
                        self.player.set_rate_milli(rate);
                    }
                }
            }
            Correction::Play(position_ms) => {
                self.player.seek_to(position_ms);
                self.player.play();
                self.expect_playing = true;
                self.last_position_ms = position_ms;
            }
            Correction::Pause(position_ms) => {
                self.player.pause();
                self.expect_playing = false;
                if (self.player.position_ms() - position_ms).abs() > DRIFT_IGNORE_MS {
                    self.player.seek_to(position_ms);
                }
                self.last_position_ms = position_ms;
            }
            Correction::SeekTo(position_ms) => {
                self.player.seek_to(position_ms);
                self.last_position_ms = position_ms;
            }
            Correction::RateAdjust(rate_milli) => {
                let chosen = self.nearest_rate(rate_milli);
                if chosen == self.player.rate_milli() {
                    if local_now_ms - self.last_rate_seek_ms >= 10_000 {
                        if let Some(shared_position) = engine.shared_position(local_now_ms) {
                            self.last_rate_seek_ms = local_now_ms;
                            self.player.seek_to(shared_position);
                            self.last_position_ms = shared_position;
                        }
                    }
                } else {
                    self.player.set_rate_milli(chosen);
                }
            }
            Correction::None => {}
        }
        if self.hidden && self.player.state() == PlayerState::Playing {
            self.player.pause();
            self.expect_playing = false;
        }
        self.last_poll_host_ms = host_now;
        if self.player.state() == PlayerState::Playing {
            self.last_position_ms = self.player.position_ms();
        }
    }

    pub async fn poll_player(&mut self, engine: &mut SyncEngine, local_now_ms: i64) {
        let host_now = engine.host_now(local_now_ms);
        let events = self.player.drain_events();
        let mut ended_item: Option<String> = None;
        for event in events {
            match event {
                PlayerEvent::Ready => {}
                PlayerEvent::Playing => {
                    if self.hidden {
                        continue;
                    }
                    if self.buffering {
                        self.buffering = false;
                        continue;
                    }
                    if !self.expect_playing {
                        self.expect_playing = true;
                        let position = self.player.position_ms();
                        engine.play(local_now_ms, position).await;
                    }
                }
                PlayerEvent::Paused => {
                    if self.hidden {
                        continue;
                    }
                    if self.expect_playing {
                        self.expect_playing = false;
                        let position = self.player.position_ms();
                        self.last_position_ms = position;
                        engine.pause(local_now_ms, position).await;
                    }
                }
                PlayerEvent::Buffering => {
                    self.buffering = true;
                }
                PlayerEvent::Ended => {
                    if let Some(item_id) = self.loaded_item_id.clone() {
                        ended_item = Some(item_id);
                    }
                }
                PlayerEvent::Error(code) => {
                    if let Some(item_id) = self.loaded_item_id.clone() {
                        let reason = match code {
                            101 | 150 => OutOfLuckReason::EmbedRestricted,
                            100 => OutOfLuckReason::NotFound,
                            other => OutOfLuckReason::PlayerError(other),
                        };
                        self.out_of_luck = Some(OutOfLuck { item_id, reason });
                        self.player.pause();
                        self.expect_playing = false;
                    }
                }
            }
        }
        if let Some(item_id) = ended_item {
            engine.report_item_ended(local_now_ms, &item_id).await;
        }
        if !self.hidden
            && !self.buffering
            && self.player.state() == PlayerState::Playing
            && self.loaded_item_id.is_some()
        {
            let elapsed = (host_now - self.last_poll_host_ms).max(0);
            let expected = self.last_position_ms + elapsed * self.player.rate_milli() as i64 / 1000;
            let actual = self.player.position_ms();
            if (actual - expected).abs() > SEEK_DETECT_THRESHOLD_MS {
                engine.seek(local_now_ms, actual).await;
                self.last_position_ms = actual;
                self.last_poll_host_ms = host_now;
            }
        }
        if !self.hidden
            && self.player.state() == PlayerState::Paused
            && self.loaded_item_id.is_some()
            && self.out_of_luck.is_none()
        {
            let actual = self.player.position_ms();
            if (actual - self.last_position_ms).abs() > SEEK_DETECT_THRESHOLD_MS {
                engine.seek(local_now_ms, actual).await;
                self.last_position_ms = actual;
                self.last_poll_host_ms = host_now;
            }
        }
        self.sync_from_engine(engine, local_now_ms);
    }
}

pub struct VirtualPlayer {
    video_id: Option<String>,
    position_ms: i64,
    playing: bool,
    rate_milli: u32,
    buffering: bool,
    ended: bool,
    duration_ms: i64,
    events: Vec<PlayerEvent>,
    rates: Vec<u32>,
    load_error: Option<i32>,
    error_code: Option<i32>,
    pub load_count: u32,
    pub seek_count: u32,
    pub last_load_start_ms: i64,
    pub last_load_video_id: Option<String>,
}

impl VirtualPlayer {
    pub fn new(duration_ms: i64) -> Self {
        Self {
            video_id: None,
            position_ms: 0,
            playing: false,
            rate_milli: 1000,
            buffering: false,
            ended: false,
            duration_ms,
            events: Vec::new(),
            rates: DEFAULT_RATES_MILLI.to_vec(),
            load_error: None,
            error_code: None,
            load_count: 0,
            seek_count: 0,
            last_load_start_ms: 0,
            last_load_video_id: None,
        }
    }

    pub fn with_rates(duration_ms: i64, rates: Vec<u32>) -> Self {
        let mut player = Self::new(duration_ms);
        player.rates = rates;
        player
    }

    pub fn set_duration_ms(&mut self, duration_ms: i64) {
        self.duration_ms = duration_ms;
    }

    pub fn set_load_error(&mut self, code: Option<i32>) {
        self.load_error = code;
    }

    pub fn advance_time(&mut self, dt_ms: i64) {
        if !self.playing || self.buffering || self.ended || self.error_code.is_some() {
            return;
        }
        self.position_ms += dt_ms.max(0) * self.rate_milli as i64 / 1000;
        if self.duration_ms > 0 && self.position_ms >= self.duration_ms {
            self.position_ms = self.duration_ms;
            self.playing = false;
            self.ended = true;
            self.events.push(PlayerEvent::Ended);
        }
    }

    pub fn user_play(&mut self) {
        if self.ended {
            self.position_ms = 0;
            self.ended = false;
        }
        self.playing = true;
        self.events.push(PlayerEvent::Playing);
    }

    pub fn user_pause(&mut self) {
        self.playing = false;
        self.events.push(PlayerEvent::Paused);
    }

    pub fn user_seek(&mut self, position_ms: i64) {
        self.position_ms = position_ms.max(0);
        if self.duration_ms > 0 && self.position_ms < self.duration_ms {
            self.ended = false;
        }
    }

    pub fn set_buffering(&mut self, buffering: bool) {
        self.buffering = buffering;
        if buffering {
            self.events.push(PlayerEvent::Buffering);
        } else if self.playing {
            self.events.push(PlayerEvent::Playing);
        }
    }

    pub fn emit_error(&mut self, code: i32) {
        self.error_code = Some(code);
        self.playing = false;
        self.events.push(PlayerEvent::Error(code));
    }
}

impl YoutubePlayer for VirtualPlayer {
    fn load(&mut self, video_id: &str, start_ms: i64) {
        self.video_id = Some(video_id.to_string());
        self.position_ms = start_ms.max(0);
        self.playing = false;
        self.buffering = false;
        self.ended = false;
        self.load_count += 1;
        self.last_load_start_ms = start_ms.max(0);
        self.last_load_video_id = Some(video_id.to_string());
        match self.load_error {
            Some(code) => {
                self.error_code = Some(code);
                self.events.push(PlayerEvent::Error(code));
            }
            None => {
                self.error_code = None;
                self.events.push(PlayerEvent::Ready);
            }
        }
    }

    fn play(&mut self) {
        if self.error_code.is_some() {
            return;
        }
        self.playing = true;
        self.events.push(PlayerEvent::Playing);
    }

    fn pause(&mut self) {
        self.playing = false;
        self.events.push(PlayerEvent::Paused);
    }

    fn seek_to(&mut self, position_ms: i64) {
        self.seek_count += 1;
        self.position_ms = position_ms.max(0);
        if self.duration_ms > 0 && self.position_ms < self.duration_ms {
            self.ended = false;
        }
    }

    fn set_rate_milli(&mut self, rate_milli: u32) {
        let mut best = self.rates.first().copied().unwrap_or(1000);
        let mut best_distance = (best as i64 - rate_milli as i64).abs();
        for rate in &self.rates {
            let distance = (*rate as i64 - rate_milli as i64).abs();
            if distance < best_distance {
                best = *rate;
                best_distance = distance;
            }
        }
        self.rate_milli = best;
    }

    fn position_ms(&self) -> i64 {
        self.position_ms
    }

    fn state(&self) -> PlayerState {
        if let Some(code) = self.error_code {
            return PlayerState::Error(code);
        }
        if self.video_id.is_none() {
            return PlayerState::Idle;
        }
        if self.ended {
            return PlayerState::Ended;
        }
        if self.buffering {
            return PlayerState::Buffering;
        }
        if self.playing {
            PlayerState::Playing
        } else {
            PlayerState::Paused
        }
    }

    fn rate_milli(&self) -> u32 {
        self.rate_milli
    }

    fn supported_rates_milli(&self) -> &[u32] {
        &self.rates
    }

    fn drain_events(&mut self) -> Vec<PlayerEvent> {
        std::mem::take(&mut self.events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_player_ends_at_duration() {
        let mut player = VirtualPlayer::new(10_000);
        player.load("dQw4w9WgXcQ", 0);
        player.play();
        player.advance_time(4_000);
        assert_eq!(player.position_ms(), 4_000);
        player.advance_time(7_000);
        assert_eq!(player.state(), PlayerState::Ended);
        assert_eq!(player.position_ms(), 10_000);
        let events = player.drain_events();
        assert!(events.contains(&PlayerEvent::Ended));
    }

    #[test]
    fn virtual_player_rate_snaps_and_buffering_freezes() {
        let mut player = VirtualPlayer::new(60_000);
        player.load("dQw4w9WgXcQ", 0);
        player.set_rate_milli(950);
        assert_eq!(player.rate_milli(), 1000);
        player.set_rate_milli(1100);
        assert_eq!(player.rate_milli(), 1000);
        player.set_rate_milli(1400);
        assert_eq!(player.rate_milli(), 1500);
        player.play();
        player.set_buffering(true);
        player.advance_time(5_000);
        assert_eq!(player.position_ms(), 0);
        player.set_buffering(false);
        player.advance_time(5_000);
        assert_eq!(player.position_ms(), 7_500);
    }

    #[test]
    fn out_of_luck_message_is_exact() {
        let blocked = OutOfLuck {
            item_id: "item-1".to_string(),
            reason: OutOfLuckReason::EmbedDisabled,
        };
        assert_eq!(blocked.message(), "You're out of luck");
    }
}
