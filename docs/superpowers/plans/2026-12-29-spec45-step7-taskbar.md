# SPEC-45 step 7: taskbar and Phone load through the helper

**Messages** (protocol stays 14). `FromPc::FlexDo{session, act}`; `FlexAct` gains `Tasks`, `Switch{task}`, `Close{task}`, `AllApps`, `Load{memory}`. Step 6 was never released, so the phone's `flex` stands for all of Flex's commands: a PC sends none of them to a phone without it. The answer is `Bytes` JSON (or the existing `Gone`, `NotAllowed`, `Busy`, `Failed`); the helper writes that JSON as its one reply line and the Companion passes it on.

- List: `{tasks:[{task,package,front}], top}`. `top`: a package, `""` nothing, absent unreadable.
- Switch: `{}` or `{error: gone|changed|failed}`. Close: the new list, or `{error: gone|changed|refused|failed}`.
- All apps: `{opened}`; false = the PC opens the Phone tab's app list.
- Load: `{paused}`, or the inputs of `build_load_sample`, each nullable. The PC calls that function, keeps the slow-figure cache it has for `adb`, and checks ranges, package names and status words.

**Limits.** 64 tasks, 64 load apps, package 255. Reply at most 32 KiB, a cap of its own on both sides (`MAX_LINE` of the sign-in stays 200). One deadline per command in the helper: 6 s, 8 s for Load with memory; Companion 10 s; PC 15 s. Out of time: figures not read are unknown, an action is `failed`. Per Flex at most one list, one load and one action in flight; another is `Busy` and the PC keeps its last list. No lock is held while a command runs, so picture and input go on.

**Readings on the phone**, all in the helper (shell uid), for the display of the named session. `/proc` files are read by the helper itself; one that cannot be read, or a process that ended, makes only that process missing. A process that was not in the `ps` of the reading before counts from 0, on the `adb` way too:

- List and `top`: `dumpsys activity activities`, ports of `parse_display_tasks` and `parse_top_app`; home and AnyFlex are not listed.
- Switch, Close: the task must be in the last list answered, then a fresh read checks display and package; `am task focus` / `am stack remove`; after a close a second read, still there = `refused`.
- All apps: AnyFlex on the display is brought to the front, checked, then menu key; none = `opened:false`.
- Load: only when awake and unlocked (else `paused`, CPU baseline dropped). `ps`, `/proc/stat`, `/proc/<pid>/stat`; with memory also `/proc/meminfo`, `dumpsys battery`, `current_now`, `dumpsys thermalservice`, `dumpsys meminfo <pid>`. CPU baseline per Flex run; a new session starts empty, the old number is `Gone`. AnyLeap = Companion, mirror servers and the helper. Nothing stored; logs hold counts and result codes.

**State (§4.6).** The taskbar and panel need only awake and unlocked, which the helper checks itself; display on/off stays with its own watch. No State message.

**PC.** The Flex window uses its label `flexlink-<deviceId>` as session id. The `flex_*` commands pick a second `FlexControl` for that prefix, else `adb`. `flex_link_follow`: when follow is active it takes the answer of a list asked for within 3 s, else asks one, and passes `top` on, which removes the step 6 deviation. The window gets the existing `FlexTaskbar`, meter button, load panel and poller, the Show taskbar setting, labels and icons as the Phone tab gets them. The picture area is measured by itself, so the orientation sums need no taskbar or panel size.

**Tests.** The Rust parser texts in Kotlin; one JSON text read by a Kotlin and a Rust test; the cases of the draft, on a passed-in clock.

**Decided at approval.** No new Right Ctrl shortcut (H = Home works; the app switcher stays out, the taskbar is the switcher). The helper counts itself in AnyLeap's cost.
