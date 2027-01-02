package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test
import uniffi.anyleap_proto.InputAction
import uniffi.anyleap_proto.InputPanel
import uniffi.anyleap_proto.InputPoint
import uniffi.anyleap_proto.ScreenInput

private fun at(x: Int = 10, y: Int = 20, w: Int = 720, h: Int = 1600) =
    InputPoint(x.toUInt(), y.toUInt(), w.toUInt(), h.toUInt())

private fun touch(finger: Int = 0, action: InputAction = InputAction.DOWN, at: InputPoint = at(), pressure: Int = 1000) =
    ScreenInput.Touch(finger.toUInt(), action, at, pressure.toUInt())

private fun mouse(action: InputAction, button: Int, buttons: Int) =
    ScreenInput.Mouse(action, button.toUInt(), buttons.toUInt(), at())

private fun wheel(dx: Float = 0f, dy: Float = 1f, buttons: Int = 0) =
    ScreenInput.Wheel(at(), dx, dy, buttons.toUInt())

private fun key(code: Int = 29, down: Boolean = true, repeat: Int = 0, meta: Int = 0) =
    ScreenInput.Key(down, code.toUInt(), repeat.toUInt(), meta.toUInt())

private fun text(value: String) = ScreenInput.Text(value)

class InputTest {
    private var now = 10_000L
    private var allowed = true
    private val gate = InputGate({ now }, { allowed })

    private fun passes(input: ScreenInput) = assertNotNull(input.javaClass.simpleName, gate.line(input))

    private fun dropped(input: ScreenInput) = assertNull(input.javaClass.simpleName, gate.line(input))

    @Test fun everyKindAtItsLimitsAndBeyondThem() {
        passes(touch(finger = 9, pressure = 1000, at = at(719, 1599)))
        passes(touch(at = at(0, 0, 16, 16)))
        passes(touch(at = at(4095, 4095, 4096, 4096), pressure = 0))
        dropped(touch(finger = 10))
        dropped(touch(pressure = 1001))
        dropped(touch(action = InputAction.HOVER))
        dropped(touch(at = at(720, 20)))
        dropped(touch(at = at(10, 1600)))
        dropped(touch(at = at(0, 0, 15, 16)))
        dropped(touch(at = at(0, 0, 16, 4097)))

        passes(mouse(InputAction.DOWN, 4, 7))
        passes(mouse(InputAction.HOVER, 0, 0))
        dropped(mouse(InputAction.DOWN, 3, 3))
        dropped(mouse(InputAction.DOWN, 0, 0))
        dropped(mouse(InputAction.MOVE, 1, 1))
        dropped(mouse(InputAction.DOWN, 1, 8))

        passes(wheel(dx = -16f, dy = 16f, buttons = 7))
        dropped(wheel(dy = 16.01f))
        dropped(wheel(dx = -16.01f))
        dropped(wheel(dy = Float.NaN))
        dropped(wheel(buttons = 8))

        passes(key(code = 3))
        passes(key(code = 6)) // End call (SPEC-45)
        passes(key(code = 187, repeat = 999, meta = 0x1 or 0x1000 or 0x200000))
        dropped(key(code = 223)) // sleep
        dropped(key(code = 224)) // wake up
        dropped(key(code = 0))
        dropped(key(repeat = 1000))
        dropped(key(meta = 0x400000))
        // End call is a Mirror key: a Flex session drops it (checked in FlexTest).
        assertNotNull(parseInput("K 1 6 0 0"))

        passes(text("a"))
        passes(text("é".repeat(2000)))
        dropped(text(""))
        dropped(text("é".repeat(2000) + "a"))
        dropped(text("a\u0000b"))

        passes(ScreenInput.Panel(InputPanel.ROTATE))
        passes(ScreenInput.Back(true))
        passes(ScreenInput.Screen(false))
        passes(ScreenInput.Held)
        dropped(ScreenInput.Other)
        assertEquals(24, gate.dropped)
        assertEquals(6, parseInput("K 1 6 0 0")?.let { (it as ScreenInput.Key).code.toInt() })
    }

    @Test fun aReleaseThatIsOutOfRangeLetsGoOfEverything() {
        assertEquals("L", gate.line(touch(action = InputAction.UP, at = at(720, 20))))
        assertEquals("L", gate.line(mouse(InputAction.UP, 3, 0)))
        assertEquals("L", gate.line(key(code = 223, down = false)))
        assertEquals(3, gate.dropped)
    }

    @Test fun tooManyPerSecondAreDroppedAndTheNextSecondTakesMore() {
        val move = touch(action = InputAction.MOVE)
        assertEquals(500, (0 until 600).count { gate.line(move) != null })
        now += 100
        assertEquals(100, (0 until 600).count { gate.line(move) != null })
    }

    @Test fun textAndTheTurningCommandsHaveTheirOwnLowerLimits() {
        assertEquals(20, (0 until 30).count { gate.line(text("a")) != null })
        assertEquals(5, (0 until 30).count { gate.line(ScreenInput.Panel(InputPanel.ROTATE)) != null })
        passes(touch())
    }

    @Test fun releasesPassWhenEverythingElseIsFull() {
        repeat(600) { gate.line(touch(action = InputAction.MOVE)) }
        passes(touch(action = InputAction.UP))
        passes(mouse(InputAction.UP, 1, 0))
        passes(key(down = false))
        passes(ScreenInput.Back(false))
        passes(ScreenInput.Lift)
        passes(ScreenInput.Held)
    }

    @Test fun withoutThePermissionNothingPassesBeforeDuringAndBetween() {
        allowed = false
        dropped(touch())
        dropped(key(code = 6))
        allowed = true
        passes(touch())
        allowed = false
        // Also what would only let go: the session ends, and the helper lifts.
        dropped(touch(action = InputAction.UP))
        dropped(ScreenInput.Lift)
        allowed = true
        passes(touch(action = InputAction.UP))
    }

    @Test fun twoPcsHaveNothingInCommon() {
        val other = InputGate({ now }, { false })
        passes(touch())
        assertNull(other.line(touch()))
        repeat(600) { gate.line(touch(action = InputAction.MOVE)) }
        val third = InputGate({ now }, { true })
        assertNotNull(third.line(touch()))
    }

    @Test fun everyInputComesOutOfItsLineAsItWentIn() {
        val all = listOf(
            touch(finger = 3, action = InputAction.MOVE, pressure = 500),
            mouse(InputAction.UP, 2, 1),
            wheel(dx = -0.5f, dy = 2.25f, buttons = 1),
            ScreenInput.Back(false),
            key(code = 66, down = false, repeat = 2, meta = 0x1000),
            text("made up \n\t é 漢 🙂"),
            ScreenInput.Panel(InputPanel.NOTIFICATIONS),
            ScreenInput.Panel(InputPanel.ROTATE),
            ScreenInput.Screen(true),
            ScreenInput.Lift,
            ScreenInput.Held,
        )
        for (input in all) assertEquals(input, parseInput(inputLine(input)!!))
    }

    @Test fun aLineThatIsNoneIsNoInput() {
        for (line in listOf(
            "", "T", "T 0 d 1 2 720", "T 0 x 1 2 720 1600 0", "T a d 1 2 720 1600 0", "X ***", "K 1 223 0 0",
            "Z", "KEY",
            // Trailing tokens are not ignored.
            "T 0 d 1 2 720 1600 0 extra", "B 1 1", "K 1 6 0 0 extra", "P n extra", "H extra", "S 1 1",
            // Booleans are exactly 0 or 1; panels are exactly n or r.
            "B true", "B 2", "S 2", "K yes 6 0 0", "P x", "P r extra",
            // Numbers are ASCII digits only, with no sign.
            "T +0 d 1 2 720 1600 0", "R +720 1600", "K 1 +6 0 0", "T 0 d -1 2 720 1600 0",
            "K 1 6 0 +0",
        )) {
            assertNull(line, parseInput(line))
        }
    }

    @Test fun theLongestTextFitsALine() {
        val line = inputLine(text("a".repeat(4000)))!!
        assertEquals(true, line.length <= MAX_INPUT_LINE)
    }
}
