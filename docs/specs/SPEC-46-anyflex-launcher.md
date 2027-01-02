# SPEC-46: AnyFlex, a launcher for the Flex display

Status: Implemented (2026-12-28), not yet in a release; the block on a real phone is pending. Plan: `docs/superpowers/plans/2026-12-28-spec46-anyflex.md`. QUEUE item 19e.

## 1. Problem

**Start Flex** makes a virtual display and leaves it to Android to put a home screen on it. On some phones nothing comes and the window stays grey. Seen on a real phone (Android 16) with a launcher from a store as its default: that launcher offers no home for a second display, and the package the system names as its replacement is not installed. An app opened from the Phone tab works, because AnyLeap starts it on the display itself.

Where the phone maker's launcher does appear there, it can leave the phone's own home screen with small icons afterwards.

## 2. Goal

Flex opens on **AnyFlex**, a launcher of our own inside the Companion. It exists only on the Flex display and only while Flex runs. The phone's launcher and its settings stay as they are.

**First version:** app list, search, favourites.
**Later, own steps:** a taskbar with open apps, wallpaper and layout, moving a running app from the phone to Flex and back.

## 3. Design

- AnyFlex is an ordinary activity of the Companion, not a home app: it never appears in Android's choice of a default launcher and has no icon of its own.
- AnyLeap starts it on the Flex display as soon as the display exists, with `adb` today and through the phone helper (SPEC-45) later. It is not open to other apps: `exported="true"` with the permission `INJECT_EVENTS`, which the shell holds and which cannot be granted to an app (`exported="false"` would keep the shell out too).
- The display is made without the system's own decorations. With them, the Home key puts the system's home above AnyFlex and nothing brings AnyFlex back. The taskbar switch is for the phone's own home only; it shows with both homes, because Flex falls back to the phone's own home.
- It is the lowest thing on that display. Back on AnyFlex itself clears the search and never closes it. When an app there closes, AnyFlex is seen again, not grey.
- A tap starts the app on the same display. An app opened from the Phone tab still opens directly, above AnyFlex. An app that is already open on the phone moves to Flex and is made anew there; what it had not saved can be lost.
- It lays itself out by the window's size and density, and works with mouse, wheel, touch and keyboard: typing searches, also after the arrow keys moved into the list; Enter opens. It takes the keys itself and has no text field, so no soft keyboard opens on the phone's own screen. Without a keyboard, by touch only, there is no typing in the first version.
- It does not show among the phone's recent apps and leaves the Companion's own screen as it is.
- The end of Flex ends AnyFlex. Favourites and order are kept on the phone and are the same for every PC.
- The list holds apps with a launcher entry, as the Companion already reads them. No new permission, and nothing about it is sent to a PC.

### Look
Chosen from three clickable mockups on 2026-12-27: the **desktop**.

- The home shows the clock, the date and the favourites, nothing else.
- A bar at the bottom holds **All apps** and the search field. **All apps** opens a sheet over the home with every app from A to Z; Escape, a click beside it or the button closes it.
- Typing anywhere searches; the results show in the same sheet, and Enter opens the first.
- A star on an app adds it to the favourites or takes it out.
- In a narrow window the **All apps** button keeps its icon only, and its name stays for screen readers. In a wide one the sheet stays in the middle instead of filling the window.
- Colours are the Companion's (Ink & Gold); icons and names are those of the phone's apps.
- The bar is where the later taskbar goes.

### When AnyFlex cannot open
| Case | What the window shows |
|---|---|
| No Companion, or one too old | The apps to choose from, listed by the PC, and a hint about the Companion |
| The display was made but refuses apps | The reason in plain words, and **Mirror** as the way on |
| The phone makes no virtual display, or has Android below 10 | The same, before a window opens |

A grey window without a word must not happen in any of them.

## 4. Limits

AnyFlex fills an empty display. It does not make Flex possible on a phone that refuses the display or refuses to start apps on it; neither does the helper, since it asks Android in the same way.

## 5. To be proven first (emulator, throwaway)

1. A shell start reaches the activity on the virtual display although other apps cannot start it.
2. An app started from AnyFlex stays on the Flex display, also one that is already open on the phone.
3. After that app closes, AnyFlex is in front again.
4. Size and density follow the window without a restart that loses the search.
5. The phone's own launcher, its size and its density are unchanged after Flex, also with the taskbar switch (`hideVirtualTaskbar`) on and off.
6. Sleep and wake of the phone during Flex, and closing Flex while an app is in front.

Then the same on the real phone.

### Result so far (2026-12-28, emulator, Android 16; paused)

| Point | Result |
|---|---|
| 1 shell only | passed |
| 2 apps stay on Flex | passed, 20 of 20 |
| 3 AnyFlex is back after an app closed, was stopped or crashed | passed |
| 4 size and density | passed, the search is kept |
| 5 the phone afterwards | passed; AnyLeap's own cleanup was not run in this test |
| 6 sleep, wake, end | passed; the emulator does not lock the display, so a phone must show it |
| Keyboard and mouse | open: the soft keyboard came up on the phone's screen, and typing after the arrow keys was lost. Wheel and click untested |
| A default launcher without a second home (the case of §1) | not run |

On a real phone (Android 16, a store launcher as default, 2026-12-28): the shell start works; without decorations the display is empty before and AnyFlex stays after Home, Back and a closed app; keys taken without a text field reach the search after the arrow keys, and no soft keyboard opens; the wheel works. With decorations the Home key covers AnyFlex, as on the emulator. Two displays at once need an instance each: `singleTask` moved the only one and left the first display empty, the default launch mode with a multiple-task start did not. Sleep and lock are left for the first build.

The first picture came 1.2 to 1.7 s after the start command. Until then the window is empty, so it needs a word of its own. An empty display can be told from outside: no task is listed for it.

### Found while building

- The component check uses `adb -s <serial> shell cmd package query-activities --brief -n dev.anyleap.companion/.ui.flex.FlexActivity`, bounded to 2 s. On Android 16 a present component prints `1 activities found:` and the component on a line of its own; absent prints `No activities found`. A line with the component means present; no activities or "does not exist" means absent; an empty or unclear answer is unknown. Present adds `--no-vd-system-decorations` once; absent, unknown, Phone's own home or no answer keeps today's arguments.
- `am start --display <id> -f 0x18000000 -n dev.anyleap.companion/.ui.flex.FlexActivity` runs when scrcpy announces the display, once per session and display id, off the event loop. A restarted session has fresh state and starts AnyFlex again. An app opened from the Phone tab waits up to 3 s for that start; when it opens, the notice becomes Ready so a message does not stay.
- After the announcement the PC looks at `dumpsys activity activities` 3 s and 8 s later. The output has `Display #N (activities from top to bottom):` headings and `* Task{...}` lines. A task under the display (AnyFlex or the phone's own home) means no message; otherwise the window shows why AnyFlex is not there, with **Choose an app**, **Get the Companion** when the Companion is missing or old, and **Use Mirror instead** when the phone refused the start. The opening word sits in the title bar next to the serial; the reason is a strip in normal flow above the viewport, with a **Dismiss** button. A non-embedded Flex window (scrcpy's own window) gets the same reason in one sentence through the existing `mirror-notice` event instead. With the component absent the window starts quiet (no opening word) and only a later look may say the Companion is missing.
- **Phone's own home** keeps the old scrcpy arguments. **Use Mirror instead** switches the chosen mode to Mirror first, so the new session gets the mirror preset and `flexDisplay` off.

## 6. Decisions

- Name **AnyFlex**, opened only for Flex: decided 2026-12-27.
- The look is the **desktop** (§3): decided 2026-12-27.
- Built for v2: decided 2026-12-28. The taskbar switch shows with both homes (with AnyFlex its hint says it is used when Flex opens on the phone's own home); the phone's own home stays available as a setting of Flex, with AnyFlex as the default.

## 7. Lock, Home and portrait-only apps

Measured on a real phone with Android 16.

### Keep Flex on

- The Flex display has its own power group. After the phone's Power button Android powers that group off, and a wake brings back only the phone's own group; only a new session brings the Flex display back.
- **Keep Flex on when the phone is locked** (`keepFlexOn`, default on, also for older settings files) adds `--keep-active` to Flex sessions only. The phone's screen can be off; anyone at this PC can go on using the open Flex window; it uses more battery.
- When the display reads `state OFF` twice while the phone is awake and unlocked (setting off, older Android), the session restarts in place: once per wake, with the existing back-off. A display that stays on for 30 s ends the back-off.
- A still picture gives no frames, so a display kept on is not restarted for `0 fps` after a lock: only when every reading since the lock said `state ON`, one of them taken while the phone was locked. Any reading that was OFF, unreadable or missing keeps the restart.

### Home

- On a Flex display whose home is AnyFlex, the control bar's Home looks for AnyFlex's task under `Display #N` and runs `am task focus <id>`; with none there it starts AnyFlex as at the beginning. It never starts a second instance beside one that exists, and never takes another display's.
- When the tasks cannot be read, or the focus or start fails, the Home key is sent as before. Every other case sends the key as before.

### Portrait-only apps

- An app that asks for portrait gets a narrow column on a wide Flex display. Started in multi-window mode (`--windowingMode 6`) in a new task, it filled the whole display; modes 1 and 5 did not.
- Only an app whose launch activity declares portrait, sensorPortrait, reversePortrait or userPortrait is started that way, from the Phone tab on a Flex display and from AnyFlex (bundle key `android.activity.windowingMode`). A refused start is tried once more as before. Other apps are started as before. An app that is already running keeps its task.
- Still to be shown on a phone: that Android accepts the bundle key from a normal app.

## 8. Wallpaper

Status: Implemented on branch `feat/v2-anyflex-wallpaper`, not yet built or tested on a device.

- **Separate picture:** AnyFlex can show a picture picked by the user, independent of the phone's own wallpaper. Without one, it keeps the Ink & Gold radial gradient.
- **Picker without permissions:** chosen through Android's system photo picker (`PickVisualMedia`, images only). The Companion sees only the picked picture and requests no storage permission.
- **Private copy, stripped metadata:** the Companion saves its own JPEG copy (`flex-wallpaper.jpg`) and settings (`flex-wallpaper.json`) in app-private storage (`filesDir`). The picture is decoded upright (EXIF orientation applied), scaled so its long side is at most 2560 px (never upscaled; zero/negative/oversized dimensions rejected; animated formats decoded as a single frame; transparent images and HDR gainmaps flattened onto Ink 950 `#12141F`), and freshly encoded from raw pixels so location, camera, and other metadata are gone. It stays if the original is deleted, is excluded from backups by the app's existing backup/data-extraction rules, is never sent to a PC, and is never logged.
- **Atomic writes and recovery:** new copies are written to `flex-wallpaper.jpg.tmp`, synced, and moved into place only after `flex-wallpaper.json.tmp` is also ready and synced. A broken file, oversized file, or full storage keeps the previous wallpaper and removes temp files. Leftover `.tmp` files from a process killed mid-copy are cleaned on the next startup.
- **Layout and memory:** drawn edge-to-edge with `ContentScale.Crop` centered from the middle, never stretched, and laid out again when the Flex window changes size. A shared bounded LRU cache (`WallpaperBitmapCache`) keyed by `(revision, decodedWidth, decodedHeight)` decodes only the pixels needed to cover the window (never the full original) and shares one decoded bitmap between two Flex displays of the same size.
- **Dim and readable labels:** a **Dim** slider runs from 0 % to 70 %, starting at 35 %. When a wallpaper is active and the 90th-percentile luminance of its visible center crop after dimming leaves `InkGold.TEXT` below 4.5:1 WCAG contrast (for example on a white picture at low dim), a dark rounded shade (`InkGold.INK_950` at 78 % alpha) sits behind home app names, the clock/date block, the empty hint, and visible star buttons. The **All apps** sheet already has an opaque surface and needs no extra shade.
- **Back to default:** deletes `flex-wallpaper.jpg`, resets dim to 35 %, increments the revision so caches drop the old bitmap, and shows the default gradient across all open Flex displays.
- **Where it is set:** in the Companion's **Settings → AnyFlex** page (with live preview, **Choose picture** / **Change picture**, **Back to default**, **Dim**, and the phone's Flex support line) and from a **Wallpaper** button in AnyFlex's own bottom dock. If the photo picker cannot open on the Flex display, that entry tells the user to pick it in AnyLeap Settings on the phone.
