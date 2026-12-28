# SPEC-46: AnyFlex, first version. Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans.

**Status:** approved 2026-12-28 after the test on a real phone.

**Goal:** Start Flex opens on AnyFlex: clock, favourites, all apps, search. No grey window without a word.

**Architecture:** One activity in the Companion, started by the PC through `adb` as soon as the virtual display is announced. The PC asks before the start whether the phone has it, because the display must then be made without system decorations. No soft keyboard is ever needed: the activity takes key events itself and has no text field.

**Tech Stack:** Kotlin, Compose; Rust (Tauri), React.

**Spec:** `docs/specs/SPEC-46-anyflex-launcher.md` (§3 with "Look", §5 results, §6). Proof code to learn from, not to copy blindly: `D:/anyleap-build/anyflex-proof/app`.

## Global Constraints

- Not a home app: no `HOME`, `SECONDARY_HOME` or `LAUNCHER` category, no icon. The phone's default launcher and settings stay untouched.
- `exported="true"` with `android:permission="android.permission.INJECT_EVENTS"`; no other new permission; nothing about apps or favourites goes to a PC or into a log.
- An older Companion, no Companion, or the choice "Phone's own home": Flex starts exactly as today, with the same arguments.
- `--display-ime-policy` stays absent (it was left out on purpose, so that the phone's own keyboard works while Flex runs).
- Android 10 and newer. Nothing fixed to one phone model.
- Colours only from the Ink & Gold theme; dark only. No wallpaper permission, no controls without function.

## Review Focus

- Typing after the arrow keys moved into the list: every character still reaches the search.
- The session is restarted (new display id) or the display is announced twice: AnyFlex opens once per display.
- An app opened from the Phone tab while Flex is just starting must end up above AnyFlex, not below.
- Two PCs with Flex on the same phone: a second start must not take AnyFlex away from the first display.
- Resize from narrow to wide keeps search, sheet and selection.
- An app is removed or added while AnyFlex is open; a favourite whose app is gone.
- 300 apps: icons load off the main thread, and the sheet opens without a wait.

### Task 1: the launcher on the phone

**Files:** create `ui/flex/FlexActivity.kt`, `ui/flex/FlexScreen.kt`, `data/FlexHome.kt`, `data/FavouriteStore.kt`; change `AndroidManifest.xml`, `platform/InstalledApps.kt` (reuse; it must return the component too). Tests `data/FlexHomeTest.kt`, `data/FavouriteStoreTest.kt`.

**Produces:** component `dev.anyleap.companion/.ui.flex.FlexActivity`.

- Manifest: the default `launchMode` (with `singleTask` a second PC's start takes AnyFlex away from the first display, seen on a phone), `taskAffinity="dev.anyleap.companion.flex"`, `excludeFromRecents="true"`, `configChanges` with `screenSize|smallestScreenSize|screenLayout|orientation|density|keyboard|keyboardHidden|navigation|uiMode|fontScale|touchscreen`.
- `data/FlexHome.kt`, pure, no `android.*`: state (`query`, `sheetOpen`, `selected`) and `fun FlexState.on(input: FlexInput, apps, columns): FlexResult` (new state and, if any, the app to open). Rules, each with a test first:
  - a printable character without Ctrl/Alt/Meta appends to the query and opens the sheet with results, wherever the selection is; Backspace removes one character (a whole code point);
  - Escape or Back clears query and sheet and never closes the activity; a click beside the sheet closes it;
  - Enter opens the selected app, or the first result while searching; without a result nothing;
  - arrows move by row and column and stop at the edges; the selection is a component, not an index, and survives a changed list and column count.
- Search: by name, ignoring case and accents, beginnings of words before the middle.
- `FavouriteStore`: components in order, one small file, atomic write like the other stores; a damaged file counts as empty; a favourite without its app is not shown, but kept.
- Start of an app: `ACTION_MAIN` + `CATEGORY_LAUNCHER` + component, `NEW_TASK or RESET_TASK_IF_NEEDED`, `setLaunchDisplayId(display.displayId)`. An app that is gone or refuses: a short message in AnyFlex.
- If the activity finds itself on the phone's own display (`display.displayId == Display.DEFAULT_DISPLAY`) it finishes at once.
- Key handling in `dispatchKeyEvent` (also `ACTION_MULTIPLE` characters). The search bar is drawn and has the semantics of a search field with its text; no `TextField`, so no soft keyboard opens anywhere. Back: `OnBackInvokedDispatcher` from API 33, `onBackPressed` below.
- Look: the mockup file named in the brief, version B. Clock by the phone's 12/24 h setting and language of dates. Favourites empty: one line that says how to add one. The star shows on hover and focus, always for touch; for screen readers it has a name with the app's.
- Apps list again on resume and on package changes while open.
- [ ] Failing tests, implementation, `testDebugUnitTest assembleDebug` green, commit `feat(companion): add AnyFlex, the home of the Flex display (SPEC-46)`.

### Task 2: the PC opens it

**Files:** create `src-tauri/src/flex_home.rs`; change `commands.rs` only where a session is started and where the display is announced; settings type in `src/lib/types.ts` and the Rust settings; `PhoneMirroringSection.tsx`, `ModeSettingsPanel.tsx`.

- Setting **Flex home**: **AnyFlex** (default) or **Phone's own home**, stored with the Flex mode settings. **Hide virtual taskbar** then says that it is for the phone's own home, and is not offered with AnyFlex. Old settings files load with the default.
- Before a Flex start with AnyFlex chosen: ask the phone whether the component exists (`cmd package query-activities` or `dumpsys package`, find which one answers for a component guarded by a permission on Android 10 to 16; bounded to 2 s). Present: add `--no-vd-system-decorations` once. Absent or no answer: today's arguments.
- When the display is announced (`parse_new_display_line`): `am start --display <id> -f 0x18000000 -n <component>` (new task, multiple task: each display its own instance), once per session and display id, off the event loop. A restart of the session gives a new display and starts it again.
- Opening an app on the Flex display waits for the AnyFlex start of that display (at most 3 s), so the app comes on top.
- `am start` prints errors and may still exit 0: reuse `am_start_failed`.
- [ ] Failing tests for: arguments with, without and unknown component; once per display; order with a waiting app start; old settings. Then all desktop gates. Commit `feat(mirror): open Flex on AnyFlex (SPEC-46)`.

### Task 3: no silent grey window

- Until AnyFlex has started, the session shows "Opening AnyFlex on the phone".
- If there is no Companion or an older one, or the start fails, and the display stays without a task (`am stack list` or `dumpsys activity activities`, looked at 3 s and 8 s after the announcement): a message in AnyLeap with the reason in plain words and buttons **Choose an app** (the app list of the Phone tab, which opens apps on the display already) and, if the Companion is missing or old, **Get the Companion** (the existing way to install it). If the phone refused the app start, **Use Mirror instead**.
- The phone's own home appearing means no message.
- [ ] Failing tests for the decision (pure function: what is known, what to say) and for the message component. Gates. Commit `feat(mirror): say why Flex is empty (SPEC-46)`.

### Task 4: documents

- `CONTEXT.md` (AnyFlex), SPEC-46 status and "Found while building", `docs/QUEUE.md` 19e, `README.md` feature line, `docs/SETTINGS-MAP.md`. Commit with task 3.

## Tests on the real phone (one block, at most 15 minutes, with the next test build)

1. Start Flex: AnyFlex is there, no grey. Time until it shows.
2. Type, arrows, type again, Enter; wheel; click; star. No keyboard on the phone's screen.
3. Open an app from AnyFlex, one that was open on the phone, and one from the Phone tab; close each: AnyFlex again.
4. Middle click (Home), resize, lock the phone for 30 s and unlock.
5. End Flex with an app in front: icons on the phone's own home unchanged, AnyFlex not among the recent apps.
6. **Phone's own home** chosen: as in 1.4.0.
