<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/anyleap-horizontal-reversed.svg" />
  <source media="(prefers-color-scheme: light)" srcset="assets/brand/anyleap-horizontal.svg" />
  <img alt="AnyLeap" src="assets/brand/anyleap-horizontal-reversed.svg" height="56" />
</picture>

<p><strong>Local-first Android mirroring, phone companion tools, and Shared Mouse &amp; Keyboard for Windows PCs.</strong></p>

[![Latest Release](https://img.shields.io/github/v/release/DarkTama/Anyleap?color=D8B46A&labelColor=1B1E2E)](https://github.com/DarkTama/Anyleap/releases/latest)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-A9822F?labelColor=1B1E2E)](LICENSE)

</div>

AnyLeap connects your Android phone and Windows PCs over USB or local Wi-Fi in a single desktop workstation. Mirror and control your phone, see its notifications, messages, photos and apps through the optional Android Companion app, and glide one physical mouse and keyboard across multiple Windows PCs. Everything runs directly between your devices—local-first, encrypted, and with no cloud accounts or relays.

> **Mirroring needs nothing installed on your phone**: it uses Android's built-in USB/Wireless debugging. Phone data (the **Phone** tab) comes through the Companion app, which can also serve the phone's camera to Camera Studio without debugging, and can show the phone's screen on the PC to look at (*not yet in a release*).

> **Status & safety:** AnyLeap is in **beta** and is currently **Windows-first**. An Apple Silicon macOS build is planned ([SPEC-36](docs/specs/SPEC-36-macos-apple-silicon-kvm.md), draft); Linux is not supported. The Windows installer is not Authenticode-signed yet, so Windows SmartScreen may warn on first run. Because **Shared Mouse & Keyboard** uses low-level keyboard/mouse hooks and input injection, some antivirus tools may also flag it—the source code is open, and official builds come directly from GitHub Actions. See [CONTRIBUTING.md](CONTRIBUTING.md) and [SECURITY.md](SECURITY.md) for details.

## Features

### Phone
- **AnyFlex (SPEC-46, *not yet in a release*)** — Flex opens on **AnyFlex**, the Companion's own launcher for the virtual display: clock, favourites, all apps and search, instead of a grey window. With **Flex home: Phone's own home**, or a missing or older Companion, Flex starts exactly as before. With **Keep Flex on when the phone is locked** (on by default) the Flex window stays usable with the phone locked and its screen off; anyone at the PC can use it, and it costs more battery. Home brings AnyFlex back, and an app that only does portrait is asked to fill the display. If AnyFlex cannot open, the window says why and offers **Choose an app**, **Get the Companion** or **Use Mirror instead**.
- **AnyFlex wallpaper (SPEC-46 §8, *not yet in a release*)** — A wallpaper of its own for AnyFlex, picked with Android's photo picker (no storage permission) and kept as a private copy without location or camera data, with a **Dim** slider and **Back to default**.
- **Whether a phone supports Flex (SPEC-47, *not yet in a release*)** — The Companion shows in its Settings whether Flex works, should work or is not possible on the phone, and tells the PC; without the Companion the PC asks over debugging. The Flex card and the Phone tab's overview show it. A phone without support keeps **Try anyway**.
- **Flex taskbar (SPEC-47, *not yet in a release*)** — A bar below the Flex picture lists the apps open on that display: switch, close, go to AnyFlex or its app list, and see what Flex costs the phone (processor, memory, battery, heat). With the phone helper (SPEC-45) the same bar and panel work in a Flex without debugging.
- **PC sound on the phone (SPEC-48, *not yet in a release*)** — Play this PC's sound on a paired phone over the Companion, without debugging. The phone asks once per PC; the PC's speakers stay silent meanwhile unless **Also play on this PC** is on. **Stop** is on the PC and in the phone's notification.
- **0.6x lens and 60 fps for the Companion camera (SPEC-42, *not yet in a release*)** — Offered where the phone can do them.
- **Devices page (SPEC-44, *not yet in a release*)** — One page for every phone: which path is connected (**Companion**, **Debugging** or both), a card for each thing that can start now, and one row naming what is missing for the rest. With debugging: **Mirror**, **Flex**, **High fidelity**, **Camera** and **Audio only**; with the Companion alone: **Show screen** (or **Mirror**, when the phone lets this PC control it) and **Camera**. Address, reconnect, disconnect, open a link, call, troubleshoot and forget are under **More** on the Debugging card; the last three activity entries of the phone are at the bottom.
- **Mirroring Modes** — Choose from **Phone Mirror** (1:1 low-latency portrait feed with wheel-to-swipe scrolling), **Desktop Flex** (secondary virtual display with custom DPI scaling and multi-window apps; uses the SDK keyboard so PC typing and the phone's own keyboard keep working), **Camera Studio** (native Windows 11 Media Foundation `"AnyLeap Camera"` virtual webcam with 16:9 live preview, Capture Photo, Pause/freeze-frame, live Fill/Fit + drag-to-pan framing, horizontal mirror, rotation, zoom, torch, per-device resolution/FPS curation, seamless hot-apply settings, and Windows 10 preview-window fallback; over debugging, or on Windows 11 through the Companion app without it — *not yet in a release*), and **High Fidelity** (60 FPS, 20 Mbps AV1/HEVC).
- **View-only mirror without debugging (SPEC-43, *not yet in a release*)** — For a phone that debugging does not reach but whose Companion is connected: **Show screen** on the PC, a tap on the phone's notification and Android's own question, and the screen (the whole screen or one app) appears in a window on the PC. It is to look at: no touch or keyboard from the PC, no sound, no recording. Controlling the phone needs **Mirror**, over debugging or through the phone helper. Locking the phone ends it on newer Android versions, and **Stop** is on the phone and on the PC. With the phone helper set up (SPEC-45, *not yet in a release*), the tap on the notification is enough: Android asks nothing more.
- **Mirror and control without debugging (SPEC-45, *not yet in a release*)** — Turn on **May control this phone** for a PC in the Companion, and **Mirror** there opens the screen without `adb` on the PC and without a question on the phone: mouse, wheel, touch, keyboard and text, with Back, Home, Recents and the other phone buttons. A notification with **Stop** shows who has the screen. A locked phone stays locked. No sound and no recording this way yet.
- **Flex without debugging (SPEC-45, *not yet in a release*)** — With **May control this phone** on for a PC, **Flex** there opens phone apps in their own desktop without `adb` on the PC: AnyFlex or the phone's own home, a display that follows the window's size, Back, Home, volume, Do Not Disturb, turning, full screen, the taskbar with **Phone load**, and **Open app** from the Phone tab. A notification with **Stop** shows who has it. A locked phone stays locked. No sound and no recording this way yet.
- **Phone Hub (`Phone` tab)** — Everything here comes from the Companion app; a phone without a connected Companion shows how to connect it, and the history and Money already saved on the PC stay readable. Labelled sidebar with **Overview** (battery, storage, RAM, Wi-Fi/cellular signal, screen state, uptime, and quick actions including **Mirror**, **Audio only**, and a Do Not Disturb switch through the Companion; Wi-Fi and Bluetooth are shown as status only), **Messages** (conversation threads grouped by app, with replies from the PC through the phone's own chat app; kept in memory only and cleared on disconnect), **Notifications** (tidy cards grouped by Today/Yesterday/Earlier and app with 2-line clamp + Show more, same-title stacking, filter chips, search, deterministic colored letter avatars, click-to-reveal sensitive-app masking, local-only Hide, **Dismiss on phone**, per-app mute filtering for both the list and desktop toasts, and optional opt-in DPAPI-encrypted local retention & offline saved history via **Settings → General → Phone notifications & Money**), **Money** (opt-in local spending & income estimator built from configured Bank, E-wallet, Paylater, and Credit card notifications with salted `sub_account` keys, two-pass cross-account transfer and amount-less `bill_paid` matching, multi-currency switcher, large-income highlight, 7-day chart, category breakdown, and review actions; a paired Companion with Money sources syncs its transactions to the PC with nothing to set up there, shown as "Synced from the phone", and corrections made here are sent back to the phone, each one retried until the phone takes it; on the Overview tab a Money sources card lists the phone's sources, changes them when the phone allows it, and copies this PC's sources to a phone that has none; transactions only one PC has are added to the phone with **Add to the phone**, so every PC shows the same Money; **Add** types in a transaction by hand, such as cash, and such rows can be edited and deleted, also while the phone is away), **Gallery** (infinite-scroll photo and video grid across all albums with an in-app photo viewer, direct video playback, and single/batch downloads), and **Apps** (searchable user/system app launcher; **Open** reuses a running Flex window or Phone Mirror, otherwise opens a new window using the preset selected in Devices; per-device pinned apps stay at the top, keyed by hardware serial so pins survive wireless IP/port changes).
- **What each PC receives (Android Companion app)** — Set once on the phone, in three tabs (PCs, Money, Settings): every PC has its own page with switches for Notifications, Money and Photos, and a new pairing asks before anything of that is sent. How long PCs keep notification history can be set there for all PCs; a PC needs no setup of its own.
- **Money on the phone (Android Companion app)** — The Companion keeps an encrypted history of spending and income read from the notifications of the bank and wallet apps you choose, and shows it on the phone without any PC: period and currency totals, daily bars, categories, a filterable list where one tap fixes how a transaction counts, **Add** for cash and anything no notification said (amount, category, note, date; edit, delete and undo), and a **Money sources** screen for apps, types, retention, the transfer window and large-income limits. An optional lock (fingerprint or screen lock) guards the Money screens; capture and sync to paired PCs carry on while it is locked.
- **Install the Companion from the PC** — When a phone is already connected through debugging, AnyLeap offers to install or update the bundled Companion on it and opens it, ready to pair. It never uninstalls the app and never replaces a newer version or one from another source.
- **Photos and sharing (Android Companion app)** — Once the phone allows it (all photos, or only the ones you pick; off by default), the PC shows the phone's gallery without debugging, opens originals and saves them; pictures are never changed or deleted from the PC. **Send to PC** in the phone's share menu sends files and text to a connected PC, a Quick Settings tile sends the clipboard, and files sent from the PC land in the phone's Download folder. Android blanks the location a camera wrote before the PC gets the picture; location that an editing program added as XMP can remain, and so can the camera's location in photos picked one by one on Android 11 and older.
- **Per-Mode Mirroring Defaults (`Settings` tab, SPEC-28 / SPEC-30 / SPEC-34)** — A **Phone mirroring** card with **Mirror / Flex / Camera / High fidelity** tabs. Each mode keeps its own quality (Smooth / Balanced / Sharp / Maximum), audio and adaptive **Audio buffer** (**Auto**: 50 ms on USB / 150 ms on Wi-Fi, or manual 50 / 100 / 200 ms, applied in place to running sessions; headless **Audio only** also uses the adaptive buffer), control, window, **Scrolling** (Smooth reading with density-independent **Auto** or **1x–5x** mouse wheel speed, separate **0.5x–3x** **Touchpad speed**, and optional **Smooth scrolling** vs. **Paged** short-video swipes), and Flex display settings, so picking Camera can never mute Mirror. Devices, the Command Palette and the control window always launch with the selected mode's settings; upgrades migrate existing settings once and never silently turn audio off.
- **Secure Screens While Mirroring (SPEC-29)** — AnyLeap checks the phone now and then (adaptive, about 10% of adb time at most, off when the window is minimized) for a lock screen or a protected screen such as a private browser tab. In Mirror and High fidelity with the phone screen off it turns the phone screen on, tells you why, and turns it off again afterwards. In Flex it tells you that protected content cannot be shown there, wakes the phone for a lock screen, and warns once about view-once media. Two per-mode switches: **Detect secure screens** and **Turn the phone screen on for secure screens**. Protected content is never captured or bypassed.
- **Sectioned Settings (`Settings` tab, SPEC-28)** — A left rail with eight sections (General, Phone mirroring, Control bar, Shared mouse & keyboard, Clipboard & files, Audio, media & power, Advanced, About) and a **Filter settings** box that matches labels, helper text and keywords. Labels are positive and sentence-case. Crossing delay and corner dead zone are read-only here with an **Edit in Computers** link; the Computers tab is their single editor and shows a **Custom** chip for other stored values. Large-file limits, the diagnostics log, and **Delete logs** live in Advanced; **About → Privacy** holds the privacy summary, policy link, **Open data folder**, and **Delete logs**. Rail, tabs, switches and filter are fully keyboard accessible.
- **Default Transfer Folders (`Settings → Clipboard & files`, SPEC-31)** — Zero-prompt downloads across Phone Hub Gallery, Command Palette screenshots, and multi-PC transfers saved to one configurable receive folder (default `Downloads\AnyLeap`), with an optional **Ask where to save each time** switch, a configurable phone upload folder (default `/sdcard/Download`) for mirror drops and pasted images, automatic collision renaming (`name (1).ext`), automatic fallback with notice if a folder is unavailable, and **Show in folder** actions on completed transfers.
- **Quick Actions & Adaptive Controls** — Embedded or floating control bar (60 px grouped icon sidebar with tooltips, keyboard access, a **Scroll** quick-settings popover for live per-mode scroll style/speed/smoothing/touchpad tuning and `Ctrl+Alt+=` / `Ctrl+Alt+-` speed stepping, and a **More** popover) for navigation, volume, screen-off mirroring, screenshots, and MP4 screen recording (`Videos\AnyLeap`, with a "Show in folder" action when it stops), plus URL handoff from PC clipboard, per-app virtual display windows, Do Not Disturb (with the Companion), Windows battery alerts, and call placement/hangup.
- **USB & Wireless Pairing** — Plug in over USB or pair wirelessly via QR code or 6-digit mDNS pairing code with saved devices and live battery telemetry.

### Shared Mouse & Keyboard
- **Main PC & Linked PC Roles (`Computers` tab)** — Clear role model: the **Main PC** shares its physical mouse and keyboard; a **Linked PC** opts in via **Allow other PCs to control this PC**.
- **Encrypted QUIC Link** — Mutually authenticated QUIC transport (UDP 4177) with unreliable datagrams for low-latency pointer motion and audio, plus separate unidirectional streams for clipboard text/images and file transfers.
- **One-Time Pairing Code & Fingerprint Trust** — First link verifies a 6-digit **Pairing code**; subsequent links authenticate automatically by pinned SHA-256 certificate fingerprint (revoke anytime with **Forget**).
- **Offset-Aware 2D Layout** — Multi-monitor canvas that shows the screens at their real size (in pixels when a screen reports none) to position the Linked PC along any screen edge (`left`, `right`, `top`, `bottom`), so the cursor crosses at the same physical height, edge deadzone/dwell tuning, and instant cursor release (`Scroll Lock`, `Pause`, `Ctrl+Alt+Esc`, or **Bring cursor back**).
- **Saved Screen Layout & Automatic Link (SPEC-37)** — The position you give the Linked PC's screens (drag or preset) is remembered per PC and per monitor arrangement, so it comes back after a restart. Tick **Link automatically** on a paired PC and the Main PC links by itself whenever it sees that PC on the network; **Unlink** stays unlinked until you click **Link** or restart AnyLeap.
- **Cursor Never Stranded** — If the Linked PC quits, crashes or drops off the network while your cursor is there, the cursor is back on the Main PC within about two seconds, and the PCs link again by themselves when automatic link is on.
- **Continuity — Cross-PC File Copy-Paste & Drag & Drop** — Copy and paste files between Main PC and Linked PC (auto-prefetched up to 100 MB by default; larger transfers wait for the **Fetch** button above, with **Cancel** on both PCs and a live **transfer bar**). Cross-PC drag & drop is available as **(Experimental, off by default)**.
- **Continuity — Audio Bridge & Media Keys** — Stream Linked PC audio to the Main PC with a volume slider and optional Linked-speaker mute (using Windows process loopback so bridged audio doesn't echo), while media and volume keys automatically follow whichever PC produced active audio.
- **Continuity — Session Sync, Open on Linked PC & Pointer Sync** — Optionally lock or sleep both PCs together (unlock is never automated), right-click files in Explorer (**Open on Linked PC**, under *Show more options* on Windows 11) or run **Open URL on Linked PC** from the Command Palette (including typing a URL directly), and optionally sync the Main PC's pointer scheme to the Linked PC.

### Desk
- **Phone list and header** — Each phone with a mark for every connected path, battery and nickname; the header adds Android version, the running session with **Stop**, and **Open Phone**.
- **Activity Timeline** — Local history ring buffer (up to 200 entries) logging mirroring sessions, screenshots, transfers, app launches, and computer links.
- **Command Palette (`Ctrl+K`)** — Zero-latency keyboard launcher for switching tabs, starting profiles, running diagnostics, and toggling Shared Mouse & Keyboard.
- **Connection Doctor** — Step-by-step diagnostics for `adb`, `scrcpy`, device authorization, wireless TCP reachability, shell responsiveness, and Android version, with fix hints and report copy.

### App

- **Start with Windows** (**Settings → General**, off by default): AnyLeap starts in the tray when you sign in, with no administrator rights. Windows' own Startup apps switch is respected and shown.
- **In-App Updater** — Background update checks and downloads verified with Minisign Ed25519 signatures, commit changelog viewer, and one-click relaunch.
- **Ink & Gold Theme** — Flat, high-contrast dark surface hierarchy (`#12141F` / `#1B1E2E` / `#2A2D40`) with restrained gold accents, tactile press physics, keyboard focus rings, and `prefers-reduced-motion` support.

## Requirements

- **PC:** Windows 10 or Windows 11 (x64) with Microsoft Edge WebView2 Runtime (preinstalled on Windows 11 and most Windows 10 systems).
- **Android, for mirroring (Mirror, Flex, Audio only, Camera Studio):** Phone with **USB debugging** enabled (Android 11+ recommended for wireless QR/pairing-code setup and audio forwarding). Camera Studio can do without it, see below.
- **Camera Studio without debugging** (*not yet in a release; barely tried on a real phone*): the **AnyLeap Companion** from the same build as the PC app, Windows 11 with the virtual camera set up, and a tap on **Start camera** in the phone's notification for each new session. The microphone is not available this way. A phone that debugging reaches is used as before.
- **View-only mirror without debugging** (*not yet in a release; tried on an emulator, not on a real phone*): the **AnyLeap Companion** from the same build as the PC app, and a tap plus Android's own question for each new session. Mirroring with control still needs debugging.
- **PC sound on the phone** (*not yet in a release; not tried on a real phone*): Windows 10 build 19041 or newer, and the **AnyLeap Companion** from the same build as the PC app.
- **Android, for the Phone tab:** The **AnyLeap Companion** app on Android 10 or newer (64-bit ARM), on the same local network as the PC (UDP 4181 for the link, UDP 4179 for finding the PC). It needs no debugging.
- **Shared Mouse & Keyboard:** Two Windows PCs running AnyLeap on the same local network (UDP 4177 for QUIC, UDP 4179 for LAN discovery).

## Install

Download the latest build from [**GitHub Releases**](https://github.com/DarkTama/Anyleap/releases):

- **`AnyLeap_<version>_x64-setup.exe`** — Windows installer.
- **`AnyLeap-<version>-portable-win64.zip`** — Portable archive (unzip and run `anyleap.exe`).
- **`AnyLeap-Companion-<version>.apk`** — The Android Companion for the phone. The Windows builds already contain it and can install it for you.

> Builds are currently unsigned for Authenticode, so Windows SmartScreen may warn on first run (*More info → Run anyway*).

## Quick Start

### Mirror a phone
1. Enable **USB debugging** under *Developer options* on your Android phone.
2. Connect via USB (or enable **Wireless debugging**, click **Pair Device** in AnyLeap, and scan the QR code or enter the 6-digit pairing code).
3. Select your phone in **Devices** and click **Start Mirror** (or **Start Flex**).

> **Automatic wireless reconnect & single device identity:** Once paired, AnyLeap identifies your phone by hardware serial. If Android rotates your Wireless debugging port after toggling Wi-Fi or rebooting, AnyLeap discovers the updated port via mDNS and reconnects automatically without re-pairing; plugging in USB while on Wi-Fi keeps everything grouped as one device (preferring USB). Every 15 s a background health check compares saved wireless phones with the live adb list; a phone the OS silently dropped shows "Reconnecting…" and is re-attached via mDNS (with 15/30/60 s backoff), and Phone Hub "device not found/offline" errors trigger the same reconnect. AnyLeap prompts to pair again only if ADB authentication is revoked or the device is unreachable via mDNS.

### Connect the Companion (Phone tab)
1. Install the Companion: with the phone connected through debugging, click **Install on phone** on the Companion card in AnyLeap, or open `AnyLeap-Companion-<version>.apk` on the phone.
2. Open it on the phone and grant what it lists as required. If Android blocks **Notification access** because the APK was installed by hand, allow restricted settings on the app's info page first.
3. On the PC, open **Pair Device → Phone**. On the phone, scan the QR code or enter the PIN.
4. Choose what this PC receives: Notifications, Money and Photos. Nothing of these is sent before you save, and you can change it later on the PC's page.

To use Money, pick your bank and wallet apps under **Money → Money sources** on the phone. Debugging can stay off; only mirroring with control needs it (looking at the screen does not, see above).

### Link two PCs (Shared Mouse & Keyboard)
1. On the **Linked PC**, open the **Computers** tab and turn on **Allow other PCs to control this PC**.
2. On the **Main PC**, open **Computers**, select the discovered PC (or enter its IP), and click **Link**.
3. Enter the 6-digit **Pairing code** displayed on the Linked PC (required on first link only; future links recognize its certificate fingerprint).
4. Arrange the Linked PC in the 2D layout canvas and move your cursor across the shared edge. Press `Scroll Lock`, `Pause`, or `Ctrl+Alt+Esc` (or click **Bring cursor back**) anytime to return control to the Main PC.

## Privacy & Security

- **No accounts, cloud, or tracking:** AnyLeap runs directly on your devices with zero analytics, telemetry, or crash uploads. The only external internet requests are optional update checks to GitHub. See [PRIVACY.md](PRIVACY.md) for the full plain-language privacy policy and [docs/PRIVACY-AUDIT.md](docs/PRIVACY-AUDIT.md) for the audited data inventory.
- **Local network only:** Phone mirroring runs over USB or local ADB; the Companion connects straight to your paired PCs; Shared Mouse & Keyboard communicates strictly over your LAN with no cloud servers or relays.
- **Encrypted transport:** PC-to-PC input, clipboard, and file transfers run over mutually authenticated TLS 1.3 / QUIC (`anyleap-kvm/1`); the Companion uses its own link of the same kind (`anyleap-phone/1`).
- **The phone decides:** Notifications, Money and Photos are switched on or off per PC in the Companion, and the phone enforces it. Its Money history is encrypted on the phone and left out of Android backups.
- **Pairing code & trust list:** Unknown peers can only send a pairing request with the one-time 6-digit pairing code (regenerated automatically after repeated failures). Trusted certificate fingerprints are stored locally in `kvm_trusted_peers.json` and can be removed anytime via **Forget**.
- **Opt-in local notification store & sanitized transfers:** Notification history is **off by default**. When enabled per app in **Settings → General**, or for all PCs in the Companion, it is stored locally in `%LOCALAPPDATA%`, like the Money a paired phone sends, using Windows DPAPI (`CryptProtectData` scoped to the current Windows user, never synced over KVM or roaming profiles), and incoming PC file transfers sanitize filenames to prevent path traversal. Opt-in diagnostics logs redact window titles, filenames, and user paths (with a 7-day retention cap and **Delete logs** control under **Settings → About → Privacy** and **Settings → Advanced**).

## Development

### Prerequisites (Windows)
- **Rust** (`stable-msvc` toolchain)
- **Visual Studio Build Tools** with *Desktop development with C++*
- **Node.js** LTS
- **WebView2 Runtime**

### Run locally
```bash
npm install          # installs dependencies and fetches pinned adb + scrcpy v5.0.1 binaries
npm run tauri dev    # starts Vite + Tauri in development mode
```

### Quality gates
All checks must pass before committing:
```bash
npm test
cargo check --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml
npm run build
```

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for development setup, architecture, and how to contribute, and [AGENTS.md](AGENTS.md) for the pull-request workflow, commit formatting, documentation sync rules, and quality gates.

## License

Apache-2.0 — see [LICENSE](LICENSE). Bundled third-party components (`scrcpy`, Android platform-tools, and the Plus Jakarta Sans font in `assets/brand/fonts/`) are attributed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) and [assets/brand/fonts/OFL.txt](assets/brand/fonts/OFL.txt).
