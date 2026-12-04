//! Pairing PIN with attempt limit and lockout.
// ponytail: duplicated from src-tauri/src/kvm/server.rs; dedup when src-tauri adopts anyleap-proto (SPEC-35 Phase 1)
use crate::tls::ct_eq;
use rand::{rngs::OsRng, Rng};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const MAX_PIN_FAILURES: u32 = 5;
#[cfg(not(test))]
pub const PAIR_LOCKOUT: Duration = Duration::from_secs(60);
#[cfg(test)]
pub const PAIR_LOCKOUT: Duration = Duration::from_millis(500);

/// Six random digits from the OS RNG.
pub fn generate_pin() -> String {
    OsRng.gen_range(100_000..=999_999).to_string()
}

struct State {
    pin: String,
    failures: u32,
    locked_until: Option<Instant>,
}

pub struct PinGate(Mutex<State>);

impl Default for PinGate {
    fn default() -> Self {
        Self::new()
    }
}

impl PinGate {
    pub fn new() -> Self {
        Self(Mutex::new(State {
            pin: generate_pin(),
            failures: 0,
            locked_until: None,
        }))
    }

    /// The PIN to show to the user; it rotates after too many failures.
    pub fn pin(&self) -> String {
        self.0.lock().unwrap().pin.clone()
    }

    /// True while attempts are rejected, so a caller can tell "locked" from "wrong".
    pub fn is_locked(&self) -> bool {
        let s = self.0.lock().unwrap();
        s.locked_until.is_some_and(|t| Instant::now() < t)
    }

    pub fn check(&self, attempt: &str) -> bool {
        // Whole check runs under one lock so parallel attempts cannot exceed the limit.
        let mut s = self.0.lock().unwrap();
        if s.locked_until.is_some_and(|t| Instant::now() < t) {
            return false;
        }
        s.locked_until = None;
        if ct_eq(attempt.as_bytes(), s.pin.as_bytes()) {
            return true;
        }
        s.failures += 1;
        if s.failures >= MAX_PIN_FAILURES {
            s.failures = 0;
            s.pin = generate_pin();
            s.locked_until = Some(Instant::now() + PAIR_LOCKOUT);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Never a valid PIN (generated PINs are six digits).
    const WRONG: &str = "wrong";

    #[test]
    fn correct_pin_is_accepted() {
        let gate = PinGate::new();
        let pin = gate.pin();
        assert_eq!(pin.len(), 6);
        assert!(pin.bytes().all(|b| b.is_ascii_digit()));
        assert!(gate.check(&pin));
    }

    #[test]
    fn five_failures_rotate_and_lock_out_until_expiry() {
        let gate = PinGate::new();
        for _ in 0..MAX_PIN_FAILURES {
            // Pin the value so the rotation below cannot collide by chance.
            gate.0.lock().unwrap().pin = "000000".into();
            assert!(!gate.check(WRONG));
        }
        let rotated = gate.pin();
        assert_ne!(rotated, "000000");
        assert!(gate.is_locked());
        assert!(!gate.check(&rotated), "locked out");
        std::thread::sleep(PAIR_LOCKOUT + Duration::from_millis(200));
        assert!(!gate.is_locked());
        assert!(gate.check(&rotated), "lockout expired");
    }
}
