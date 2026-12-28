# SPEC-45 step 3: the helper returns by itself. Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans.

**Goal:** After a restart of the phone, a Wi-Fi change, an app update or a lost helper, the helper runs again without a tap, and never when the user would not want it.

**Architecture:** One pure class decides what to do next from a snapshot of the phone; it has no clock, thread or Android call of its own. `HelperSetup` keeps the only path that talks to `adbd` and the helper and gains one action, `restart()`. `LinkService` feeds the decisions, because it already lives through a restart and sees the network.

**Tech Stack:** Kotlin, coroutines; one new export in `crates/anyleap-proto`.

**Spec:** `docs/specs/SPEC-45-phone-helper-and-control.md` §4.2, §4.3, §5, "Found while building".

## Global Constraints

- All behind `BuildConfig.HELPER`, as in step 2. A build without it behaves exactly as before.
- Android 11 and newer. No new permission: the network is told apart without location.
- Nothing starts without a stored record, so nothing after **Turn off**, also not after a restart.
- USB debugging (`adb_enabled`) is never written.
- Never logged: network identity, code, token, key. States and result codes only.
- Runs while `LinkService` runs, so with at least one paired PC. After a restart of the phone that is after the first unlock.
- The mirror, sound, input and the proof of `shell` are later steps.

## Review Focus

- Wi-Fi drops: Android writes `adb_wifi_enabled=0` before or after the network callback. That must not count as the user's hand.
- A guest network with the same router address as home: at most one question from Android, then never again there.
- **Turn off** or a new set-up in the middle of a return.
- An updated app whose old helper still answers for up to 30 s.
- The phone sleeps for hours: the helper ends after its hour; the next wake brings one return, not a row of them.

---

### Task 1: when to return (`data/HelperReturn.kt`)

**Produces:**
```kotlin
data class ReturnFacts(
    val record: Boolean, val rightHeld: Boolean, val startByItself: Boolean,
    val developerOptions: Boolean, val userTurnedOff: Boolean,
    val wifi: Boolean, val wifiDebugging: Boolean, val network: String?, val known: Set<String>,
    val pairedKeyRefused: Boolean,
)
enum class Hold { NotSetUp, SwitchedOff, DeveloperOptionsOff, UserTurnedOff, NoWifi, UnknownNetwork, NoRight, SetUpAgain }
/** Null: a return may be tried now. */
fun holdOf(facts: ReturnFacts): Hold?
fun pauseMs(failures: Int): Long            // 2 s, doubled, at most 10 min
fun networkId(gateways: List<String>, prefixes: List<String>, domains: String?): String?
class WifiDebuggingWatch { fun ours(on: Boolean, nowMs: Long); fun changed(on: Boolean, network: String?, nowMs: Long); fun verdict(network: String?, nowMs: Long): Verdict? }
enum class Verdict { UserTurnedOff, UserTurnedOn, NetworkRefused }
```

- `holdOf` in the order of the enum. `NoRight` only when Wireless Debugging is off: when it is on, no write is needed. `UnknownNetwork` likewise only when it is off, since only the write can raise Android's question.
- `networkId`: SHA-256 (hex) over sorted IPv4 gateways, IPv4 prefixes and the domain; null without an IPv4 gateway. A network counts as known once our own connection to `adbd` worked on it. The set holds the newest 16, sealed in the record.
- `WifiDebuggingWatch`: a change to 0 is judged 3 s later. Same network still there and not our write: `UserTurnedOff`. Within 10 s after our own write of 1: `NetworkRefused`; that network leaves the known set. Network gone or another one: no verdict. A change to 1 that is not ours: `UserTurnedOn`, which clears `userTurnedOff`.
- [ ] Tests first: one per `Hold`, and that each alone holds; the order; pauses 2, 4, 8 s … 600 s and no overflow at 100 failures; the same router address in another range gives another id; setting to 0 before, with and after the network callback; user's off on a network that stays; refusal after our write; our own write back to 0 is no verdict.

### Task 2: the record and `restart()` (`data/HelperSetup.kt`, `platform/HelperControl.kt`)

**Consumes:** Task 1. **Produces:**
```kotlin
class HelperRecord(val wifiWasOn: Boolean, val port: Int? = null, val token: ByteArray? = null,
    val apk: String? = null, val known: Set<String> = emptySet(), val startByItself: Boolean = true,
    val userTurnedOff: Boolean = false, val keyRefused: Boolean = false, val keyUsedAtMs: Long = 0)
sealed interface HelperState { /* new */ data class Held(val why: Hold) : HelperState }   // set up, not running, and why
enum class Step { /* new */ Returning }
fun HelperSetup.restart(asked: Boolean): Boolean     // true: Ready. asked = the user tapped "Start now"
fun HelperSetup.setStartByItself(on: Boolean)
// HelperPhone, new
fun setWifiDebugging(on: Boolean): Boolean           // written and read back as such after 1.5 s
fun usbDebugging(): Boolean
fun network(): String?
fun refreshKey(port: Int, key: ByteArray)
```

- The record gets a leading format byte. An unreadable or older record reads as none; the feature was never released.
- `restart`: Ping first. An answer counts only when `record.apk` is the current `sourceDir`; otherwise a new helper is started, which ends the older one. Then: Wireless Debugging on if it is off; port found; if none answers, off and on once per network arrival; start; Ping; Grant when the right is missing; store port, token, apk, network, time. Then Wireless Debugging back to how it was found, only if USB debugging is on.
- It uses the locks of step 2: **Turn off** cancels it and waits for it, a second one does nothing, a set-up waiting for a code is never interrupted.
- `asked = true` skips `SwitchedOff`, `UserTurnedOff` and `UnknownNetwork` (Android may then ask, the user is looking), never `DeveloperOptionsOff`, `NoWifi` or `NotSetUp`.
- `NotPaired` sets `keyRefused`: no further try in silence, the page says **Set up again**. A new set-up clears it and `userTurnedOff`.
- [ ] Tests first, each "never" at the level of `restart` with a stand-in phone that records its writes: no write in any `Hold`; write that does not stick; USB debugging on and off afterwards; old apk; Turn off during each step leaves nothing running and the setting as before; two at once; `NotPaired`.

### Task 3: **Turn off** reaches every helper (`data/HelperSetup.kt`)

- If the stored helper does not answer, or none was stored although a key was: when `adbd` can be reached with the stored key by the rules of `restart(asked = true)`, start a helper (it ends older ones) and send that one the quit word. Only if that fails too: `NotTurnedOff`, as today.
- If nothing could be started because pairing never worked, and Wireless Debugging was off before the set-up and is on now: the state is **Off** with the sentence "Wireless debugging is still on. Turn it off in Developer options." The page never says it was put back when it was not.
- [ ] Tests first: dead helper with a live older one; failed set-up before and after pairing; no Wi-Fi; at most 25 s in all.

### Task 4: the driver (`platform/HelperKeeper.kt`, `platform/LinkService.kt`)

**Produces:** `class HelperKeeper(context, setup)` with `suspend fun run()`, started in `LinkService.onCreate` next to `DebugMonitor`, only with the flag.

- Wakes on: start of the service, Wi-Fi there or gone or changed, a change of the two debugging settings, screen on, app update, the switch. Several within 1 s are one.
- While Ready: Ping every 15 min, so that the helper's hour does not run out; on no answer, a return.
- On failure `pauseMs`, back to 2 s after a change of network, a screen-on after more than 10 min, or a tap.
- Once a day (`keyUsedAtMs`), when Wireless Debugging is on or may be turned on by `holdOf`: `refreshKey`. New export `adb_refresh_key(port, cert, key, check)`: connect and shell check, start nothing. The setting is put back as in Task 2.
- Every connection goes through `OwnAdb.during`. `DebugMonitor` must not tell PCs a debugging port or a warning that exists only for our own short visit: while `OwnAdb` is open and Wireless Debugging was turned on by us, the state sent to PCs stays the last one.
- [ ] Tests first with virtual time and a stand-in: a burst of wakes gives one try; eight hours asleep give one return; pauses; daily refresh once, not after each wake; no PC paired: the keeper does not run. `ForeignWatch` with a PC online during our own connection: never `Foreign`.
- [ ] Rust test for `adb_refresh_key` against the stand-in `adbd`: accepted, `NotPaired`, `NotShell`; nothing started. Export name in `.github/workflows/android-ci.yml`.

### Task 5: page (`data/HelperPage.kt`, `ui/settings/HelperScreen.kt`)

- **Start by itself**, a switch, on after a set-up: "After a restart or a Wi-Fi change AnyLeap turns Wireless debugging on for a moment, only on Wi-Fi where this worked before."
- One text and one next action per `Hold`:

| Hold | Text | Action |
|---|---|---|
| SwitchedOff | "Not running. It does not start by itself." | Start now |
| DeveloperOptionsOff | "Not running: Developer options are off." | Open Developer options |
| UserTurnedOff | "Not running: you turned Wireless debugging off." | Start now |
| NoWifi | "Not running: this phone is not on Wi-Fi." | none |
| UnknownNetwork | "Not running: it has not been used on this Wi-Fi yet. Android may ask." | Start now |
| NoRight | "Not running: AnyLeap may not turn Wireless debugging on. Turn it on." | Open Developer options |
| SetUpAgain | "This phone no longer accepts the key. Set up again." | Set up again |

- With USB debugging off, one line: "USB debugging is off, so Wireless debugging stays on while the helper runs."
- The Ready text loses "it stops after an hour unused and when the phone restarts".
- **Turn off** stays reachable in every state with a record.
- [ ] State-to-text tests for all of them.

### Task 6: checks and documents

- [ ] `cargo fmt` for both packages, workspace clippy, `cargo test -p anyleap-proto --features ffi --locked`, `testDebugUnitTest assembleDebug`. The other gates run in CI.
- [ ] `android-permissions-security` on the diff.
- [ ] SPEC-45: §3.3 stays as open points, "Found while building" gets a step 3 part with what was not tried. `CONTEXT.md` (Phone helper), QUEUE.
- [ ] No emulator, no phone, no `adb` command.

## For the real phone afterwards (coordinator, after asking)

A signed build with `helper` ticked: set-up; restart; Wi-Fi off and on; Wireless debugging turned off by hand (must stay off); a network not allowed before; USB debugging off, then Wi-Fi off and on; **Turn off**, then a restart (nothing may start).
