# SPEC-45 step 5: control through the phone helper

Phone code behind `BuildConfig.HELPER`. Protocol 14. Server facts are read from the source of the bundled 5.0.1. Mirror over `adb` is not touched.

## 1. Path of one input

window → Tauri `screen_input` → the PC's half of the mirror stream → Rust core on the phone → `on_screen_input(request, input)` → Companion (checks) → one typed line on the helper's connection → helper (holds what is down, writes the server's bytes) → server's control socket.

- **Never behind the picture:** pictures go phone→PC. Input goes the other way, on the half of that stream which carries only the 8-byte receipts: `[u64: bit 63 | length ≤ 32 KiB][JSON]` between them. The PC writes input at once (receipts keep their 100 ms pause), at a priority above control frames and files. The phone reads it beside the picture writer and only queues it (512 lines; full: the session ends, which lifts).
- Input belongs to the request of its stream. Another PC, an old session or a camera stream reach nothing.
- **The server's format is written in the helper**, not in the app: only the helper outlives every cause in §4 and holds the socket. It is the same package; the app sends it checked words, never bytes.

## 2. Messages (`ScreenInput`, PC → phone)

`x y w h`: a point on a picture of size w×h; 16 ≤ w,h ≤ 4096, 0 ≤ x < w, 0 ≤ y < h.

| kind | fields and limits | server |
|---|---|---|
| `touch` | finger 0–9, down/move/up, x y w h, pressure 0–1000 | touch |
| `mouse` | hover/down/move/up, button primary/secondary/tertiary, buttons 0–7, x y w h | touch, mouse pointer |
| `wheel` | x y w h, dx dy −16…16, buttons 0–7 | scroll |
| `back` | down/up: the right click | back, or wakes a dark screen |
| `key` | down/up, code from a fixed list, repeat 0–999, meta of Shift/Ctrl/Alt/Meta/lock bits | keycode |
| `text` | 1–4000 bytes of UTF-8, no NUL | text or paste |
| `panel` | notifications / rotate | expand, rotate |
| `screen` | on: bool (§5) | display power |
| `lift` | — | releases |
| `held` | — (the window's beat) | — |
| anything else | counted, dropped | — |

- **Key list:** Home, Back, Recents, 0–9, A–Z, arrows, page/start/end, Tab, Space, Enter, Del, Forward Del, Escape, Insert, punctuation, numpad, F1–F12, volume and mute, Power, Screenshot. Not Sleep or Wakeup.
- Never written to the server: app start, file scan, virtual devices, resize, camera words.
- **Rate:** 1000 a second (burst 500); `text` 20; `panel` and `screen` 5. A release (`up`, `lift`, `held`) is never rate-limited; a release that fails a range check lifts everything instead.

## 3. Permission and session

- `PairedPc.mayControl`: missing in the file = false; a new pairing clears it; not in the pairing form. Switch **May control this phone** on the PC's page, only in builds with the helper.
- With it: the session opens without a question (`Asked(allowed)`), with the notice "Controlled by NAME" and **Stop**. A notice that cannot be shown: refused. Stop and retries as today.
- Without it: step 4. The answer says which: mime `video/h264;control` or `video/h264`. The PC sends input only in the first case; the phone checks the stored permission and that the session began with control, **at every message**.
- Switching it off ends that PC's controlling session at once, like Stop. Switching it on changes nothing in a running view-only session.
- `PhoneMsg::Control { allowed, helper }` to PCs of 14 or newer, after `Welcome` and on change, only from builds with the helper. It is for the card; the answer to the request is what counts.

## 4. What holds fingers and keys, and who lifts them

The helper's `InputWriter` (pure, time passed in) keeps fingers and mouse buttons with their last point, keys down, a dark display and a saved clipboard. A release for something not down is dropped.

**Lift** = per pointer *cancel*, then *up* (cancel alone leaves it in the server's list; up alone would be a tap on whatever is under it); per key *up*.

| Cause | Trigger |
|---|---|
| Window loses focus or is hidden, pointer capture lost | `lift` from the window |
| Window closed; Stop; permission off; unpair; link loss noticed; Turn off; a new mirror | the helper's connection closes or the run ends |
| Window hangs; link stalls; a release is lost | 2 s without a line while something is down (window sends `held` every 500 ms) |
| Companion killed or updated | the connection closes |
| Phone turned | new picture size at the helper |

- **End of a run:** lift, restore, half-close the control output, wait up to 500 ms for the server to exit (it handles all it was sent before it sees the end), then kill it. Today it is killed first.
- **Turn:** the server ignores a position of another size, and an ignored *up* would leave the finger in every later event. So the server now sends its size (`send_stream_meta=true`); the helper takes those packets and the codec header out of the video (the app gets the same bytes as today), lifts with the new size at once, and drops positions of the old one.
- A helper or server killed outright lifts nothing.

**Text.** Printable ASCII, tab and newline only: injected, 300 characters a message. Anything else: clipboard. `GET`, then `SET+paste` with a number; the old text is what arrives before that number's acknowledgement (nothing arrives: it cannot be read, and stays replaced). Restored 500 ms after the last paste, or at the end. Pastes at least 150 ms apart. Text and keys are in no log.

## 5. PC

**Window:** asks as today; `live` names the way. With control: touch (≤10), mouse with hover, wheel; right = Back, middle = Home, side buttons = Recents, Notifications; Shift+click passes the real button; Ctrl+drag pinches; letters and space go as keys (games), other characters and input-method text as `text`; other keys with their modifiers; Ctrl+V sends the PC's clipboard text; Right Ctrl + B H S P O N R ↑ ↓ as over `adb`.

**Bar** (the user's control-bar settings): Back, Home, Recents, volume, Power, **Turn phone screen off** (turned on again at every end), Rotate, Screenshot (saved on the phone); More: Notifications, Do Not Disturb.

**Choice of way**, one pure function in `deviceOffers.ts`, used by the card, the phone list and the palette:

| Reached by | Phone says | Mirror goes | Card says |
|---|---|---|---|
| `adb` | anything | `adb` | — |
| link, question open, or no link | | not offered over the link (a saved phone keeps "connect") | |
| link, below 12 | | — | update the Companion |
| link, no `Control` (12–13, or no helper in the build) | | Show screen | — |
| link | allowed, helper ready | **Mirror**, this way | — |
| link | not allowed, helper ready | Show screen | turn on **May control this phone** |
| link | allowed, helper not running | Show screen | the phone helper is not running |
| link | neither | Show screen | both |

## 6. Mirror over `adb` does, this does not

Sound · recording on the PC · phone clipboard to the PC · pasting images · dropping a file or app on the window · the Mirror settings (size, bit rate, codec, stay awake, show touches, full screen, screen off at start) · scroll speed and paged scrolling (one notch is Android's own) · physical-keyboard mode · a modifier held alone · a tilt gesture · End call · the window embedded in the main one and its floating bar.

## 7. Tests (failing first; here only `cargo fmt`, `tsc`, Vitest run)

JVM: every row of §4 with a finger and a key down; permission off before, during, between two messages; each kind below, at and above its limits; rate; releases past a full rate; two PCs; Stop and its retry; turn during a drag; line round trip; server bytes per kind; text typed, pasted, clipboard unreadable, restore; `mayControl` stored, cleared. Rust: frames between receipts, too long, unknown kind; answer mime; `Control` to 13 and 14. Vitest: pointer, wheel, key and focus mapping; the beat; view-only sends nothing; every row of §5.

**Only a device can show:** cancel-then-up as a lift; that the paste has happened before the restore; the display coming back; size packets on a turn; lock screen with a finger and the PIN.
