//! The pairing window: one PIN and one QR token for one pairing, gone after the TTL.
use anyleap_proto::phone::{PairingProof, RefuseReason, QR_TOKEN_TTL_SECS};
use anyleap_proto::pin::PinGate;
use anyleap_proto::tls::ct_eq;
use rand::{rngs::OsRng, RngCore};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct PairingSession {
    pub gate: PinGate,
    pub token: String,
    pub expires_at: Instant,
}

impl PairingSession {
    fn is_live(&self) -> bool {
        Instant::now() < self.expires_at
    }
}

#[derive(Default)]
pub struct PairingWindow(Mutex<Option<PairingSession>>);

impl PairingWindow {
    /// Replace any open window. Returns `(pin, token, expires)`.
    pub fn open(&self) -> (String, String, Instant) {
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let gate = PinGate::new();
        let pin = gate.pin();
        let expires_at = Instant::now() + Duration::from_secs(QR_TOKEN_TTL_SECS);
        *self.0.lock().unwrap() = Some(PairingSession {
            gate,
            token: token.clone(),
            expires_at,
        });
        (pin, token, expires_at)
    }

    /// The PIN of the open window; it changes after a lockout.
    pub fn pin(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .filter(|s| s.is_live())
            .map(|s| s.gate.pin())
    }

    pub fn close(&self) {
        *self.0.lock().unwrap() = None;
    }

    pub fn is_open(&self) -> bool {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(PairingSession::is_live)
    }

    /// A valid proof closes the window: one pairing per window. The whole check runs under
    /// one lock, so two connections cannot both pass.
    pub fn check(&self, proof: &PairingProof) -> Result<(), RefuseReason> {
        let mut guard = self.0.lock().unwrap();
        let Some(s) = guard.as_mut().filter(|s| s.is_live()) else {
            return Err(RefuseReason::BadProof);
        };
        match proof {
            PairingProof::Pin { pin } => {
                if s.gate.is_locked() {
                    Err(RefuseReason::LockedOut)
                } else if !s.gate.check(pin) {
                    Err(RefuseReason::BadProof)
                } else {
                    Ok(())
                }
            }
            PairingProof::QrToken { token } => {
                if ct_eq(token.as_bytes(), s.token.as_bytes()) {
                    Ok(())
                } else {
                    Err(RefuseReason::BadProof)
                }
            }
        }?;
        *guard = None;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn set_expiry(&self, at: Instant) {
        if let Some(s) = self.0.lock().unwrap().as_mut() {
            s.expires_at = at;
        }
    }
}
