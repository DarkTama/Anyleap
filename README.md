<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/anyleap-horizontal-reversed.svg" />
  <source media="(prefers-color-scheme: light)" srcset="assets/brand/anyleap-horizontal.svg" />
  <img alt="AnyLeap" src="assets/brand/anyleap-horizontal-reversed.svg" height="56" />
</picture>

<p><strong>Local-first Android mirroring, phone companion tools, and Shared Mouse &amp; Keyboard for Windows PCs.</strong></p>

[![Latest Release](https://img.shields.io/github/v/release/DarkTama/Anyleap?color=D8B46A&labelColor=1B1E2E)](https://github.com/DarkTama/Anyleap/releases/latest)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-A9822F?labelColor=1B1E2E)](LICENSE)

**English** · [Bahasa Indonesia](README.id.md)

</div>

AnyLeap connects your Android phone and Windows PCs over USB or local Wi-Fi in one desktop workstation. Mirror and control your phone, read its notifications, messages and Money, use its camera, sound and microphone, and glide one mouse and keyboard across several Windows PCs. Everything runs directly between your devices — local-first, encrypted, and with no cloud accounts or relays.

> **Status:** AnyLeap is in **beta** and **Windows-first**. An Apple Silicon macOS build is planned ([SPEC-36](docs/specs/SPEC-36-macos-apple-silicon-kvm.md)); Linux is not supported. The Windows installer is not Authenticode-signed yet, so SmartScreen may warn on first run. Shared Mouse & Keyboard uses low-level input hooks and injection, so some antivirus tools may flag it; official builds come straight from GitHub Actions and the source is open.

## Features

### Phone Mirroring & Flex
- **Phone Mirror** — low-latency 1:1 portrait mirror with wheel-to-swipe scrolling, keyboard, clipboard and file drops; no app needed on the phone.
- **Desktop Flex** — a second screen on the phone's own virtual display with multi-window apps, DPI scaling and the phone's keyboard. **AnyFlex**, the Companion's own launcher, replaces the grey window with clock, favourites, apps and search; optional custom wallpaper (photo picker, stripped copy), taskbar with app switching and **Phone load** (CPU, memory, battery, heat), portrait-only apps fill the display, and **Keep Flex on when the phone is locked**.
- **Mirror & Flex without PC `adb`** — with the phone helper and **May control this phone**, both open over the Companion link: Mirror size/rate/keep-awake/show-touches/screen-off/full-screen settings, Flex screen-off, PC-side screenshots, WebM recording and file drops, automatic phone clipboard sync, **End call**, and the active helper window shown as running with **Stop**.
- **USB & Wireless pairing** — plug in over USB, or pair wirelessly with a QR code or 6-digit code; saved devices reconnect by themselves over mDNS.

### Audio & Camera
- **Camera Studio** — native Windows 11 virtual webcam (**AnyLeap Camera**) with 16:9 preview, photo capture, pause, Fill/Fit framing, mirror, rotation, zoom, torch and per-device resolution/FPS; over USB/Wi-Fi debugging or through the Companion without debugging.
- **Phone sound on the PC** — in Mirror, Show screen and Audio only; without debugging it runs over the Companion (Android 11+) and respects the Mirror **Audio buffer** setting.
- **Phone microphone on PC** — send the phone's microphone over the Companion without debugging or the helper, into a chosen Windows output or a virtual audio cable other apps can use as a microphone.
- **PC sound on the phone** — play this PC's sound on a paired phone over the Companion; the phone asks once per PC, and the PC's speakers stay silent unless **Also play on this PC** is on.
- **Windows virtual output devices** *(optional)* — with Synchronous Audio Router (MIT, WHCP-signed) installed, PC sound on the phone gets a dedicated Windows playback device named after the phone, and a Linked PC can add the Main PC as an output device for the audio bridge; **Also play on this PC** replays with a synced 110 ms delay.

### Phone Hub & Companion
- **Overview** — battery, storage, RAM, signal, screen state and quick actions.
- **Messages** — reply from the PC through the phone's own chat app; kept in memory only and cleared on disconnect.
- **Notifications** — Today/Yesterday/Earlier cards, search, filter chips, per-app mute, **Dismiss on phone**, and optional encrypted history.
- **Money** — spending and income estimated from the notifications of the apps you choose; encrypted on phone and PC, synced both ways, manual cash rows.
- **Gallery & Share Sheet** — browse and save the phone's photos and videos; **Send to PC** and a clipboard Quick Settings tile.
- **Apps & pins** — open phone apps in Mirror or Flex; per-device pinned apps stay on top.
- **Per-PC sharing** — Notifications, Money and Photos are switched on or off per PC on the phone, and one click **Install on phone** sets the Companion up from the PC.

### Shared Mouse & Keyboard
- **Main PC / Linked PC** — the Main PC shares its physical mouse and keyboard; a Linked PC opts in with **Allow other PCs to control this PC**.
- **Encrypted QUIC link** — mutually authenticated QUIC on UDP 4177 with a 6-digit pairing code and a pinned certificate fingerprint.
- **Real-size 2D layout** — monitors drawn at their real size; place the Linked PC on any screen edge, tune the dead zone, release anytime with `Scroll Lock`, `Pause` or `Ctrl+Alt+Esc`.
- **Saved layout & automatic link** — the position is remembered per PC and monitor setup; **Link automatically** reconnects when that PC appears on the network.
- **Continuity** — cross-PC clipboard and files (up to 100 MB prefetched), Audio Bridge with media keys, session sync, **Open on Linked PC**, and optional pointer sync.

## Requirements

- **PC:** Windows 10 or Windows 11 (x64) with Microsoft Edge WebView2 Runtime (preinstalled on Windows 11 and most Windows 10 systems).
- **Phone:** Android 10 or newer, 64-bit ARM (`arm64-v8a`). **Android 11+** is needed for the phone helper and for phone sound on the PC.
- **Mirroring over debugging:** USB debugging enabled for Mirror and Flex; wireless QR / pairing-code setup and audio forwarding work best on Android 11+.
- **Shared Mouse & Keyboard:** two Windows PCs running AnyLeap on the same local network (UDP 4177 for QUIC, UDP 4179 for discovery).

## Install

Download the latest build from [**GitHub Releases**](https://github.com/DarkTama/Anyleap/releases):

- **`AnyLeap_<version>_x64-setup.exe`** — Windows installer.
- **`AnyLeap-<version>-portable-win64.zip`** — portable archive (unzip and run `anyleap.exe`).
- **`AnyLeap-Companion-<version>.apk`** — the Android Companion. The Windows builds already include it and can install it for you.

> Builds are unsigned for Authenticode, so Windows SmartScreen may warn on first run (*More info → Run anyway*).

## Quick Start

### Mirror a phone
1. Enable **USB debugging** under *Developer options*, or **Wireless debugging** to pair by QR code or 6-digit code.
2. Select your phone in **Devices** and click **Start Mirror** or **Start Flex**.

### Connect the Companion
1. With the phone on debugging, click **Install on phone** on the Companion card, or open the APK on the phone.
2. Open the app and grant the permissions it lists.
3. On the PC, open **Pair Device → Phone**. Scan the QR code or enter the PIN on the phone, then choose what this PC receives: Notifications, Money and Photos.

### Link two PCs
1. On the **Linked PC**, open **Computers** and turn on **Allow other PCs to control this PC**.
2. On the **Main PC**, select the discovered PC and click **Link**, then enter the 6-digit **Pairing code** shown on the Linked PC (first link only).
3. Arrange the Linked PC in the 2D layout and move the cursor across the shared edge.

## Privacy & Security

- **No accounts, cloud, or tracking:** zero analytics, telemetry, or crash uploads; the only external requests are optional update checks to GitHub. See [PRIVACY.md](PRIVACY.md) and [docs/PRIVACY-AUDIT.md](docs/PRIVACY-AUDIT.md).
- **Local network only:** USB or local Wi-Fi ADB, the Companion link, and Shared Mouse & Keyboard all run directly between your devices with no cloud servers or relays.
- **Encrypted transport:** PC-to-PC input, clipboard, files and audio use mutually authenticated TLS 1.3 / QUIC (`anyleap-kvm/1`); the Companion uses its own pinned link (`anyleap-phone/1`), and helper-backed Mirror, Flex and Audio only stream media and input directly from the phone helper over certificate-pinned TLS 1.3 authenticated with a single-use token.
- **The phone decides:** Notifications, Money, Photos, sound playback and microphone use are switched on per PC on the phone and enforced there. Money stays encrypted on the phone and is left out of Android backups.
- **Encrypted local data:** saved notification history and Money on the PC are protected with Windows DPAPI under your user account and are never sent to another PC.
- **Pairing & trust:** unknown peers can only send a pairing request with the one-time 6-digit code; trusted fingerprints are stored locally and can be removed with **Forget**. Opt-in diagnostics logs redact titles, filenames and user paths, keep 7 days at most, and can be deleted at any time.

## Development

### Prerequisites (Windows)
- **Rust** (`stable-msvc` toolchain)
- **Visual Studio Build Tools** with *Desktop development with C++*
- **Node.js** LTS
- **WebView2 Runtime**

### Run locally
```bash
npm install          # installs dependencies and fetches pinned adb + scrcpy binaries
npm run tauri dev    # starts Vite + Tauri in development mode
```

### Quality gates
All checks must pass before committing:
```bash
npm test
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --locked -- -D warnings
cargo check --manifest-path src-tauri/Cargo.toml
npm run build
```

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for development setup and architecture, and [AGENTS.md](AGENTS.md) for the pull-request workflow, commit format, documentation sync rules and quality gates.

## License

Apache-2.0 — see [LICENSE](LICENSE). Bundled third-party components (`scrcpy`, Android platform-tools, and the Plus Jakarta Sans font in `assets/brand/fonts/`) are attributed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) and [assets/brand/fonts/OFL.txt](assets/brand/fonts/OFL.txt).
