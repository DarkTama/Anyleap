package dev.anyleap.companion.data

import uniffi.anyleap_proto.DirectTarget
import uniffi.anyleap_proto.FlexHomeWant
import uniffi.anyleap_proto.FlexWant
import uniffi.anyleap_proto.MirrorCodec
import uniffi.anyleap_proto.TransferAnswer

/*
 * Flex through the phone helper (SPEC-45 §4.6, §8 step 6): a display of the server's own, on the
 * phone. The Companion signs in as for a mirror and sends one line,
 * `FLEX <session> <w> <h> <density> <fps> <bit_rate> h264 <anyflex|phone> <taskbar> <keep_on>
 * <restore_launcher>` and, when the phone's own screen starts dark, ` screen_off`. The helper
 * answers `OK` once the display is there, or `NO`, and the
 * connection then goes on as a mirror's (`Mirror.kt`). A command has a connection of its own,
 * `FLEXDO <session> HOME` or `FLEXDO <session> APP <component> <fill>`, answered `OK`, `GONE`
 * (no Flex of that session) or `NO`. The taskbar's and the load panel's are `LIST`,
 * `SWITCH <task>`, `CLOSE <task>`, `ALLAPPS` and `LOAD <memory>`, answered with one line of JSON
 * (`FlexTasks.kt`, `FlexLoad.kt`), `GONE` or `BUSY`. No line names a display, a path or a shell
 * line: the helper finds the display itself, and takes a task only from its own last list.
 */

const val FLEX_WORD = "FLEX"
const val FLEXDO_WORD = "FLEXDO"
/** AnyFlex, the Companion's home for a Flex display. */
const val FLEX_HOME_ACTIVITY = "dev.anyleap.companion/.ui.flex.FlexActivity"

private val SIDE = 320..4096
private val DENSITY = 72..640
private val FPS = 1..60
private val BIT_RATE = 500_000..20_000_000

private fun digits(text: String): Long? =
    text.takeIf { it.length in 1..10 && it.all { c -> c in '0'..'9' } }?.toLong()

private fun number(text: String, range: IntRange): UInt? =
    digits(text)?.takeIf { it >= range.first && it <= range.last }?.toUInt()

private fun session(text: String): UInt? = digits(text)?.takeIf { it in 1..UInt.MAX_VALUE.toLong() }?.toUInt()

private fun task(text: String): Int? = digits(text)?.takeIf { it <= Int.MAX_VALUE }?.toInt()

private fun bit(on: Boolean) = if (on) "1" else "0"

private fun flag(text: String): Boolean? = when (text) {
    "1" -> true
    "0" -> false
    else -> null
}

/** What one Flex is started with: its session number, checked numbers and fixed words. */
data class FlexAsk(
    val session: UInt,
    val want: FlexWant,
    /** The single-use direct media target of this request, when the PC offered one (SPEC-52). */
    val direct: DirectTarget? = null,
) {
    fun words(): String = with(want) {
        val home = if (home == FlexHomeWant.ANYFLEX) "anyflex" else "phone"
        "$FLEX_WORD $session $width $height $density $fps $bitRate h264 $home " +
            "${bit(taskbar)} ${bit(keepOn)} ${bit(restoreLauncher)}" +
            if (screenOff) " screen_off" else ""
    }

    companion object {
        /** Null for anything but exactly the line of [words] with numbers within the limits. */
        fun parse(line: String): FlexAsk? {
            val words = line.split(' ')
            if ((words.size != 12 && words.size != 13) || words[0] != FLEX_WORD || words[7] != "h264") return null
            if (words.size == 13 && words[12] != "screen_off") return null
            val home = when (words[8]) {
                "anyflex" -> FlexHomeWant.ANYFLEX
                "phone" -> FlexHomeWant.PHONE
                else -> return null
            }
            val density = if (words[4] == "0") 0u else number(words[4], DENSITY)
            return FlexAsk(
                session(words[1]) ?: return null,
                FlexWant(
                    width = number(words[2], SIDE) ?: return null,
                    height = number(words[3], SIDE) ?: return null,
                    density = density ?: return null,
                    fps = number(words[5], FPS) ?: return null,
                    bitRate = number(words[6], BIT_RATE) ?: return null,
                    codec = MirrorCodec.H264,
                    home = home,
                    taskbar = flag(words[9]) ?: return null,
                    keepOn = flag(words[10]) ?: return null,
                    restoreLauncher = flag(words[11]) ?: return null,
                    screenOff = words.size == 13,
                ),
            )
        }
    }
}

/**
 * Why a command of [pcId] for the Flex of [session] does not go to the helper, or null when it
 * does. [allowed] is asked for every command; [live] is the session of the Flex that [state] holds.
 */
fun flexActRefusal(
    allowed: Boolean,
    state: SessionState<*>,
    pcId: String,
    live: UInt?,
    session: UInt,
): TransferAnswer? = when {
    !allowed -> TransferAnswer.NotAllowed
    state.owner != pcId || live != session -> TransferAnswer.Gone
    else -> null
}

/** The helper's answer to a command, as the PC is told it; [TransferAnswer.Saved]: done. */
fun flexDoAnswer(said: String?): TransferAnswer = when (said) {
    "OK" -> TransferAnswer.Saved
    "GONE" -> TransferAnswer.Gone
    "BUSY" -> TransferAnswer.Busy
    else -> TransferAnswer.Failed
}

/** **Open app**: only what the phone's launcher lists ([listed]: package and component) goes on;
 * null refuses. [fill]: the component shows in portrait only. */
fun flexAppCommand(
    session: UInt,
    packageName: String,
    listed: List<Pair<String, String>>,
    fill: (String) -> Boolean,
): FlexCommand.App? = listed.firstOrNull { it.first == packageName }
    ?.let { FlexCommand.App(session, it.second, fill(it.second)) }

/** What goes to the helper as one argument of `am`: no space, no quote, nothing a shell reads. */
private val COMPONENT = Regex("[A-Za-z0-9_.]{1,255}/[A-Za-z0-9_.$]{1,255}")

/** A command for the Flex of [session]. */
sealed interface FlexCommand {
    val session: UInt

    data class Home(override val session: UInt) : FlexCommand
    /** [component]: of an app in the phone's launcher list. [fill]: it shows in portrait only. */
    data class App(override val session: UInt, val component: String, val fill: Boolean) : FlexCommand
    data class Tasks(override val session: UInt) : FlexCommand
    data class Switch(override val session: UInt, val task: Int) : FlexCommand
    data class Close(override val session: UInt, val task: Int) : FlexCommand
    data class AllApps(override val session: UInt) : FlexCommand
    data class Load(override val session: UInt, val memory: Boolean) : FlexCommand

    fun words(): String = when (this) {
        is Home -> "$FLEXDO_WORD $session HOME"
        is App -> "$FLEXDO_WORD $session APP $component ${bit(fill)}"
        is Tasks -> "$FLEXDO_WORD $session LIST"
        is Switch -> "$FLEXDO_WORD $session SWITCH $task"
        is Close -> "$FLEXDO_WORD $session CLOSE $task"
        is AllApps -> "$FLEXDO_WORD $session ALLAPPS"
        is Load -> "$FLEXDO_WORD $session LOAD ${bit(memory)}"
    }

    companion object {
        fun parse(line: String): FlexCommand? {
            val words = line.split(' ')
            if (words.size < 3 || words[0] != FLEXDO_WORD) return null
            val session = session(words[1]) ?: return null
            return when {
                words.size == 3 && words[2] == "HOME" -> Home(session)
                words.size == 5 && words[2] == "APP" && COMPONENT.matches(words[3]) ->
                    App(session, words[3], flag(words[4]) ?: return null)
                words.size == 3 && words[2] == "LIST" -> Tasks(session)
                words.size == 4 && words[2] == "SWITCH" -> Switch(session, task(words[3]) ?: return null)
                words.size == 4 && words[2] == "CLOSE" -> Close(session, task(words[3]) ?: return null)
                words.size == 3 && words[2] == "ALLAPPS" -> AllApps(session)
                words.size == 4 && words[2] == "LOAD" -> Load(session, flag(words[3]) ?: return null)
                else -> null
            }
        }
    }
}

/**
 * The command that starts the server with a display of its own: an argument list, no shell line.
 * It says its display on standard output, so it logs at `info`. No `max_size`: that would hold
 * every later resize to the first size.
 */
fun flexServerCommand(want: FlexWant, version: String, scid: Int): List<String> = serverList(
    version,
    scid,
    "info",
    listOfNotNull(
        "new_display=${want.width}x${want.height}" + if (want.density > 0u) "/${want.density}" else "",
        "flex_display=true",
        // AnyFlex brings its own; without them there is no taskbar of the phone's.
        "vd_system_decorations=false".takeIf { want.home == FlexHomeWant.ANYFLEX || !want.taskbar },
        "keep_active=true".takeIf { want.keepOn },
        "max_fps=${want.fps}",
        "video_bit_rate=${want.bitRate}",
    ),
    // A Flex always requires control permission: clipboard updates may be synced to the PC.
    clipboard = true,
)

private val NEW_DISPLAY = Regex("""New display: \d+x\d+/\d+ \(id=(\d{1,9})\)""")

/** The display of the server's line about it; never 0, the phone's own. */
fun newDisplayId(line: String): Int? =
    NEW_DISPLAY.find(line)?.groupValues?.get(1)?.toInt()?.takeIf { it > 0 }

/** `am start` for AnyFlex on [display], as over `adb` (`flex_home.rs`, `start_args`). */
fun startHomeCommand(display: Int): List<String> =
    listOf("am", "start", "--display", "$display", "-f", "0x18000000", "-n", FLEX_HOME_ACTIVITY)

/** `am start` for an app on [display], as over `adb` (`phone_hub/apps.rs`, `display_start_args`). */
fun startAppCommand(component: String, display: Int, fill: Boolean): List<String> =
    listOf("am", "start", "--display", "$display") +
        (if (fill) listOf("--windowingMode", "6") else emptyList()) +
        listOf("-n", component)

/** What `am` says when it did not do it (`phone_hub/apps.rs`, `am_command_failed`). */
fun amFailed(exit: Int, output: String): Boolean = exit != 0 ||
    listOf("Error:", "Exception", "Permission Denial", "does not exist").any { it in output } ||
    output.lineSequence().any { it.startsWith("error:") || it.startsWith("Unknown command") }

/** What Home does on an AnyFlex display. */
sealed interface HomeAction {
    data class Focus(val task: Int) : HomeAction
    data object Start : HomeAction
    data object Key : HomeAction
}

/**
 * Focus the AnyFlex task that is on this display, start one when there is none, and send the key
 * when the display's tasks could not be read. [dump] is `dumpsys activity activities`; ported
 * from `flex_home.rs` (`display_lines`, `plan_home`).
 */
fun planHome(dump: String, display: Int): HomeAction {
    for (line in displayLines(dump, display) ?: return HomeAction.Key) {
        val after = line.substringAfter("ActivityRecord{", "").substringAfter(FLEX_HOME_ACTIVITY, "")
        // `f}` marks an instance that is finishing.
        if (after.isEmpty() || " f}" in after) continue
        val task = after.trim().split(' ').first().takeIf { it.startsWith("t") } ?: continue
        return HomeAction.Focus(task.drop(1).trimEnd('}').toIntOrNull() ?: continue)
    }
    return HomeAction.Start
}

/** `null`: the key Home says it, with [display] as its own. */
fun homeCommand(action: HomeAction, display: Int): List<String> = when (action) {
    is HomeAction.Focus -> listOf("am", "task", "focus", "${action.task}")
    HomeAction.Start -> startHomeCommand(display)
    HomeAction.Key -> listOf("input", "-d", "$display", "keyevent", "3")
}

/** The package of the phone's own home, from `cmd package resolve-activity --brief`. */
fun homePackage(resolved: String): String? {
    val line = resolved.lineSequence().map { it.trim() }.lastOrNull { '/' in it } ?: return null
    return line.substringBefore('/').trim().takeIf { Regex("[A-Za-z0-9_.]+").matches(it) && '.' in it }
}

enum class PhonePower { Active, Locked, Asleep, Unknown }

private val LOCKED_WORDS = listOf(
    "mDreamingLockscreen=true",
    "mShowingLockscreen=true",
    "isStatusBarKeyguard=true",
    "mKeyguardShowing=true",
    "KeyguardStateMonitor: mIsShowing=true",
    "KeyguardShowing=true",
)

/**
 * From `dumpsys power` and `dumpsys window policy`; ported from `flex_watch.rs`
 * (`parse_phone_power_state`, the screen not turned off on purpose).
 */
fun phonePower(power: String, window: String): PhonePower {
    var awake: Boolean? = null
    var lit: Boolean? = null
    for (raw in power.lineSequence()) {
        val line = raw.trim()
        if (line.startsWith("mWakefulness=")) {
            val value = line.substringAfter('=').trim()
            if (value.equals("Awake", true)) awake = true
            if (value.equals("Asleep", true) || value.equals("Dozing", true)) awake = false
        } else if ("Display Power: state=OFF" in line || "Display Power: state=DOZE" in line) {
            lit = false
        } else if ("Display Power: state=ON" in line) {
            lit = true
        }
    }
    if (awake == false) return PhonePower.Asleep
    if (LOCKED_WORDS.any { it in power || it in window }) return PhonePower.Locked
    return when {
        lit == false -> PhonePower.Asleep
        awake == true || lit == true -> PhonePower.Active
        else -> PhonePower.Unknown
    }
}

/**
 * Whether the server's display [display] reads `state ON` in `dumpsys display`; null: not said.
 * Ported from `flex_orientation.rs` (`parse_virtual_display_on`).
 */
fun virtualDisplayOn(dumpsys: String, display: Int): Boolean? {
    var base: Boolean? = null
    for (line in dumpsys.lineSequence()) {
        if ("DisplayInfo{\"scrcpy\"" !in line) continue
        if (line.substringAfter("displayId ", "").takeWhile { it in '0'..'9' }.toIntOrNull() != display) continue
        val on = when (line.substringAfter(", state ", "").substringBefore(',').substringBefore('}').trim()) {
            "ON" -> true
            "OFF" -> false
            else -> null
        }
        // The override line is the live one.
        if ("mOverrideDisplayInfo" in line) return on
        base = base ?: on
    }
    return base
}

/** How often the helper looks at the phone's and the display's power. */
const val FLEX_LOOK_MS = 3_000L
/** A new server at most this often. */
const val FLEX_SERVER_APART_MS = 10_000L
private const val OFF_READS = 2

/**
 * What the helper does about a picture that would stay black (the causes of `flex_watch.rs`): a
 * new server for a display that stays dark under an awake, unlocked phone, once per wake and never
 * twice in [FLEX_SERVER_APART_MS]; a new key frame once the phone is back. [now] in milliseconds.
 */
class FlexWatch(private val now: () -> Long) {
    enum class Step { Nothing, Video, Server }

    private var off = 0
    private var spent = false
    private var away = false
    private var served = now()

    /** A server has started. */
    @Synchronized
    fun served() {
        served = now()
        off = 0
    }

    @Synchronized
    fun read(power: PhonePower, on: Boolean?): Step {
        if (power != PhonePower.Active) {
            off = 0
            if (power != PhonePower.Unknown) {
                spent = false
                away = true
            }
            return Step.Nothing
        }
        val back = away
        away = false
        if (on == true) spent = false
        off = if (on == false) off + 1 else 0
        if (off >= OFF_READS && !spent && now() - served >= FLEX_SERVER_APART_MS) {
            spent = true
            served()
            return Step.Server
        }
        return if (back) Step.Video else Step.Nothing
    }
}
