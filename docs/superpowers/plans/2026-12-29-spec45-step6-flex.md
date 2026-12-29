# SPEC-45 step 6: Flex through the phone helper

Phone code behind `BuildConfig.HELPER`. Protocol stays 14. Flex over `adb` is not changed. Server facts are from the 5.0.1 source (Apache-2.0); none is tried on a device.

## 1. Messages and limits

**Phone → PC:** `Control` gets `flex: bool` (absent = false). Without it the PC offers and sends nothing below.

**PC → phone**

| Message | Fields and limits | Answer |
|---|---|---|
| `FromPc::Flex` (opens the video stream) | `session` u32, not 0; `width`, `height` 320..4096; `density` 0 or 72..640; `fps` 1..60; `bit_rate` 500k..20M; `codec` `h264`; `home` `anyflex`/`phone`; `taskbar`, `keep_on`, `restore_launcher` bool; `retry` | as `Mirror`, plus `NotAllowed` |
| `FromPc::FlexDo` | `session`; `home`, or `open { package }` (`[A-Za-z0-9_.]{1,255}`, in the phone's launcher list) | done, `Gone`, `NotAllowed`, `Failed` |
| `FromPc::FlexEnd` | `session` | done; another number ends nothing |
| `ScreenInput::Resize` (on the Flex stream) | `width`, `height` 320..4096; at most 10 a second | none |

The core checks the start head (as `check_screen`), the Companion checks again, the helper's parser a third time.

**Companion → helper:** `FLEX <session> <w> <h> <dpi> <fps> <bit_rate> h264 <anyflex|phone> <taskbar> <keep_on> <restore>` → `OK` or `NO`, then packets; on that connection `KEY`, the input lines and `R <w> <h>`. Commands are a connection each: `FLEXDO <session> HOME`, `FLEXDO <session> APP <component> <fill>` → `OK`, `GONE`, `NO`. The Companion resolves the component from its launcher list; the helper checks its characters and passes it as one argument to `am`.

## 2. One connection, two kinds; the display number

One connection carries one server: the phone's screen (`MIRROR`) or one Flex (`FLEX`). `MirrorHost` holds one run of each kind; a new one replaces only its own kind.

The server is started with `new_display=WxH[/dpi] flex_display=true`, `vd_system_decorations=false` (AnyFlex, or `taskbar` off), `keep_active=true` (if `keep_on`), the rest as for the mirror, but `log_level=info` with stdout piped. The helper reads the line `New display: WxH/dpi (id=N)`, keeps draining the pipe, and answers `OK` only with that line in time. Nothing of the output is logged, and nothing is kept past that line. The number stays in the helper's run, under the session: no command takes it, and neither the Companion nor a PC is told it. Input, app start and resize (message 21, two u16) go to that server or that number only.

**Mirror and Flex at once:** yes, two servers. If the phone gives no second encoder, the second one is refused and says so; the first goes on. **One Flex per phone:** another PC gets `Busy`; the same PC starting again replaces its own. Two writers share the phone's clipboard: a paste in both within 500 ms can leave the pasted text there (known limit).

## 3. The window

A window `flex-<device>`, built on `ScreenWindow`'s session, decoder and input hook, with today's Flex window frame: the title bar (minimise, maximise, close) and the bar on the right side. It is a canvas instead of scrcpy's child window. Under the picture row is the place of J's taskbar, empty now; the picture area is measured by itself, so what stands there later is not part of it. **Full screen:** the title bar's maximise button (and double click) as today, Right Ctrl+F for the whole monitor, and the setting **Start in fullscreen**. The picture area, in device pixels, scaled to the Flex setting's maximum size and the limits, goes out as `Resize` (150 ms after the last change). On the PC, `Screens` keys sessions by window label, so mirror and Flex run side by side.

Buttons and their Right Ctrl shortcuts: Back, Home, volume, Do Not Disturb, portrait/landscape (the window swaps its sides). Settings come from the Flex mode as over `adb`.

**Phone tab:** `phone_open_app` for a phone with no `adb` that can do Flex this way sends `FlexDo open` to the running window ("Opened in Flex"). With none, it opens the window, waits for the picture and sends it then. A refused or failed start is the command's error, and the app is dropped: no later start opens it. AnyFlex's own taps need no command.

## 4. What `adb` does for Flex today, and here

| Today | Here |
|---|---|
| AnyFlex start after the display is announced | helper: `am start --display N -f 0x18000000 -n …FlexActivity`, once per server |
| Home: focus AnyFlex, never a second one | helper: the same plan from `dumpsys activity activities`; with the phone's home, key Home to this display |
| App open, portrait apps fill | helper: `am start --display N [--windowingMode 6]`, refused fill retried plain |
| Keep on while locked | `keep_active`: the server reports activity on its display. Nothing is stored on the phone, nothing to put back, no wake, no unlock |
| Orientation follow, self-heal | the PC's own `OrientationTracker` of `flex_orientation.rs`, unchanged: every 3 s, a manual swap pauses it 10 s. Its rotation is read from the picture: portrait/landscape unlike the last size asked for. It has no top app here, so the way back is the next turn. Its restart is a new start of the session |
| Density | in the server's argument; nothing on the phone's own display is changed, so no `wm density/size reset` (it would drop the user's own) |
| Black picture: display off after unlock | helper, as `flex_watch.rs`: every 3 s `dumpsys display` and power state; off twice while awake and unlocked → a new server on the same stream, AnyFlex again. Once per wake and never twice in 10 s; held input is lifted first. As over `adb`, the apps that were open are closed with the display and not opened again (known limit) |
| Black picture: encoder stalled after wake; dropped picture on a still screen | reset video by the helper when awake and unlocked again, and `KEY` as for the mirror |
| Black picture: encoder refuses a tiny size; turn during a resize | limits of §1; the follow rule leaves no lasting mismatch |
| Launcher clean-up (`restore_launcher`) | helper, at every end of the run (not for the new server after a dark display, not when replaced by a new Flex): resolve home, `am force-stop`, Home key on display 0, only awake and unlocked, else when next so while the helper lives. As over `adb` |

## 5. Permission and ends

**May control this phone** is checked at the start, at every `FlexDo` and at every input line. Off, **Stop** (own notification, names the PC), unpairing and **Turn off** end the Flex at once. A second `Session` instance for Flex (same rules: 60 s for a lost link, refusals after Stop). Partial wake and Wi-Fi locks only, never the screen lock. A broken link or an ended Companion closes the helper connection; the helper ends the server and does the clean-up, so neither needs to be there for it. A helper that is killed cleans nothing; the display dies with its server.

Flex input has its own list: touch, mouse, wheel, keys, text, lift, resize. Not Home/Power/Recents/Screenshot keys, not `Panel`, not `Screen`; `Back` is sent as the Back key, not the server's "back or screen on", which would wake the phone.

## 6. The Devices page

One function `flexWay`, a test per row: `adb` reaches it → `adb`; linked, `flex`, allowed, helper → this way; linked, `flex`, not allowed and/or no helper → the card names what is missing; no `flex` field (older or no helper), link question, or offline → as today. Cards, list, command palette and "Needs debugging" follow it.

**`FlexControl` (draft J):** no second implementation now. The new PC module offers `home(device)` and `open(device, package)` returning `FlexError`, which J's implementation wraps; the `flex_*` commands stay as they are and this window has no taskbar.

## 7. What this cannot, unlike Flex over `adb`

Sound; recording; screenshot, Power, Recents, notifications, turning the phone's screen off (button and at start), End call (all of these follow-ups move to SPEC-45 "Not yet"), scroll speed and paged scrolling; taskbar, list/switch/close, load; H.265/AV1, above 20 Mbit/s, 60 fps; the window inside the main window and the floating bar; show touches, stay awake while plugged, physical keyboard mode; phone clipboard to the PC, image paste, file and APK drop; the "why AnyFlex is not there" strip; apps reopened after a dark display. **State** of §4.6 is not sent to the PC: the phone watches itself; J adds it with its readings.

## 8. Tests (written first, run by the coordinator)

Rust: each field below, at, above; the package with shell characters; old PC and old phone both ways; `flex` default. JVM: line parsers; server arguments; display line, none, late; a new server after a dark display (AnyFlex only, no app started, 10 s, lifted first); output not kept; each end with "server gone, clean-up run or deferred"; locked phone (no wake, no unlock, no Home); wrong session number; unlisted app; permission off before, during, between; two PCs; mirror beside Flex; resize around a turn. Vitest: every row of §6; size clamp; tracker fed from picture sizes; Open app with and without Flex, refused; full screen; what the window shows and sends.
