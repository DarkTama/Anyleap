//! The pairing port: TLS, then SPAKE2 over the 6-digit code and the TLS key material.

use super::link::{self, Link};
use super::spake::{PairCipher, Spake};
use super::{AdbError, ACTION};
use rustls::{ClientConnection, Stream};
use std::io::{Read, Write};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const VERSION: u8 = 1;
const SPAKE2_MESSAGE: u8 = 0;
const PEER_INFO: u8 = 1;
/// `adb`'s own limit of a pairing packet.
const MAX_PACKET: usize = 16 * 1024;
const PEER_INFO_SIZE: usize = 8192;
/// The type of the peer information `adbd` sends.
const DEVICE_GUID: u8 = 1;
/// The fixed name the key has in Android's list of paired devices.
const KEY_NAME: &str = " AnyLeap@phone";
/// `adb`'s public key form is 524 bytes, in base64.
const KEY_BASE64: usize = 700;

type Tls<'a> = Stream<'a, ClientConnection, Link>;

fn send(tls: &mut Tls<'_>, kind: u8, body: &[u8]) -> Result<(), AdbError> {
    let mut packet = vec![VERSION, kind];
    packet.extend((body.len() as u32).to_be_bytes());
    packet.extend(body);
    tls.write_all(&packet)
        .and_then(|()| tls.flush())
        .map_err(link::error)
}

fn receive(tls: &mut Tls<'_>, kind: u8) -> Result<Vec<u8>, AdbError> {
    let mut head = [0u8; 6];
    tls.read_exact(&mut head).map_err(link::error)?;
    let size = u32::from_be_bytes([head[2], head[3], head[4], head[5]]) as usize;
    if head[..2] != [VERSION, kind] || size == 0 || size > MAX_PACKET {
        return Err(AdbError::Io);
    }
    let mut body = vec![0; size];
    tls.read_exact(&mut body).map_err(link::error)?;
    Ok(body)
}

fn is_public_key(text: &str) -> bool {
    text.strip_suffix(KEY_NAME)
        .and_then(|base64| base64.strip_suffix('='))
        .is_some_and(|base64| {
            base64.len() == KEY_BASE64 - 1
                && base64
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
        })
}

fn pair(
    port: u16,
    code: &str,
    cert: Vec<u8>,
    key: Vec<u8>,
    public_key: &str,
    limit: Duration,
) -> Result<(), AdbError> {
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AdbError::WrongCode);
    }
    if !is_public_key(public_key) {
        return Err(AdbError::Io);
    }
    let mut sock = Link::open(port, Instant::now() + limit)?;
    let mut conn = link::tls(cert, key, &mut sock)?;
    let exported = Zeroizing::new(
        conn.export_keying_material([0u8; 64], b"adb-label\0", None)
            .map_err(|_| AdbError::Io)?,
    );
    let password = Zeroizing::new([code.as_bytes(), exported.as_ref()].concat());
    let spake = Spake::client(&password);
    let mut tls = Stream::new(&mut conn, &mut sock);

    send(&mut tls, SPAKE2_MESSAGE, &spake.message())?;
    let theirs = receive(&mut tls, SPAKE2_MESSAGE)?;
    let theirs = <[u8; 32]>::try_from(theirs).map_err(|_| AdbError::Io)?;
    let mut cipher = PairCipher::new(&Zeroizing::new(spake.finish(&theirs)?));

    // The listener shows that it knows the code before it gets anything sealed with it: with our
    // packet first, a fake one could try all codes on it, or send it back as its own. `adbd`
    // writes before it reads (`PairingConnectionCtx::DoExchangePeerInfo`), so nothing waits.
    let sealed = receive(&mut tls, PEER_INFO).map_err(|error| match error {
        AdbError::Timeout => AdbError::Timeout,
        // Under another code `adbd` closes.
        _ => AdbError::WrongCode,
    })?;
    let theirs = cipher.open(&sealed)?;
    if theirs.len() != PEER_INFO_SIZE || theirs[0] != DEVICE_GUID {
        return Err(AdbError::Io);
    }

    let mut info = vec![0u8; PEER_INFO_SIZE];
    // Type 0: an RSA public key, ended by the zeros that follow.
    info[1..1 + public_key.len()].copy_from_slice(public_key.as_bytes());
    send(&mut tls, PEER_INFO, &cipher.seal(&info))
}

/// Registers `public_key` with the `adbd` whose pairing dialog shows `code`.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn adb_pair(
    port: u16,
    code: String,
    cert: Vec<u8>,
    key: Vec<u8>,
    public_key: String,
) -> Result<(), AdbError> {
    pair(port, &code, cert, key, &public_key, ACTION)
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;

    /// Form and length of the key Kotlin makes; the content is not looked at here.
    fn public_key() -> String {
        format!("{}= AnyLeap@phone", "A".repeat(699))
    }

    fn attempt(port: u16, code: &str) -> Result<(), AdbError> {
        let (cert, key) = client_identity();
        let limit = Duration::from_secs(3);
        pair(port, code, cert, key, &public_key(), limit)
    }

    #[test]
    fn right_code_registers_the_public_key() {
        let (port, registered) = pairing("123456");
        assert_eq!(attempt(port, "123456"), Ok(()));
        for _ in 0..100 {
            if registered.lock().unwrap().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(*registered.lock().unwrap(), Some(public_key()));
    }

    #[test]
    fn wrong_code_is_said_and_registers_nothing() {
        let (port, registered) = pairing("123456");
        assert_eq!(attempt(port, "654321"), Err(AdbError::WrongCode));
        assert_eq!(*registered.lock().unwrap(), None);
    }

    #[test]
    fn a_listener_without_the_code_never_gets_our_peer_information() {
        let (port, registered, arrived) = pairing_as("123456", 1);
        assert_eq!(attempt(port, "654321"), Err(AdbError::WrongCode));
        assert_eq!(arrived.recv_timeout(Duration::from_secs(3)), Ok(false));
        assert_eq!(*registered.lock().unwrap(), None);
    }

    #[test]
    fn a_listener_that_echoes_our_packets_is_not_a_success() {
        assert_eq!(attempt(echoing(), "123456"), Err(AdbError::WrongCode));
    }

    #[test]
    fn peer_information_that_is_not_the_devices_is_refused_before_ours_is_sent() {
        let (port, _, arrived) = pairing_as("123456", 0);
        assert_eq!(attempt(port, "123456"), Err(AdbError::Io));
        assert_eq!(arrived.recv_timeout(Duration::from_secs(3)), Ok(false));
    }

    #[test]
    fn silent_listener_times_out() {
        assert_eq!(attempt(silent(), "123456"), Err(AdbError::Timeout));
    }

    #[test]
    fn oversized_packet_header_is_refused() {
        let port = listen(|sock| {
            oversized_pairing_header(sock);
        });
        assert_eq!(attempt(port, "123456"), Err(AdbError::Io));
    }

    #[test]
    fn odd_code_or_public_key_is_refused_before_connecting() {
        for code in ["12345", "1234567", "12345a", ""] {
            let error = refused_before_connecting(|port| attempt(port, code));
            assert_eq!(error, AdbError::WrongCode);
        }
        let long = format!("{}A", public_key());
        for public in ["", "AAAA= AnyLeap@phone", long.as_str()] {
            let (cert, key) = client_identity();
            let error = refused_before_connecting(|port| {
                pair(port, "123456", cert, key, public, Duration::from_secs(3))
            });
            assert_eq!(error, AdbError::Io);
        }
    }
}
