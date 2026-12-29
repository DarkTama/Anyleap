//! Phone link primitives shared by AnyLeap Desktop and AnyLeap Companion (SPEC-35 Phase 0).
pub mod adb;
pub mod audio;
pub mod beacon;
pub mod client;
#[cfg(test)]
mod client_beacon_tests;
pub mod dnd;
pub mod framing;
pub mod money;
pub mod notif;
pub mod phone;
pub mod pin;
pub mod settings;
pub mod tls;
pub mod transfer;
pub mod video;

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();

#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct PhoneIdentity {
    pub cert_der: Vec<u8>,
    pub key_der: Vec<u8>,
    pub fingerprint: String,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn proto_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn phone_alpn() -> String {
    String::from_utf8_lossy(tls::PHONE_ALPN).into_owned()
}

#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn cert_fingerprint(cert_der: Vec<u8>) -> String {
    tls::fingerprint(&cert_der)
}

/// Panics (surfaced to Kotlin as an exception) only if key generation fails.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn generate_identity() -> PhoneIdentity {
    let id = tls::Identity::generate().expect("identity generation");
    PhoneIdentity {
        fingerprint: tls::fingerprint(&id.cert),
        cert_der: id.cert.to_vec(),
        key_der: id.key,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_identity_fingerprint_matches_its_cert() {
        let id = generate_identity();
        assert_eq!(id.fingerprint, cert_fingerprint(id.cert_der));
        assert!(!id.key_der.is_empty());
        assert_eq!(phone_alpn(), "anyleap-phone/1");
        assert_eq!(proto_version(), env!("CARGO_PKG_VERSION"));
    }
}
