# AnyLeap Privacy Audit & Data Inventory

> **Scope:** Full codebase audit of data read from Android devices, written to disk on Windows, transmitted over LAN/internet, and system permissions/privileges.
> **Summary finding:** **Zero telemetry, analytics, or crash uploaders exist in AnyLeap.** All phone and multi-PC features run directly over USB or LAN. The only external internet traffic is optional update checks to GitHub (`api.github.com` and `github.com`).

---

## 1. Read from the phone (ADB & bundled `scrcpy` only; no companion app)

| Data Flow | What Is Read & Mechanism | Retention / Destination | Source (`file:line`) |
|---|---|---|---|
| **Screen video & audio stream** | Live display mirror (`scrcpy`) and headless audio (`scrcpy --no-video --no-window`) over local ADB forward socket | Streamed in RAM / window only (not written to disk unless recording) | `src-tauri/src/commands.rs:353-417`, `src-tauri/src/phone_hub/audio_only.rs:38-45,111-165` |
| **Camera feed & lens metadata** | `scrcpy --list-cameras` and `scrcpy --video-source=camera` | Live camera stream only | `src-tauri/src/commands.rs:419-535,1235-1325` |
| **Screenshots & recordings** | `adb exec-out screencap -p` PNG capture; `scrcpy --record=<path>` MP4 recording | User-initiated only; saved to `receiveDir` or `Videos\AnyLeap` | `src-tauri/src/commands.rs:2555-2628,4243-4362` |
| **Notifications** | Pushed by the Companion over the phone link (mutually pinned TLS 1.3 over QUIC, ALPN `anyleap-phone/1`); the phone applies its forwarding list before sending | In-memory only (`PhoneHubState` / Zustand); optional OS toast if `desktopNotifications` enabled; cleared on exit | `src-tauri/src/phone_link/notifs.rs`, `src-tauri/src/phone_hub/feed.rs`, `src/stores/phoneHubStore.ts` |
| **Chat messages (`Messages`)** | Built in RAM from the chat notifications the Companion sends | Memory-only (`MessageStore`, max 200 msgs/conversation), never logged or written to disk, cleared on exit | `src-tauri/src/phone_hub/messages.rs`, `src-tauri/src/phone_hub/feed.rs` |
| **Saved notification history (opt-in, SPEC-33 phase 2)** | Notifications from apps set to Keep history, after the user enables **Save notifications on this PC** | `%LOCALAPPDATA%\id.co.dak.anyleap\phone_hub_history.v1.dpapi` (DPAPI CurrentUser + entropy, atomic writes), pruned at 7/30/90 days, deleted per app or all; `phone_hub_transactions.v1.dpapi` stays empty until phase 3. Debug-build logs carry counts only. | `src-tauri/src/phone_hub/vault.rs` (PR #124) |
| **Gallery metadata, thumbnails & media** | Sent by the Companion, only for photos the user allowed on the phone | Metadata in memory; thumbnails/opened media cached with LRU eviction caps; downloaded files saved to `receiveDir` | `src-tauri/src/phone_link/media.rs`, `src-tauri/src/phone_hub/media.rs` |
| **Files sent to the phone** | `adb push` for a file dropped on a mirror window or a pasted image; other sends go over the Companion | The phone upload folder | `src-tauri/src/commands.rs`, `src-tauri/src/phone_files.rs` |
| **Installed apps list** | Sent by the Companion | In memory; only pinned package IDs are written, to `phone_hub_apps.json` keyed by `hw_serial` | `src-tauri/src/phone_link/`, `src-tauri/src/phone_hub/apps.rs` |
| **Device, battery & network telemetry** | `adb devices -l`, `adb mdns services`, `getprop`, `dumpsys battery`, `dumpsys telephony.registry` (`mCallState`), `dumpsys power`/`window`, `settings get global`; Phone tab overview values are sent by the Companion | Live UI state (RAM only); hardware serial, model, and LAN IP:port saved in `settings.json` only if saved/paired | `src-tauri/src/commands.rs:672-675,1868-1886,3234-3326,4175-4241,4555-4576`, `src-tauri/src/device_identity.rs:18-39`, `src-tauri/src/phone_hub/overview.rs` |
| **Phone clipboard** | Forwarded interactively by `scrcpy` during an active mirror session (when `noControl` is false) | RAM / OS clipboard during session only | `src-tauri/src/commands.rs:353-384` |

---

## 2. Written to disk on this PC

| Artifact / Folder | Contents | Location | Retention / Cleanup | Can Hold Personal Data? | Source (`file:line`) |
|---|---|---|---|---|---|
| **`settings.json`** | `modeDefaults`, `modeDefaultsNotice`, frozen legacy `settings`/`preset`, `appPrefs`, `controlBar`, `transferFolders`, `savedDevices`, `nicknames`, `activities` (max 200), `phoneHubMutedPackages`, `phoneHubLastGalleryDownloadDir`, `phoneHubBlurThumbnails`, migration flags | `%APPDATA%\id.co.dak.anyleap\settings.json` | Persists until changed/cleared or data folder deleted (`activities` capped at 200) | Yes (device serials, nicknames, LAN IPs, custom folder paths, activity titles/details) | `src/lib/settingsStore.ts:30-40,119-334`, `src/stores/activityStore.ts:14-24,77-87`, `src/stores/phoneHubStore.ts:9-30` |
| **WebView2 `localStorage`** | `anyleap_kvm_settings`, `anyleap_kvm_allow_control`, `anyleap_kvm_placement`, `anyleap_last_update_check`, `anyleap_cached_update_info`, `anyleap_last_releases_check`, `anyleap_cached_releases` | `%LOCALAPPDATA%\id.co.dak.anyleap\EBWebView` | Persists until cleared or WebView data deleted (update cache refreshes every 30 min) | No (KVM prefs and public GitHub release metadata) | `src/stores/kvmStore.ts:241-295`, `src/components/computers/TopologyCanvas.tsx:107-108,301-302`, `src/services/updateChecker.ts:64-173` |
| **KVM Identity & Trust Store** | Self-signed TLS cert/key (`kvm_identity.der`, `kvm_identity.key`); paired peer `computer_id`, `name` (hostname), SHA-256 fingerprint, LAN IP (`kvm_trusted_peers.json`) | `%APPDATA%\id.co.dak.anyleap\` | Persists until peer **Forget** or data folder deleted | Yes (PC hostname, LAN IP, cert identity) | `src-tauri/src/kvm/identity.rs:33-143`, `src-tauri/src/kvm/commands.rs:152-157` |
| **Pinned apps** | `phone_hub_apps.json`: pinned package IDs per `hw_serial` (a file from an older version may still hold app lists; they are not read) | `%APPDATA%\id.co.dak.anyleap\phone_hub_apps.json` | Kept until data folder deleted | Yes (reveals pinned apps) | `src-tauri/src/phone_hub/apps.rs` |
| **Diagnostics Logs (opt-in)** | `kvm-debug.log` & `kvm-debug.log.1`: input/hook decisions, process exe names, redacted key classes, hashed transfer IDs (`short_hash`), path-redacted errors | `%LOCALAPPDATA%\id.co.dak.anyleap\logs\` | Rotates at 5 MB (max 2 files); 7-day age cap (`MAX_LOG_AGE`); manual **Delete logs** action | Minimal (process exe names only; window titles, filenames, and paths redacted) | `src-tauri/src/kvm/debug_log.rs:10-13,495-645,767-960`, `src-tauri/src/kvm/commands.rs:3813-3862`, `src-tauri/src/lib.rs:164-169` |
| **Photo, Thumbnail & Media Caches** | Opened media (`phone_hub_media/`). Older versions also left `phone_hub_thumbs/` and `photos/`, no longer used and not removed | `%LOCALAPPDATA%\id.co.dak.anyleap\` | LRU eviction cap 500 MB (`phone_hub_media`) | Yes (user's phone photos/videos) | `src-tauri/src/phone_hub/media.rs` |
| **KVM Staging, Open-temp & Cursor Cache** | Cross-PC transferred files (`staging/`), `open-*` temporary opened files, remote cursor `.cur`/`.ani` files (`_cursors/`) | `%LOCALAPPDATA%\AnyLeap\staging\` | 4,096 MB LRU cap; 24-hour expiration cleanup (`STAGING_MAX_AGE`, `OPEN_TEMP_MAX_AGE`); immediate delete on cancel/replace | Yes (transferred files between user's PCs) | `src-tauri/src/kvm/staging.rs:15-17,177-182,391-419`, `src-tauri/src/kvm/open_on_linked.rs:17-94`, `src-tauri/src/kvm/cursor_scheme.rs:208-262` |
| **Audio Mute Crash Marker** | `audio_mute_marker.json` (`prior_muted`, `we_muted`) | `%LOCALAPPDATA%\AnyLeap\audio_mute_marker.json` | Deleted on bridge stop or next app startup | No | `src-tauri/src/kvm/audio.rs:126-148,1192,1222` |
| **Clipboard Image Temp File** | `paste_<ts>.png` written transiently before `adb push` | `%TEMP%\paste_<ts>.png` | Deleted immediately after `adb push` | Transient only (pasted image) | `src-tauri/src/commands.rs:3140-3169` |
| **User Downloads, Screenshots & Recordings** | Pulled phone files, screenshots, large KVM files (`> stagingLimitMb`), MP4 recordings | `receiveDir` (default `%USERPROFILE%\Downloads\AnyLeap`); `%USERPROFILE%\Videos\AnyLeap\` | Permanent under user control | Yes (user-saved files/media) | `src-tauri/src/transfer_paths.rs:46-53`, `src-tauri/src/commands.rs:2585-2605,4277-4300`, `src-tauri/src/phone_files.rs:913-939` |
| **Windows Registry Entry (opt-in)** | `AnyLeapOpenOnLinked` command pointing to `anyleap.exe` | `HKCU\Software\Classes\*\shell\AnyLeapOpenOnLinked` | Removed when setting disabled or on NSIS uninstall | No (executable path only) | `src-tauri/src/kvm/open_on_linked.rs:13-14,276-362`, `src-tauri/nsis/hooks.nsh:38-42` |
| **Start with Windows (opt-in)** | `AnyLeap` value holding the quoted exe path and `--autostart` | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` | Removed when switched off or on uninstall (kept on update) | No (executable path only) | `src-tauri/src/autostart.rs` |
| **Crash Dumps** | None written by AnyLeap | None | N/A | No | Verified via grep (`minidump` / `crash` — only `audio_mute_marker.json`, `_cursors/.applied`, and optional `PANIC` log line) |

---

## 3. Leaving this PC (Network & Transport)

| Flow | Destination | What Is Sent | Transport & Encryption / Auth | Source (`file:line`) |
|---|---|---|---|---|
| **KVM LAN Discovery** | Local IPv4 broadcast (`255.255.255.255` + subnet broadcast, UDP 4179) | `PeerBeacon`: `id`, `name` (`COMPUTERNAME`), QUIC `port`, screen width/height | Unencrypted UDP broadcast on LAN only (2 s interval while server running) | `src-tauri/src/kvm/discovery.rs:8-43,81-147`, `src-tauri/src/kvm/commands.rs:1654-1676` |
| **KVM Control & Continuity** | Paired peer PC on LAN (UDP 4177 default) | Input events, cursor deltas, monitor/seam layout, clipboard text/images, dragged/copied files, `OpenUrl`/`OpenFile`, 48 kHz stereo PCM audio, media keys, lock/sleep signals | Mutually authenticated **TLS 1.3 over QUIC** (`quinn` + `rustls` ring, ALPN `anyleap-kvm/1`); 6-digit one-time pairing code (5-attempt lockout) + pinned SHA-256 cert fingerprint | `src-tauri/src/kvm/identity.rs:13-17,269-296`, `src-tauri/src/kvm/server.rs:19-70,123-126`, `src-tauri/src/kvm/client.rs:69-120`, `src-tauri/src/kvm/protocol.rs:65-242` |
| **Phone ADB / Mirroring** | User's Android device (USB or LAN TCP/TLS) | ADB commands, video/audio/input streams, pushed files/APKs | USB or local ADB wireless TLS pairing/connect | `src-tauri/src/commands.rs:1890-1945`, `src-tauri/src/phone_files.rs:920-975` |
| **Update & Changelog Checks** | `https://api.github.com/repos/DarkTama/Anyleap/releases*` & `https://github.com/DarkTama/Anyleap/releases/latest/download/latest.json` | Standard HTTPS `GET` (`Accept: application/vnd.github.v3+json`); zero app telemetry or identifiers sent | HTTPS + **Minisign Ed25519** signature verification on installer updates; scoped in Tauri capabilities; opt-out via `checkUpdates` | `src/services/updateChecker.ts:28-29,88-93,144-149`, `src-tauri/tauri.conf.json:57-61`, `src-tauri/capabilities/default.json:31-37`, `src/stores/appUpdateStore.ts:92-117` |
| **User-Clicked External Links** | `https://github.com/DarkTama/Anyleap/*` (Privacy Policy, release note links) | Opened in default browser only on user click | Scoped to `https://github.com/*` | `src/components/settings/AboutSection.tsx`, `src/components/shell/UpdateModal.tsx:132`, `src-tauri/capabilities/default.json:34-37` |
| **Telemetry / Analytics / Crash Upload** | **None found** | None | Repository-wide grep for `reqwest`, `fetch(`, `http`, `https://`, `tauri-plugin-http`, `UdpSocket`, `TcpListener`, `TcpStream`, `Endpoint::` confirms no other outbound endpoints exist | `src-tauri/capabilities/default.json:31-37`, `package.json`, `src-tauri/Cargo.toml` |

---

## 4. Permissions & OS Privileges

| Mechanism | Purpose | Elevation / Scope | Source (`file:line`) |
|---|---|---|---|
| **ADB Debugging** | USB or Wireless debugging on Android (`adb` & `scrcpy` sidecars) | User-authorized on phone; no companion app installed | `src-tauri/capabilities/default.json:21-29` |
| **Low-Level Windows Hooks & Subclassing** | `WH_MOUSE_LL` / `WH_KEYBOARD_LL` for KVM edge crossing, mirror scrolling, and embedded `Ctrl+V` image paste; `SetWindowSubclass` for embedded mirror focus | Standard user integrity level; no global keylogging persisted | `src-tauri/src/kvm/hooks.rs:1229-1230`, `src-tauri/src/wheel_swipe.rs:399`, `src-tauri/src/embed.rs:649,850` |
| **Elevation / UAC** | AnyLeap runs un-elevated (no UAC elevation manifest/paths). Reads `TokenElevation` on foreground window only to **block** input/leap across UIPI boundaries | Read-only `PROCESS_QUERY_LIMITED_INFORMATION` + `TokenElevation` | `src-tauri/src/kvm/hooks.rs:2589-2600`, `src-tauri/src/kvm/debug_log.rs:680-758` |
| **Firewall / Network Ports** | Listens on UDP 4177 (QUIC) and UDP 4179 (LAN discovery) when enabled; does **not** invoke `netsh` or alter firewall rules automatically | OS prompts user via standard Windows Defender Firewall dialog if needed | `src-tauri/src/kvm/server.rs:123-126`, `src-tauri/src/kvm/discovery.rs:8,123` |
| **HKCU Registry** | Registers `Open on Linked PC` Explorer context menu entry | Current user (`HKCU`) only, non-elevated; cleaned up on disable or uninstall | `src-tauri/src/kvm/open_on_linked.rs:276-362`, `src-tauri/nsis/hooks.nsh:38-42` |
| **HKCU Run (opt-in)** | **Start with Windows** writes one `Run` value; switching on also clears Windows' own `StartupApproved\Run` value of the same name | Current user (`HKCU`) only, non-elevated; removed on switch-off or uninstall | `src-tauri/src/autostart.rs` |

---

## 5. Log Redaction Summary

The following personal fields were removed or redacted from `kvm-debug.log`:
- **Foreground window titles (`title="..."`):** Removed `GetWindowTextW` lookup and omitted `title="..."` from all `DebugEvent` variants (`Key`, `Engage`, `EngagePerform`, `Return`, `ReceiverEnter`, `RemoteKey`, `RemoteMouseButton`, `Note`) (`src-tauri/src/kvm/debug_log.rs:680-758,767-958`). Process executable names (`proc="notepad.exe"`) are retained without directory paths (`unwrap_or_else(|| format!("pid:{pid}"))`).
- **Transferred file names & relative paths (`rel=...`, `name=...`):** Replaced with deterministic 8-char SHA-256 hashes (`file_hash=...`) across `DRAG_STAGING_FILE_DONE`, `CLIP_STAGING_FILE_DONE`, `STAGING_FAIL`, `DRAG_FILE_SEND_DONE`, `DRAG_FILE_SEND_ERR`, and `DRAG_*`/`CLIP_*` stream lifecycle logs (`src-tauri/src/kvm/commands.rs:975-980,1107-1112,1217-1223,1553-1589`, `src-tauri/src/kvm/files.rs:1271-1330`).
- **Drag result notice text (`notice=...`):** Replaced raw notice text in `DRAG_RESULT_RECV` with `has_notice=<bool>` so failure notices containing filenames are not logged (`src-tauri/src/kvm/commands.rs:1486-1492`).
- **Filesystem paths in error strings, panics, and notes:** Added `redact_paths_in_text` to replace Windows drive paths (`C:\...`), UNC paths (`\\server\...`), and POSIX user/device paths (`/Users/...`, `/home/...`, `/storage/...`, `/sdcard/...`) with `<path:hash>` across `DebugEvent::Note`, `PANIC`, `kvm_debug_note`, and staging/drag error logs (`src-tauri/src/kvm/debug_log.rs:412,595-645,953`, `src-tauri/src/kvm/client.rs:243`, `src-tauri/src/kvm/server.rs:497`, `src-tauri/src/kvm/commands.rs:3881`).
- **Retention & user deletion:** Added a 7-day age cap (`MAX_LOG_AGE`, enforced on startup and log enable) alongside 5 MB × 2 rotation, plus **Delete logs** (`kvm_delete_debug_logs`) in **Settings → Advanced** and **Settings → About → Privacy** (`src-tauri/src/kvm/debug_log.rs:13,495-532`, `src-tauri/src/lib.rs:164-169`).
