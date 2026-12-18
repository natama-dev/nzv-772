use argon2::{
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Argon2,
};
use nana_core::{PIN_LOCKOUT_SECS, PIN_MAX_FAILURES};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinResult {
    Ok,
    Wrong { attempts_remaining: u32 },
    Locked { locked_until: i64 },
    NotSet,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinGuard {
    hash: Option<String>,
    failures: u32,
    locked_until: i64,
}

impl Default for PinGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl PinGuard {
    pub fn new() -> Self {
        Self {
            hash: None,
            failures: 0,
            locked_until: 0,
        }
    }

    pub fn is_set(&self) -> bool {
        self.hash.is_some()
    }

    pub fn set_pin(&mut self, pin: &str) -> bool {
        if !valid_pin(pin) {
            return false;
        }
        match Argon2::default().hash_password(pin.as_bytes()) {
            Ok(hash) => {
                self.hash = Some(hash.to_string());
                self.failures = 0;
                self.locked_until = 0;
                true
            }
            Err(_) => false,
        }
    }

    pub fn verify(&mut self, pin: &str, now: i64) -> PinResult {
        let hash = match &self.hash {
            Some(hash) => hash.clone(),
            None => return PinResult::NotSet,
        };
        if self.locked_until > now {
            return PinResult::Locked {
                locked_until: self.locked_until,
            };
        }
        if self.locked_until != 0 && self.locked_until <= now {
            self.locked_until = 0;
            self.failures = 0;
        }
        let parsed = match PasswordHash::new(&hash) {
            Ok(parsed) => parsed,
            Err(_) => return PinResult::NotSet,
        };
        if Argon2::default()
            .verify_password(pin.as_bytes(), &parsed)
            .is_ok()
        {
            self.failures = 0;
            self.locked_until = 0;
            PinResult::Ok
        } else {
            self.failures += 1;
            if self.failures >= PIN_MAX_FAILURES {
                self.locked_until = now + PIN_LOCKOUT_SECS;
                PinResult::Locked {
                    locked_until: self.locked_until,
                }
            } else {
                PinResult::Wrong {
                    attempts_remaining: PIN_MAX_FAILURES - self.failures,
                }
            }
        }
    }

    pub fn locked_until(&self) -> i64 {
        self.locked_until
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_json(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }
}

pub fn valid_pin(pin: &str) -> bool {
    (4..=8).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn correct_pin_unlocks_and_resets_counter() {
        let mut guard = PinGuard::new();
        assert_eq!(guard.verify("1234", 100), PinResult::NotSet);
        assert!(guard.set_pin("1234"));
        assert_eq!(
            guard.verify("9999", 100),
            PinResult::Wrong {
                attempts_remaining: 4
            }
        );
        assert_eq!(guard.verify("1234", 100), PinResult::Ok);
        assert_eq!(
            guard.verify("9999", 100),
            PinResult::Wrong {
                attempts_remaining: 4
            }
        );
    }

    #[test]
    fn five_failures_lock_for_one_hour() {
        let mut guard = PinGuard::new();
        assert!(guard.set_pin("1234"));
        for _ in 0..4 {
            assert!(matches!(guard.verify("0000", 1000), PinResult::Wrong { .. }));
        }
        assert_eq!(
            guard.verify("0000", 1000),
            PinResult::Locked {
                locked_until: 1000 + PIN_LOCKOUT_SECS
            }
        );
        assert_eq!(
            guard.verify("1234", 1000 + 60),
            PinResult::Locked {
                locked_until: 1000 + PIN_LOCKOUT_SECS
            }
        );
        assert_eq!(guard.verify("1234", 1000 + PIN_LOCKOUT_SECS), PinResult::Ok);
    }

    #[test]
    fn pin_state_survives_serialization() {
        let mut guard = PinGuard::new();
        assert!(guard.set_pin("2468"));
        for _ in 0..5 {
            let _ = guard.verify("0000", 500);
        }
        let restored = PinGuard::from_json(&guard.to_json()).unwrap();
        assert_eq!(restored.locked_until(), 500 + PIN_LOCKOUT_SECS);
        let mut restored = restored;
        assert_eq!(
            restored.verify("2468", 600),
            PinResult::Locked {
                locked_until: 500 + PIN_LOCKOUT_SECS
            }
        );
    }

    #[test]
    fn invalid_pins_rejected() {
        let mut guard = PinGuard::new();
        assert!(!guard.set_pin("123"));
        assert!(!guard.set_pin("123456789"));
        assert!(!guard.set_pin("12ab"));
        assert!(!guard.is_set());
    }
}
