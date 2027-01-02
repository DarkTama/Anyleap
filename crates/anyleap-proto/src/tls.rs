//! Self-signed identity, certificate fingerprints and the permissive TLS verifiers
//! (authorisation happens on the fingerprint). The phone link has its own ALPN so a
//! paired phone can never reach the PC-to-PC input handlers (ADR-0008).
// ponytail: duplicated from src-tauri/src/kvm/identity.rs; dedup when src-tauri adopts anyleap-proto (SPEC-35 Phase 1)
use ::ring::hmac;
use quinn_proto::HashedConnectionIdGenerator;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{ring, verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, Error as TlsError, SignatureScheme};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::Duration;

pub const PHONE_ALPN: &[u8] = b"anyleap-phone/1";

fn provider() -> Arc<CryptoProvider> {
    Arc::new(ring::default_provider())
}

/// SHA-256 of the certificate DER, lowercase hex.
pub fn fingerprint(cert: &[u8]) -> String {
    Sha256::digest(cert)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Constant-time equality (lengths are public).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// In memory only; persistence belongs to the application.
pub struct Identity {
    pub cert: CertificateDer<'static>,
    pub key: Vec<u8>,
}

impl Identity {
    pub fn generate() -> Result<Self, String> {
        let ck = rcgen::generate_simple_self_signed(vec!["anyleap-phone".to_string()])
            .map_err(|e| format!("Identity generation failed: {e}"))?;
        Ok(Self {
            cert: ck.cert.der().to_vec().into(),
            key: ck.key_pair.serialize_der(),
        })
    }

    /// Rebuild a persisted identity; validity is checked when a TLS config is built.
    pub fn from_der(cert: Vec<u8>, key: Vec<u8>) -> Self {
        Self {
            cert: cert.into(),
            key,
        }
    }

    pub fn key_der(&self) -> PrivatePkcs8KeyDer<'static> {
        PrivatePkcs8KeyDer::from(self.key.clone())
    }
}

/// Accepts any self-signed cert at the TLS layer; handshake signatures are
/// still verified, so the peer must hold the key of the cert it presents.
#[derive(Debug)]
pub struct AnyCert(Arc<CryptoProvider>);

impl AnyCert {
    pub fn new() -> Arc<Self> {
        Arc::new(Self(provider()))
    }
}

impl ServerCertVerifier for AnyCert {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

impl ClientCertVerifier for AnyCert {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, TlsError> {
        Ok(ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// Fingerprint of the peer's certificate on an established connection.
pub fn peer_fingerprint(conn: &quinn::Connection) -> Option<String> {
    let id = conn.peer_identity()?;
    let certs = id.downcast::<Vec<CertificateDer<'static>>>().ok()?;
    certs.first().map(|c| fingerprint(c))
}

const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(2);
const MAX_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
// Eight transfer streams at the stream window below must not use up what the control stream
// needs: the connection windows stay above eight of them.
const RECEIVE_WINDOW_BYTES: u32 = 16 * 1024 * 1024;
const STREAM_RECEIVE_WINDOW_BYTES: u32 = 1_250_000;
const SEND_WINDOW_BYTES: u64 = 4 * 1024 * 1024;

pub fn transport_config() -> Arc<quinn::TransportConfig> {
    let mut t = quinn::TransportConfig::default();
    t.keep_alive_interval(Some(KEEP_ALIVE_INTERVAL));
    t.max_idle_timeout(Some(MAX_IDLE_TIMEOUT.try_into().unwrap()));
    t.receive_window(RECEIVE_WINDOW_BYTES.into());
    t.stream_receive_window(STREAM_RECEIVE_WINDOW_BYTES.into());
    t.send_window(SEND_WINDOW_BYTES);
    // Cubic avoids Quinn BBR's 10 s PROBE_RTT stalls and datagram pacer throttling on LAN Wi-Fi.
    t.congestion_controller_factory(Arc::new(quinn::congestion::CubicConfig::default()));
    // QUIC datagrams carry live audio frames and RTT pings ahead of stream head-of-line blocking.
    t.datagram_receive_buffer_size(Some(64 * 1024));
    t.datagram_send_buffer_size(64 * 1024);
    Arc::new(t)
}

pub fn server_config(id: &Identity) -> Result<quinn::ServerConfig, String> {
    let mut tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_client_cert_verifier(AnyCert::new())
        .with_single_cert(vec![id.cert.clone()], id.key_der().into())
        .map_err(|e| e.to_string())?;
    tls.alpn_protocols = vec![PHONE_ALPN.to_vec()];
    let q = quinn::crypto::rustls::QuicServerConfig::try_from(tls).map_err(|e| e.to_string())?;
    let mut cfg = quinn::ServerConfig::with_crypto(Arc::new(q));
    cfg.transport_config(transport_config());
    Ok(cfg)
}

/// The listening endpoint of a PC. Its reset key and connection ids come from the identity,
/// so after a restart or a crash it answers a packet of an old connection with a stateless
/// reset and the phone need not wait for the idle timeout.
pub fn server_endpoint(
    id: &Identity,
    bind: std::net::SocketAddr,
) -> std::io::Result<quinn::Endpoint> {
    let server = server_config(id).map_err(std::io::Error::other)?;
    // One key per purpose, each a MAC of its own label: the private key is used nowhere else.
    let master = hmac::Key::new(hmac::HMAC_SHA256, &id.key);
    let derive = |label: &[u8]| hmac::sign(&master, label);
    let reset = hmac::Key::new(
        hmac::HMAC_SHA256,
        derive(b"anyleap-phone stateless reset v1").as_ref(),
    );
    let mut ids = [0u8; 8];
    ids.copy_from_slice(&derive(b"anyleap-phone connection id v1").as_ref()[..8]);
    let ids = u64::from_le_bytes(ids);
    let mut config = quinn::EndpointConfig::new(Arc::new(reset));
    config.cid_generator(move || Box::new(HashedConnectionIdGenerator::from_key(ids)));
    let socket = std::net::UdpSocket::bind(bind)?;
    quinn::Endpoint::new(config, Some(server), socket, Arc::new(quinn::TokioRuntime))
}

pub fn client_config(id: &Identity) -> Result<quinn::ClientConfig, String> {
    client_config_with_alpn(id, PHONE_ALPN)
}

/// Private so the only public client offers `PHONE_ALPN`; tests use it to offer others.
fn client_config_with_alpn(id: &Identity, alpn: &[u8]) -> Result<quinn::ClientConfig, String> {
    let mut tls = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(AnyCert::new())
        .with_client_auth_cert(vec![id.cert.clone()], id.key_der().into())
        .map_err(|e| e.to_string())?;
    tls.alpn_protocols = vec![alpn.to_vec()];
    let q = quinn::crypto::rustls::QuicClientConfig::try_from(tls).map_err(|e| e.to_string())?;
    let mut cfg = quinn::ClientConfig::new(Arc::new(q));
    cfg.transport_config(transport_config());
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::timeout;

    const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn fingerprint_is_lowercase_hex_sha256() {
        assert_eq!(
            fingerprint(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn from_der_keeps_cert_and_key() {
        let a = Identity::generate().unwrap();
        let b = Identity::from_der(a.cert.to_vec(), a.key.clone());
        assert_eq!((&a.cert, &a.key), (&b.cert, &b.key));
        assert!(server_config(&b).is_ok());
    }

    #[test]
    fn ct_eq_compares_content_and_length() {
        assert!(ct_eq(b"123456", b"123456"));
        assert!(!ct_eq(b"123456", b"123457"));
        assert!(!ct_eq(b"123456", b"12345"));
    }

    fn listen(id: &Identity) -> quinn::Endpoint {
        let cfg = server_config(id).unwrap();
        quinn::Endpoint::server(cfg, "127.0.0.1:0".parse().unwrap()).unwrap()
    }

    /// Dial `server` once, returning both ends' handshake results.
    async fn dial(
        server: &quinn::Endpoint,
        cfg: quinn::ClientConfig,
    ) -> (
        Result<quinn::Connection, quinn::ConnectionError>,
        Result<quinn::Connection, quinn::ConnectionError>,
        quinn::Endpoint,
    ) {
        let client = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        let connecting = client
            .connect_with(cfg, server.local_addr().unwrap(), "anyleap-phone")
            .unwrap();
        let accept = async { server.accept().await.unwrap().await };
        let (c, s) = timeout(WAIT, async { tokio::join!(connecting, accept) })
            .await
            .expect("handshake timed out");
        (c, s, client)
    }

    #[tokio::test]
    async fn loopback_handshake_pins_both_sides() {
        let (a, b) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        let server = listen(&a);
        let (c, s, _client) = dial(&server, client_config(&b).unwrap()).await;
        let (c, s) = (c.unwrap(), s.unwrap());
        let alpn = c
            .handshake_data()
            .unwrap()
            .downcast::<quinn::crypto::rustls::HandshakeData>()
            .unwrap()
            .protocol;
        assert_eq!(alpn.as_deref(), Some(&b"anyleap-phone/1"[..]));
        assert_eq!(peer_fingerprint(&c), Some(fingerprint(&a.cert)));
        assert_eq!(peer_fingerprint(&s), Some(fingerprint(&b.cert)));
    }

    #[tokio::test]
    async fn kvm_alpn_cannot_reach_the_phone_server() {
        let (a, b) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        let server = listen(&a);
        let cfg = client_config_with_alpn(&b, b"anyleap-kvm/1").unwrap();
        let (c, s, _client) = dial(&server, cfg).await;
        assert!(c.is_err(), "client must be rejected");
        assert!(s.is_err(), "server must not accept");
    }
}
