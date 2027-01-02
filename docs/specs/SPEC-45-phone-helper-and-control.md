# SPEC-45: Phone helper, and mirror with control without a PC's `adb`

Status: Approved (2026-12-27). Build steps 2 to 6 are built behind a flag. Step 2 passed on an emulator; steps 3 to 6 were not tried on an emulator or a phone, and none of them on a real phone (see Found while building). In v2 (QUEUE item 19, first part). Builds on SPEC-43.

## 1. Problem

Without `adb` on the PC, the phone's screen can only be looked at (SPEC-43). Touching it, hearing all of its sound and opening apps in a window of their own (Flex) need rights Android gives to its `shell` user, not to an ordinary app.

## 2. Goal

The phone starts a small helper with those rights by itself, after one setup **on the phone**. A PC that is paired with the Companion can then show and control the phone. The PC needs no `adb`, no cable and no Wireless Debugging address.

**This spec:** the helper, its setup and return, mirror with touch, mouse, wheel, keys and text.
**Also on this helper, in v2:** Flex (§4.6), then its taskbar (SPEC-47), then phone sound to the PC (also for **Show screen**). v2 is not released before Flex and the taskbar run without a PC's `adb` (decided 2026-12-28).
**Not here:** PC sound to the phone and the output device; they need no helper and get their own specs.

What exists stays: mirror, Flex and sound over `adb`, and **Show screen**, work as in 1.4.0 and SPEC-43.

## 3. What is known

### 3.1 Measured on a real phone (Android 16, 2026-12-27)

| Check | Result |
|---|---|
| Process started detached from `adb` | goes on; its parent is `init`, its control group is still that of `adbd` |
| Wi-Fi off for 10 s and on, USB debugging on | **the process survived**; `adbd` kept running |
| Wireless Debugging after that | switched off by Android; still off 6 s after Wi-Fi was back, when the user turned it on. The port was a new one |
| Bundled mirror server, started detached | picture, sound and control sockets open; stopped when they closed |
| Virtual display from the same server | created and removed; size and density of the main screen unchanged |
| `shell` rights | screen capture, sound capture, input, trusted displays and secure settings are granted |

### 3.2 Measured on an emulator (Android 16, release build that checks keys, 2026-12-27)

A throwaway app, no `adb` from the PC for any of these steps:

| Check | Result |
|---|---|
| Pairing with the device's own Wireless Debugging, code typed into a notification | works; a wrong code and a key that was never paired are refused |
| Helper started by the app | runs as `shell`, goes on after the connection closed |
| Sign-in over loopback from the real app process | works; wrong token, repeated proof, swapped role and silence are refused |
| Wireless Debugging turned on by the app | works without a question on an allowed network. On another one Android asks, and sets the value back to 0 |
| New port | found by mDNS (which also lists dead ports) and by a search on loopback (3.3 s) |
| Wi-Fi off and on, app ended, restart | the helper lived, was found again, and was started again without a tap about 8.5 s after the restart |
| USB debugging switched off | ended `adbd` and the helper at once, although Wireless Debugging was on and its setting stayed 1. Turning Wireless Debugging off and on brought them back |

**The same app on the real phone of §3.1 (Android 16):** pairing with the code typed into the notification, start of the helper, sign-in from the app's process and its four refusals, and the refusal of a key that was never paired all passed. With Wireless Debugging off and the helper ended, one call of the app had both back after about 6 s without a question. After Wi-Fi went off and on with USB debugging on, the same helper answered, and the app turned Wireless Debugging on again. mDNS listed a dead port here too.

### 3.3 Not proven yet

- On the real phone: the return after a restart, USB debugging switched off, and a network not allowed before.
- Wi-Fi coming back while USB debugging is off.
- The phone keeping the Companion's key. This phone forgets a key that has not connected for 7 days (`adb_allowed_connection_time`).
- A touch sent from the PC, real sound, the screen off, and hours of running with the phone maker's battery saver.
- USB debugging off. By Android's source the helper then ends when Wi-Fi drops, because `adbd` stops.

The first point is tested with build step 3.

## 4. Design

```text
PC window ──phone link (QUIC)── Companion ──loopback, both sides prove a token── helper (shell)
  picture <───────────────────────  passes  <──────────────────────────  mirror server: video
  input   ───────────────────────>  checks  ───────────────────────────> mirror server: control
```

### 4.1 Setup, once, on the phone
1. **Control from a PC** in the Companion's settings explains what the helper can do (§5) and asks for agreement.
2. The Companion opens Developer options. The user turns on Wireless Debugging and taps **Pair device with pairing code**.
3. Leaving that dialog makes the code invalid, so the code is typed into a notification of the Companion. Where a phone hides that field, a small window beside Settings takes it.
4. The Companion pairs with the phone's own `adbd`, starts the helper and shows "Ready".

Needs Android 11. On Android 10 the entry says so, and the other ways stay.

### 4.2 The helper returns by itself
- While the helper runs, a restarted Companion connects to it again without `adb`.
- After a phone restart, or when `adbd` ended it, the Companion turns Wireless Debugging on, starts the helper and connects. The setting being 1 does not mean that `adbd` runs: the Companion reads it back, asks every port it finds whether it is `adbd`, and turns Wireless Debugging off and on once if none answers. It needs the right to write secure settings for that, which the helper grants once.
- On a network the user has not allowed, each try would put Android's question on the screen. So it does so only on a Wi-Fi network where the setup worked before (recognised without the location permission, by its router and address range), with growing pauses (2 s to 10 min). It never does so when Developer options are off, when the user has turned Wireless Debugging off by hand, or when **Start by itself** is off.
- It leaves Wireless Debugging as it found it once the helper runs, if USB debugging is on. If USB debugging is off, turning it off would end the helper, so it stays on. The setting says so.
- So that the phone does not forget the key while the helper runs for weeks, the Companion connects to `adbd` once a day if Wireless Debugging is on, or can be turned on by the rules above. A phone away from known Wi-Fi for longer than its limit (7 days by default) needs the setup again; the app says so and does not try in silence.
- USB debugging is never switched by AnyLeap, except by the pause in §7.5. With it on, the helper survives a Wi-Fi change; with it off, it is started again. Moving that switch may itself end the helper, which is then a loss like any other. The setup page tells the user this.

### 4.3 The helper
- A small program inside the Companion's own package, started as `shell`. It starts the bundled mirror server and passes its streams on. The server file is part of the package. The helper writes it to `/data/local/tmp/` under a name of its own, readable and writable by `shell` only, checks it against a hash fixed at build time, starts it and deletes it once the server is up.
- It takes a **fixed list of commands**: start and stop a mirror, input, state, quit, and those of §4.6. Later: sound. **No command takes a shell line**, a path or a free argument.
- The start keeps its `adb` connection open until the helper has said that it is detached; closed too early, no helper started in the emulator.
- It listens on loopback only. Both sides prove that they know a random token made for each start, over fresh random numbers; the token is never sent, and it is not on the command line, where other programs could read it. Three seconds in all to sign in, few places, constant-time comparison.
- Before the Companion sends anything to a port it takes for `adbd`, it checks that the other side really runs as `shell`.
- It ends itself: on **Turn off**, when the Companion is updated or removed, and an hour after the Companion last spoke to it. A helper that starts first ends an older one and deletes server files that a crash left; **Turn off** does the same.

### 4.4 Mirror with control
- The picture goes the way of SPEC-43: same packets, receipts and drop rule. After a dropped picture the PC needs a key frame, also when the screen stands still and the encoder gets nothing new. The helper then sends the server's "reset video" message (present in the bundled 5.0.1), at most once a second. Step 4 measures how long that takes on a still screen.
- The PC sends input as typed messages (touch with up to 10 fingers, mouse, wheel, key, text), never the server's raw bytes. The Companion checks range, rate and size and writes the server's format.
- A broken link lifts all fingers and keys at once.
- Text that the virtual keyboard cannot type is pasted through the phone's clipboard. Its previous content is put back if it can be read.
- The window is the one of SPEC-43 with input added. **Mirror** on the Devices page picks the way by itself: `adb` if it reaches the phone, else the helper, else **Show screen**.
- An older Companion or PC is sent none of the new messages.

### 4.5 Who may control
- Per PC, on the phone: **May control this phone**, off at first (ADR-0012). A PC without it is offered **Show screen**.
- While a PC controls the phone, a notification names it and has **Stop**. After a Stop that PC's own retries are refused, as in SPEC-42 §4.4.
- A locked phone stays locked. The PC sees the lock screen and can type the PIN there like a finger could; AnyLeap neither stores nor skips it.

### 4.6 Flex through the helper

Flex is the same mirror server, started with a display of its own instead of the phone's screen. The window, AnyFlex (SPEC-46) and the settings stay the same; only the way to the phone changes.

| Command | Takes | Does |
|---|---|---|
| Start Flex | width, height, density, frame rate, bit rate, codec, keep on while locked, own home or the phone's | starts the server with a new display; the helper keeps the display's number |
| Resize | width, height | the server's own message |
| Open app | a package name | opens it on this session's display |
| Home | nothing | AnyFlex, or the phone's own home |
| List | nothing | the open apps: task, package, which is in front |
| Switch, Close | a task from the last list | SPEC-47 §2 |
| State | nothing | display on or off, phone awake, locked |
| Load | nothing | the readings of SPEC-47 §3 |

- **A command names the session, never a display or a process.** The helper looks the display up itself, so a PC cannot reach the phone's own screen, another PC's Flex or a task that is not in this Flex.
- Numbers have fixed ranges and choices are fixed words. The one text is the package name: letters, digits, `_` and `.`, at most 255 characters, and only an app the phone lists in its launcher. It is handed over as one argument, never through a shell.
- Close reads the task again first: still on this display, still the same package. The command reports success for a task that is already gone, so the list is read again afterwards and only that counts.
- Answers are parsed on the phone. The PC gets the fields above, never the text of a system dump: that also names apps outside Flex.
- Flex needs the same permission per PC as control (§4.5).
- An app already open on the phone moves to Flex when it is opened there, as over `adb`.
- `adb` stays the first way when it reaches the phone (§7.4). Both ways give the window the same answers, so the taskbar is built once.

## 5. Privacy and security

- The helper has the rights of Android's `shell`: see the screen, hear the sound, enter input, change settings and permissions, install apps. The setup page says this in these words. The fixed command list keeps a paired PC from most of it, not a flaw in the helper itself.
- With control allowed, a PC can do on the phone what the user can do by touch. That is why it is allowed per PC and off at first.
- Apps that forbid screenshots stay black.
- Some banking apps refuse to run while debugging is on. The setup page says so, and **Turn off** ends the helper, takes back the right to write secure settings, deletes the key and restores Wireless Debugging to its state before. The right is taken back by name, since clearing the app's data keeps it. The entry in Android's "Paired devices" stays until the user taps **Forget**; the page says so. After **Turn off** nothing starts by itself, also not after a restart.
- The key for `adbd` is made on the phone, sealed by Android's key store and left out of backups. Pairing and the connection are done in the shared Rust library: Android offers the needed TLS function to apps only from version 12, and this way Android 11 is kept.
- Logs hold counts, states and result codes; never keys, text, touch positions or the token.
- The package then carries the mirror server, so its licence text and notice go into the app's own licence page and into `THIRD-PARTY-NOTICES.md`.
- PRIVACY, SECURITY and the README describe the helper before it is released.

## 6. Risks

- Phone makers' battery savers may end the Companion or the helper. The return in §4.2 covers the helper; the setup page names the battery setting.
- Android's development branch no longer lists the `shell` rights for trusted displays. If that ships, Flex breaks both over `adb` and here; mirror, input and sound do not depend on them.
- An app store may refuse the helper. It is a part that can be left out of such a build.

## 7. Decisions (approved 2026-12-27)

1. **Control is off for every PC until it is allowed on the phone.**
2. **AnyLeap may turn Wireless Debugging on by itself** on known Wi-Fi, so that nothing has to be tapped after a restart. A switch turns this off.
3. **With control allowed, no question on the phone at each session**, only the notification with Stop. Otherwise the phone has to be picked up each time.
4. **`adb` first when both ways work.** It is the tested way.
5. **A pause for payment and banking apps:** one button (and tile) that ends the helper and turns debugging off, and puts back exactly what was on when it is pressed again. It comes in the step after control works. Whether an app then opens depends on that app.

## 8. Build order

1. **Proof, throwaway** (done on the emulator and the real phone, §3.2): the Companion pairs with the phone's own `adbd`, starts an empty helper and exchanges the proof over loopback; the helper grants the right to write secure settings, the Companion turns Wireless Debugging on with it and finds the new port. First the emulator, then the real phone. If this fails, the rest is not built as written.
2. Pairing, key, helper with sign-in, **Turn off**; unit tests against a stand-in `adbd`.
3. Return after a restart and a Wi-Fi change; every "never" of §4.2 has a test. With it: **Turn off** ends older helpers too, and says so when Wireless Debugging stays on after a set-up that failed.
4. Mirror server through the helper into the window of SPEC-43. Before that, the check of the `adbd` connection must prove `shell`, not only the right to write settings. A running session counts as use, so the one-hour limit does not end it.
5. Input, the permission per PC, the choice of way on the Devices page.
6. Flex (§4.6): first a proof on the real phone that the helper can open, list, switch and close.
7. The taskbar of SPEC-47 on both ways.
8. Documents, security review, real phone.

Steps 3 to 7 each end with unit tests against stand-ins. What needs the real phone is collected into few short blocks, each asked for before.

## 9. Tests

- Sign-in: wrong token, repeated proof, swapped roles, silence, too many at once.
- Commands: unknown, too long, out of range; nothing reaches a shell.
- A dropped link with fingers down; Stop during a stream; the Companion updated while the helper runs.
- Old PC with new phone, and the other way round.
- **With the real phone:** touch, text, a turned phone, locked phone, Wi-Fi change with USB debugging on and off, a restart, a night of idling with battery use.

## Found while building

### Step 2: pairing, key, helper, Turn off, page

Built behind `BuildConfig.HELPER` (debug builds, and a release built with `ANYLEAP_HELPER=1`, which only a manual run of the `release` workflow with `helper` ticked sets). A release without it neither asks for `WRITE_SECURE_SETTINGS` nor has the set-up service.

**Tried on an emulator (Android 16, debug build):** pairing in the new order against a real `adbd`, wrong code, set-up from the notification (2 to 3 s from the reply to Ready, 4 s when the app had been ended), the right given and taken back, **Turn off** in each state, set-up again after the helper was killed, and a build without the flag. No defect that needed a change.

**Not tried:** a real phone, Android 11 to 13, a release build with the helper, a screen reader, and whether the Companion's own connection leads to a warning about a foreign debugger while a PC is online.

**Known limits:**
- Another app on the phone can occupy the helper's sign-in places. **Turn off** then says it failed.
- Closed in step 4: the check before the token is sent proved only that the other side could write global settings, which an app can be granted. It is now a `content call`, over the same connection that starts the helper, to a provider of the Companion that counts it only from the user id of `shell`, which Android tells and no app can imitate. Not tried on a device.
- A helper whose start was not confirmed, or whose Companion was ended during the start, has a token nobody stored. **Turn off** cannot reach it; it ends after an hour, or when the next helper starts. §4.3 says that **Turn off** also ends older helpers: it does not yet.
- The helper ends after an hour unused and with a restart, and only it can take the right to write secure settings back. The right then stays until the user sets up again and taps **Turn off**, or takes it back from a computer. The page says so.
- A helper of an earlier set-up that died leaves how Wireless Debugging was before the first set-up as the state **Turn off** restores.
- **Turn off** after a set-up that failed leaves Wireless Debugging as the user turned it on: without a helper nothing may write that setting. The page does not say so yet.
- Android ends a `shortService` after about three minutes. A set-up does not take that long in the cases measured.
- A local app that announces the connect service and answers like `adbd` can make the port told to PCs wrong, or a set-up fail. It gets no token.

### Step 3: the helper returns by itself

Built behind the same flag: the return after a restart of the phone, a change of Wi-Fi, an app update or a lost helper, **Start by itself**, **Start now**, one text per reason it does not run, the daily use of the key, and **Turn off** reaching older helpers. Of the known limits of step 2, the two about **Turn off** (an unconfirmed or older helper, and Wireless Debugging left on after a set-up that never got to a helper) are closed.

Settled while building:
- Unattended, nothing is tried while a set-up by hand is under way (10 minutes after the user's last step), or while a change of the Wireless Debugging setting is not judged yet.
- Wireless Debugging is written to 1 only when the facts read anew at that moment allow it; **Start now** skips the switch, the earlier switching off and the unknown network. The one other write of 1 puts back a setting the Companion itself had just switched off, on the same network and with the right.
- A set-up begun during a return or the daily use of the key ends it: the setting is put back at the tap, and a helper already started is left for the set-up, whose own start ends it.
- **Start by itself** switched off ends an unattended return, not one asked for.
- Off and on is only tried while the setting still reads on, also by **Turn off**: switched off meanwhile, it stays off.
- **Turn off** does not switch Wireless Debugging on after the user switched it off.
- A VPN is not counted as the Wi-Fi network.
- A held state is looked at again on the next change, and once a day.

**Not tried:** any emulator or phone. In particular not: that the app's own write of the setting takes effect and is read back after 1.5 s, what Android writes and when on a network that is not allowed, whether the router, address range and domain tell networks apart, the order of the callbacks when Wi-Fi drops, the return after a restart or an update, and `adbd` accepting the daily connection.

**Known limits:**
- It runs while the link service runs, so with at least one paired PC.
- Switching Wireless Debugging off while the Companion's process is not running is not seen.
- Switching it off within 10 s of the Companion's own switching on counts as the network's refusal: the network is forgotten, and **Start now** is needed there.
- A set-up begun during a start and then given up without a code can leave that helper running where USB debugging keeps `adbd` alive.
- A switching off that Android has not reported yet when a visit writes is not seen.
- Two networks with the same router address, range and domain are one. After a refusal on one of them, neither is used without a tap until it has worked there again.
- **Turn off** plans for 25 s. A helper that accepts a connection and then says nothing can add up to 13 s for its answer.
- **Start now** tapped while a return is already running does nothing further.

### Step 4: the phone's picture through the helper

Built behind the same flag: a paired PC that debugging does not reach sees the whole screen in the window of SPEC-43, through the mirror server the helper runs (protocol 14). The plan is `docs/superpowers/plans/2026-12-29-spec45-step4-picture.md`. Picture only; input and the permission per PC are step 5, so each session is still asked for on the phone, naming the PC, but without Android's second question.

Settled while building:
- The screen stays on, dimmed, while pictures go to a window, as in SPEC-43. It is released when the session ends, when the link breaks (at once, not after the minute's wait) and when the window takes nothing. A screen switched off by hand is not woken; the session stays.
- The helper's session has no foreground service of its own: the link service holds the process. Its notification comes back when it is swiped away.
- A helper or server that ends is a clean end on the PC and refuses nothing. A retry that finds no session on the phone is answered as failed: a retry never puts a new question.
- A PC that holds a session with Android's consent keeps that way; a PC that asks Android's way ends its own session through the helper first.

**Not tried:** any emulator or phone; only unit tests against stand-ins have run. In particular not: the `content call` proof, that the server loads from a file only its owner reads, its name in the process list, the key frame it sends after a reset on a still screen, the screen staying on without a foreground service of the session, and the download of the server file in a build without it.

**Known limits:**
- The server takes the first connections to its socket without asking who connects. The name is random and an app cannot list the sockets on the Android versions the helper needs; if another app got there first, the helper's own connection fails and nothing is shown.
- The helper is taken as ready from its last look (at the start, on the page, every 15 minutes). One that died since fails that request; the next one takes Android's way.
- A second user or a work profile of the phone is not covered.

### Step 5: control through the helper

Built behind the same flag: **May control this phone** per PC, mouse, wheel, touch, keys and text in the window, the phone's buttons, and the choice of way behind **Mirror**. The plan is `docs/superpowers/plans/2026-12-29-spec45-step5-control.md`.

Settled while building:
- Input goes on the PC's half of the video stream, between the receipts, and only on a stream the phone answered as taking it (`video/h264;control`). No picture travels that way, so input never waits behind one.
- The helper keeps what is held down, and lifts it: on the window losing focus or being hidden, after 2 s without a word from a window that holds something, on a turn of the phone, and at every end of the connection (window closed, **Stop**, permission off, unpaired, link lost, **Turn off**). Before the server ends, it also puts the clipboard back and switches a darkened display on.
- A release that does not fit what is held, a second down for a finger that is down, and a mouse whose held buttons differ from the helper's all end in a clean state.
- The phone tells a PC of protocol 14 whether it may control it and whether the helper runs; nothing else about the permission.
- **Turn phone screen off** is offered, and the display is on again at every end the helper survives.

**Not tried:** any emulator or phone; only unit tests against stand-ins have run. The server now also names the size of the pictures on their stream, and the helper takes that out: whether the picture still arrives is the first thing to check. In particular not: that a cancel followed by an up lifts a finger the way Android expects, that the pasted text arrives before the old clipboard is put back, that a paste reads the old clipboard at all, the display coming back after a session, the size the server names after a turn, and typing a PIN on the lock screen.

**Known limits:**
- A helper that is killed cannot lift anything, restore the clipboard or switch the display on. The power button brings the display back.
- A clipboard that cannot be read keeps the pasted text.
- A letter is sent as the key of that letter, so the phone's keyboard layout decides what appears if it is not the Latin one.
- Tab moves on in the phone, not in the window; the buttons of the window are reached with Right Ctrl and a letter.

### Step 6: Flex through the helper

Built behind the same flag: Start, Resize, Open app and Home of §4.6, a second server beside the mirror's, a Flex window of its own on the PC, and the choice of way behind **Flex**. List, Switch, Close and Load came with step 7; State is not sent to the PC, the phone watches itself. The plan is `docs/superpowers/plans/2026-12-29-spec45-step6-flex.md`.

Settled while building:
- One connection carries one server. A phone has one Flex, beside its mirror: another PC is told it is in use, the same PC starting again replaces its own.
- The helper reads the display's number from the server's output, keeps it under the session and takes it from no command. Nothing of the output is logged or kept beyond that line.
- The phone says next to what it says of control that it can do Flex this way. Without that the PC offers and sends nothing of it.
- **May control this phone** is checked at the start, at every command and at every input line. Off, **Stop** on the Flex notification, unpairing and **Turn off** end the Flex at once.
- Keys for Home, Power, Recents and screenshot, the phone's panels and turning its screen off are dropped for a Flex, on the phone as well. **Back** is the Back key, which does not wake the phone.
- A display that is dark while the phone is awake and unlocked gets a new server on the same stream: once per wake, never twice in 10 s, held input lifted first.
- The window resizes the display without a restart, and follows a turn with the rules of `flex_orientation.rs`. A size that changes while the link is down is asked for by the next try.
- **Open app** without `adb` starts Flex first when none runs. A start that is refused is the error, and the app is not opened later.

**Not tried:** any emulator or phone; no Rust or Kotlin test has run. In particular not: that the helper's server makes the display and takes input on it as it does over `adb`, the line the server names the display with, a resize on the running server, AnyFlex and apps started on the display, the display after an unlock, mirror and Flex at once, and what an app that locks its own orientation does with a resized display.

**Known limits:**
- After a new server for a dark display, the apps that were open are closed and not opened again, as over `adb`.
- The clean-up of the phone's launcher waits for the phone to be awake and unlocked. A helper that ends before that does not run it.
- Mirror and Flex share the phone's clipboard: a paste in both within half a second can leave the pasted text on it.

### Step 7: taskbar and Phone load through the helper

Built behind the same flag: List, Switch, Close, All apps and Load of §4.6, a second `FlexControl` on the PC, and the taskbar, meter and Phone load panel of SPEC-47 in the Flex window of this way. The plan is `docs/superpowers/plans/2026-12-29-spec45-step7-taskbar.md`.

Settled while building:
- The helper reads and parses everything itself and answers in one line of JSON, at most 32 KiB. No text of a dump, no app outside this Flex and no process argument leaves the phone.
- Switch and Close take only a task of the last list of this Flex; the helper reads it again and compares display and package first, and after a close the list alone counts.
- At most 64 tasks are listed. Per Flex one list, one load and one action run at a time, each with a deadline; another is answered as busy.
- Nothing is read while the phone is locked or asleep, or while the window is minimized or hidden. A figure that could not be read, or has no earlier reading, is unknown, never 0.
- With the list on the phone, the window now goes back when the app that turned it leaves the top, as over `adb`. The follow adds at most one list in 3 s.
- While keys are typed to the phone, Escape is the phone's and does not close the load panel.

**Not tried:** any emulator or phone; no Rust or Kotlin test has run. In particular not: the forms of the phone's dumps on this way, `am task focus` and `am stack remove` from the helper, the menu key in AnyFlex, reading `/proc` of other apps from the helper, how long a load with memory takes, and the window growing for the panel.

**Known limits:**
- Show taskbar is read when the Flex is asked for; changed later, it counts at the next one.
- A load with memory asks for one app after the other; with many processes the last figures are unknown.

### Wave 2: Mirror settings and phone-side parity

Added behind the same flag (QUEUE 19i / 19h), protocol stays 14:

- A Mirror window sends its Mirror mode settings: picture size (0 = native, capped at 1920), frame rate and bit rate, clamped on the PC (`mirror_request` in `screen.rs`, `mirrorWant.ts`) and held to the same fixed bounds on the phone (`MirrorWant.parse`). `stay_awake`, `show_touches` and `screen_off` are optional fields of `FromPc::Mirror`, omitted when off, so older phones and PCs keep working; `FromPc::Flex` carries an optional `screen_off`.
- The phone passes only fixed server flags: `stay_awake=true`, `show_touches=true`, `clipboard_autosync=true` only for a session that may control, and `clipboard_autosync=true` for Flex. The helper reads the phone's `show_touches` and `stay_on_while_plugged_in` before a session that changes them and puts them back at every end; a darkened screen is put back through the server's display-power message before the server ends.
- Flex can turn the phone's physical screen off from the bar and at start (`modeDefaults.flex.turnScreenOff`), with the same restore at every end.
- A clipboard copy on the phone while a controlled Mirror or Flex runs comes to the PC as the existing text transfer (`set_clipboard_text_from_phone`). It is capped at 64 KiB of UTF-8, never logged, and text the PC itself wrote (a paste or the old clipboard put back) is ignored as an echo for 5 s. Only the owning PC of a running session that may control gets it.
- End call is on the helper Mirror bar as key code 6, through the same input gate as every other input; Flex drops it.

**Not tried:** no emulator or phone and no Rust or Kotlin test run at hand-off; only the TypeScript tests and formatting were run. In particular not: the server honouring `show_touches`/`stay_awake` with `cleanup=false`, clipboard listener messages on the bundled server, the display-power message on a Flex, and the settings put back after a killed helper.

### Not yet

What Mirror over `adb` does and this way does not yet, each an open follow-up:

| Not yet | What it needs |
|---|---|
| Phone sound on the PC | the server's audio stream through the helper (QUEUE 19a) |
| Recording on the PC | the picture and sound of this way written by the PC's recorder |
| Pasting a picture | a new step on the phone that puts a received picture on the clipboard; the file transfer could carry the picture, not paste it |
| Dropping a file on the window | the existing PC to phone file transfer could carry it (to Downloads) |
| Dropping an app (APK) to install it | an install command of the helper; the file transfer could carry the file |
| Codecs other than H.264 and a bit rate or frame rate outside the fixed bounds | a decoder in the window and wider limits |
| Scroll speed and paged scrolling | the PC's wheel mapping; no phone change |
| Physical keyboard mode, a modifier held alone, the tilt gesture | PC input mapping; a physical keyboard needs a device from the server |
| The window inside the main window, and the floating bar | PC only: the screen window's surface in the embedded view |

What Flex over `adb` does and this way does not yet:

| Not yet | What it needs |
|---|---|
| Phone sound on the PC, recording on the PC | as for Mirror |
| Screenshot, Power, Recents, notifications, End call | commands of the helper that act for this display, not the phone's own screen |
| Scroll speed and paged scrolling | the PC's wheel mapping |
| H.265 and AV1, above 20 Mbit/s or 60 fps | a decoder in the window for them, wider limits |
| The window inside the main window, and the floating bar | PC only |
| Show touches, stay awake while plugged in, physical keyboard mode | settings sent with the request; a keyboard device from the server |
| Pasting a picture, dropping a file or an APK | as for Mirror |
| The strip that says why AnyFlex is not there | the start's outcome sent to the PC |
| Apps reopened after a dark display | the list of open apps, kept by the helper |

