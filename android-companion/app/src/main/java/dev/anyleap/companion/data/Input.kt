package dev.anyleap.companion.data

import java.util.Base64
import uniffi.anyleap_proto.InputAction
import uniffi.anyleap_proto.InputPanel
import uniffi.anyleap_proto.InputPoint
import uniffi.anyleap_proto.ScreenInput

/*
 * Input of a PC for the screen it sees through the phone helper (SPEC-45 §8): what the Companion
 * lets through, and the line it becomes on the connection to the helper. Input is typed all the
 * way; only the helper writes the server's bytes. Nothing here is ever logged.
 */

/** Of one line, newline not counted: the longest text in base64. */
const val MAX_INPUT_LINE = 6000
const val MAX_FINGERS = 10
private const val MAX_TEXT_BYTES = 4000
private const val MAX_SCROLL = 16f
/** Of a side of a Flex display (`FLEX_SIDE` in `video.rs`). */
private val RESIZE_SIDE = 320u..4096u
/** Home, Screenshot, Power, Recents and End call act on the whole phone: a Flex display has none. */
private val PHONE_KEYS = setOf(3u, 6u, 26u, 120u, 187u)
private const val BACK_KEY = 4u

/** Lift everything that is held. */
private const val LIFT_LINE = "L"

/** The keys a PC may press: what is on a keyboard, and the phone's own buttons. */
private val KEYS: Set<Int> = buildSet {
    // 6: End call (SPEC-45, Mirror only).
    addAll(listOf(3, 4, 6, 24, 25, 26, 55, 56, 61, 62, 66, 67, 81, 92, 93, 111, 112, 113, 114, 117, 118, 120, 122, 123, 124, 164, 187))
    addAll(7..16) // digits
    addAll(19..22) // arrows
    addAll(29..54) // letters
    addAll(57..60) // Alt and Shift
    addAll(68..77) // punctuation
    addAll(131..142) // F1 to F12
    addAll(144..163) // the number pad
}

/** Shift, Ctrl, Alt, Meta and the two locks: the bits of `KeyEvent`'s meta state a PC may set. */
private const val META_BITS = 0x3770F3

private fun InputPoint.valid() = w in 16u..4096u && h in 16u..4096u && x < w && y < h

fun validInput(input: ScreenInput): Boolean = when (input) {
    is ScreenInput.Touch -> input.finger < MAX_FINGERS.toUInt() && input.action != InputAction.HOVER &&
        input.pressure <= 1000u && input.at.valid()
    is ScreenInput.Mouse -> input.buttons <= 7u && input.at.valid() && when (input.action) {
        InputAction.DOWN, InputAction.UP -> input.button == 1u || input.button == 2u || input.button == 4u
        else -> input.button == 0u
    }
    is ScreenInput.Wheel -> input.at.valid() && input.buttons <= 7u &&
        input.dx in -MAX_SCROLL..MAX_SCROLL && input.dy in -MAX_SCROLL..MAX_SCROLL
    is ScreenInput.Key -> input.code.toInt() in KEYS && input.repeat <= 999u &&
        input.meta.toInt() and META_BITS.inv() == 0
    is ScreenInput.Text -> '\u0000' !in input.text && input.text.toByteArray().size in 1..MAX_TEXT_BYTES
    is ScreenInput.Resize -> input.width in RESIZE_SIDE && input.height in RESIZE_SIDE
    is ScreenInput.Back, is ScreenInput.Panel, is ScreenInput.Screen -> true
    ScreenInput.Lift, ScreenInput.Held -> true
    ScreenInput.Other -> false
}

/** What lets go of something: it is never held back. */
private fun ScreenInput.releases() = when (this) {
    is ScreenInput.Touch -> action == InputAction.UP
    is ScreenInput.Mouse -> action == InputAction.UP
    is ScreenInput.Back -> !down
    is ScreenInput.Key -> !down
    ScreenInput.Lift -> true
    else -> false
}

/**
 * [input] as it goes to the server, null when it does not. Only a Flex display is resized. It gets
 * nothing that acts on the phone's display content itself: no panel, none of the phone's own
 * buttons; Back is the key, because the server's own Back may press Power on a dark screen.
 * Turning the phone's physical screen off or on is allowed on a Flex (SPEC-45).
 */
fun inputFor(flex: Boolean, input: ScreenInput): ScreenInput? = when {
    !flex -> input.takeIf { it !is ScreenInput.Resize }
    input is ScreenInput.Panel -> null
    input is ScreenInput.Key && input.code in PHONE_KEYS -> null
    input is ScreenInput.Back -> ScreenInput.Key(input.down, BACK_KEY, 0u, 0u)
    else -> input
}

private val ACTIONS = mapOf(InputAction.DOWN to "d", InputAction.UP to "u", InputAction.MOVE to "m", InputAction.HOVER to "h")

private fun InputPoint.words() = "$x $y $w $h"

private fun Boolean.word() = if (this) "1" else "0"

fun inputLine(input: ScreenInput): String? = when (input) {
    is ScreenInput.Touch -> "T ${input.finger} ${ACTIONS[input.action]} ${input.at.words()} ${input.pressure}"
    is ScreenInput.Mouse -> "M ${ACTIONS[input.action]} ${input.button} ${input.buttons} ${input.at.words()}"
    is ScreenInput.Wheel -> "W ${input.at.words()} ${input.dx} ${input.dy} ${input.buttons}"
    is ScreenInput.Back -> "B ${input.down.word()}"
    is ScreenInput.Key -> "K ${input.down.word()} ${input.code} ${input.repeat} ${input.meta}"
    is ScreenInput.Text -> "X " + Base64.getEncoder().encodeToString(input.text.toByteArray())
    is ScreenInput.Panel -> if (input.what == InputPanel.NOTIFICATIONS) "P n" else "P r"
    is ScreenInput.Screen -> "S ${input.on.word()}"
    is ScreenInput.Resize -> "R ${input.width} ${input.height}"
    ScreenInput.Lift -> LIFT_LINE
    ScreenInput.Held -> "H"
    ScreenInput.Other -> null
}

/** The input of a line, within the limits; null for anything else. */
fun parseInput(line: String): ScreenInput? {
    val words = line.split(' ')
    fun word(i: Int): String? = words.getOrNull(i)
    fun number(i: Int): UInt? = word(i)
        ?.takeIf { it.isNotEmpty() && it.all { c -> c in '0'..'9' } }
        ?.toUIntOrNull()
    fun flag(i: Int): Boolean? = when (word(i)) {
        "1" -> true
        "0" -> false
        else -> null
    }
    fun action(i: Int): InputAction? = ACTIONS.entries.firstOrNull { it.value == word(i) }?.key
    fun point(i: Int): InputPoint? {
        val x = number(i) ?: return null
        val y = number(i + 1) ?: return null
        val w = number(i + 2) ?: return null
        val h = number(i + 3) ?: return null
        return InputPoint(x, y, w, h)
    }
    val input = when {
        words.size == 8 && words[0] == "T" -> ScreenInput.Touch(
            number(1) ?: return null,
            action(2) ?: return null,
            point(3) ?: return null,
            number(7) ?: return null,
        )
        words.size == 8 && words[0] == "M" -> ScreenInput.Mouse(
            action(1) ?: return null,
            number(2) ?: return null,
            number(3) ?: return null,
            point(4) ?: return null,
        )
        words.size == 8 && words[0] == "W" -> ScreenInput.Wheel(
            point(1) ?: return null,
            word(5)?.toFloatOrNull() ?: return null,
            word(6)?.toFloatOrNull() ?: return null,
            number(7) ?: return null,
        )
        words.size == 2 && words[0] == "B" -> ScreenInput.Back(flag(1) ?: return null)
        words.size == 5 && words[0] == "K" -> ScreenInput.Key(
            flag(1) ?: return null,
            number(2) ?: return null,
            number(3) ?: return null,
            number(4) ?: return null,
        )
        words.size == 2 && words[0] == "X" -> {
            val text = try {
                String(Base64.getDecoder().decode(words[1]))
            } catch (e: IllegalArgumentException) {
                return null
            }
            ScreenInput.Text(text)
        }
        words.size == 2 && words[0] == "P" -> ScreenInput.Panel(
            when (words[1]) {
                "n" -> InputPanel.NOTIFICATIONS
                "r" -> InputPanel.ROTATE
                else -> return null
            },
        )
        words.size == 2 && words[0] == "S" -> ScreenInput.Screen(flag(1) ?: return null)
        words.size == 3 && words[0] == "R" -> ScreenInput.Resize(
            number(1) ?: return null,
            number(2) ?: return null,
        )
        words.size == 1 && words[0] == LIFT_LINE -> ScreenInput.Lift
        words.size == 1 && words[0] == "H" -> ScreenInput.Held
        else -> null
    }
    return input?.takeIf(::validInput)
}

/** So many at once, and so many more each second. */
private class Bucket(private val size: Int, private val perSecond: Int) {
    private var left = size.toDouble()
    private var at = 0L

    fun take(now: Long): Boolean {
        left = minOf(size.toDouble(), left + (now - at) * perSecond / 1000.0)
        at = now
        if (left < 1) return false
        left -= 1
        return true
    }
}

/**
 * What of a PC's input goes on to the helper: of the kinds above, within their limits and rates,
 * and only while [allowed] says the PC may still control the phone, asked at every one. [now] in
 * milliseconds. [flex]: the input is for a Flex display ([inputFor]).
 */
class InputGate(
    private val now: () -> Long,
    private val allowed: () -> Boolean,
    private val flex: Boolean = false,
) {
    var dropped = 0
        private set
    private val all = Bucket(500, 1000)
    private val texts = Bucket(20, 20)
    private val turns = Bucket(5, 5)
    private val sizes = Bucket(10, 10)

    /** The helper's line, or null: dropped, and the session goes on. */
    @Synchronized
    fun line(sent: ScreenInput): String? {
        if (!allowed()) return drop()
        val input = inputFor(flex, sent) ?: return drop()
        val release = input.releases()
        if (!validInput(input)) {
            drop()
            // A release that cannot be passed on as it is must still let go.
            return if (release) LIFT_LINE else null
        }
        if (!release && input != ScreenInput.Held) {
            val time = now()
            val own = when (input) {
                is ScreenInput.Text -> texts
                is ScreenInput.Panel, is ScreenInput.Screen -> turns
                is ScreenInput.Resize -> sizes
                else -> null
            }
            if (own != null && !own.take(time) || !all.take(time)) return drop()
        }
        return inputLine(input)
    }

    private fun drop(): String? {
        dropped++
        return null
    }
}
