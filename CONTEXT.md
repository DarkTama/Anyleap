# AnyLeap Domain Model & Glossary

## Core Concepts

### Workstation Hub
The desktop application container (Tauri 2 + React) managing connected external endpoints, video pipelines, and input routing.

### Device Connection (`DeviceSource`)
An abstract polymorphic handle representing an attached client device:
- **`AdbDevice`**: An Android device connected via USB or Wi-Fi (ADB pairing / QR code) running `scrcpy` subprocesses for mirroring, camera studio, and audio forwarding.
- **Stable Device Identity (`hw_serial` & `transports`)**: Every Android phone is keyed by its hardware serial (`ro.serialno` / `ro.boot.serialno`, or parsed from mDNS `_adb-tls-connect._tcp` instance names `adb-<serial>-<suffix>`), rather than ephemeral wireless `IP:port` endpoints. USB and Wi-Fi transports for the same `hw_serial` merge into one logical device entry across `list_devices`, saved devices, Device Rack, Hero Card, and Timeline (preferring USB when both transports are live). When Wireless debugging rotates ports, AnyLeap matches `_adb-tls-connect._tcp` by `hw_serial`, calls `adb connect` on the new endpoint, removes stale offline `IP:port` duplicates, and only prompts to re-pair (`"This phone needs to be paired again"`) if no mDNS match exists or ADB rejects authentication.
- **`NetworkPcDevice`**: A secondary PC or laptop connected over local network (UDP broadcast discovery on port 4179 / direct IP) running a native QUIC link for virtual KVM, remote desktop, and deck control.

### Virtual KVM (Computer Link / Shared Mouse & Keyboard)
A software-defined keyboard, video, and mouse multiplexer that allows a single physical mouse and keyboard to control another PC by roaming across spatial screen boundaries.

#### UI-Term ↔ Code-Term Glossary (SPEC-23)
| User-Facing UI Term | Internal Code Term(s) | Meaning |
|---|---|---|
| **Shared Mouse & Keyboard** | `kvm`, Computer Link | Feature name across UI; backend module and commands retain the `kvm` prefix. |
| **Main PC** | Controller (`kvm.client`, `hooks`, `role: "main"`) | PC whose physical mouse and keyboard are used; runs input hooks and QUIC client. |
| **Linked PC** | Receiver (`kvm.server`, `injector`, `role: "linked"`) | PC being controlled; runs QUIC server and injects received input. |
| **Allow other PCs to control this PC** | `allow_control`, `kvm_set_allow_control`, `is_host_running` | Starts/stops the QUIC receiver server independently of any outgoing Main PC controller link. |
| **Pairing code** | `security_pin`, `pin` | 6-digit one-time code required only on first link before the peer's certificate fingerprint is pinned. |
| **Link** | `kvm_connect_peer`, `kvm_pair_peer` | Establishes the active single-peer link from Main PC to Linked PC. |
| **Unlink** | `kvm_disconnect_peer` | Role-aware disconnect: closes outgoing client + stops hooks on Main PC, or closes incoming controller sessions on Linked PC. |
| **Forget** | `kvm_forget_peer` | Removes a peer's pinned fingerprint from `TrustStore` by `computer_id` and closes any active session with it. |
| **Bring cursor back** | `kvm_emergency_release` | Un-traps the Main PC cursor and sends `EmergencyRelease` / `ReleaseAll`. |

### Trust Store
`kvm_trusted_peers.json` in the app data dir: the peers (`computer_id`, `name`, `fingerprint`) a PC has paired with. A connection from an unknown fingerprint may only send `Pair`; everything else closes it.

### Peer Fingerprint
SHA-256 (hex) of a peer's self-signed certificate DER. Pinned at PIN pairing and checked on every later connection; a changed fingerprint means "peer identity changed — re-pair".

### Edge Leap & Per-Monitor Layout (`SPEC-24`)
The spatial transition mechanism that lets a cursor move seamlessly between PCs across touching monitor boundaries:
- **Remote Origin (`remote_origin`)**: Optional `Point { x, y }` placement of the Linked PC's virtual-desktop origin `(0, 0)` inside the Main PC's virtual-desktop coordinates (physical px). Supersedes single-edge `TopologyLink` offsets (and auto-migrates from legacy links when absent).
- **Seam (`Seam` / `LinkedSeam`)**: A strictly positive overlapping segment where a Main PC monitor edge touches a Linked PC monitor edge with zero gap and zero overlap. Controller leaps (`CursorEnter`) and receiver returns (`CursorReturn`) trigger only across active seams (with per-seam `dwell_ms` and end-of-seam `deadzone_px`) and carry `target_monitor` (`device_name`) and `along_px` (local pixel coordinate along the target monitor's entry edge). Crossing an uncovered edge clamps inside the local desktop.

### Continuity (`SPEC-25`)
Cross-PC workstation continuity features layered over the authenticated QUIC link (Windows):
- **Staging**: Receiving incoming cross-PC file transfers into a sanitized temporary staging directory over unidirectional QUIC streams before committing them to the local clipboard (`CF_HDROP`), OLE drop target, or shell-open handler.
- **Clip Offer / Prefetch Limit / Fetch**: File copy-paste broadcasts a `ClipFileOffer` metadata packet first; transfers within the configured **prefetch limit** (`stagingLimitMb`, default 100 MB) stream immediately, while larger offers wait for the user to click **Fetch** on the receiving PC.
- **Transfer Bar**: In-app progress banner tracking active cross-PC file transfers with **Cancel** support on both sender and receiver (`TransferCancel`).
- **Edge Catcher & Drag Mode**: An invisible, topmost, non-activating 2-px OLE drop-target strip (`WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE`) shown along active seams when **Drag & drop** (Experimental, off by default) is enabled and a mouse button is held; catching `CF_HDROP` cancels the local drag and leaps in **drag mode** across the seam.
- **Audio Bridge**: Unidirectional 48 kHz stereo PCM audio streaming from Linked PC to Main PC using tagged (`0x41`) QUIC datagrams and a ~40 ms sequence-ordered jitter buffer, with media/volume keys following whichever PC produced active audio within the last 10 seconds.
- **Process Loopback & Linked Mute**: WASAPI `VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK` (`PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE`) capture paired with `IAudioEndpointVolume::SetMute` (**Linked mute**, persisted via a crash marker in `%LOCALAPPDATA%\AnyLeap\audio_mute_marker.json`) so the Linked PC's local speakers stay silent without muting the bridged stream.
- **Session Sync**: Propagating Windows session lock (`WM_WTSSESSION_CHANGE`) and suspend (`WM_POWERBROADCAST`) events to the linked peer with echo-suppression windows; unlock is never automated.
- **Open on Linked PC**: Handoff of a local file (via the `HKCU` Windows Explorer context menu `--open-on-linked`, under *Show more options* on Windows 11) or URL (via Command Palette **Open URL on Linked PC**) to open on the linked peer with scheme and executable safety guards.

### Deck Macro Surface
A touch-grid interface (phone, tablet, or secondary window) presenting interactive buttons, hardware vital gauges, and application shortcut triggers.

### Media Source Pipeline
The capture, encoding, and transmission pipeline:
- **Android Display**: `scrcpy` video stream over local ADB forward socket.
- **PC Display**: DXGI Desktop Duplication API + Windows Media Foundation hardware encoder.
- **Camera Studio**: Camera sensor capture (`scrcpy --video-source=camera`) routed to the native Windows 11 Media Foundation virtual camera (`SPEC-32`, `ADR-0006`) or an external virtual-camera app fallback on Windows 10.

### Studio Deck Diagnostics & Navigation
- **Device Hero Card**: Top-of-deck summary showing the selected device's identity, Android version, connection type (`usb`/`wifi`), battery telemetry, live state, and primary actions.
- **Activity Timeline**: Persistent local ring buffer (max 200 entries) recording mirroring sessions, screenshots, file/clipboard transfers, app launches, KVM peer events, and device connections.
- **Command Palette**: Keyboard-driven (`Ctrl+K`) action launcher across tabs, streaming profiles, diagnostics, and KVM controls.
- **Connection Doctor**: Sequenced diagnostic pipeline (`adb_binary` → `adb_server` → `scrcpy_binary` → `device_present` → `wireless_tcp` → `device_shell` → `android_version`) with actionable fix hints and plain-text report export.

### Phone Hub (`src-tauri/src/phone_hub/`, `SPEC-27`)
The tiered backend phone-data service and Phone tab dashboard for a connected `AdbDevice` (ADB + bundled `scrcpy` only, no phone companion app):
- **Poll Tiers (`poller`)**: Per-serial polling scheduled at **static** (once per connection: model, brand, Android version, security patch), **fast** (30 s while watched: battery, Wi-Fi, cellular, screen state), **slow** (5 min while watched or manual refresh: `/data` storage, RAM, uptime), and **notifications** (default 10 s, min 5 s via `notificationPollSecs`), all paused on unwatch and cleaned up on disconnect.
- **App Label Cache (`AppLabelCache`)**: Disk-cached (`phone_hub_apps.json`) mapping of package IDs to human-readable app labels from `scrcpy --list-apps`, keyed by stable device identity (`hw_serial`) and applied to notifications, messages, and app lists.
- **Conversation (`MessageStore`)**: Memory-only chat history aggregated from `MessagingStyle` / `category=msg` notification dumps, keyed by `<package>::<conversationKey>`, deduplicated by `(sender, text, timestampMs)`, capped at 200 messages per conversation, never logged or written to disk, and cleared on device disconnect or app exit.
- **Audio-Only (`audio_only`)**: Headless PC audio playback via `scrcpy --no-video --no-window` (refused if a mirror session with audio is already active on the same device).

### Phone Workspace (`PhoneView`, `SPEC-27`)
The ADB-only companion dashboard for a selected `AdbDevice` (requiring no companion app on the phone):
- **Overview (`OverviewView`)**: Status cards for battery, storage/RAM, Wi-Fi/cellular signal, and device info, plus quick actions (Mirror, Audio-only, and Wi-Fi/Bluetooth/DND toggles with wireless Wi-Fi-off confirmation).
- **Messages (`MessagesView`)**: Read-only chat history aggregated in memory from chat notifications, grouped by app and conversation, and cleared on disconnect or app exit.
- **Notifications (`NotificationsView`)**: Active notifications partitioned into Today/Yesterday/Earlier and grouped by resolved app label with deterministic colored letter avatars, featuring collapsed whitespace, 2-line clamp with **Show more**, same-title stacking (`+N more`), collapsible app groups, filter chips, search, click-to-reveal sensitive-app masking (`sensitivePackages`), local-only **Hide** (`hiddenNotificationIds`), and persisted per-app mute filtering (`mutedPackages`) applied to both the list and native desktop toasts.
- **Gallery (`GalleryView`)**: Infinite-scroll (pages of 60) windowed grid of MediaStore photos and videos across all albums, with an in-app photo viewer, direct PC playback for videos, and single/multi-select downloads via `pull_device_file`.
- **Device Storage Browser (`FilesView`)**: Sandboxed file operations scoped to `/storage/emulated/0` via `stat`, `adb pull`, `adb push`, and `rm -r`.
- **Apps Launcher (`AppsView`)**: Searchable list/grid of installed user and system apps (resolved via cached app labels) with one-click per-app mirror launch.

### ADB Quick Actions
Direct device-control and session utilities executed over `adb` and `scrcpy`: URL handoff (`VIEW` intent), per-app virtual display windows (`--new-display --start-app`), system toggles (`svc`/`cmd notification`), MP4 screen recording (`--record`), Windows battery threshold notifications, and telephony intents (`CALL`/`DIAL`, `KEYCODE_ENDCALL`).

### Ink & Gold Design System (`SPEC-26`)
Flat, high-contrast workstation theme replacing the Graphite palette (`SPEC-17`):
- **Ink Surfaces**: `--ink-950` (`#12141F` canvas), `--ink-900` (`#1B1E2E` panels/tiles), `--ink-800` (`#2A2D40` raised controls), `--ink-700` (`#3A3D52` borders/hover).
- **Text Hierarchy**: `--text-strong` (`#ECEAE3`), `--text` (`#C9CBD6`), `--text-muted` (`#8B8FA3`).
- **Accents**: `--gold-400` (`#D8B46A`, used sparingly for primary CTAs, active/selected states, focus rings, active KVM edge highlight, and brand moments), `--gold-600` (`#A9822F` pressed/light accent), `--mist-300` (`#B7C9D6` info/secondary highlight).
- **Status Tokens**: `--status-success` / `--status-warning` / `--status-danger` (non-neon, `>= 4.5:1` contrast).
- **Motion Curve**: `--ease-out` (`cubic-bezier(0.23, 1, 0.32, 1)`), 160ms press feedback (`scale(0.97)`), zero gradients or backdrop-blur, zero animation on keyboard-initiated actions (`Ctrl+K`).

### Mode defaults (`SPEC-28`, ADR-0005)
The per-mode mirroring settings persisted as `modeDefaults` in `settings.json`. Each **mirroring mode** (`mirror`, `flex`, `camera`, `hifi`; code type `StudioMode`) owns a complete object, so switching modes never changes another mode. A Devices launch builds its `CoreSettings` with `resolveLaunchSettings(mode, defaults)`, which forces only `flexDisplay` (true for `flex`).
- **Quality** (UI): per-mode choice Smooth / Balanced / Sharp / Maximum, the former Low / Medium / High / Highest preset bundles. Derived from `maxSize`, `videoBitRate`, `maxFps`, `videoCodec`; shown as Custom when no bundle matches. Replaces the global "Quality preset".
- **Migration**: on first load without `modeDefaults`, `migrateLegacy` copies the frozen legacy `settings` + `preset` into every mode (undoing old preset residue) and never sets `noAudio = true`; a one-time notice (`modeDefaultsNotice`) tells users whose audio was off that it is now on. Legacy keys stay frozen for downgrade.
- **Phone mirroring section** (Settings tab): per-mode tabs (Mirror / Flex / Camera / High fidelity) that edit only the selected mode's object; selecting a tab writes nothing. `syncFileTransfer` is retired from the UI and always sent as `true`.
- **Settings rail**: eight sections (General, Phone mirroring, Control bar, Shared mouse & keyboard, Clipboard & files, Audio, media & power, Advanced, About) with a filter box. **About → Privacy** surfaces the local-first privacy summary, **Open privacy policy** link (`PRIVACY.md`), **Open data folder** (`open_app_data_folder`), and **Delete logs** (`kvm_delete_debug_logs`, also available in **Advanced**).
- **Diagnostics log privacy (`src-tauri/src/kvm/debug_log.rs`)**: `kvm-debug.log` (opt-in, 5 MB × 2 rotation + 7-day `MAX_LOG_AGE` cleanup) omits window titles, redacts non-allowlisted keys to key class, hashes transferred filenames (`short_hash`), and replaces filesystem paths with `<path:hash>` (`redact_paths_in_text`).
- **Control bar groups**: the mirror window sidebar is 60 px of 40 px icon buttons in groups Navigate, Sound, Screen, Capture, Scroll (Camera mode: a camera group) plus a **More** popover (Notifications, Wi-Fi, Bluetooth, Do Not Disturb). Model: `controlBarGroups` in `src/lib/controlBarModel.ts`. End call appears only during an active call (`get_call_active`); Sleep and the legacy More-popover `swipeScroll` toggle were removed and dropped on load (`normalizeControlConfig`). In **Desktop Flex** mode, the Rotate button is hidden (`showOrientToggle = false`) since physical orientation does not apply to the virtual display.
- **Embedded mirror focus & input routing**: On Windows, `embed.rs` reparents the `SDL_app` mirror window as a `WS_CHILD` of the Tauri `mirror-*` host and installs a lock-free `SetWindowSubclass` / `DefSubclassProc` handler so clicking/activating the viewport routes Win32 keyboard focus (`SetFocus` + `AttachThreadInput`) to `SDL_app` only when the host is already foreground and responsive (detaching `AttachThreadInput` on WebView focus, deactivation, re-embed, exit, or hung child, and resizing with `SWP_ASYNCWINDOWPOS`). `EMBEDDED_HWNDS` stores `EmbeddedEntry { hwnd, pid, host_hwnd }` so stale entries from exited sessions or reopened windows are evicted and PID-scoped cleanup never clobbers a newly reopened mirror. A gated `WH_KEYBOARD_LL` hook intercepts `Ctrl+V` when `SDL_app` is focused and the clipboard holds an image (not text) to push it to the configured phone upload folder (default `/sdcard/Download`), while `wheel_swipe.rs` resolves the embedded child HWND directly and `commands.rs` emits `session-restarting` / `session-replaced` so in-place restarts keep the mirror window open and toolbar state synchronized.
- **Flex post-wake stall recovery (`flex_watch.rs`)**: Flex sessions (`--flex-display`) pass `--print-fps` and pair parsed FPS samples with 3 s filtered `dumpsys power` / `dumpsys window policy` wakefulness/keyguard probes in `FlexStallDetector`; restarts never trigger on static screens or while asleep/locked, trigger in place at most once per observed sleep/lock -> awake+unlocked transition when `0 fps` persists for `3` s (`POST_WAKE_STALL_SECS`) with `10` s–`120` s exponential back-off, and surface a transient `"Reconnecting…"` state in `EmbeddedMirrorWindow`.
- **Flex keyboard mode (`build_scrcpy_args`, `build_app_window_args`)**: `--new-display` sessions (Flex and per-app windows) omit `--keyboard=uhid` (using the default SDK keyboard) and omit `--display-ime-policy`, so PC typing works while Android does not see a hardware keyboard and keeps the phone's own on-screen keyboard working (the phone's keyboard may appear while typing in Flex). In `PhoneMirroringSection`, the `Use Android on-screen keyboard` switch (`M-12`) is disabled on the Flex tab with helper text explaining this behaviour, while Mirror and High fidelity keep per-mode `noKeyboardIme` (`--keyboard=uhid`).
- **Single-source rule**: a setting has one editor; other places show it read-only with a link (for example dwell and deadzone are edited in the Computers tab).

### Scroll feel (`SPEC-30`, Phases 1 & 2 + touchpad separation + Scroll popover implemented)
Per-mode scrolling settings inside `modeDefaults` that shape how the PC wheel or touchpad scrolls a mirrored phone screen. Implemented by re-posting scaled `WM_MOUSEWHEEL` / `WM_MOUSEHWHEEL` messages from the `wheel_swipe.rs` hook thread to the scrcpy window (`set_scroll_feel`, `get_scroll_multiplier`, `get_scroll_style`); it needs scrcpy `sdk` mouse mode.
- **Scroll style**: `Smooth (reading)` scrolls continuously; `Paged (short videos)` is the existing wheel swipe, one `adb shell input swipe` fling per cooldown. One style is active per session.
- **Control bar Scroll popover (`ScrollPopover`)**: `scroll` button (visible by default in Mirror, Flex, and High fidelity; hidden in Camera; customizable in Settings → Control bar) opening a keyboard-trapped popover with Scroll style (moving Paged scrolling out of More), Scroll speed (`Auto · <N>x` or `1x`–`5x`), Smooth scrolling, Touchpad speed (`0.5x`–`3x`), `"Saved for <Mode>"` footer, and an `"All settings"` link to Settings → Phone mirroring. Edits go through `editMode`, apply live via `set_scroll_feel`, and sync across windows via `"mode-defaults"`. While an embedded mirror is focused, `Ctrl+Alt+=` / `Ctrl+Alt+-` step scroll speed by `0.25x` with a toast.
- **Wheel classification (`classify_wheel_source`)**: non-blocking per-event check in the hook (`LLMHF_INJECTED` set OR `delta % 120 != 0` ⇒ **Touchpad**; every non-injected multiple-of-120 event regardless of interval ⇒ **Mouse wheel**).
- **Scroll speed**: `Auto` or a manual 1x to 5x multiplier on mouse-wheel delta. Android scrolls about 64 dp per notch, and dp follows display density, so low-density Flex displays scroll slowly while the UI stays small.
- **Auto multiplier**: `clamp(native_density / session_density, 1, 4)` rounded to 0.25 (`src-tauri/src/scroll_feel/speed.rs`). Native density is the phone's physical density (`wm density`); session density is the mirrored display's (`wm density` override/physical for Mirror, `dumpsys display` virtual display density for Flex).
- **Smooth scrolling** *(Phase 2, `src-tauri/src/scroll_feel/smooth.rs`)*: `AxisSmoother` eases each mouse-wheel notch into exponential ease-out steps (`tau = 35 ms`, `8 ms` tick, `150 ms` max settle, `20`-notch cap) with a scoped `1 ms` timer period while animating (zero idle CPU) and exact total-distance conservation. Default on for Mirror and Flex, off for Camera and High fidelity.
- **Touchpad speed**: per-mode `0.5x` to `3x` multiplier (step `0.25`, default `1x`, disabled under Paged). Touchpad-like events skip Auto multiplier and `AxisSmoother`: at `1x` they pass through the hook untouched; at other speeds they scale 1:1 via a per-axis remainder accumulator and re-post via `PostMessageW`.
- **Touchpad momentum (inertia)** *(Phase 3, unbuilt)*: stays unbuilt with **Touchpad momentum** unshipped because the Windows touchpad driver already produces flick momentum (injected `±120` bursts; SPEC-30 §7.3, §14).
- **Pending distance**: the not-yet-emitted scaled scroll delta `P` that `AxisSmoother` drains each `8 ms` tick until `< 1` unit or `150 ms` settle, then flushes.

### Transfer Folders (`SPEC-31`)
Unified destination settings stored under `transferFolders` in `settings.json` and resolved live by `src-tauri/src/transfer_paths.rs`:
- **Receive folder (`receiveDir`)**: Single PC destination for Phone Hub downloads, Command Palette screenshots, and KVM disk-saved receives (`StreamHeader::File` and `DownloadsFallback`). Defaults to `<OS Downloads>\AnyLeap`; missing or unwritable paths fall back safely to the default folder (then OS Downloads / temp) with a user notice.
- **Ask where to save each time (`askWhereToSave`)**: Default `false`. When enabled, user-initiated PC downloads in the UI prompt with a native dialog pre-seeded at the receive folder; background peer KVM receives never block on a dialog.
- **Phone upload folder (`phoneUploadDir`)**: Android destination (default `/sdcard/Download`) for mirror drag-and-drop and pasted clipboard images.
- **Show in folder**: Completed PC-side transfers surface `revealItemInDir(savedPath)` across Phone Hub, screenshot toasts, the KVM Transfer Bar, and the Computers activity feed.

### Notification Retention, Encrypted Store & Money (`SPEC-33`, `ADR-0007`)
Opt-in local notification persistence and financial estimation layered on `PhoneHub` while keeping Android strictly read-only:
- **Tidy Notification View (`NotificationsView`)**: 2-line clamped notification cards with collapsed whitespace and **"Show more"**, same-app + same-title stacking (`+N more`), collapsible app groups, **Today / Yesterday / Earlier** date sections, app filter chips, search, deterministic per-package colored letter avatars, click-to-reveal **Sensitive app** masking, and local-only **Hide** (never dismisses on Android).
- **Separate Retention & `0..n` Money Sources (`NotificationStorageSettings`)**: Master opt-in (`historyEnabled: false` by default) in **Settings → General**. Each app independently configures **Notification retention** (**Don't keep** `none`, **Keep history** `history` 7/30/90 days, or **Transactions only** `transactions` with zero raw text stored) and **`0..n` Money sources** (`moneySources`, each with `type`: `Bank` / `E-wallet` / `Paylater` / `Credit card` + `ruleTemplate`). Classification is per notification: non-source apps and unmatched alerts (e.g., promos from a mixed-purpose app) never count. Multiple cards/accounts on one source are separated via an opaque salted hash of the last 4 digits (`sub_account`, with optional user nickname — never storing raw digits). Parsed transactions follow a separate **Transaction retention** (`1 year` default / `2 years` / `Forever`) and survive `Keep history` notification expiration.
- **Encrypted Local Store (`VaultStore`, `src-tauri/src/phone_hub/vault.rs`)**: Windows DPAPI (`CryptProtectData` / `CryptUnprotectData`, current-user scope with `AnyLeap.PhoneHub.Vault.v1` entropy) encrypted files (`phone_hub_history.v1.dpapi` and `phone_hub_transactions.v1.dpapi`) in `%LOCALAPPDATA%` (`app_local_data_dir()`, local-only, never synced or sent over KVM), deduplicated by `(hw_serial, key, posted_unix)` with zero idle disk writes, fail-closed decryption recovery, and per-app / full delete. Phase 2 persists notification history (`Keep history` 7/30/90d) and initializes the encrypted `TransactionsVault` shell (`rule_salt`), while **Settings → General → Phone notifications & Money** (`N-01`–`N-08`) manages opt-in, background capture (`N-03`), per-app retention, and `0..n` Money sources.
- **Transaction Rule Pack (`TransactionRulePack`, `crates/anyleap-proto/src/money/`, `crates/anyleap-proto/resources/transaction_rules.default.json`) & Two-Pass Matching**: Data-driven JSON regex templates (`targetField: "title_text"` default, optional `excludePattern` unpaid/promo vetoes) with locale number parsing (`1,021,403.00` and `1.021.403,00`) shipping with generic English, Indonesian, and co-branded card patterns (zero hardcoded third-party names) plus optional `<app_local_data_dir>/transaction_rules.user.json`. Pre-Pass-2 bill-paid collapse deduplicates same-source `bill_paid` events within `±W`; Pass 1 greedy closest-time 1:1 matching across distinct `(package, source_id)` sources within `±W` marks **Transfer between your accounts** (asset ↔ asset, excluded from In/Out totals) or **Debt payment** (asset → amounted liability); Pass 2 links amount-less `bill_paid` `LiabilityEvent`s to remaining unmatched asset `OUT`s within `±W` (preferring `payment`/`virtual_account`/`bill`/`repayment` lines, or recording **"Bill paid (amount unknown)"** for review); Pass 3 preserves rule-tagged `repayment` outflows as `debt_payment` and flags remaining unmatched bank VA/top-up outflows as **Possible transfer**. `Phone → Money` (`MoneyView.tsx`, `phone_get_transactions`, `phone_resolve_liability_event`, `phone_apply_transaction_correction`) surfaces Today/Week/Month Spending totals, multi-currency separation, large-income highlights, 7-day daily In/Out chart, category breakdown, and review queue triage.
- **Liabilities, Views, Comparisons & Salted-Hash Corrections (`Phone → Money`)**: **Spending** *(default)* counts Paylater/Credit card purchases at purchase time and excludes **Debt payments** (asset → liability repayments) to prevent double-counting; **Cash flow** tracks actual liquid account inflows/outflows including Debt payments. Tracks per-source and per-`sub_account` outstanding balance (with user nicknames) + stated bill/due amount, **"Due next month"** vs monthly income, Month-over-Month & Year-over-Year per-category comparisons, **"Where did spending grow"**, inline manual corrections (`Mark as transfer`, `Mark as debt payment`, `Ignore`, category override) with `"Apply to similar in the future"` keyed by a vault-salted hash (never raw names) that survives pruning, `"Bill paid (amount unknown)"` linking, and formula-safe CSV export via `transfer_paths`.

### Phone Audio Resilience (`SPEC-34`)
Two-phase resilience for `scrcpy` phone audio over wireless ADB (`host:port`) without requiring an Android companion app:
- **Adaptive Audio Buffer (`audioBuffer`, Phase 1 implemented)**: Per-mode setting (`auto | 50 | 100 | 200` ms) in `modeDefaults` passed as `--audio-buffer=<ms>` when audio is on (`src-tauri/src/commands.rs`, `src-tauri/src/phone_hub/audio_only.rs`). `auto` resolves via `is_wifi_serial` to `50` ms on USB and `150` ms on wireless `IP:port`, leaving `--audio-output-buffer` at `scrcpy`'s `10` ms default. Changing `Audio buffer` in Settings applies to a running session via `restart_with_audio_buffer` using the `#93` / `#108` / `#110` in-place restart flow (`mark_restarting`, `session-restarting`, `session-replaced`, `destroy_mirror_window = false`).
- **Bluetooth Audio Mode (`AudioPlaybackConnection`)**: Optional Windows 10 2004+ (`10.0.19041.0`) mode (`Windows.Media.Audio.AudioPlaybackConnection`) routing audio from a Windows-paired phone directly through Windows' Bluetooth A2DP sink (no PCM sample access by AnyLeap; ±150–250 ms latency behind mirrored video). Single persistent settings home in **Settings → Audio, media & power** (`SPEC-28` §9.1).
- **Double Audio Prevention**: Invariant requiring `scrcpy --no-audio` (and stopping any active `phone_hub::audio_only` session) whenever `AudioPlaybackConnection` is open, using the `#93` in-place restart (`mark_restarting` + `session-restarting` / `session-replaced`) if mirroring is already running. Automatic Wi-Fi ↔ Bluetooth failover is explicitly deferred (`SPEC-34` §9).

### Android Companion (`SPEC-35`, `ADR-0008`, `ADR-0009`)
| Term | Meaning |
|---|---|
| **AnyLeap Companion** | The Android app that is the primary Phone Hub path (`ADR-0009`). `adb`/`scrcpy` stays only for Mirror, Flex, Audio only, Camera Studio, installing it, and ending Do Not Disturb the user turned on, or a schedule that is running, while `adb` is already connected. Not built yet; the `adb` Phone Hub remains until cutover. |
| **Phone link** (`phone_link`) | The persistent LAN connection in which the phone dials each paired PC. Port proposal: UDP `4181`. Separate trust store from the Computer Link. |
| **Short code** | The first 12 hex characters of a PC's certificate fingerprint (`XXXX-XXXX-XXXX`), compared on both screens when pairing. |
| **Pairing window** | The period, opened from the desktop, in which a new phone may pair: a QR token and a 6-digit PIN, both valid 120 s; one pairing per window (the first successful pairing closes it). |
| **Manage switch** ("may manage settings") | Per-PC permission, set on the phone and off by default, letting that PC change Companion settings. |
| **Forwarding filter** ("Notifications sent to PCs") | The phone's one list, for all PCs, of apps whose notifications stay on the phone. Every app is sent until turned off. The desktop applies the last known list to `adb` notifications too. |
| **On-phone request** | The Companion's notification "<PC> asks to turn off Do Not Disturb". Android lets only the user end Do Not Disturb they turned on, so a PC without `adb` can only ask; the notification opens the phone's setting. |
| **Settings ownership** | What leaves the phone is set on the Companion; how a PC stores or shows data is set on that PC. |
| **`anyleap-proto`** | Shared Rust crate (`crates/anyleap-proto`) holding the phone link primitives: identity and fingerprint pinning, PIN gate, framing, UniFFI exports for Kotlin. Phase 0 duplicates the logic from the desktop KVM code; `src-tauri` does not depend on it yet. |
| **Phone link ALPN `anyleap-phone/1`** | QUIC protocol identifier of the phone link, separate from `anyleap-kvm/1` so a paired phone can never reach KVM input injection or PC-to-PC handlers. |

### Secure Content and Screen-Wake (`SPEC-29`)
| Term | Meaning |
|---|---|
| **Secure window** | A window carrying the secure flag (`FLAG_SECURE`; token `SECURE` in the `fl=` line of `dumpsys window windows`). Android blanks it in any capture. AnyLeap detects it, never bypasses it. |
| **Secure probe** | One `adb shell` round (about 0.2 s) returning `{ secureFocused, keyguardShowing, focusedDisplayId }`. |
| **Secure watch** | Backend poller (`secure_watch`) running the probe per active display session while its window is visible. Emits `secure-state` on change. |
| **Keyguard** | The phone lock screen. Shown on display 0 only, never on the Flex virtual display. |
| **Wake on secure** | Per-mode setting "Turn the phone screen on for secure screens" (`wakeOnSecure`, default on). Turns the phone panel on via the scrcpy screen-power toggle when a secure window or keyguard needs the user. |
| **Woke by us** | Session state recording that AnyLeap, not the user, turned the screen on. Screen-off is restored only when it is set. |
### Native Virtual Camera (`SPEC-32`, `ADR-0006`)
Windows 11 software webcam subsystem exposing `"AnyLeap Camera"` directly to video-call and browser apps via Media Foundation (`MFCreateVirtualCamera`, build 22000+), with no kernel driver and no DirectShow filter:
- **Media Source DLL (`anyleap_vcam.dll`, `crates/anyleap-vcam`)**: Standalone `cdylib` COM server implementing `IMFActivate` (whose `ActivateObject` instantiates `IMFMediaSourceEx` / `IMFMediaSource` and `IMFMediaStream2`, `MFVideoFormat_NV12`), registered under `HKLM\SOFTWARE\Classes\CLSID\{...}\InprocServer32` and loaded in-process by the Windows Camera **Frame Server** (`FrameServer`, `svchost.exe` running as `NT AUTHORITY\LOCAL SERVICE` in Session 0).
- **Direct Stream Client (`scrcpy_stream.rs`)**: Rust socket client connecting directly to bundled `scrcpy-server` over `adb forward` (`--video-source=camera`, forced `video_codec=h264`) and feeding raw H.264 packets into a Windows Media Foundation hardware decoder MFT (`CLSID_CMSH264DecoderMFT`) to produce `NV12` frames without spawning a `scrcpy.exe` video window or muxing containers; when `playAudio` is enabled, a lightweight audio-only `scrcpy --no-video --no-window` sidecar handles phone microphone playback.
- **Shared Frame Buffer (`frames.shm`) & Telemetry Buffer (`telemetry.shm`, `crates/anyleap-vcam-ipc`)**: Cross-session triple-buffered `NV12` ring buffer (`frames.shm`) with explicit ACLs (`CurrentUser` read/write, `LOCAL SERVICE` read-only `FILE_MAP_READ`) plus a separate 1-page `telemetry.shm` (`CurrentUser` and `LOCAL SERVICE` read/write) bridging `anyleap.exe` (Session 1+) and `anyleap_vcam.dll` (Session 0).
- **Camera In-Use Indicator**: Live consumer state driven by `consumer_count` in `telemetry.shm` (incremented on `IMFMediaSource::Start`, decremented on `Stop`/`Shutdown`).
- **Disconnect Placeholder Frame**: Branded `NV12` status card rendered immediately when the phone disconnects or times out so downstream apps never freeze on the last video frame or output black frames.
- **Windows 10 Fallback**: On Windows 10 (build < 22000) or when virtual-camera COM registration is unavailable, Camera Studio falls back to the existing `scrcpy` window plus external virtual-camera app guide.
