# Manual Test Checklist — SPEC-18 to SPEC-22

Build under test: `main` @ `c28b9c0`. Tick each box; note failures with device/OS and steps.

Equipment: 2 Windows PCs on the same LAN (ideally one with 2 monitors of different resolution), 1 Android phone (USB + wireless adb).

---

## A. Computer Link / KVM (SPEC-19, SPEC-22) — needs 2 PCs

### Pairing & security
- [ ] PC-B: start receiver; PC-A: "Link PC" on the discovered PC-B → PIN dialog opens automatically
- [ ] Wrong PIN → "Incorrect PIN"; 5 wrong PINs → PIN changes on PC-B and pairing is refused for ~60 s, even with the new correct PIN
- [ ] Correct PIN → paired; disconnect + reconnect → no PIN asked
- [ ] "Forget peer" → next connect asks for PIN again
- [ ] Discovery still finds the other PC with Cloudflare WARP / VPN enabled
- [ ] Manual IP field starts empty

### Pointer feel
- [ ] Leap A → B at the configured edge; cursor appears at the same relative height on B
- [ ] Slow, precise movement on B feels like a local mouse (no double acceleration)
- [ ] Fast flick on B travels the expected distance (no truncation)
- [ ] Return B → A only when B's cursor really reaches the entry edge (no early return in mid-screen, no getting stuck at the edge)
- [ ] Back on A: cursor appears at matching height, visible, not clipped
- [ ] Holding a mouse button at the edge (drag) does **not** leap
- [ ] Receiver with 2 monitors: both reachable; cursor never escapes into a gap; returns only through the entry edge
- [ ] Controller with 2 monitors: leap only from the configured outer edge, not from the inner border between its own monitors
- [ ] Different resolutions (e.g. 1080p ↔ 1440p/4K): entry/return heights still line up

### Keyboard & stuck input
- [ ] Typing on B works, including Shift, Ctrl+C/V, Alt+Tab, arrow keys, numpad, AltGr (if used)
- [ ] Hold Ctrl on A, leap to B, release → Ctrl not stuck on A
- [ ] Hold Shift on B, return to A, release → Shift not stuck on B
- [ ] Scroll Lock / Pause / Ctrl+Alt+Esc → instant release, cursor visible on A, nothing stuck on B
- [ ] "Release Cursor Now" button works

### Clipboard & files
- [ ] Copy text on A → paste on B (and B → A)
- [ ] Copy cells from a spreadsheet / text from a browser page with images → pastes as **text**
- [ ] Copy a screenshot (image only) → pastes as image
- [ ] Settings: turn off text sync → copy no longer syncs and no activity entry appears; same for image
- [ ] Send a large file (≥ 500 MB) → arrives intact in the configured receive folder (default `Downloads\AnyLeap`); mouse/keyboard stay smooth during transfer
- [ ] Turn off file sync on the receiver → incoming file is rejected, no `.part` leftovers
- [ ] Sending a file whose name already exists → saved as `name (1).ext`
- [ ] Drag and drop on: right after linking, drag a file from the main PC over the edge → the drag starts (no repeated `show_rejected` in the log)
- [ ] Press on the linked PC, drag back to the main PC and keep holding → the drop happens, also for a folder that takes more than 2 s to arrive; letting go early still cancels
- [ ] Drop a folder of a few small files into a file manager other than the system's → all files arrive (the staged copy stays 10 minutes)
- [ ] After an incoming drag, the cursor still leaps at the next try
- [ ] Money, Add on PC and phone: `4850000` shows `4,850,000` while typing, editing in the middle and Backspace after a comma keep the cursor in place, `32,50` stays and shows `32.50` after leaving the field

### Sessions
- [ ] Unplug network / close app on B while cursor is on B → A gets its cursor back automatically within ~10 s
- [ ] With two controllers linked to one receiver, disconnecting one leaves the other working

---

## B. Phone tab (SPEC-21) — needs phone

- [ ] Files: browse Internal storage, Download, DCIM; breadcrumb navigation
- [ ] Download a file to PC; upload a file from PC (button and drag-drop)
- [ ] Delete a test file and a test folder (confirmation shown); internal storage root cannot be deleted
- [ ] Folder/file names with spaces, quotes (`it's`), and `;` work
- [ ] Photos: grid loads newest first; "Load more" past 2 pages; lightbox + download
- [ ] Notifications: a fresh notification appears within ~10 s; "Copy" copies the OTP text; **check on your Android version — parser is the riskiest part (fixtures were synthetic)**
- [ ] Desktop pop-ups setting (default off) → when on, new notifications show a Windows toast

## C. Quick actions (SPEC-20) — needs phone

- [ ] Open link on phone (http/https); `file:` / `intent:` URLs rejected
- [ ] App drawer → "Open in window" opens the app in its own window; two apps side by side
- [ ] The Do Not Disturb switch is offered only with a linked Companion and reflects the real state
- [ ] Battery alert toast at ≤ 20 % (not charging) and at 100 % (charging), once per crossing; setting can disable it
- [ ] Screen recording → MP4 in `Videos\AnyLeap` plays to the end
- [ ] Toggle screen-off **while recording** → recording stops cleanly, file plays fully, no overwrite
- [ ] Switch mirror mode while recording → file plays fully
- [ ] Place a call (dialer may ask for confirmation); End call works

## D. Dashboard (SPEC-18)

- [ ] Hero card: model, Android version, USB / Wi-Fi badge, battery; empty state with no device
- [ ] Timeline logs mirror sessions with duration, screenshots, files, KVM connect/disconnect, phone file actions; never notification contents
- [ ] Ctrl+K opens palette (not while typing in an input); arrows/Enter/Esc; disabled items show a reason
- [ ] Connection Doctor: all pass with a healthy device; decline the USB-debugging prompt → "unauthorized" with fix hint; "Copy report" works

## E. Regression smoke

- [ ] Standard mirror, Desktop Flex, Camera Studio, High Fidelity modes still start and stop
- [ ] QR / mDNS wireless pairing still works
- [ ] In-app updater still detects updates (after the next version bump)

---

## Automated receiver harness

Single-PC check that QUIC-injected keys reach a focused Win32 `EDIT` control on the local AnyLeap receiver without physical input.

1. Start AnyLeap locally with **Allow other PCs to control this PC** enabled and copy the 6-digit **Pairing code**.
2. First run (pairs and caches its certificate/trust store under `%LOCALAPPDATA%\anyleap-kvm-harness`):
   ```powershell
   cargo run --example kvm_harness --manifest-path src-tauri/Cargo.toml -- --addr 127.0.0.1:4177 --pin <CODE> --scenario all --repeat 3
   ```
3. Subsequent runs reuse the cached pairing without `--pin`:
   ```powershell
   cargo run --example kvm_harness --manifest-path src-tauri/Cargo.toml -- --scenario hud --repeat 5
   ```
4. Options: `--scenario` (`basic`, `hud` [<=50 ms while HUD toast appears], `reenter`, `after-click`, or `all`), `--repeat <N>`, `--delay-ms <MS>`, `--addr <IP:PORT>`. Prints per-step foreground HWND/process and a summary table; exits non-zero on any `FAIL`.


---

## F. Per-mode mirroring settings (SPEC-28 phase 1)

- [ ] Upgrade a profile that had Camera residue (`noAudio: true`): Mirror and Flex have sound, and Settings > Phone mirroring shows the one-time audio notice; Dismiss removes it for good.
- [ ] Launch each mode (Mirror, Flex, High fidelity) from the Devices rack, the Devices deck, the Command Palette and Phone Hub > Mirror: each uses its own tab's values.
- [ ] Switching the mode in Devices changes no value on the Settings tabs; switching tabs in Settings changes nothing.
- [ ] Flex size, Hide Android taskbar and the DPI preview appear on the Flex tab only; the deck toggles edit the selected mode's values.
- [ ] Camera tab: microphone, bitrate and one-window toggles pre-fill the Camera launch dialog.
- [ ] Keyboard only: Tab to the mode tabs, Left/Right/Home/End select; Space toggles a switch; every control has a visible label.
- [ ] "File Transfer Drop Sync" is gone; a profile that had it off now has "Copy-paste files across PCs" off.
- [ ] Control window hides Rotate for a Flex session and shows it for Mirror.

## G. Sectioned Settings (SPEC-28 phase 2)

- [ ] Rail lists seven sections in order; Tab enters it once, Up/Down/Home/End move, Enter opens a section and focus lands on its heading.
- [ ] "Skip to settings" appears on focus after the filter box and jumps into the pane.

## H. Native Virtual Camera (SPEC-32)

- [ ] Windows 11 (22000+): **Settings → Phone mirroring → Camera** → **Set up virtual camera** registers `"AnyLeap Camera"` cleanly via UAC.
- [ ] Launch Camera Studio → open **Windows Camera** app and select `"AnyLeap Camera"` → live 720p30/1080p60 phone video streams directly with **Camera in use** indicator shown in AnyLeap.
- [ ] Toggle **Mirror camera image horizontally** (in Settings or Control Bar) → video flips live without restarting the stream.
- [ ] Disconnect USB / Wi-Fi mid-stream → Windows Camera immediately displays AnyLeap's branded placeholder frame (not frozen, not black), and resumes live video on reconnect.
- [ ] Windows 10 (pre-22000): Camera Studio falls back cleanly to the preview window + external virtual-camera guide.
- [ ] Filter: "mute" and "sound" find the audio switches; Escape clears; a nonsense query shows "No settings match" with Clear; the match count is announced; Advanced expands while it has a match; no value changes.
- [ ] Shared mouse & keyboard: crossing delay and corner dead zone are read-only with "Edit in Computers", which opens the Computers tab. A stored value that is not a chip (for example 60 px) shows a "Custom: 60px" chip there.
- [ ] Each relabelled switch still changes behaviour (clipboard text/images, file copy and drop, pointer style, audio bridge, lock/sleep together, Explorer menu, cursor badge).
- [ ] Advanced: large-file limits and the diagnostics log toggle work; "Open log folder" opens the folder.
- [ ] Contrast spot check: helper text readable on every surface; selected rail item is dark text on gold.

## H. Mirror control bar (SPEC-28 phase 3)

- [ ] Mirror and Flex: sidebar is 60 px; 40 px icon buttons grouped Navigate / Sound / Screen / Capture with dividers; More at the bottom.
- [ ] Tab through the bar: each button shows a tooltip on keyboard focus; More opens with Enter, arrows move, Escape closes and focus returns to More.
- [ ] Volume down shows the volume-down icon; no Sleep button; Rotate hidden in Flex.
- [ ] Screen-off, Record, Do Not Disturb, Mouse wheel swipes show `aria-pressed` and a gold outline when on; Record is red while recording.
- [ ] Stopping a recording shows a toast with "Show in folder".
- [ ] End call appears (red) only during a call.
- [ ] Camera mode: torch, zoom, stop camera group; help text names no third-party apps.
- [ ] Title-bar buttons are 36 x 28 px; Close turns red on hover.

## I. Default transfer folders (SPEC-31)

- [ ] Phone Hub Gallery download with default settings → saves straight to `Downloads\AnyLeap` without prompting; **Show in folder** opens Explorer at the file.
- [ ] Toggle **Ask where to save each time** on → Gallery and Files prompt once per click; cancelling leaves no file.
- [ ] Command Palette **Take screenshot** → saves PNG to the configured receive folder and shows **Show in folder** toast.
- [ ] Set **Save files sent to phone in** to `/sdcard/Documents`, drop a non-APK onto the mirror window and paste an image (`Ctrl+V`) → lands in `/sdcard/Documents/` on phone.
- [ ] Set PC receive folder to an unavailable path (e.g. `Z:\Missing`), trigger a phone download and a multi-PC transfer → falls back to `Downloads\AnyLeap` with a notice.
- [ ] Drop a file onto the Computers canvas or paste a large (`> stagingLimitMb`) file across PCs → Transfer Bar and Activity Feed show **Show in folder**.

## J. Tidy Notification View (SPEC-33 Phase 1) — needs phone

- [ ] Notifications appear under **Today / Yesterday / Earlier** with collapsed whitespace, 2-line clamp + **Show more** / **Show less**, and same-title stacks (`+N more`).
- [ ] App filter chips, search (Escape clears), collapsible app headers, and deterministic colored letter avatars work smoothly.
- [ ] Mark an app as sensitive via `Mute…` → **Mark `<App>` as sensitive**: notification body and desktop toast preview mask immediately; clicking **Sensitive content hidden — click to reveal** reveals in memory and switching away re-masks automatically.
- [ ] Click **Hide in AnyLeap** on a notification → removed locally with `<N> hidden · Show` restore control while remaining untouched in Android's notification shade.

## K. Per-App Retention & DPAPI Encrypted Vault (SPEC-33 Phase 2) — needs phone

- [ ] **Settings → General → Phone notifications & Money**: confirm **Save notification history & transactions on this PC** (`N-01`) defaults to **off**, and `%LOCALAPPDATA%\id.co.dak.anyleap\phone_hub_history.v1.dpapi` does not exist while off.
- [ ] Turn on `N-01`, configure one app to **Keep history (30 days)** and one app to **Transactions only** with a Money source (`Bank` / `Credit card`), trigger notifications, and verify `phone_hub_history.v1.dpapi` and `phone_hub_transactions.v1.dpapi` contain zero plaintext strings and only the `Keep history` app is hydrated after restarting AnyLeap.
- [ ] Disconnect the phone while `N-01` is on → open **Phone → Notifications** and verify `"Offline — showing saved history"` renders saved notifications for the known device.
- [ ] Downgrade the app from **Keep history** to **Don't keep** → confirm the prompt `"Also delete existing saved data for <App>?"` (checked by default) clears its saved history; test **Search apps** (filters live, `Esc` clears, `Enter` never adds), **Other apps (N)** collapse/expand, **"Add an app that isn't listed"** package validation, **Remove from list**, and **Delete all saved data** (`N-08`) confirmation modal removes both `.dpapi` files.

## L. Adaptive Audio Buffer (SPEC-34 Phase 1)
- [ ] **USB baseline (`Auto` = 50 ms):** Connect a phone over USB, launch Mirror with **Audio buffer** set to `Auto` (`Currently 50 ms on USB.`), and verify audio plays with crisp lip-sync.
- [ ] **Wireless (`Auto` = 150 ms) & weak Wi-Fi check:** Connect over wireless ADB (`IP:port`), confirm `Auto` shows `Currently 150 ms on Wi-Fi.`, reproduce crackling at `50 ms` on busy Wi-Fi, then switch to `Auto` or `200 ms` and verify playback stabilizes.
- [ ] **In-place restart while mirroring:** With an embedded mirror session running and audio on, change **Audio buffer** in **Settings → Phone mirroring** (e.g., `Auto` → `200 ms`); verify the session restarts in place inside the same embedded window (no new window opens) and `No audio` disables the control.

## M. Camera over the Companion (SPEC-42) — needs the real phone and Windows 11

A first test with a real phone led to the preview, taken-camera and lens-log changes (SPEC-42), not tried on one yet. Both sides from the same build. Phone's wireless debugging off unless said.

- [ ] Devices tab shows Camera Studio; the lens list matches the phone, front camera included
- [ ] Start on the PC → notification on the phone names that PC; **Start camera** → picture in the Windows Camera app as **AnyLeap Camera**
- [ ] With the phone locked: the request shows on the lock screen and Start asks to unlock
- [ ] **Decline**, and nobody tapping for 60 s: the PC says which, and nothing stays running on the phone
- [ ] Lens, size, frame rate and torch changed on the PC: no new tap
- [ ] Ten minutes with the screen off: pictures go on; note heat and battery
- [ ] Weak Wi-Fi: the picture gets jerky but the delay stays short; note the delay
- [ ] Wi-Fi off and on within 60 s: the picture comes back without a tap
- [ ] Both PCs: the second one is told the camera is busy
- [ ] During a stream, lock and unlock the phone, or open its camera app for a few seconds: the PC says "The phone is using its camera. The picture comes back by itself." and the picture returns without a tap
- [ ] The phone's camera app kept open for more than a minute: the PC says the camera is in use, nothing stays on the phone, and the next Start asks for a tap
- [ ] **Stop** on the phone's "Waiting for NAME" notification: no new question comes up
- [ ] The preview in Camera Studio moves smoothly at 720p and 1080p; minimising the window and coming back shows the live picture at once
- [ ] Lens list opened once: note the `unlisted lens` lines of the phone's log (tag `AnyLeapCamera`)
- [ ] **Stop** on the phone and on the PC; unpair during a stream
- [ ] Debugging on again: Camera Studio works over `adb` as before, microphone included

## N. View-only mirror over the Companion (SPEC-43) — needs the real phone

Not tested with a real phone. Both sides from the same build. Phone's wireless debugging off unless said.

- [ ] First of all: the PC app and the Companion together. Each was only tested against a stand-in for the other
- [ ] Devices tab offers **Show screen**, "View only"; with debugging on it offers the normal Mirror instead
- [ ] **Show screen** on the PC → notification names that PC; tap, then Android's question → the screen appears in its own window; note the delay by eye
- [ ] With the phone locked: the tap asks to unlock first, and Android's question is not empty
- [ ] **Decline**, **Cancel** in Android's question, and nobody tapping for 90 s: the PC says which; no sharing sign and no notification stays
- [ ] **One app**: the window shows that app only; note what the PC shows while another app is in front
- [ ] Turn the phone: the window follows, without a new question
- [ ] A screen that does not change for a minute, on weak Wi-Fi: the last picture is the one on the phone
- [ ] Phone screen off without a lock, then on: the pictures come back. Lock the phone: the PC says it ended
- [ ] Wi-Fi off and on within 60 s: the picture comes back without a tap; off for longer: nothing stays on the phone
- [ ] **Stop** on AnyLeap's notification, on Android's sharing sign, on the PC (close the window), and by unpairing
- [ ] Camera and screen at the same time: both notifications can be read and stopped
- [ ] Ten minutes: heat and battery

## O. Devices page by what works now (SPEC-44) — needs the real phone

Not tested with a real phone.

- [ ] Both paths on: five cards; **Start Mirror**, **Start Flex**, **Start** (High fidelity), **Start Audio** and **Open Camera** each work, and Stop shows in the header, on the card and in the list
- [ ] Flex and Mirror **Settings**: size, DPI, taskbar, screen off, touches; a change applies to the next start of that mode only
- [ ] Wireless debugging off on the phone: the Debugging card says "Off", only **Show screen** and **Camera** remain, **Show how** shows the steps
- [ ] Companion closed, debugging on: "Needs the Companion"; **Install Companion**, or "Open the Companion on the phone" when it is installed
- [ ] Phone off: "Offline" in the list, "Last seen", **Try now**; a saved phone comes back by itself
- [ ] USB and wireless together: the card says "USB and wireless"
- [ ] **More**: Reconnect, Disconnect, Open link, Call, Troubleshoot, Rescan devices, Forget
- [ ] Start the camera from the list (Camera chosen) and from Ctrl+K; then select another phone: no camera starts there
- [ ] **Audio only** started on the Devices page shows as running on the Phone tab, and the other way round
- [ ] Recent activity shows this phone's entries, also for a phone never paired for debugging
- [ ] Keyboard only through the list and the page; Windows text size 150 %; narrowest window
- [ ] After Wireless debugging was off and on again, the phone is back by itself within about a minute (an old address in adb's list does not appear every time; the unit tests cover it)
