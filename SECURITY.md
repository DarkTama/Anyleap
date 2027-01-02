# Security Policy

## Supported Versions

Security updates are provided for the **latest minor release** of AnyLeap:

| Version | Supported |
|---|---|
| `2.0.x` (latest) | Yes |
| `< 2.0` | No |

## Reporting a Vulnerability

**Please do not report security vulnerabilities through public GitHub issues or Discussions.**

Instead, use GitHub's private vulnerability reporting (**Security -> Advisories -> Report a vulnerability** on the repository):
- https://github.com/DarkTama/Anyleap/security/advisories/new

Please include:
- A clear description of the issue and potential impact.
- Step-by-step reproduction instructions or a minimal proof of concept.
- The AnyLeap version and OS you tested on.

## Scope

Reports affecting the following security boundaries are especially relevant:
- **Pairing & authentication:** 6-digit pairing code validation/rate-limiting, SHA-256 certificate fingerprint pinning (`kvm_trusted_peers.json`), and mutual TLS 1.3 / QUIC (`anyleap-kvm/1`) peer verification.
- **Android Companion link:** QR/PIN pairing, certificate pinning and mutual TLS 1.3 / QUIC (`anyleap-phone/1`), the per-PC switches for Notifications, Money and Photos, the tap that alone turns on the camera, the tap and Android's question that start screen capture (with the phone helper, the tap alone), the helper that runs as `shell` and the proof that `adbd` runs as `shell` before it gets a token, the per-PC switch **May control this phone** (off by default) and the check on the phone of every input a PC sends (permission, kind, range, size, rate), the Flex a PC starts through the helper (commands that name only the session and a task of its last list, fixed ranges, a package name only of a listed app, no display, path or shell line taken from a PC, input bound to that Flex's display, system dumps read and parsed on the phone), the per-PC switch **May play sound here**, and what a paired PC may read or change on the phone (`crates/anyleap-proto`, `src-tauri/src/phone_link/`, `android-companion/`).
- **Phone sound over the Companion (protocol 14, SPEC-50):** sound goes only to a paired PC on the paired encrypted link; the phone checks the per-PC right **May send this phone's sound to this PC** for every session, shows a public ongoing notice naming the PC with **Stop**, and refuses retries after Stop; no sound content, PCM bytes or per-packet sizes are logged or stored.
- **Direct Helper TLS 1.3 media channel (SPEC-52):** helper-backed Mirror, Flex and Phone Sound stream directly from the phone helper (`uid=2000`) to the PC over TLS 1.3 TCP with strict leaf-certificate SHA-256 pinning, a single-use 256-bit CSPRNG token (15 s TTL, constant-time verified, peer-IP checked), and private/link-local IP literal validation in the helper; all user consent, per-PC permissions and Stop controls remain enforced by the Companion, with automatic fallback to Companion QUIC.
- **Phone microphone over the Companion (protocol 15, SPEC-51):** only a paired PC whose `Control` names `mic` can ask; the phone checks the per-PC right **May use this phone's microphone** (off by default) for every session and Stop refuses automatic retries; an older peer is sent none of it, and nothing is recorded, stored or logged.
- **Helper clipboard forwarding (SPEC-45):** clipboard text seen during a controlled helper Mirror/Flex travels only over the existing text transfer while that PC holds control permission and the session is running; capped at 64 KiB of UTF-8, echo-suppressed for text the PC wrote, and never logged.
- **Windows virtual output devices (SPEC-49):** the Synchronous Audio Router host opens the local control interface only after the user starts PC sound or enables the Linked PC output-device setting; endpoint defaults are restored best-effort via the local `IPolicyConfig` COM call with no elevation and no registry writes by AnyLeap.
- **Input injection:** Unauthorized input injection or cursor-trap bypass in Shared Mouse & Keyboard (`kvm/injector.rs`, `kvm/server.rs`).
- **File transfer path handling:** Path traversal, symlink escapes, or size-validation bypasses in incoming file staging (`kvm/staging.rs`, `kvm/files.rs`) or phone file operations.
- **Open on Linked PC:** URI scheme filtering, executable safety guards, or argument-injection issues (`kvm/open_on_linked.rs`).
- **Auto-updater signing:** Minisign Ed25519 signature verification and update feed integrity.

## Response Expectations

AnyLeap is maintained by a solo maintainer on a best-effort basis. I aim to acknowledge private reports within a few days, investigate the root cause, and coordinate a fix before public disclosure.
