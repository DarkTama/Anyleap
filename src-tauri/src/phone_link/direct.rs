//! Direct TLS 1.3 media server for the phone helper (SPEC-52).
//!
//! The Companion/QUIC link stays the authority for pairing and consent. Real-time media (Phone
//! Sound, Mirror, Flex) can instead come straight from the phone helper on a TLS 1.3 TCP
//! connection to this server. A connection is admitted only when it comes from the connected
//! phone's IP and starts with the 32 raw bytes of a single-use token the PC registered on that
//! phone's head. Every token lives 15 seconds and is consumed by its one match.
//!
//! Logs hold nothing of the token or the media content.

use super::store::LinkIdentity;
use anyleap_proto::tls::ct_eq;
use anyleap_proto::transfer::DirectTarget;
use rand::RngCore;
use rustls::ServerConfig;
use std::io::{self, Read as _, Write as _};
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{ready, Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, Semaphore};
use tokio::task::JoinHandle;
use tokio::time::timeout;

const LISTEN_ADDR: &str = "0.0.0.0:0";
/// Pending single-use tokens kept at once.
const MAX_PENDING: usize = 16;
/// How long a token waits for its connection.
const TOKEN_TTL: Duration = Duration::from_secs(15);
/// Concurrent handshakes + token reads.
const MAX_HANDSHAKES: usize = 8;
/// TLS handshake plus the 32-byte token must arrive within this.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Raw token bytes.
const TOKEN_BYTES: usize = 32;
/// How often expired tokens are dropped without a new connection.
const SWEEP_EVERY: Duration = Duration::from_secs(1);

/// IPv4-mapped IPv6 (`::ffff:a.b.c.d`) as plain IPv4, so a dual-stack socket matches an IPv4
/// phone address. Everything else is unchanged.
pub(crate) fn normalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        v4 => v4,
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        // Writing into a String cannot fail.
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn server_tls_config(identity: &LinkIdentity) -> Result<ServerConfig, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(vec![identity.id.cert.clone()], identity.id.key_der().into())
        .map_err(|e| e.to_string())
}

// --- Async adapters driving rustls over a tokio TcpStream ------------------------------------

/// Turns `poll_read` Pending into `WouldBlock` for rustls' blocking `Read` interface.
struct SyncReadAdapter<'a, 'b> {
    io: &'a mut TcpStream,
    cx: &'a mut Context<'b>,
}

impl std::io::Read for SyncReadAdapter<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut read_buf = ReadBuf::new(buf);
        match Pin::new(&mut *self.io).poll_read(self.cx, &mut read_buf) {
            Poll::Ready(Ok(())) => Ok(read_buf.filled().len()),
            Poll::Ready(Err(e)) => Err(e),
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
}

/// Turns `poll_write` Pending into `WouldBlock` for rustls' blocking `Write` interface.
struct SyncWriteAdapter<'a, 'b> {
    io: &'a mut TcpStream,
    cx: &'a mut Context<'b>,
}

impl std::io::Write for SyncWriteAdapter<'_, '_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match Pin::new(&mut *self.io).poll_write(self.cx, buf) {
            Poll::Ready(res) => res,
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match Pin::new(&mut *self.io).poll_flush(self.cx) {
            Poll::Ready(res) => res,
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
}

/// A TLS 1.3 stream over a `TcpStream` (`TCP_NODELAY` is set by the accept loop). The TLS
/// handshake advances from both `poll_read` and `poll_write`; errors surface as `io::Error`.
pub struct AsyncTlsStream {
    io: TcpStream,
    session: rustls::ServerConnection,
    eof: bool,
    need_flush: bool,
}

impl AsyncTlsStream {
    fn new(io: TcpStream, session: rustls::ServerConnection) -> Self {
        Self {
            io,
            session,
            eof: false,
            need_flush: false,
        }
    }

    fn read_io(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<usize>> {
        let mut reader = SyncReadAdapter {
            io: &mut self.io,
            cx,
        };
        let n = match self.session.read_tls(&mut reader) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Poll::Pending,
            Err(e) => return Poll::Ready(Err(e)),
        };
        if let Err(e) = self.session.process_new_packets() {
            // Send any alert rustls queued, but keep the original error.
            let _ = self.write_io(cx);
            return Poll::Ready(Err(io::Error::new(io::ErrorKind::InvalidData, e)));
        }
        Poll::Ready(Ok(n))
    }

    fn write_io(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<usize>> {
        let mut writer = SyncWriteAdapter {
            io: &mut self.io,
            cx,
        };
        match self.session.write_tls(&mut writer) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Poll::Pending,
            res => Poll::Ready(res),
        }
    }

    fn poll_handshake(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        loop {
            let mut write_would_block = false;
            let mut read_would_block = false;

            while self.session.wants_write() {
                match self.write_io(cx) {
                    Poll::Ready(Ok(0)) => return Poll::Ready(Err(io::ErrorKind::WriteZero.into())),
                    Poll::Ready(Ok(_)) => self.need_flush = true,
                    Poll::Pending => {
                        write_would_block = true;
                        break;
                    }
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                }
            }

            if self.need_flush {
                match Pin::new(&mut self.io).poll_flush(cx) {
                    Poll::Ready(Ok(())) => self.need_flush = false,
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                    Poll::Pending => write_would_block = true,
                }
            }

            while !self.eof && self.session.wants_read() {
                match self.read_io(cx) {
                    Poll::Ready(Ok(0)) => self.eof = true,
                    Poll::Ready(Ok(_)) => {}
                    Poll::Pending => {
                        read_would_block = true;
                        break;
                    }
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                }
            }

            if !self.session.is_handshaking() {
                return Poll::Ready(Ok(()));
            }
            if self.eof {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "tls handshake eof",
                )));
            }
            if !write_would_block && !read_would_block {
                continue;
            }
            return Poll::Pending;
        }
    }
}

impl AsyncRead for AsyncTlsStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.session.is_handshaking() {
            ready!(this.poll_handshake(cx))?;
        }
        let mut io_pending = false;
        while !this.eof && this.session.wants_read() {
            match this.read_io(cx) {
                Poll::Ready(Ok(0)) => {
                    this.eof = true;
                    break;
                }
                Poll::Ready(Ok(_)) => {}
                Poll::Pending => {
                    io_pending = true;
                    break;
                }
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
            }
        }
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let eof = this.eof;
        let mut reader = this.session.reader();
        match reader.read(buf.initialize_unfilled()) {
            Ok(n) => {
                buf.advance(n);
                Poll::Ready(Ok(()))
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if eof {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "tls stream ended",
                    )));
                }
                if !io_pending {
                    cx.waker().wake_by_ref();
                }
                Poll::Pending
            }
            Err(e) => Poll::Ready(Err(e)),
        }
    }
}

impl AsyncWrite for AsyncTlsStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.session.is_handshaking() {
            ready!(this.poll_handshake(cx))?;
        }
        let mut pos = 0;
        while pos != buf.len() {
            let mut would_block = false;
            match this.session.writer().write(&buf[pos..]) {
                Ok(0) => return Poll::Ready(Err(io::ErrorKind::WriteZero.into())),
                Ok(n) => pos += n,
                Err(e) => return Poll::Ready(Err(e)),
            }
            while this.session.wants_write() {
                match this.write_io(cx) {
                    Poll::Ready(Ok(0)) | Poll::Pending => {
                        would_block = true;
                        break;
                    }
                    Poll::Ready(Ok(_)) => {}
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                }
            }
            match (pos, would_block) {
                (0, true) => return Poll::Pending,
                (n, true) => return Poll::Ready(Ok(n)),
                (_, false) => continue,
            }
        }
        Poll::Ready(Ok(pos))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.session.is_handshaking() {
            ready!(this.poll_handshake(cx))?;
        }
        this.session.writer().flush()?;
        while this.session.wants_write() {
            if ready!(this.write_io(cx))? == 0 {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
        }
        Pin::new(&mut this.io).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.session.send_close_notify();
        while this.session.wants_write() {
            if ready!(this.write_io(cx))? == 0 {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
        }
        match ready!(Pin::new(&mut this.io).poll_shutdown(cx)) {
            Ok(()) => Poll::Ready(Ok(())),
            Err(e) if e.kind() == io::ErrorKind::NotConnected => Poll::Ready(Ok(())),
            Err(e) => Poll::Ready(Err(e)),
        }
    }
}

// --- Token table and accept loop -----------------------------------------------------------

struct Pending {
    token: [u8; TOKEN_BYTES],
    expected_ip: IpAddr,
    expires: Instant,
    sender: oneshot::Sender<AsyncTlsStream>,
}

/// At most `MAX_PENDING` single-use tokens. Scans all entries with `ct_eq` so a wrong token
/// leaks no position or prefix.
struct TokenTable {
    entries: Mutex<Vec<Pending>>,
}

impl TokenTable {
    fn new() -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
        }
    }

    fn prune_locked(entries: &mut Vec<Pending>, now: Instant) -> bool {
        let before = entries.len();
        entries.retain(|e| e.expires > now);
        entries.len() != before
    }

    fn prune(&self) -> bool {
        let mut entries = self.entries.lock().unwrap();
        Self::prune_locked(&mut entries, Instant::now())
    }

    fn clear(&self) {
        self.entries.lock().unwrap().clear();
    }

    fn insert(
        &self,
        expected_ip: IpAddr,
        ttl: Duration,
    ) -> Option<([u8; TOKEN_BYTES], oneshot::Receiver<AsyncTlsStream>)> {
        let mut entries = self.entries.lock().unwrap();
        let now = Instant::now();
        Self::prune_locked(&mut entries, now);
        if entries.len() >= MAX_PENDING {
            return None;
        }
        let mut token = [0u8; TOKEN_BYTES];
        rand::rngs::OsRng.fill_bytes(&mut token);
        let (sender, receiver) = oneshot::channel();
        entries.push(Pending {
            token,
            expected_ip: normalize_ip(expected_ip),
            expires: now + ttl,
            sender,
        });
        Some((token, receiver))
    }

    fn take(
        &self,
        peer_ip: IpAddr,
        token: &[u8; TOKEN_BYTES],
    ) -> Option<oneshot::Sender<AsyncTlsStream>> {
        let mut entries = self.entries.lock().unwrap();
        let now = Instant::now();
        Self::prune_locked(&mut entries, now);
        let mut chosen = None;
        for (i, entry) in entries.iter().enumerate() {
            // Check every entry's token with constant-time equality, without stopping early.
            let token_matches = ct_eq(&entry.token, token);
            if token_matches && entry.expected_ip == peer_ip && chosen.is_none() {
                chosen = Some(i);
            }
        }
        chosen.map(|i| entries.swap_remove(i).sender)
    }
}

async fn accept_loop(listener: TcpListener, config: Arc<ServerConfig>, tokens: Arc<TokenTable>) {
    let permits = Arc::new(Semaphore::new(MAX_HANDSHAKES));
    let mut sweep = tokio::time::interval(SWEEP_EVERY);
    sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = sweep.tick() => {
                tokens.prune();
            }
            accepted = listener.accept() => match accepted {
                Ok((tcp, peer)) => {
                    let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
                        // Over the handshake cap: drop this connection silently.
                        drop(tcp);
                        continue;
                    };
                    let config = Arc::clone(&config);
                    let tokens = Arc::clone(&tokens);
                    tokio::spawn(async move {
                        let _permit = permit;
                        handle_connection(tcp, peer, config, tokens).await;
                    });
                }
                Err(_) => {
                    // Transient accept error: let the loop breathe, then try again.
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    }
}

async fn handle_connection(
    tcp: TcpStream,
    peer: SocketAddr,
    config: Arc<ServerConfig>,
    tokens: Arc<TokenTable>,
) {
    let _ = tcp.set_nodelay(true);
    let Ok(session) = rustls::ServerConnection::new(config) else {
        return;
    };
    let mut tls = AsyncTlsStream::new(tcp, session);
    let mut token = [0u8; TOKEN_BYTES];
    let read = timeout(HANDSHAKE_TIMEOUT, tls.read_exact(&mut token)).await;
    if !matches!(read, Ok(Ok(_))) {
        return;
    }
    if let Some(sender) = tokens.take(normalize_ip(peer.ip()), &token) {
        let _ = sender.send(tls);
    }
}

// --- Public server -------------------------------------------------------------------------

/// The PC's direct TLS 1.3 media listener. Dropping it (or `stop`) aborts the accept task and
/// drops every pending token.
pub struct DirectMediaServer {
    port: u16,
    tokens: Arc<TokenTable>,
    accept: Mutex<Option<JoinHandle<()>>>,
}

impl DirectMediaServer {
    /// Binds `0.0.0.0:0` with the link's certificate and key. Must be called inside a tokio
    /// runtime.
    pub fn start(identity: &LinkIdentity) -> Result<Self, String> {
        let config = Arc::new(server_tls_config(identity)?);
        let listener = std::net::TcpListener::bind(LISTEN_ADDR).map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let listener = TcpListener::from_std(listener).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let tokens = Arc::new(TokenTable::new());
        let task = tokio::spawn(accept_loop(
            listener,
            Arc::clone(&config),
            Arc::clone(&tokens),
        ));
        Ok(Self {
            port,
            tokens,
            accept: Mutex::new(Some(task)),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Registers a single-use 32-byte token for a connection from `expected_ip`.
    /// `None` when `MAX_PENDING` are already waiting.
    pub fn register(
        &self,
        expected_ip: IpAddr,
    ) -> Option<(DirectTarget, oneshot::Receiver<AsyncTlsStream>)> {
        self.register_for(expected_ip, TOKEN_TTL)
    }

    fn register_for(
        &self,
        expected_ip: IpAddr,
        ttl: Duration,
    ) -> Option<(DirectTarget, oneshot::Receiver<AsyncTlsStream>)> {
        let (token, receiver) = self.tokens.insert(expected_ip, ttl)?;
        Some((
            DirectTarget {
                port: self.port,
                token: hex_encode(&token),
            },
            receiver,
        ))
    }

    /// Stops accepting and drops all pending tokens.
    pub fn stop(&self) {
        if let Some(task) = self.accept.lock().unwrap().take() {
            task.abort();
        }
        self.tokens.clear();
    }
}

impl Drop for DirectMediaServer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyleap_proto::tls::{AnyCert, Identity};
    use rustls::pki_types::ServerName;
    use rustls::{ClientConfig, ClientConnection, StreamOwned};
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, Ipv6Addr, TcpStream as StdTcpStream};
    use tokio::io::AsyncWriteExt;

    fn server() -> DirectMediaServer {
        let identity = LinkIdentity {
            id: Identity::generate().unwrap(),
        };
        DirectMediaServer::start(&identity).unwrap()
    }

    fn decode_token(token: &str) -> [u8; TOKEN_BYTES] {
        assert_eq!(token.len(), 64);
        let mut out = [0u8; TOKEN_BYTES];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&token[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    }

    fn client_config() -> Arc<ClientConfig> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(AnyCert::new())
            .with_no_client_auth();
        Arc::new(config)
    }

    fn connect(port: u16) -> StreamOwned<ClientConnection, StdTcpStream> {
        let tcp = StdTcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).unwrap();
        tcp.set_nodelay(true).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        tcp.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
        let conn = ClientConnection::new(
            client_config(),
            ServerName::try_from("anyleap-phone").unwrap(),
        )
        .unwrap();
        StreamOwned::new(conn, tcp)
    }

    /// Writes `token` and expects the server to close without answering.
    fn rejected(port: u16, token: [u8; TOKEN_BYTES]) -> bool {
        let mut stream = connect(port);
        if stream.write_all(&token).is_err() || stream.flush().is_err() {
            return true;
        }
        let mut byte = [0u8; 1];
        match stream.read(&mut byte) {
            Ok(0) => true,
            Ok(_) => false,
            Err(e) => matches!(
                e.kind(),
                io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::BrokenPipe
            ),
        }
    }

    #[test]
    fn normalize_ip_unmaps_ipv4_mapped_addresses() {
        let mapped: IpAddr = "::ffff:192.168.1.5".parse().unwrap();
        assert_eq!(
            normalize_ip(mapped),
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5))
        );
        let real: IpAddr = "fd00::1".parse().unwrap();
        assert_eq!(normalize_ip(real), real);
        assert_eq!(
            normalize_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)),
            IpAddr::V6(Ipv6Addr::LOCALHOST)
        );
        let v4 = IpAddr::V4(Ipv4Addr::LOCALHOST);
        assert_eq!(normalize_ip(v4), v4);
    }

    #[tokio::test]
    async fn register_mints_64_lowercase_hex_chars_and_caps_pending() {
        let server = server();
        let mut receivers = Vec::new();
        for _ in 0..MAX_PENDING {
            let (target, rx) = server
                .register(IpAddr::V4(Ipv4Addr::LOCALHOST))
                .expect("under the cap");
            assert_eq!(target.port, server.port());
            assert_eq!(target.token.len(), 64);
            assert!(target
                .token
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
            receivers.push(rx);
        }
        assert!(server.register(IpAddr::V4(Ipv4Addr::LOCALHOST)).is_none());
        drop(receivers);
    }

    #[tokio::test]
    async fn a_valid_tls13_token_echoes_bidirectionally() {
        let server = server();
        let (target, rx) = server.register(IpAddr::V4(Ipv4Addr::LOCALHOST)).unwrap();
        let token = decode_token(&target.token);
        let port = target.port;
        let client = tokio::task::spawn_blocking(move || {
            let mut stream = connect(port);
            stream.write_all(&token).unwrap();
            stream.flush().unwrap();
            stream.write_all(b"hello server!").unwrap();
            stream.flush().unwrap();
            let mut first = [0u8; 13];
            stream.read_exact(&mut first).unwrap();
            stream.write_all(b"second hello").unwrap();
            stream.flush().unwrap();
            let mut second = [0u8; 12];
            stream.read_exact(&mut second).unwrap();
            (first, second)
        });
        let tls = timeout(Duration::from_secs(5), rx).await.unwrap().unwrap();
        let (mut read_half, mut write_half) = tokio::io::split(tls);
        let mut first = [0u8; 13];
        timeout(Duration::from_secs(5), read_half.read_exact(&mut first))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&first, b"hello server!");
        write_half.write_all(b"hello client!").await.unwrap();
        write_half.flush().await.unwrap();
        let mut second = [0u8; 12];
        timeout(Duration::from_secs(5), read_half.read_exact(&mut second))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&second, b"second hello");
        write_half.write_all(b"second reply").await.unwrap();
        write_half.flush().await.unwrap();
        let (first, second) = client.await.unwrap();
        assert_eq!(&first, b"hello client!");
        assert_eq!(&second, b"second reply");
    }

    #[tokio::test]
    async fn a_wrong_token_is_dropped_and_leaves_the_real_one_usable() {
        let server = server();
        let (target, mut rx) = server.register(IpAddr::V4(Ipv4Addr::LOCALHOST)).unwrap();
        let token = decode_token(&target.token);
        let port = target.port;
        let mut wrong = token;
        wrong[0] ^= 0xff;
        let rejected = tokio::task::spawn_blocking(move || rejected(port, wrong))
            .await
            .unwrap();
        assert!(rejected);
        assert!(timeout(Duration::from_millis(300), &mut rx).await.is_err());
        // The token was not burned by the wrong attempt.
        let accepted = tokio::task::spawn_blocking(move || {
            let mut stream = connect(port);
            stream.write_all(&token).unwrap();
            stream.flush().unwrap();
            stream.write_all(b"still valid? ").unwrap();
            stream.flush().unwrap();
            let mut echo = [0u8; 13];
            stream.read_exact(&mut echo).unwrap();
            echo
        });
        let tls = timeout(Duration::from_secs(5), rx).await.unwrap().unwrap();
        let (mut read_half, mut write_half) = tokio::io::split(tls);
        let mut msg = [0u8; 13];
        timeout(Duration::from_secs(5), read_half.read_exact(&mut msg))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&msg, b"still valid? ");
        write_half.write_all(&msg).await.unwrap();
        write_half.flush().await.unwrap();
        assert_eq!(accepted.await.unwrap(), msg);
    }

    #[tokio::test]
    async fn a_token_from_the_wrong_ip_is_rejected() {
        let server = server();
        let (target, mut rx) = server
            .register(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10)))
            .unwrap();
        let token = decode_token(&target.token);
        let port = target.port;
        let rejected = tokio::task::spawn_blocking(move || rejected(port, token))
            .await
            .unwrap();
        assert!(rejected);
        assert!(timeout(Duration::from_millis(300), &mut rx).await.is_err());
    }

    #[tokio::test]
    async fn an_expired_token_is_rejected() {
        let server = server();
        let (target, mut rx) = server
            .register_for(IpAddr::V4(Ipv4Addr::LOCALHOST), Duration::from_millis(1))
            .unwrap();
        let token = decode_token(&target.token);
        let port = target.port;
        tokio::time::sleep(Duration::from_millis(30)).await;
        let rejected = tokio::task::spawn_blocking(move || rejected(port, token))
            .await
            .unwrap();
        assert!(rejected);
        // The register entry is gone: its sender is dropped.
        assert!(timeout(Duration::from_secs(2), rx).await.unwrap().is_err());
    }

    #[tokio::test]
    async fn a_token_is_single_use() {
        let server = server();
        let (target, rx) = server.register(IpAddr::V4(Ipv4Addr::LOCALHOST)).unwrap();
        let token = decode_token(&target.token);
        let port = target.port;
        let first = tokio::task::spawn_blocking(move || {
            let mut stream = connect(port);
            stream.write_all(&token).unwrap();
            stream.flush().unwrap();
            true
        });
        let _tls = timeout(Duration::from_secs(5), rx).await.unwrap().unwrap();
        assert!(first.await.unwrap());
        let rejected = tokio::task::spawn_blocking(move || rejected(port, token))
            .await
            .unwrap();
        assert!(rejected);
    }
}
