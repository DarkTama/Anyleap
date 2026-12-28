//! A loopback connection with one deadline for the whole action, and TLS as `adb` speaks it.

use super::AdbError;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{ring, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Every read and write gets the time that is left, so a slow drip cannot go on for ever.
pub(super) struct Link {
    sock: TcpStream,
    until: Instant,
}

impl Link {
    /// The app connects to its own phone only.
    pub(super) fn open(port: u16, until: Instant) -> Result<Link, AdbError> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let sock =
            TcpStream::connect_timeout(&address, left(until).map_err(error)?).map_err(error)?;
        Ok(Link { sock, until })
    }

    /// Gives a last step, such as removing what was written, time of its own.
    pub(super) fn at_least(&mut self, time: Duration) {
        self.until = self.until.max(Instant::now() + time);
    }
}

fn left(until: Instant) -> io::Result<Duration> {
    let left = until.saturating_duration_since(Instant::now());
    match left.is_zero() {
        true => Err(ErrorKind::TimedOut.into()),
        false => Ok(left),
    }
}

impl Read for Link {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.sock.set_read_timeout(Some(left(self.until)?))?;
        self.sock.read(buf)
    }
}

impl Write for Link {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.sock.set_write_timeout(Some(left(self.until)?))?;
        self.sock.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.sock.flush()
    }
}

/// The kind of a failure; the text of the error is dropped.
pub(super) fn error(error: io::Error) -> AdbError {
    let tls = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>());
    match (tls, error.kind()) {
        // `adbd` answers a key it does not know with an alert.
        (Some(rustls::Error::AlertReceived(_)), _) => AdbError::NotPaired,
        // A socket's time limit is `TimedOut` on Windows and `WouldBlock` on Android.
        (_, ErrorKind::TimedOut | ErrorKind::WouldBlock) => AdbError::Timeout,
        _ => AdbError::Io,
    }
}

/// `adbd`'s certificate is made at random: there is nothing to check it against. Pairing binds
/// it through the exported key material, and the connect port is trusted only after the shell
/// check. Used nowhere else.
#[derive(Debug)]
struct AnyAdbd;

impl ServerCertVerifier for AnyAdbd {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.3 only".into()))
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &ring::default_provider().signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// TLS 1.3 with the Companion's certificate, handshake done.
pub(super) fn tls(
    cert: Vec<u8>,
    key: Vec<u8>,
    link: &mut Link,
) -> Result<ClientConnection, AdbError> {
    let config = ClientConfig::builder_with_provider(Arc::new(ring::default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| AdbError::Io)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyAdbd))
        .with_client_auth_cert(vec![cert.into()], PrivatePkcs8KeyDer::from(key).into())
        .map_err(|_| AdbError::Io)?;
    let name = ServerName::IpAddress(std::net::IpAddr::from(Ipv4Addr::LOCALHOST).into());
    let mut conn = ClientConnection::new(Arc::new(config), name).map_err(|_| AdbError::Io)?;
    while conn.is_handshaking() {
        conn.complete_io(link).map_err(error)?;
    }
    Ok(conn)
}
