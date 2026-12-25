# SPEC-35 revision — Companion-primary Phone Hub (design, approved 2026-12-04)

Date: 2026-12-04. Repo: AnyLeap (Tauri 2 + Rust + React, Windows-first). Integration branch: `feat/spec35-companion`.
Supersedes the "zero-install ADB stays the default, Companion is an optional Boost Mode" principle of SPEC-35 §1 and ADR-0008 §5. SPEC-35 and a new ADR are rewritten from this document after approval.

## 1. Intent

Today every Phone Hub feature (Overview, Messages, Notifications, Money, Gallery, Files, Apps) works by polling the phone over `adb` (`src-tauri/src/phone_hub/poller.rs`). That needs Wireless Debugging, which many ROMs switch off after a reboot or network change; notifications dismissed while away are lost; nothing can be replied to.

The maintainer's decision (2026-12-03/04): once the **AnyLeap Companion** Android app ships, **Phone Hub runs entirely through the Companion**, and the `adb` Phone Hub path is removed. `adb`/scrcpy stays only for what needs it: Mirror, Flex, Audio only, Camera Studio, and installing the Companion from the desktop.

Success, in the maintainer's terms: the phone is always "there" on the PC without Wireless Debugging; one phone is always exactly one device entry; the user can see at a glance (on the phone) when a PC is also using `adb` on it, so they are not left wondering.

## 2. Goals

1. **Persistent LAN link** phone ↔ PC(s) over QUIC (`anyleap-phone/1`), kept alive by a `ForegroundService`, surviving reboots and network changes, with several paired PCs online at once.
2. **Pairing**: QR (shown on the PC, scanned by the phone) and 6-digit PIN fallback; mutual certificate-fingerprint pinning on both sides.
3. **One device entry per phone**: the Companion owns the phone's identity; a phone that is also connected over `adb` is linked to the same entry; existing Notifications/Money history stored under the phone's `hw_serial` is kept *(how: proposal, §7.3/§7.5)*.
4. **adb presence indicator**: the user can always see when a PC is also using the phone over `adb`, on the phone and on the PC, including warning about a foreign device connected over adb, on the phone and on the PC *(see §7.3)*.
4a. **Link latency** (maintainer, 2026-12-04): both sides show phone ↔ PC latency (PC device entry, Companion paired-PC list) from the QUIC connection RTT, with good/fair/poor colouring; when the phone is also on `adb`, its round-trip is measured too and used to suggest a mirror quality preset (§7.3).
5. **Overview** via Companion: battery (level, charging, temperature, health), storage, RAM, Wi-Fi (connected + signal; network name only if the user grants location), cellular (operator + signal), model/brand/Android/security patch, screen on/off, uptime. **Wi-Fi and Bluetooth become status only** (toggles removed). **DND toggle** stays (notification-policy access).
6. **Notifications** pushed in real time; **inline reply** (`RemoteInput`) and **two-way dismiss**; **Messages** built from chat notifications as today.
7. **Money**: opt-in capture of configured financial apps on the phone 24/7. **The phone holds the full Money history and is its source of truth**; each PC syncs from it with per-PC `since_seq`/`ack_seq` catch-up into its DPAPI store. **The Money dashboard is also on the phone, same content as on the PC** (maintainer, 2026-12-04). The notification→transaction parser moves from `src-tauri/src/phone_hub/money.rs` into `anyleap-proto` so phone and PC parse identically.
7a. **The phone owns the settings** (maintainer, 2026-12-04): settings about *what leaves the phone* (Money sources, which apps' notifications are forwarded, per-PC access) live on the Companion. Settings about *how a PC stores or shows data* (its notification vault/history, Windows toasts, receive folder) stay on that PC.
7b. **Per-PC access, one switch** (maintainer, 2026-12-04): every paired PC may view and act (read Overview/notifications/messages/Money/Gallery; reply, dismiss, DND, send files). A single per-PC switch **"may manage settings"**, off by default and turned on only from the phone, lets that PC change Companion settings. Without it the PC shows those settings read-only, labelled "Managed on the phone". The phone can turn the switch off or unpair the PC at any time, effective immediately.
7c. **Revoke is honest**: unpairing a PC stops all new data to it immediately; data already synced cannot be pulled back. The Companion asks that PC to delete its copy (AnyLeap Desktop complies), and the UI says it is a request.
7d. **Data protection**: in transit QUIC TLS 1.3 with mutual fingerprint pinning; at rest on the phone AES-GCM with an Android Keystore key; at rest on the PC DPAPI (ADR-0007). **Android auto-backup and device-transfer backup are disabled for Companion data (mandatory).** Optional biometric lock for opening the phone's Money dashboard.
8. **Gallery** via `MediaStore` with photo/video read permission declared as core functionality on Play, Photo Picker as fallback if Play rejects it; handles Android 14+ "selected photos only" *(proposal, §7.5)*.
9. **Share to PC** (maintainer's request): Android Share Sheet → "AnyLeap" → pick PC (if more than one online) → file lands in the SPEC-31 receive folder. **Clipboard phone → PC** via Share (text) and a Quick Settings tile (from SPEC-35). **PC → phone** send into the phone's Download folder *(proposal, §7.5)*.
10. **Apps** tab: launcher-app list (name + icon) from the Companion; "open in Flex/Mirror" still uses scrcpy over `adb` *(proposal, §7.5)*.
11. **Cutover**: the `adb` Phone Hub paths and the Wi-Fi/BT toggles are removed (maintainer's decision). Removing the Files tab (replaced by Share to PC), one-click Companion install over `adb` as onboarding, and doing the removal in the same release the Companion debuts *(proposals, §7.5)*.

## 3. Non-goals

A phone file manager or all-files access; two build flavors; Wi-Fi/Bluetooth toggles; any internet relay or cloud; iOS; ADB-free camera or view-only mirror (stays SPEC-35 v2); launching phone apps without `adb`.

## 4. Anti-goals (failure even if it works)

- The same phone showing up twice, or history split/duplicated between an `adb` entry and a Companion entry.
- Phone Hub data (notification text, messages, money) leaving the LAN, written to logs, or printed in test output.
- A paired phone reaching KVM handlers (`anyleap-kvm/1`), or the phone link weakening KVM in any way.
- Noticeable battery drain from the Companion.
- Placeholder UI: controls for features that are not wired end to end, "coming soon" switches, phase jargon in copy.
- A half-migrated release: `main` never sees a state where `adb` Phone Hub is gone but a Companion feature is missing.

## 5. Constraints

### 5.1 Verified in the code (2026-12-04, `feat/spec35-companion` 3443ebc)
- Desktop identity today: phones are keyed by `hw_serial` (CONTEXT.md "Stable Device Identity"); the notification vault ingests by `hw_serial` (`phone_hub/vault.rs` `ingest_notifications_into_vault`); events `phone-notifications` / `phone-messages-updated` carry the adb `serial` (`poller.rs:335-400`).
- Ports in use: KVM QUIC `4177` (`kvm/commands.rs:24`), KVM discovery UDP broadcast `4179` (`kvm/discovery.rs:8`). The phone link must use its own ports and its own trust store; KVM code is not modified.
- `crates/anyleap-proto` (Phase 0) provides TLS identity/pinning, ALPN `anyleap-phone/1`, PIN gate, `u32` BE + JSON framing, UniFFI exports; Android `.so` is built in `android-ci`.
- Real-device testing follows `.claude/skills/anyleap-android/SKILL.md` (ask first, ≤20 min, counts only, no phone setting changes).

### 5.2 Android / Play platform limits (from knowledge, NOT checked this session — confirm against official docs in the phase plan)
- A normal app cannot read the hardware serial (Android 10+), cannot toggle Wi-Fi (10+) or Bluetooth (13+ target), and cannot start activities from the background.
- An app cannot see whether a PC is connected over `adb`; it can read whether USB/wireless debugging is enabled (`Settings.Global`).
- Play policy: all-files access is for file managers/backup only (not requested); broad photo/video read must be declared as core functionality, otherwise Photo Picker.
- Wi-Fi network name needs location permission + location on (Android 10+).

## 6. Approaches considered

| | Approach | Trade-off | Decision |
|---|---|---|---|
| **A** | **Phone dials the PCs.** PCs announce themselves on the LAN; the Companion connects to each paired PC. | Reconnect logic lives in one place (the phone, which knows about Wi-Fi changes, doze, battery); multi-PC is one connection per PC; PCs already accept inbound QUIC for KVM. Needs a new PC announcement separate from the KVM beacon. | **Chosen by the maintainer (2026-12-04).** |
| B | PCs dial the phone (phone advertises via mDNS). | Phone must keep a listening socket open to the LAN; phone IP changes often; every PC chases the phone; worse for battery and reliability. | Rejected. |
| C | Cloud relay. | Works across networks, but needs a server, costs money, and routes notification/money data through a third party, against the LAN-only promise. | Rejected. |

Delivery order (one way): build every Companion feature on the integration branch first; delete the `adb` Phone Hub paths only in the last phase, right before the single PR to `main`.

## 7. Decided design

### 7.1 Desktop side
- New module `src-tauri/src/phone_link/`: QUIC server on its own port (proposal: UDP `4181`) using `anyleap-proto` (ALPN `anyleap-phone/1` only), its own trust store file (separate from the KVM `TrustStore`), and a PC announcement for discovery.
- `src-tauri` depends on `anyleap-proto` for the phone link only. KVM keeps its own copies; deduplicating KVM onto the crate stays a separate, later change (needs a two-PC KVM test) and is out of scope here.
- Phone Hub consumers (overview, messages, notifications/vault, money, gallery, apps) take data from a Companion source keyed by the phone's identity; the existing events and vault keep working so the React views change as little as possible.
- Pairing UI: the existing "Pair Device" entry gains a Companion QR/PIN flow.

### 7.2 Phone side (`android-companion/`)
- Kotlin + Jetpack Compose, Ink & Gold tokens (source `src/index.css` `:root`), single Play-compliant build.
- Rust core (`libanyleap_proto.so`, `arm64-v8a`) runs the QUIC client; Kotlin talks to it through UniFFI.
- `ForegroundService` holds the links; `NotificationListenerService` for notifications/reply/dismiss and money capture; notification-policy access for DND.
- Private key generated in Rust and stored wrapped by an Android Keystore key (never in plaintext on disk).

### 7.3 Identity and the adb indicator
- Companion identity = its certificate fingerprint (device id = first 16 hex chars, same rule as `computer_id`).
- When a Companion connects while the same phone is also on `adb`, the desktop links the two and, on first link, re-keys the existing `hw_serial` history to the Companion entry (or keeps a mapping) so nothing is lost or doubled.
- adb awareness on both sides, including foreign devices (maintainer, 2026-12-04):
  - Both AnyLeap Desktop and the Companion show (a) when a paired PC is connected to the phone over `adb` (USB/wireless) and which PC, and (b) when some **other** device is connected over `adb`.
  - Signals: the PC knows its own `adb` connection and reports it to the Companion; the Companion reads whether USB/wireless debugging is enabled (`Settings.Global`) and sees the system "USB debugging connected" / "Wireless debugging connected" notification through its notification listener.
  - Foreign rule: an `adb` connection the system reports that no paired PC claims within a short grace period (a few seconds, tuned on the test phone) is shown as "Another device is connected over debugging", on the phone (persistent notification and in-app, with a button to Developer options, opened from a user tap) and on every connected paired PC (device entry warning).
  - Limits: the phone cannot tell **who** the foreign device is; notification text and channel differ per ROM, so detection is keyed on the system package/channel and proven on the test phone first.
- adb assist over the phone link (maintainer, 2026-12-04; Phase 1c):
  - The Companion reports the current wireless debugging port to its paired PCs, so they reconnect without waiting for Windows mDNS. Needs an on-phone proof first: whether the app can discover its own `_adb-tls-connect._tcp` service through `NsdManager`.
  - The Companion reports when wireless or USB debugging turns off: the PC shows "Wireless debugging is off, turn it on on the phone", and the phone shows a notification that opens the setting on tap.
  - Rejected: tunnelling `adb` inside the QUIC link (no benefit on a LAN).
- Link latency (maintainer, 2026-12-04; Phase 1c): taken from the QUIC connection's RTT (`quinn::Connection::rtt`), with no extra ping traffic; good/fair/poor thresholds are decided in the 1c plan. When the phone is also on `adb`, the desktop measures the `adb` round-trip too and uses it to suggest the mirror quality preset.

### 7.4 Phases (replaces SPEC-35 §6 Phases 1–3; Phase 0 is done, v2 camera unchanged)
1. **Link**: desktop `phone_link` server + PC announcement; Companion scaffold, ForegroundService, QR/PIN pairing, multi-PC, paired-PC list with the "may manage settings" switch and unpair, Keystore-wrapped key, backup disabled, identity linking, two-sided adb awareness with foreign-device warning, adb assist, link latency on both sides, **Overview** as the first live payload.
2. **Notifications**: push, Messages, inline reply, two-way dismiss, DND toggle, notification forwarding filter on the phone.
3. **Money**: parser moved into `anyleap-proto`; encrypted full history on the phone; Money dashboard + Money sources on the phone; `since_seq`/`ack_seq` sync into each PC's DPAPI store; "may manage settings" switch enforced for source edits from a PC.
4. **Media & sharing**: Gallery, Share to PC, PC → phone, clipboard, Apps list.
5. **Cutover**: Companion install over `adb` from the desktop, remove `adb` Phone Hub paths, Files tab and Wi-Fi/BT toggles; remove the integration-branch CI push triggers; docs sync (README, CONTEXT, PLAN/BACKLOG, QUEUE); final PR to `main`.

Each phase is one verified commit (or a few) on `feat/spec35-companion` and updates `docs/progress/SPEC-35-progress.md`.

### 7.5 Calls made by the coordinator (approved 2026-12-04)
- Phone UI: permission onboarding, pair (scan QR / enter PIN), paired PCs (with the "may manage settings" switch and unpair), link status, Money dashboard, Money sources, notification forwarding filter, biometric-lock option. Other data (notifications, messages, gallery) is viewed on the PC.
- Messages stay memory-only on the desktop (SPEC-27 rule); the phone keeps no message history of its own beyond the Money queue.
- Notifications fan out to every online paired PC, after the phone's forwarding filter; each PC's own toast/history settings still apply.
- Biometric lock is optional and off by default.
- Distribution follows SPEC-35 §5: signed APK on GitHub Releases + install over `adb` first, Play Store later. The release signing key is created by the maintainer and never committed.
- Phone link port proposal UDP `4181`.
- Gallery with broad photo/video permission + Photo Picker fallback (Goal 8).
- PC → phone send into Download (Goal 9).
- Apps list from the Companion (Goal 10).
- Files tab removed, replaced by Share to PC; one-click Companion install over `adb` as onboarding; `adb` Phone Hub removed in the same release the Companion debuts, no transition release (Goal 11).
- Existing `hw_serial` history is re-keyed (or mapped) to the Companion entry on first link (§7.3).
- Single Play-compliant build supersedes the earlier two-flavor idea.

## 8. Left to the builder (decide in the phase plan, with evidence)

- PC announcement mechanism: UDP broadcast beacon on a new port vs mDNS (desktop responder + `NsdManager`); requirement: a paired phone finds its PC within ~5 s on the same LAN, tries the last known address first, and a manual IP entry exists as fallback. The QR already carries address + port + fingerprint, so first pairing never depends on discovery.
- How to prove "same phone" when linking `adb` and Companion without the hardware serial (e.g. compare a value both sides can read, such as the Companion's install time from `dumpsys package` vs `PackageManager`; fall back to asking the user once).
- UniFFI shape for the long-lived link (async functions vs callback interface for incoming messages); QUIC runtime threading inside the `.so`.
- Wire messages per phase (defined in `anyleap-proto` when the phase needs them, not earlier).
- minSdk (proposal: 29 / Android 10) and targetSdk (latest).
- Battery target and how it is measured on the test phone.
- QR scanning library that does not require Google Play services, if possible.
- **Later, not scheduled:** the Companion re-enables wireless debugging itself after a one-time `WRITE_SECURE_SETTINGS` grant over `adb`. Rejected for now: the grant is not limited to debugging and widens the blast radius, and Play may object.

Must be proven on the test phone before the Phase 5 cutover (the first three gate it):
- **Notification text parity**: the listener receives the same text for the configured financial apps as `dumpsys notification --noredact` does today (Money parsing depends on it); check whether recent Android redacts sensitive content for ordinary listeners.
- **Notification access after a non-store install**: whether an APK / `adb install` puts notification access behind an extra "restricted setting" step; shape onboarding accordingly.
- **Service survival**: the ROM keeps the ForegroundService alive overnight (battery optimisation, vendor task killers).
- **Identity edge cases**: a phone that was never on `adb`; a Companion reinstall (new certificate) — neither may produce a second entry or split history.
