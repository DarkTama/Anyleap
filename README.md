<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/anyleap-horizontal-reversed.svg" />
  <source media="(prefers-color-scheme: light)" srcset="assets/brand/anyleap-horizontal.svg" />
  <img alt="AnyLeap" src="assets/brand/anyleap-horizontal-reversed.svg" height="64" />
</picture>

<h3>One desk. Every screen. Zero cloud.</h3>

<p>Control your Android phone, stream its screen, camera and audio, and glide one mouse &amp; keyboard across Windows PCs — directly over your own local network.</p>

[![Latest Release](https://img.shields.io/github/v/release/DarkTama/Anyleap?color=D8B46A&labelColor=1B1E2E&style=flat-square)](https://github.com/DarkTama/Anyleap/releases/latest)
[![Windows](https://img.shields.io/badge/Windows-10%20%2F%2011-D8B46A?labelColor=1B1E2E&style=flat-square)](https://github.com/DarkTama/Anyleap/releases/latest)
[![Android](https://img.shields.io/badge/Android-10%2B-A9822F?labelColor=1B1E2E&style=flat-square)](https://github.com/DarkTama/Anyleap/releases/latest)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-A9822F?labelColor=1B1E2E&style=flat-square)](LICENSE)

[**Download Latest Release**](https://github.com/DarkTama/Anyleap/releases/latest) · **English** · [Bahasa Indonesia](README.id.md)

</div>

---

## What AnyLeap Does

### Your Phone, On Your Desk
- **Phone Mirror & Desktop Flex** — Mirror your phone at low latency or open **Desktop Flex**, a resizable second display powered by **AnyFlex** (our built-in launcher with custom wallpaper, taskbar app switching, and live **Phone load** stats). Works wirelessly without PC `adb` once the Companion & Phone Helper are set up.
- **Two-Way Audio & Mic** — Play your phone's sound on your PC (**Mirror**, **Show screen**, or **Audio only**), use your phone as a **PC microphone**, or route **PC sound to your phone** (with optional dedicated Windows output devices via Synchronous Audio Router).
- **Camera Studio** — Turn your phone into a native Windows 11 virtual webcam (**AnyLeap Camera**) with zoom, torch, rotation, and framing controls.

### Private Phone Hub
- **Notifications & Quick Replies** — Read, filter, dismiss, and reply to phone chats right from your desktop.
- **Money** — Track spending and income from bank/wallet notifications you choose, plus manual entries — encrypted on your devices and synced locally.
- **Gallery, Clipboard & Files** — Browse and save photos/videos, drag-and-drop files onto Mirror/Flex, share from Android's Share Sheet, and sync clipboard automatically.

### One Mouse & Keyboard Across PCs
- **Seamless Multi-PC KVM** — Arrange your Windows PCs in a real-size 2D monitor layout and glide your cursor across screen edges (`Scroll Lock`, `Pause`, or `Ctrl+Alt+Esc` to release).
- **Continuity Built In** — Cross-PC text & image clipboard, file transfers, Audio Bridge with media keys, synchronized lock/sleep, and **Open on Linked PC**.

---

## Why AnyLeap?

| | |
|---|---|
| **100% Local-First** | Runs directly over USB or your local Wi-Fi — zero accounts, zero cloud servers, zero relays. |
| **Encrypted End-to-End** | Certificate-pinned TLS 1.3 & QUIC between every paired device, with one-time QR/PIN pairing. |
| **Your Phone Decides** | Notifications, Money, Photos, screen control, sound, and mic are opt-in per PC and enforced on the phone. |
| **Open & Transparent** | Apache-2.0 licensed, built in the open via GitHub Actions, zero analytics or telemetry. |

---

## Quick Start

1. **Install AnyLeap** — Download **`AnyLeap_<version>_x64-setup.exe`** (or the portable ZIP) from [**GitHub Releases**](https://github.com/DarkTama/Anyleap/releases/latest).
2. **Connect Your Phone** — Plug in via USB (or pair over Wi-Fi), then click **Install on phone** to set up the **Android Companion** and pair by QR code or PIN.
3. **Link Another PC *(optional)*** — On the second PC, turn on **Allow other PCs to control this PC** under **Computers**, click **Link** on your Main PC, and enter the 6-digit code.

> **Beta note:** AnyLeap is currently Windows-first (macOS Apple Silicon planned in [SPEC-36](docs/specs/SPEC-36-macos-apple-silicon-kvm.md)). The Windows installer is not Authenticode-signed yet, so SmartScreen may prompt (*More info → Run anyway*).

---

<details>
<summary><strong>Requirements, Security &amp; Development</strong></summary>

### Requirements
- **PC:** Windows 10 or Windows 11 (x64) with Microsoft Edge WebView2 Runtime.
- **Phone:** Android 10+ (`arm64-v8a`); **Android 11+** for the Phone Helper and phone sound on PC.
- **Local Network:** Devices on the same LAN (QUIC UDP 4177 / 4181, discovery UDP 4179, direct helper TLS 1.3 TCP).

### Privacy & Security
- Full details in [PRIVACY.md](PRIVACY.md), [SECURITY.md](SECURITY.md), and [docs/PRIVACY-AUDIT.md](docs/PRIVACY-AUDIT.md).
- Saved PC history and Money are protected with Windows DPAPI; phone secrets use Android Keystore and are excluded from Android backups.

### Build from Source (Windows)
Requires **Rust** (`stable-msvc`), **Visual Studio Build Tools** (*Desktop development with C++*), **Node.js** LTS, and **WebView2 Runtime**:
```bash
npm install          # installs dependencies and fetches pinned adb + scrcpy binaries
npm run tauri dev    # starts Vite + Tauri in development mode
```
See [CONTRIBUTING.md](CONTRIBUTING.md) and [AGENTS.md](AGENTS.md) for architecture, PR workflow, and quality gates (`npm test`, `cargo fmt`, `cargo clippy -D warnings`, `cargo check`, `npm run build`).

</details>

## License

Apache-2.0 — see [LICENSE](LICENSE) and [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
