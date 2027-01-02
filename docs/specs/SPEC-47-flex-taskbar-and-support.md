# SPEC-47: Flex taskbar, phone load, and whether a phone supports Flex

Status: §2 (taskbar), §3 (phone load), and §4 (whether a phone supports Flex) implemented, not yet in a release; device checks for All apps (`KEYCODE_MENU`), Android 10–15, load cost over a minute, and panel resize on a real phone remain pending. QUEUE item 19f. Builds on SPEC-46.

## 1. Problem

- With AnyFlex the Flex display has no Android taskbar. An app that was opened disappears behind the next one: nothing lists the open apps, switches between them or closes them.
- Nobody sees what Flex costs the phone, or which app costs it.
- Whether a phone can do Flex shows only after a try. Neither the Companion nor the PC knows it before.

## 2. Taskbar

A bar below the picture in the Flex window on the PC. It is part of the window, not of the phone's picture: an app covers AnyFlex, and the picture's native window covers anything drawn above it.

From left to right: **Home**, **All apps**, the open apps, **Flex load** (§3).

| Action | Result |
|---|---|
| Click an app | It comes to the front on the Flex display |
| × or middle click | The app closes there |
| Home | AnyFlex |
| All apps | AnyFlex with its list of all apps open |

- The app in front is marked. With more than four apps, or in a narrow window, only the icons show, and × only on the app in front; the row scrolls. The name stays as tooltip and for screen readers. Every button works with the keyboard.
- Listed is what has a task on **this** Flex display, in the order opened. AnyFlex itself and the phone's own display are never listed. No apps: "No apps open".
- Closing removes the task, as a swipe in the phone's recent apps does. It is not a forced stop: notifications, music or downloads of that app may go on, and unsaved input can be lost. No question before it.
- When the app in front closes, the one below it or AnyFlex shows.
- An app that refuses or a phone that does not answer: the entry stays, and the message strip says why. An entry is never taken away before the phone confirms it.
- App windows and Mirror have no taskbar. With **Phone's own home** the bar shows too; Home then does what it does today, and All apps opens the Phone tab's list.
- Setting **Show taskbar**, on by default, in Settings > Phone > Flex only, not on the Devices page too.

### Commands (over `adb` first, the phone helper of SPEC-45 later)
- List: `dumpsys activity activities`, section `Display #N`: the task id from the `Task{` line, the package from the task's own `* Hist` line. The name on the `Task{` line is the affinity and is often another one (measured: 7 of 14 tasks). `ResumedActivity` lines are not used: inside one display's section they can name an app of another. Flex already reads this dump for its orientation; one read serves both.
- Switch: `am task focus <task>`. **Proven on a real phone (Android 16): switched right in 9 of 9 tries, without second copies.**
- Close: `am stack remove <task>`. **Proven on a real phone (Android 16): closes the app in front, one behind, and the last one; the next app or AnyFlex shows; the phone's own display is untouched. It answers success also for a task that is gone, so only reading the list again counts.** Android 10 to 15 to be checked. The command takes the id of a root task ("stack"); it is the listed task id only when that task stands directly on the display, so only such tasks can be closed.
- All apps: bring AnyFlex to the front the way Home does, verify from a fresh read that AnyFlex is in front, then send `input -d <display> keyevent 82` (`KEYCODE_MENU`) to this session's display. AnyFlex opens its app list on Menu and never closes it with that key. If AnyFlex does not come to the front, no key is sent. With **Phone's own home**, the button opens the Phone tab's list. **Unproven on a real phone.**
- Before a close the task is read again: it is removed only if it is still on this display and still the same package.
- An app already open on the phone moves to Flex when it is opened there (proven on Android 16).
- Every command names the session, not only the phone. The control bar's keys get the same: today they take the first session of the phone.
- Opening an app while Flex restarts waits for the restart instead of opening a window of its own.

## 3. Phone load

The button in the bar shows processor and memory of Flex. It opens a panel **beside** the picture.

The Flex display follows the size of its picture, so a smaller picture would make every app lay itself out again, and could turn a portrait-only app. Therefore the window grows to the right by the width of the panel and the picture keeps its size; closing the panel takes the width back. In a narrow window that cannot grow, the panel stands below the picture. Only where the screen has no room (maximised, full width) the picture gives way, once on opening and once on closing. A window that was moved or resized meanwhile keeps its new place.

- **Processor** and **Memory** of the whole phone, each as one bar: apps in Flex, AnyLeap (picture to the PC, AnyFlex), rest of the phone, free.
- A table: each app in Flex with processor, memory and ×; AnyLeap as one line.
- Battery level and current, temperature with Android's own word for it. The current is read as microamps, the kernel's documented unit; a value that cannot be in that unit shows "–" and is never converted by guess.
- Under 1 GB or 12 % of free memory, whichever is less, the button turns to the warning colour and the panel names the app that uses the most. Nothing closes by itself.

### Honest numbers
- Processor is the share of all cores, from two readings of `/proc/stat` and `/proc/<pid>/stat`. Memory of an app is its PSS (`dumpsys meminfo`), so shared memory does not count twice.
- Two open windows of one app share one row of numbers.
- The mirror server is found by its command line (`com.genymobile.scrcpy.Server`), filtered on the phone; other processes' arguments are not read.
- An app is counted by its processes. That means the processes of its user id plus its isolated ones (user `u0_i…`, whose name starts with the package; seen on the measured phone). Apps that share a system user id are counted by the process named in the task's `ProcessRecord`, not by that user id.
- Work that Android does for Flex (composing the picture, video encoding outside our process) counts as rest of the phone. The panel says so in one line.
- Not shown, because no source was found on the measured phone: graphics load, and battery per app.
- A value that cannot be read shows "–", never 0.

### Cost of measuring (measured: 0.3 s for one processor reading, 0.4 s for the memory of one app)
- Panel closed: every 15 s, only while the window can be seen. Panel open: processor every 3 s, memory every 15 s, one app after the other. Minimised, hidden or phone locked (or its state unknown): none; the reading starts again by itself.
- One reading at a time; a slow phone is asked less often, not more.
- Values stay in memory. They are not stored, logged or sent anywhere.

## 4. Does this phone support Flex?

Android tells it to any app without a permission: the feature `android.software.activities_on_secondary_displays`, and Android 10 or newer. Without that feature Android itself refuses activities on any second display (`ActivityTaskManagerService`, `mSupportsMultiDisplay`). A real phone (Android 16) declares it.

| State | When | Shown |
|---|---|---|
| Works | AnyFlex was in front on a Flex display on this phone since its last system update | "Flex works on this phone" |
| Supported | The feature is there and Android is new enough, not tried yet | "Flex should work on this phone" |
| Not supported | One of the two is missing | The reason, and Mirror as the way on |
| Unknown | No answer, or an older Companion | Nothing, as today |

- "Supported" is Android's word, not a promise: a phone can declare it and still show nothing. That is why **Works** is a state of its own.
- The Companion finds it out, shows it with the phone's details, and sends it to the PC in the Overview as an optional field. Older versions on either side ignore it: no message type refuses unknown fields, and a missing one reads as Unknown. A test pins both. Only the state and the reason are sent.
- Without the Companion the PC asks over `adb` (`pm has-feature`, `ro.build.version.sdk`).
- On the PC it shows on the Flex card of the Devices page and in the Phone tab's overview. **Not supported** does not lock Flex: the card says why and keeps **Try anyway**.

## 5. Proven on a real phone (Android 16) and still to check

1. **Proven (Android 16):** `am stack remove <task>` closes the app in front, one behind, and the last one; the next app or AnyFlex shows; the phone's own display is untouched. Because it also answers success for a task that is gone, only reading the list again counts.
2. **Still to check:** Android 10 to 15, and an app with two tasks.
3. **Proven (Android 16):** `am task focus <task>` switched right in 9 of 9 tries without second copies. An app already open on the phone moves to Flex when opened there.
4. **Still to check:** **All apps** (`KEYCODE_MENU` after confirming AnyFlex is in front), readings with the panel open for a minute (cost to the phone), and panel opened/closed with a portrait-only app in front in a window with room and maximised.

## 6. Decisions

- Taskbar and load in v2, look as in the mockup: decided 2026-12-28.
- Support is found out by the Companion and sent to the PC: decided 2026-12-28.
- Proposed: the bar is on by default; it shows with the phone's own home too; **Try anyway** stays on phones without support.

## 7. Order

1. Proof of §5. 2. Support state (§4), independent of the rest. 3. Taskbar with sessions named in every command. 4. Phone load.
