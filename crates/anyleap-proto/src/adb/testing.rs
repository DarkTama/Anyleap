//! A stand-in `adbd` on loopback, for tests only.

use super::spake::{PairCipher, Spake};
use super::{AdbError, ShellCheck};
use rustls::client::danger::HandshakeSignatureValid;
use rustls::crypto::{ring, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, ServerConfig, ServerConnection};
use rustls::{SignatureScheme, Stream};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub const CNXN: u32 = 0x4e58_4e43;
pub const STLS: u32 = 0x534c_5453;
pub const OPEN: u32 = 0x4e45_504f;
pub const OKAY: u32 = 0x5941_4b4f;
pub const CLSE: u32 = 0x4553_4c43;
pub const WRTE: u32 = 0x4554_5257;

/// The Companion's side of the test: a key and its certificate. ECDSA, because `ring` makes no
/// RSA keys; the real `adbd` test brings an RSA one.
pub fn client_identity() -> (Vec<u8>, Vec<u8>) {
    let key = rcgen::KeyPair::generate().unwrap().serialize_der();
    (super::adb_certificate(key.clone()).unwrap(), key)
}

#[derive(Debug)]
struct Clients {
    paired: bool,
}

impl ClientCertVerifier for Clients {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        match self.paired {
            true => Ok(ClientCertVerified::assertion()),
            false => Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            )),
        }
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

fn tls_server(paired: bool) -> ServerConnection {
    let server = rcgen::generate_simple_self_signed(vec!["adbd".to_string()]).unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_client_cert_verifier(Arc::new(Clients { paired }))
        .with_single_cert(
            vec![server.cert.der().clone()],
            PrivatePkcs8KeyDer::from(server.key_pair.serialize_der()).into(),
        )
        .unwrap();
    ServerConnection::new(Arc::new(config)).unwrap()
}

/// Serves every connection to a new loopback port with `serve`.
pub fn listen(serve: impl Fn(TcpStream) + Send + 'static) -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for sock in listener.incoming().flatten() {
            serve(sock);
        }
    });
    port
}

/// Holds the connection open and never says a word.
pub fn silent() -> u16 {
    let held = Mutex::new(Vec::new());
    listen(move |sock| held.lock().unwrap().push(sock))
}

/// Answers whatever comes with these bytes, then closes.
pub fn replies(reply: Vec<u8>) -> u16 {
    listen(move |mut sock| {
        let mut first = [0u8; 1024];
        let _ = sock.read(&mut first);
        let _ = sock.write_all(&reply);
        let _ = sock.shutdown(std::net::Shutdown::Write);
        while matches!(sock.read(&mut first), Ok(n) if n > 0) {}
    })
}

pub fn message(cmd: u32, arg0: u32, arg1: u32, data: &[u8]) -> Vec<u8> {
    let sum: u32 = data.iter().map(|b| u32::from(*b)).sum();
    let mut out = Vec::new();
    for word in [cmd, arg0, arg1, data.len() as u32, sum, !cmd] {
        out.extend(word.to_le_bytes());
    }
    out.extend(data);
    out
}

fn read_message(from: &mut impl Read) -> Option<(u32, u32, u32, Vec<u8>)> {
    let mut head = [0u8; 24];
    from.read_exact(&mut head).ok()?;
    let word = |i: usize| u32::from_le_bytes(head[4 * i..4 * i + 4].try_into().unwrap());
    let mut data = vec![0; word(3) as usize];
    from.read_exact(&mut data).ok()?;
    Some((word(0), word(1), word(2), data))
}

/// What the pairing stand-in saw: the public key the client registered.
pub type Registered = Arc<Mutex<Option<String>>>;

/// The pairing port while Settings shows `code`.
pub fn pairing(code: &'static str) -> (u16, Registered) {
    let (port, registered, _) = pairing_as(code, 1);
    (port, registered)
}

/// As [`pairing`], with the type byte of its own peer information. The channel says, once per
/// connection, whether the client's peer information arrived.
pub fn pairing_as(code: &'static str, kind: u8) -> (u16, Registered, Receiver<bool>) {
    let (got_info, arrived) = channel();
    let got_info = Mutex::new(got_info);
    let registered = Registered::default();
    let seen = registered.clone();
    let port = listen(move |mut sock| {
        let mut conn = tls_server(true);
        while conn.is_handshaking() {
            if conn.complete_io(&mut sock).is_err() {
                return;
            }
        }
        let exported = conn
            .export_keying_material([0u8; 64], b"adb-label\0", None)
            .unwrap();
        let spake = Spake::server(&[code.as_bytes(), &exported].concat());
        let mut tls = Stream::new(&mut conn, &mut sock);
        let send = |tls: &mut Stream<ServerConnection, TcpStream>, kind: u8, body: &[u8]| {
            let mut packet = vec![1, kind];
            packet.extend((body.len() as u32).to_be_bytes());
            packet.extend(body);
            tls.write_all(&packet).and_then(|()| tls.flush())
        };
        let recv = |tls: &mut Stream<ServerConnection, TcpStream>| {
            let mut head = [0u8; 6];
            tls.read_exact(&mut head).ok()?;
            let mut body = vec![0; u32::from_be_bytes(head[2..].try_into().unwrap()) as usize];
            tls.read_exact(&mut body).ok()?;
            Some(body)
        };
        let Some(theirs) = recv(&mut tls) else { return };
        send(&mut tls, 0, &spake.message()).unwrap();
        let mut cipher = PairCipher::new(&spake.finish(&theirs.try_into().unwrap()).unwrap());
        let mut info = [0u8; 8192];
        info[0] = kind; // 1 is the device's GUID
                        // Written before reading, as `DoExchangePeerInfo` of the real one does.
        send(&mut tls, 1, &cipher.seal(&info)).unwrap();
        let sealed = recv(&mut tls);
        let _ = got_info.lock().unwrap().send(sealed.is_some());
        let Some(sealed) = sealed else { return };
        if let Ok(info) = cipher.open(&sealed) {
            assert_eq!((info.len(), info[0]), (8192, 0));
            let text: Vec<u8> = info[1..].iter().copied().take_while(|b| *b != 0).collect();
            *seen.lock().unwrap() = Some(String::from_utf8(text).unwrap());
        }
    });
    (port, registered, arrived)
}

/// A pairing port that does not know the code and sends every packet back as it came.
pub fn echoing() -> u16 {
    listen(|mut sock| {
        sock.set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let mut conn = tls_server(true);
        let mut tls = Stream::new(&mut conn, &mut sock);
        loop {
            let mut head = [0u8; 6];
            if tls.read_exact(&mut head).is_err() {
                return;
            }
            let mut body = vec![0; u32::from_be_bytes(head[2..].try_into().unwrap()) as usize];
            if tls.read_exact(&mut body).is_err() {
                return;
            }
            let _ = tls.write_all(&[&head[..], &body[..]].concat());
            let _ = tls.flush();
        }
    })
}

#[derive(Default)]
pub struct Seen {
    /// The services opened, in order.
    pub services: Vec<String>,
    /// The connection each of them came on, counted from 1.
    pub connections: Vec<usize>,
    /// What was written to a service's standard input.
    pub input: Vec<u8>,
    /// The connection the input came on.
    pub input_connection: Option<usize>,
    /// The number the shell check's call handed to the Companion.
    pub proof: Option<String>,
}

pub struct Adbd {
    pub paired: bool,
    /// What the helper prints once it has the token; nothing if `None`.
    pub helper: Option<&'static str>,
}

/// The connect port of Wireless Debugging.
pub fn adbd(behaviour: Adbd) -> (u16, Arc<Mutex<Seen>>) {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let record = seen.clone();
    let count = std::sync::atomic::AtomicUsize::new(0);
    let port = listen(move |mut sock| {
        let connection = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        match read_message(&mut sock) {
            Some((CNXN, ..)) => {}
            _ => return,
        }
        let _ = sock.write_all(&message(STLS, 0x0100_0000, 0, &[]));
        match read_message(&mut sock) {
            Some((STLS, ..)) => {}
            _ => return,
        }
        let mut conn = tls_server(behaviour.paired);
        while conn.is_handshaking() {
            if conn.complete_io(&mut sock).is_err() {
                let _ = sock.shutdown(std::net::Shutdown::Write);
                let mut rest = [0u8; 1024];
                while matches!(sock.read(&mut rest), Ok(n) if n > 0) {}
                return;
            }
        }
        let mut tls = Stream::new(&mut conn, &mut sock);
        let send = |tls: &mut Stream<ServerConnection, TcpStream>, bytes: Vec<u8>| {
            let _ = tls.write_all(&bytes).and_then(|()| tls.flush());
        };
        send(&mut tls, message(CNXN, 0x0100_0001, 1 << 18, b"device::\0"));
        while let Some((cmd, id, _, data)) = read_message(&mut tls) {
            match cmd {
                OPEN => {
                    let service = String::from_utf8_lossy(&data)
                        .trim_end_matches('\0')
                        .to_string();
                    send(&mut tls, message(OKAY, 100 + id, id, &[]));
                    let mut record = record.lock().unwrap();
                    record.services.push(service.clone());
                    record.connections.push(connection);
                    if !service.starts_with("exec:content call ") {
                        continue; // waits for the token
                    }
                    record.proof = service.rsplit(' ').next().map(str::to_string);
                    send(&mut tls, message(CLSE, 100 + id, id, &[]));
                }
                WRTE => {
                    let mut record = record.lock().unwrap();
                    record.input.extend(&data);
                    record.input_connection = Some(connection);
                    drop(record);
                    send(&mut tls, message(OKAY, 100 + id, id, &[]));
                    if let Some(line) = behaviour.helper {
                        send(&mut tls, message(WRTE, 100 + id, id, line.as_bytes()));
                    }
                }
                _ => {}
            }
        }
    });
    (port, seen)
}

/// Reads what the stand-in's call handed over, as the Companion reads its provider's record.
pub struct Check(pub Arc<Mutex<Seen>>);

impl ShellCheck for Check {
    fn seen(&self, nonce: String) -> bool {
        self.0.lock().unwrap().proof.as_deref() == Some(nonce.as_str())
    }
}

pub fn refused_before_connecting(run: impl FnOnce(u16) -> Result<(), AdbError>) -> AdbError {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let error = run(listener.local_addr().unwrap().port()).unwrap_err();
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_err(), "it connected");
    error
}

/// A pairing port that claims a packet of 2 GiB.
pub fn oversized_pairing_header(mut sock: TcpStream) {
    let mut conn = tls_server(true);
    let mut tls = Stream::new(&mut conn, &mut sock);
    let _ = tls.write_all(&[1, 0, 0x7f, 0xff, 0xff, 0xff]);
    let _ = tls.flush();
    let mut rest = [0u8; 1024];
    while matches!(tls.read(&mut rest), Ok(n) if n > 0) {}
}
