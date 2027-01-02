# SPEC-52 — Direct Helper Media Channel (Bypass OEM App Freezers & Traffic Limiters)

Status: Draft / Implementing on `test/v2-combined-1`

## 1. Problem Statement (Measured on Real Hardware)

When Mirror, Flex, or Phone Sound (SPEC-45 / SPEC-50) streams from `Helper` (`uid=2000`, cgroup `/system/`) through `Companion` (`uid=10597`, cgroup `/apps/`) to the PC over QUIC, OEM background managers on Android (verified live on Android 16 HiOS) interfere with `Companion` whenever another app is in the foreground:

1. **Background network throttling (`TranNet` `tc` + `iptables` on `wlan0`):** throttles `Companion`'s UDP socket (`Send-Q` backs up to ~80 KiB), starving Phone Sound down to 4 frames/sec (~830–1050 ms gaps, severe clipping) until QUIC idle timeout. Bringing `Companion` to foreground immediately restores 200 frames/sec with 0 gaps.
2. **Background app freezing (`Usf_Hiber` `fastFreeze reason=cpuboost/appStart`, 3000 ms):** freezes `Companion` for 3.0 seconds on every app launch or menu transition even with Foreground Service and Battery Unrestricted, freezing Mirror, Flex, and Audio Only for 3.0 seconds.

`Helper` runs as `uid=2000` (`shell`, group `3003/inet`, cgroup `/system/`), which neither OEM app freezers nor OEM background network limiters touch — identical to `adbd`, while remaining **100% free of `adb` on the PC and Wireless debugging off**.

## 2. Design Overview

Keep **Companion (`uid=10597`)** as the sole authority for pairing, user consent, permissions, mutual exclusion, notifications, Stop controls, and clipboard forwarding. Move **only the real-time media transport** for:
- **Phone Sound (Audio Only & Mirror-attached audio)** (SPEC-50)
- **Helper Mirror** (SPEC-45)
- **Helper Flex** (SPEC-45 §4.6)

onto a **direct, TLS 1.3-encrypted TCP connection (`TCP_NODELAY = true`) from `Helper (uid=2000)` to the PC's `LinkServer`**.

If the direct connection cannot be established (e.g., firewall or strict VLAN), `Helper` reports failure to `Companion` and `Companion` transparently falls back to the existing Companion/QUIC media path.

## 3. Wire Contract & Security Invariants

Protocol version stays **`PHONE_PROTO_VERSION = 15`**. All new fields use `#[serde(default, skip_serializing_if = "Option::is_none")]` so older peers ignore them safely.

### 3.1 New Shared Types (`crates/anyleap-proto`)

1. **`transfer.rs`:**
   ```rust
   #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
   #[cfg_attr(feature = "ffi", derive(uniffi::Record))]
   pub struct DirectTarget {
       pub port: u16,
       /// 64 lowercase hex chars (32-byte single-use CSPRNG token).
       pub token: String,
   }
   ```
   Add `#[serde(default, skip_serializing_if = "Option::is_none")] pub direct: Option<DirectTarget>` to:
   - `FromPc::PhoneSound`
   - `FromPc::Mirror`
   - `FromPc::Flex`

2. **`audio.rs`:**
   - `pub const DIRECT_MEDIA_MAGIC: u32 = 0x4449_5243;` (`"DIRC"`).
   - Used as the 4-byte response body when Companion answers a `FromPc::PhoneSound` request via `answer_bytes(request, DIRECT_MEDIA_MAGIC.to_be_bytes())` to tell the PC: "Helper is streaming directly on the TLS socket registered for this token."

3. **`video.rs`:**
   - `pub const DIRECT_VIDEO_MIME: &str = "video/h264;direct";`
   - `pub const DIRECT_CONTROL_MIME: &str = "video/h264;control;direct";`
   - Companion answers `FromPc::Mirror` / `FromPc::Flex` with `answer_bytes` or `TransferAnswer::Bytes { size: None, mime: DIRECT_VIDEO_MIME | DIRECT_CONTROL_MIME }` (zero body bytes, stream closes or stays idle as lifecycle channel; PC immediately takes the already-connected direct TLS stream).

4. **`client.rs` (UniFFI):**
   - `#[cfg_attr(feature = "ffi", derive(uniffi::Record))] pub struct DirectPeer { pub host: String, pub fingerprint: String }`
   - `pub fn direct_peer(&self, pc_id: String) -> Option<DirectPeer>` — returns the connected IP address (`conn.remote_address().ip().to_string()`) and pinned SHA-256 certificate fingerprint of `pc_id` if currently online, else `None`.

### 3.2 PC Direct TLS 1.3 Server (`src-tauri/src/phone_link/direct.rs`)

- Uses **only existing crates** (`rustls 0.23` + `tokio::net::TcpListener`, **no new Cargo dependencies, no `Cargo.lock` edits**).
- Binds `0.0.0.0:0` alongside `LinkServer`, using `LinkServer`'s existing `LinkIdentity` self-signed certificate & private key (TLS 1.3 only, no client auth — auth is via 256-bit single-use token + peer IP match).
- Implements `AsyncTlsStream` (`AsyncRead + AsyncWrite` over `tokio::net::TcpStream` + `rustls::ServerConnection`, with `TCP_NODELAY = true`, zero `unsafe`).
- **Token table:**
  - `register(expected_ip: IpAddr) -> (DirectTarget, oneshot::Receiver<AsyncTlsStream>)`
  - Generates 32 random bytes (`rand::rngs::OsRng`), hex-encodes to 64 lowercase hex chars.
  - Max 16 pending tokens, 15-second TTL, single-use (removed immediately on match or expiry).
- **Accept loop:**
  - Max 8 concurrent handshakes (`Semaphore::new(8)`).
  - 5-second handshake + 32-byte raw token read timeout.
  - Verifies `peer_addr.ip() == entry.expected_ip` AND constant-time token match (`anyleap_proto::tls::ct_eq`).
  - On mismatch or timeout: drops TCP connection silently without writing any bytes.
  - On match: delivers `AsyncTlsStream` to the waiting `oneshot::Sender`.
- **Lifecycle:**
  - `PhoneSound`: when `read_audio_start` returns `DIRECT_MEDIA_MAGIC`, `phone_sound.rs` awaits the `oneshot::Receiver` (up to 5 s) and feeds the `AsyncTlsStream` into the exact same `read_audio_start` + `read_audio_packet` + `PcmFramer` + `JitterBuffer` raw PCM loop! Log `PHONE_SOUND_START mode=direct`.
  - `Mirror` / `Flex`: when `open_mirror` / `open_flex` receives `DIRECT_VIDEO_MIME` or `DIRECT_CONTROL_MIME`, `screen.rs` awaits the `oneshot::Receiver` (up to 5 s), splits `AsyncTlsStream` into `(read, write)`, feeds `read` into `play_kind`, and sends `ScreenInput` / receipts over `write` (`Receipts` generic over `AsyncWrite` or direct writer task). Log `SCREEN_RX_STATS` with existing telemetry.

### 3.3 Android Helper Direct TLS 1.3 Client (`android-companion`)

- **Loopback commands (`Helper.kt` & `MirrorHost.kt`):**
  - `DIRECT_SOUND <host> <port> <fp> <token>`
  - `DIRECT_MIRROR_AUDIO <host> <port> <fp> <token>`
  - `DIRECT_MIRROR <host> <port> <fp> <token> <MirrorWant words...>`
  - `DIRECT_FLEX <host> <port> <fp> <token> <FlexAsk words...>`
- **Strict validation in `Helper` (`data/DirectTarget.kt`):**
  - `host` must parse as a **private or link-local IP address** (`10/8`, `172.16/12`, `192.168/16`, `169.254/16`, `fc00::/7`, `fe80::/10`). Reject hostnames, `0.0.0.0`, loopback, multicast, and public IPs.
  - `port` in `1..=65535`.
  - `fp` and `token` each exactly 64 lowercase hex chars (32 bytes).
- **TLS 1.3 connection with strict certificate pinning (`shell/DirectTls.kt`):**
  - Opens TCP socket with `tcpNoDelay = true`, connect timeout 4 s, wraps with `SSLContext.getInstance("TLSv1.3")` and a custom `X509TrustManager` that computes `SHA-256(chain[0].encoded)` and compares with `MessageDigest.isEqual` against `fp`.
  - Performs handshake (4 s timeout), writes the 32 raw bytes of `token`, flushes.
  - On connect/handshake failure: replies `DIRECT_FAIL` to Companion on loopback (triggering Companion's automatic fallback to the existing QUIC path).
- **Streaming & Lifecycle in `MirrorHost.kt`:**
  - **Audio (`DIRECT_SOUND` / `DIRECT_MIRROR_AUDIO`):** replies `OK` to Companion on loopback, copies `scrcpy-server` audio bytes directly to the TLS socket `OutputStream` (`flush()` per packet). A small watcher thread reads the Companion loopback socket; if Companion closes it (user tapped Stop or revoked permission), Helper immediately closes the TLS socket and kills `scrcpy-server`. If PC closes the TLS socket (user clicked Stop on PC), Helper ends the loop, kills `scrcpy-server`, and closes the Companion loopback socket.
  - **Mirror / Flex (`DIRECT_MIRROR` / `DIRECT_FLEX`):**
    - Replies `OK` to Companion on loopback.
    - Video packets (`[pts_flags: u64 BE][size: u32 BE][Annex-B]`) go directly to the TLS socket `OutputStream`.
    - Clipboard notes (`clipboardNote(text)`) still go to the Companion loopback socket so Companion's existing clipboard forwarding works unchanged.
    - PC-to-Phone input (`[u64 BE: INPUT_FLAG | len][JSON ScreenInput]` and `[u64 BE: pts]` receipts) is read directly from the TLS socket `InputStream` by Helper, parsed via `org.json.JSONObject` into `ScreenInput`, validated through the existing `InputGate` (when `canControl`), and written to `InputWriter`!
    - Closing either the TLS socket (PC Stop) or the Companion loopback socket (Phone Stop / permission revoked) immediately closes the other and terminates `scrcpy-server` + restores settings/launcher cleanly.

## 4. Verification Criteria

1. Unit tests in `crates/anyleap-proto` (serde round-trip & backwards compatibility of `DirectTarget`, `DIRECT_MEDIA_MAGIC`, `DIRECT_VIDEO_MIME`, `DIRECT_CONTROL_MIME`).
2. Unit tests in `src-tauri` (`DirectMediaServer`: valid TLS 1.3 + token succeeds, wrong token rejected, expired token rejected, wrong IP rejected, token single-use, bidirectional echo through `AsyncTlsStream`).
3. Unit tests in `android-companion` (`DirectTarget` IP/hex validation rejecting public/loopback/invalid inputs, `Helper` command parsing, JSON `ScreenInput` parser for direct TLS input).
4. All 5 `AGENTS.md §2` quality gates + Android CI pass on GitHub Actions.
5. **Real-device verification on TECNO_CM7 + DarkTama (Wireless debugging OFF, Companion in background, Instagram/YouTube active):**
   - `PHONE_SOUND_START mode=direct` with `200 frames/sec`, `0` gaps, `0` clipping even while `TranNet` logs `isLimit = 1`!
   - Flex & Mirror with `0` 3-second freezes even while `Usf_Hiber` logs `fastFreeze reason=cpuboost uid=10597`!
