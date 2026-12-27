# SPEC-35: Android Companion App & Companion-Primary Phone Hub

> **Status:** Implemented, Phases 0–5, shipped in v1.4.0 (v2: Money added by hand (SPEC-41) and the camera (SPEC-42) and the view-only mirror (SPEC-43) without `adb` are implemented, not in a release)
> **Scope:** `crates/anyleap-proto/`, `android-companion/`, `src-tauri/src/phone_link/`, `src-tauri/src/phone_hub/`, `src/components/phone/`, `.github/workflows/android-ci.yml`
> **Design (detail):** [Companion-primary Phone Hub design](../superpowers/specs/2026-12-04-spec35-companion-primary-design.md)
> **Related:** [ADR-0009](../adr/0009-companion-primary-phone-hub.md), [ADR-0008](../adr/0008-android-companion-shared-rust-proto.md), [ADR-0003](../adr/0003-quic-transport-for-computer-link.md), [ADR-0007](../adr/0007-dpapi-encrypted-notification-store.md), [SPEC-19](SPEC-19-computer-link-pairing.md), [SPEC-31](SPEC-31-default-transfer-folders.md), [SPEC-32](SPEC-32-native-virtual-camera.md), [SPEC-33](SPEC-33-notifications-and-money.md)

---

## 1. Problem & Positioning

Phone Hub today polls the phone over `adb`. That needs Wireless Debugging, which many Android ROMs switch off after a reboot or network change; notifications dismissed while away are lost (including financial ones needed by **Money**); and nothing can be replied to.

### Design principle: Companion-primary
- Once **AnyLeap Companion** ships, **Phone Hub runs entirely through it**, and the `adb` Phone Hub path is removed at cutover.
- `adb`/`scrcpy` stays only for what needs it: **Mirror, Flex, Audio only, Camera Studio** (which since SPEC-42 also works without it; since SPEC-43 the screen can also be looked at without it), and installing the Companion from the desktop. It may also end Do Not Disturb the user turned on or a schedule that is running (for that window only; the schedule stays on), and only while it is already connected: Android does not let the Companion do that.
- Success: the phone is always there on the PC without Wireless Debugging; one phone is always exactly one device entry; the user can see on the phone and on the PC when a PC is also using `adb` on it.

**Non-goals:** a phone file manager or all-files access; two build flavors; Wi-Fi/Bluetooth toggles; internet relay or cloud; iOS; launching phone apps without `adb`; ADB-free camera or view-only mirror (v2: SPEC-42 and SPEC-43); a mirror with control without `adb`.

**Failure even if it works:** one phone shown twice or its history split; Phone Hub data leaving the LAN, logged or printed in tests; a paired phone reaching `anyleap-kvm/1` handlers or the phone link weakening KVM; noticeable battery drain; placeholder UI; a release on `main` where `adb` Phone Hub is gone but a Companion feature is missing.

---

## 2. Architecture

**The phone dials the PCs.** PCs announce themselves on the LAN and the Companion connects to each paired PC, so reconnect logic lives in one place, the side that knows about Wi-Fi changes, doze and battery. (PCs dialing the phone, and a cloud relay, were rejected; design §6.)

```
Anyleap/
├── src-tauri/src/phone_link/   # NEW: phone QUIC server, trust store, PC announcement
├── crates/anyleap-proto/       # Shared TLS pinning, PIN gate, framing, wire types, Money parser, UniFFI
└── android-companion/          # NEW: Kotlin + Jetpack Compose + cargo-ndk UniFFI bindings
```

- **Desktop `phone_link`:** its own port (proposal: UDP `4181`), ALPN `anyleap-phone/1` only, and its own trust store, separate from the KVM one. Phone Hub consumers take data from this source keyed by the phone's identity, so existing events and views change as little as possible. `src-tauri` uses `anyleap-proto` for the phone link only; KVM code is not modified.
- **Companion:** `libanyleap_proto.so` (`arm64-v8a`) runs the QUIC client; a `ForegroundService` holds the links across reboots and network changes, with several PCs online at once.
- **CI:** desktop CI compiles and tests `anyleap-proto` as a workspace member; Android cross-compilation is isolated in the path-filtered `.github/workflows/android-ci.yml`.

---

## 3. Pairing, Identity & Security

- **Pairing:** QR shown on the PC and scanned by the phone, with a 6-digit PIN fallback; mutual certificate-fingerprint pinning.
- **Transport isolation:** the dedicated ALPN structurally keeps a paired phone away from KVM input injection and PC-to-PC handlers. Phone discovery is separate from the KVM beacon (UDP `4179`).
- **Identity:** the Companion's certificate fingerprint. When the same phone is also on `adb`, the desktop links both to one entry and keeps its existing `hw_serial` history (re-key or mapping).
- **`adb` awareness on both sides:** AnyLeap Desktop and the Companion both show when a paired PC (and which one) is connected over `adb`, and warn when some other device is: an `adb` connection reported by the system notification that no paired PC claims within a few seconds shows as "Another device is connected over debugging" on the phone (with a user-tapped button to Developer options) and on every connected paired PC. The phone cannot tell who that device is, and detection is proven per ROM on the test phone first (design §7.3).
- **`adb` assist:** the Companion reports the wireless debugging port to paired PCs for faster reconnect, and reports debugging being turned off, which the PC explains and the phone notifies about.
- **Link latency:** both sides show it from the QUIC connection RTT (no extra pings), rated good/fair/poor; with `adb` also connected, its round-trip suggests a mirror quality preset.
- **Multiple PCs:** all paired PCs work concurrently. In v2, hardware-bound streams get an `in_use_by` lock.

---

## 4. Features

| Capability | Through the Companion | Notes |
|---|---|---|
| Overview | Battery, storage, RAM, Wi-Fi, cellular, device info, screen state, uptime | Wi-Fi/Bluetooth are **status only**; network name only if location is granted |
| DND | Toggle | Needs notification-policy access |
| Notifications & Messages | Real-time push, inline reply, two-way dismiss | Filtered on the phone before leaving it; desktop keeps Messages memory-only |
| Money | Capture 24/7, dashboard and sources on the phone, sync to each PC | §4.1 |
| Gallery | `MediaStore`, Photo Picker fallback | Handles "selected photos only" (Android 14+) |
| Share to PC | Share Sheet → pick PC → SPEC-31 receive folder | **Replaces Files browsing** |
| PC → phone | Send into the phone's Download folder | |
| Clipboard phone → PC | Share (text) and Quick Settings tile | |
| Apps | Launcher-app list with icons | Open in Flex/Mirror still uses `scrcpy` over `adb` |
| Mirror, Flex, Audio only, Camera Studio | Stay on `adb`/`scrcpy` | Without `adb`: Camera Studio over the phone link (SPEC-42) and a view-only mirror (SPEC-43). Mirror with control needs `adb` |

### 4.1 Money
- The notification→transaction parser moves into `anyleap-proto`, so phone and PC parse identically.
- Only configured financial apps are captured. **The phone holds the full history and is the source of truth.**
- Each PC syncs with its own `since_seq`/`ack_seq` cursor (monotonic `seq`), deduplicated into its DPAPI store (SPEC-33).
- Rows a PC read before the phone's book began are added to the phone by a click on that PC (protocol 9), and reach every PC from there (ADR-0010 item 6).
- The phone's Money dashboard has the same content as the PC's, with an optional biometric lock (off by default).

### 4.2 Settings ownership & access
- **What leaves the phone, and to which PC,** is set on the Companion ([ADR-0012](../adr/0012-sharing-per-pc-set-on-the-phone.md)): Money sources and rules, forwarded apps, visible photos, and per PC the switches Notifications, Money and Photos. Notification history on PCs is set there too; until the user does, each PC decides. Toasts and the receive folder stay on the PC.
- **A new pairing asks** what that PC may receive. None of the three is sent before the answer.
- **Companion layout:** three tabs, PCs, Money and Settings, and one page per PC.
- Every paired PC may view and act on what it receives. One per-PC switch, **"may manage settings"** (off by default, turned on only from the phone), lets it change Companion settings; otherwise it shows them read-only as "Managed on the phone".
- The phone can turn the switch off or unpair at any time, effective immediately.
- **Revoke is honest:** unpairing stops new data at once; synced data cannot be pulled back. The Companion asks the PC to delete its copy (AnyLeap Desktop complies) and the UI calls it a request.

### 4.3 Data protection
- In transit: QUIC TLS 1.3 with mutual fingerprint pinning.
- On the phone: AES-GCM with an Android Keystore key; the identity private key is stored Keystore-wrapped.
- On the PC: DPAPI (ADR-0007).
- **Android auto-backup and device-transfer backup are disabled for Companion data.**

### 4.4 Video over the phone link (camera: SPEC-42)
- Protocol 11. Each camera stream is its own transfer stream (`FromPc::Camera`, `crates/anyleap-proto/src/video.rs`); an older peer is never sent one.
- Packets: `[pts_flags: u64 BE][size: u32 BE][H.264 Annex-B]`, the framing `src-tauri/src/vcam/scrcpy_stream.rs` reads, so the phone's pictures feed `mf_decoder.rs` → `anyleap_vcam.dll` (SPEC-32).
- The Devices tab gives a phone without `adb` Camera Studio when its Companion speaks protocol 11. Tap, waiting, falling behind and end rules: SPEC-42 §4.
- Protocol 12: the view-only mirror (`FromPc::Screen`) sends the screen as the same kind of stream with the same packets; each session needs the tap and Android's own question (SPEC-43).

---

## 5. Distribution

- **A single Play-compliant build.** No all-files access, no second flavor.
- First: signed APK on GitHub Releases plus install over `adb` from the desktop. The release signing key is created by the maintainer and never committed.
- Later: Play Store (hosted Privacy Policy and Terms, Data Safety declarations, closed testing).

---

## 6. Phased Delivery Plan

Everything is built on the integration branch; the `adb` Phone Hub paths are removed only in the last phase, right before the single PR to `main`.

- **Phase 0 — Implemented:** `anyleap-proto`, `arm64-v8a` build, `android-ci`.
- **Phase 1 — Link:** `phone_link` and PC announcement; Companion scaffold, service, pairing, multi-PC, paired-PC list with manage switch and unpair, Keystore-wrapped key, backup disabled, identity linking, two-sided `adb` awareness with foreign-device warning, `adb` assist, link latency, Overview.
- **Phase 2 — Notifications:** push, Messages, reply, dismiss, DND, forwarding filter.
- **Phase 3 — Money:** shared parser, encrypted history, dashboard and sources on the phone, per-PC sync, manage switch enforced for source edits.
- **Phase 4 — Media & sharing:** Gallery, Share to PC, PC → phone, clipboard, Apps.
- **Phase 5 — Cutover:** install over `adb`; remove `adb` Phone Hub paths, Files tab and Wi-Fi/Bluetooth toggles; remove integration-branch CI triggers; docs sync; final PR.
- **v2:** ADB-free camera (SPEC-42) and view-only mirror (SPEC-43); Money transactions added by hand.

Open items left to each phase plan, and what must be proven on the test phone before cutover, are in design §8. Platform limits in design §5.2 still need confirming against official documentation.
