use nana_client::pin::PinResult;

pub const HIDDEN_MENU_CODE: &str = "51626";
pub const MIN_PIN_LEN: usize = 4;
pub const MAX_PIN_LEN: usize = 8;
pub const RESET_CODE_LEN: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinPadMode {
    Unlock,
    CreateFirst,
    CreateConfirm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinPadMessage {
    None,
    WrongPin { attempts_remaining: u32 },
    Locked { remaining_secs: i64 },
    PinTooShort,
    PinsDoNotMatch,
    ForbiddenPin,
    PinCreated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinPadEffect {
    Verify(String),
    OpenHiddenMenu,
    PinCreated(String),
    Unlocked,
}

#[derive(Debug, Clone)]
pub struct PinPad {
    mode: PinPadMode,
    buffer: String,
    first_entry: Option<String>,
    locked_until: i64,
    message: PinPadMessage,
    shake_counter: u32,
}

impl Default for PinPad {
    fn default() -> Self {
        Self::new_unlock()
    }
}

impl PinPad {
    pub fn new_unlock() -> Self {
        Self {
            mode: PinPadMode::Unlock,
            buffer: String::new(),
            first_entry: None,
            locked_until: 0,
            message: PinPadMessage::None,
            shake_counter: 0,
        }
    }

    pub fn new_create() -> Self {
        Self {
            mode: PinPadMode::CreateFirst,
            ..Self::new_unlock()
        }
    }

    pub fn mode(&self) -> PinPadMode {
        self.mode
    }

    pub fn dots(&self) -> usize {
        self.buffer.len()
    }

    pub fn message(&self) -> PinPadMessage {
        self.message
    }

    pub fn shake_counter(&self) -> u32 {
        self.shake_counter
    }

    pub fn is_locked(&self, now: i64) -> bool {
        self.locked_until > now
    }

    pub fn lock_remaining_secs(&self, now: i64) -> i64 {
        (self.locked_until - now).max(0)
    }

    pub fn set_locked_until(&mut self, locked_until: i64, now: i64) {
        self.locked_until = locked_until;
        if self.is_locked(now) {
            self.message = PinPadMessage::Locked {
                remaining_secs: self.lock_remaining_secs(now),
            };
        }
    }

    pub fn start_create(&mut self) {
        self.mode = PinPadMode::CreateFirst;
        self.buffer.clear();
        self.first_entry = None;
        self.message = PinPadMessage::None;
    }

    pub fn digit(&mut self, digit: u8) -> Option<PinPadEffect> {
        if digit > 9 || self.buffer.len() >= MAX_PIN_LEN {
            return None;
        }
        self.buffer.push((b'0' + digit) as char);
        if self.mode == PinPadMode::Unlock && self.buffer == HIDDEN_MENU_CODE {
            self.buffer.clear();
            return Some(PinPadEffect::OpenHiddenMenu);
        }
        None
    }

    pub fn backspace(&mut self) {
        self.buffer.pop();
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
    }

    pub fn submit(&mut self, now: i64) -> Option<PinPadEffect> {
        match self.mode {
            PinPadMode::Unlock => {
                if self.is_locked(now) {
                    self.message = PinPadMessage::Locked {
                        remaining_secs: self.lock_remaining_secs(now),
                    };
                    self.buffer.clear();
                    return None;
                }
                if self.buffer.len() < MIN_PIN_LEN {
                    self.message = PinPadMessage::PinTooShort;
                    return None;
                }
                let pin = std::mem::take(&mut self.buffer);
                Some(PinPadEffect::Verify(pin))
            }
            PinPadMode::CreateFirst => {
                if self.buffer.len() < MIN_PIN_LEN {
                    self.message = PinPadMessage::PinTooShort;
                    return None;
                }
                if self.buffer == HIDDEN_MENU_CODE {
                    self.message = PinPadMessage::ForbiddenPin;
                    self.buffer.clear();
                    self.shake_counter += 1;
                    return None;
                }
                self.first_entry = Some(std::mem::take(&mut self.buffer));
                self.mode = PinPadMode::CreateConfirm;
                self.message = PinPadMessage::None;
                None
            }
            PinPadMode::CreateConfirm => {
                let first = self.first_entry.take().unwrap_or_default();
                let second = std::mem::take(&mut self.buffer);
                if first == second && !first.is_empty() {
                    self.mode = PinPadMode::Unlock;
                    self.message = PinPadMessage::PinCreated;
                    Some(PinPadEffect::PinCreated(first))
                } else {
                    self.mode = PinPadMode::CreateFirst;
                    self.message = PinPadMessage::PinsDoNotMatch;
                    self.shake_counter += 1;
                    None
                }
            }
        }
    }

    pub fn apply_verify_result(&mut self, result: PinResult, now: i64) -> Option<PinPadEffect> {
        match result {
            PinResult::Ok => {
                self.locked_until = 0;
                self.message = PinPadMessage::None;
                self.buffer.clear();
                Some(PinPadEffect::Unlocked)
            }
            PinResult::Wrong { attempts_remaining } => {
                self.message = PinPadMessage::WrongPin { attempts_remaining };
                self.shake_counter += 1;
                self.buffer.clear();
                None
            }
            PinResult::Locked { locked_until } => {
                self.locked_until = locked_until;
                self.message = PinPadMessage::Locked {
                    remaining_secs: self.lock_remaining_secs(now),
                };
                self.shake_counter += 1;
                self.buffer.clear();
                None
            }
            PinResult::NotSet => {
                self.start_create();
                None
            }
        }
    }

    pub fn tick(&mut self, now: i64) {
        if self.locked_until != 0 && now >= self.locked_until {
            self.locked_until = 0;
            if matches!(self.message, PinPadMessage::Locked { .. }) {
                self.message = PinPadMessage::None;
            }
        } else if self.is_locked(now) {
            self.message = PinPadMessage::Locked {
                remaining_secs: self.lock_remaining_secs(now),
            };
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CodePad {
    buffer: String,
}

impl CodePad {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn dots(&self) -> usize {
        self.buffer.len()
    }

    pub fn digit(&mut self, digit: u8) -> Option<String> {
        if digit > 9 || self.buffer.len() >= RESET_CODE_LEN {
            return None;
        }
        self.buffer.push((b'0' + digit) as char);
        if self.buffer.len() == RESET_CODE_LEN {
            Some(std::mem::take(&mut self.buffer))
        } else {
            None
        }
    }

    pub fn backspace(&mut self) {
        self.buffer.pop();
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nana_core::{PIN_LOCKOUT_SECS, PIN_MAX_FAILURES};

    fn type_digits(pad: &mut PinPad, digits: &str) -> Option<PinPadEffect> {
        let mut effect = None;
        for ch in digits.chars() {
            effect = pad.digit(ch.to_digit(10).unwrap() as u8).or(effect);
        }
        effect
    }

    #[test]
    fn hidden_menu_code_opens_hidden_menu() {
        let mut pad = PinPad::new_unlock();
        assert_eq!(pad.digit(5), None);
        assert_eq!(pad.digit(1), None);
        assert_eq!(pad.digit(6), None);
        assert_eq!(pad.digit(2), None);
        assert_eq!(pad.digit(6), Some(PinPadEffect::OpenHiddenMenu));
        assert_eq!(pad.dots(), 0);
    }

    #[test]
    fn hidden_menu_code_requires_exact_sequence() {
        let mut pad = PinPad::new_unlock();
        assert_eq!(type_digits(&mut pad, "5162"), None);
        assert_eq!(pad.dots(), 4);
        pad.backspace();
        assert_eq!(type_digits(&mut pad, "7"), None);
        assert_eq!(pad.dots(), 4);
        pad.clear();
        assert_eq!(
            type_digits(&mut pad, "516260"),
            Some(PinPadEffect::OpenHiddenMenu)
        );
        assert_eq!(pad.dots(), 1);
    }

    #[test]
    fn hidden_menu_still_opens_during_lockout() {
        let mut pad = PinPad::new_unlock();
        pad.set_locked_until(1000 + PIN_LOCKOUT_SECS, 1000);
        assert!(pad.is_locked(1000));
        assert_eq!(
            type_digits(&mut pad, "51626"),
            Some(PinPadEffect::OpenHiddenMenu)
        );
    }

    #[test]
    fn submit_is_blocked_during_lockout_without_verify() {
        let mut pad = PinPad::new_unlock();
        pad.set_locked_until(1000 + PIN_LOCKOUT_SECS, 1000);
        type_digits(&mut pad, "1234");
        assert_eq!(pad.submit(1000), None);
        assert_eq!(
            pad.message(),
            PinPadMessage::Locked {
                remaining_secs: PIN_LOCKOUT_SECS
            }
        );
        assert_eq!(pad.dots(), 0);
    }

    #[test]
    fn lockout_countdown_and_expiry() {
        let mut pad = PinPad::new_unlock();
        pad.set_locked_until(4600, 1000);
        assert_eq!(pad.lock_remaining_secs(1000), 3600);
        pad.tick(2000);
        assert_eq!(
            pad.message(),
            PinPadMessage::Locked {
                remaining_secs: 2600
            }
        );
        pad.tick(4600);
        assert!(!pad.is_locked(4600));
        assert_eq!(pad.message(), PinPadMessage::None);
        type_digits(&mut pad, "1234");
        assert_eq!(
            pad.submit(4600),
            Some(PinPadEffect::Verify("1234".to_string()))
        );
    }

    #[test]
    fn wrong_pin_shakes_and_reports_attempts() {
        let mut pad = PinPad::new_unlock();
        type_digits(&mut pad, "9999");
        assert_eq!(
            pad.submit(100),
            Some(PinPadEffect::Verify("9999".to_string()))
        );
        let before = pad.shake_counter();
        assert_eq!(
            pad.apply_verify_result(
                PinResult::Wrong {
                    attempts_remaining: PIN_MAX_FAILURES - 1
                },
                100
            ),
            None
        );
        assert_eq!(
            pad.message(),
            PinPadMessage::WrongPin {
                attempts_remaining: 4
            }
        );
        assert_eq!(pad.shake_counter(), before + 1);
        assert_eq!(pad.dots(), 0);
    }

    #[test]
    fn fifth_failure_locks_pad() {
        let mut pad = PinPad::new_unlock();
        assert_eq!(
            pad.apply_verify_result(
                PinResult::Locked {
                    locked_until: 1000 + PIN_LOCKOUT_SECS
                },
                1000
            ),
            None
        );
        assert!(pad.is_locked(1000));
        assert_eq!(
            pad.message(),
            PinPadMessage::Locked {
                remaining_secs: PIN_LOCKOUT_SECS
            }
        );
    }

    #[test]
    fn correct_pin_unlocks() {
        let mut pad = PinPad::new_unlock();
        type_digits(&mut pad, "2468");
        assert_eq!(
            pad.submit(100),
            Some(PinPadEffect::Verify("2468".to_string()))
        );
        assert_eq!(
            pad.apply_verify_result(PinResult::Ok, 100),
            Some(PinPadEffect::Unlocked)
        );
        assert_eq!(pad.message(), PinPadMessage::None);
    }

    #[test]
    fn short_pin_is_rejected_without_verify() {
        let mut pad = PinPad::new_unlock();
        type_digits(&mut pad, "12");
        assert_eq!(pad.submit(100), None);
        assert_eq!(pad.message(), PinPadMessage::PinTooShort);
        assert_eq!(pad.dots(), 2);
    }

    #[test]
    fn buffer_caps_at_eight_digits() {
        let mut pad = PinPad::new_unlock();
        type_digits(&mut pad, "123456789");
        assert_eq!(pad.dots(), MAX_PIN_LEN);
    }

    #[test]
    fn create_flow_confirms_and_emits_pin() {
        let mut pad = PinPad::new_create();
        type_digits(&mut pad, "1357");
        assert_eq!(pad.submit(0), None);
        assert_eq!(pad.mode(), PinPadMode::CreateConfirm);
        type_digits(&mut pad, "1357");
        assert_eq!(
            pad.submit(0),
            Some(PinPadEffect::PinCreated("1357".to_string()))
        );
        assert_eq!(pad.mode(), PinPadMode::Unlock);
    }

    #[test]
    fn create_mismatch_restarts() {
        let mut pad = PinPad::new_create();
        type_digits(&mut pad, "1357");
        pad.submit(0);
        type_digits(&mut pad, "9999");
        assert_eq!(pad.submit(0), None);
        assert_eq!(pad.mode(), PinPadMode::CreateFirst);
        assert_eq!(pad.message(), PinPadMessage::PinsDoNotMatch);
    }

    #[test]
    fn hidden_code_cannot_be_chosen_as_pin() {
        let mut pad = PinPad::new_create();
        assert_eq!(type_digits(&mut pad, "51626"), None);
        assert_eq!(pad.submit(0), None);
        assert_eq!(pad.message(), PinPadMessage::ForbiddenPin);
        assert_eq!(pad.mode(), PinPadMode::CreateFirst);
    }

    #[test]
    fn not_set_switches_to_create() {
        let mut pad = PinPad::new_unlock();
        assert_eq!(pad.apply_verify_result(PinResult::NotSet, 0), None);
        assert_eq!(pad.mode(), PinPadMode::CreateFirst);
    }

    #[test]
    fn code_pad_submits_at_six_digits() {
        let mut pad = CodePad::new();
        for digit in [4u8, 8, 2, 9, 1] {
            assert_eq!(pad.digit(digit), None);
        }
        assert_eq!(pad.digit(0), Some("482910".to_string()));
        assert_eq!(pad.dots(), 0);
    }
}
