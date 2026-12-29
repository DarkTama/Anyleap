//! The phone's own `adbd`, from the Companion (SPEC-45): pair, connect, start the helper.
//! Only whole actions leave this module; there is no "run this command".
//!
//! Protocol after the Android Open Source Project's `adb` (`pairing_auth`, `pairing_connection`,
//! `tls`, `protocol.txt`) and BoringSSL's `spake25519`, both Apache-2.0.

mod client;
mod link;
mod pairing;
#[cfg(test)]
mod real_adbd;
mod spake;
#[cfg(test)]
mod testing;

pub use client::{adb_answers, adb_refresh_key, adb_start_helper};
pub use pairing::adb_pair;

use std::time::Duration;

/// The limit of a whole action, and of the start of the helper.
const ACTION: Duration = Duration::from_secs(10);
const START: Duration = Duration::from_secs(20);
/// Of the question whether a port is `adbd`; a search asks many.
const ANSWER: Duration = Duration::from_secs(1);

/// A kind only: never the bytes, the code or a key.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
pub enum AdbError {
    NotAdbd,
    WrongCode,
    NotPaired,
    NotShell,
    HelperDidNotStart,
    Timeout,
    Io,
}

impl std::fmt::Display for AdbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for AdbError {}

/// Implemented by the Companion: true when the global setting it reads holds `nonce`, which
/// only a process with `shell` rights can have written.
///
/// `seen` must return promptly: the time limits do not cover it.
#[cfg_attr(feature = "ffi", uniffi::export(callback_interface))]
pub trait ShellCheck: Send + Sync {
    fn seen(&self, nonce: String) -> bool;
}

/// A self-signed certificate for the Companion's `adb` key (PKCS#8, RSA 2048 on the phone).
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn adb_certificate(key_pkcs8: Vec<u8>) -> Result<Vec<u8>, AdbError> {
    let key = rcgen::KeyPair::try_from(key_pkcs8.as_slice()).map_err(|_| AdbError::Io)?;
    let mut params = rcgen::CertificateParams::default();
    params.distinguished_name = rcgen::DistinguishedName::new();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "AnyLeap");
    let cert = params.self_signed(&key).map_err(|_| AdbError::Io)?;
    Ok(cert.der().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn certificate_is_made_from_the_key_and_from_nothing_else() {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = adb_certificate(key.serialize_der()).unwrap();
        let public = key.public_key_der();
        assert!(cert.windows(public.len()).any(|w| w == public.as_slice()));
        assert_eq!(adb_certificate(vec![1, 2, 3]), Err(AdbError::Io));
    }
}
