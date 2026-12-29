package dev.anyleap.companion.shell

import dev.anyleap.companion.data.inputLine
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.util.concurrent.LinkedBlockingQueue
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.InputAction
import uniffi.anyleap_proto.InputPanel
import uniffi.anyleap_proto.InputPoint
import uniffi.anyleap_proto.ScreenInput

private fun at(x: Int = 10, y: Int = 20, w: Int = 720, h: Int = 1600) =
    InputPoint(x.toUInt(), y.toUInt(), w.toUInt(), h.toUInt())

private fun touch(action: InputAction, finger: Int = 0, at: InputPoint = at()) =
    ScreenInput.Touch(finger.toUInt(), action, at, 1000u)

private fun mouse(action: InputAction, button: Int, buttons: Int, at: InputPoint = at()) =
    ScreenInput.Mouse(action, button.toUInt(), buttons.toUInt(), at)

private fun key(code: Int, down: Boolean = true) = ScreenInput.Key(down, code.toUInt(), 0u, 0u)

/** The server's messages as short words. */
private fun read(bytes: ByteArray): List<String> {
    val data = DataInputStream(bytes.inputStream())
    fun action(a: Int) = mapOf(0 to "down", 1 to "up", 2 to "move", 3 to "cancel", 7 to "hover")[a]
    fun text() = String(ByteArray(data.readInt()).also { data.readFully(it) })
    fun position() = "${data.readInt()},${data.readInt()} ${data.readShort()}x${data.readShort()}"
    return generateSequence { data.read().takeIf { it >= 0 } }.map { type ->
        when (type) {
            0 -> "key ${action(data.read())} ${data.readInt()}".also { data.readInt(); data.readInt() }
            1 -> "text ${text()}"
            2 -> {
                val a = action(data.read())
                val id = data.readLong()
                val p = position()
                data.readShort()
                "${if (id == -1L) "mouse" else "finger $id"} $a $p b=${data.readInt()} held=${data.readInt()}"
            }
            3 -> "scroll ${position()} h=${data.readShort()} v=${data.readShort()} held=${data.readInt()}"
            4 -> "back ${action(data.read())}"
            5 -> "notifications"
            8 -> "get clipboard ${data.read()}"
            9 -> "set clipboard ${data.readLong()} paste=${data.readBoolean()} ${text()}"
            10 -> "display ${data.readBoolean()}"
            11 -> "rotate"
            17 -> "key frame"
            21 -> "resize ${data.readUnsignedShort()}x${data.readUnsignedShort()}"
            else -> error("type $type")
        }
    }.toList()
}

class InputWriterTest {
    private var now = 0L
    private val out = ByteArrayOutputStream()
    private val replies = LinkedBlockingQueue<DeviceReply>()
    private val slept = mutableListOf<Long>()
    private val writer = InputWriter(out, replies, { now }, { slept.add(it); now += it })

    private fun send(vararg inputs: ScreenInput) = inputs.forEach { writer.apply(inputLine(it)!!) }

    private fun wrote() = read(out.toByteArray()).also { out.reset() }

    private fun pressFingerAndKey() {
        writer.size(720u, 1600u)
        send(touch(InputAction.DOWN), key(29))
        wrote()
    }

    private val lifted = listOf(
        "finger 0 cancel 10,20 720x1600 b=0 held=0",
        "finger 0 up 10,20 720x1600 b=0 held=0",
        "key up 29",
    )

    // Each cause of a lift by itself.

    @Test fun theLiftMessageLetsGo() {
        pressFingerAndKey()
        send(ScreenInput.Lift)
        assertEquals(lifted, wrote())
    }

    @Test fun theEndOfTheConnectionLetsGoAndNothingComesAfter() {
        pressFingerAndKey()
        writer.end()
        assertEquals(lifted, wrote())
        send(touch(InputAction.DOWN))
        writer.tick()
        writer.keyFrame()
        writer.end()
        assertEquals(emptyList<String>(), wrote())
    }

    @Test fun twoSecondsOfSilenceLetGoAndABeatKeepsIt() {
        pressFingerAndKey()
        now = QUIET_MS - 1
        writer.tick()
        send(ScreenInput.Held)
        now += QUIET_MS - 1
        writer.tick()
        assertEquals(emptyList<String>(), wrote())
        now += 1
        writer.tick()
        assertEquals(lifted, wrote())
    }

    @Test fun aTurnOfThePhoneDuringADragLiftsOnTheNewSizeAndTakesNoOldPosition() {
        writer.size(720u, 1600u)
        send(touch(InputAction.DOWN, at = at(700, 1500)), key(29))
        wrote()
        writer.size(1600u, 720u)
        assertEquals(
            listOf(
                "finger 0 cancel 700,719 1600x720 b=0 held=0",
                "finger 0 up 700,719 1600x720 b=0 held=0",
                "key up 29",
            ),
            wrote(),
        )
        // Made on the picture before the turn.
        send(touch(InputAction.MOVE), touch(InputAction.DOWN), touch(InputAction.UP))
        assertEquals(emptyList<String>(), wrote())
        send(touch(InputAction.DOWN, at = at(5, 6, 1600, 720)))
        assertEquals(listOf("finger 0 down 5,6 1600x720 b=0 held=0"), wrote())
    }

    @Test fun theMouseAndBackAreLiftedToo() {
        send(mouse(InputAction.DOWN, 2, 2), ScreenInput.Back(true))
        wrote()
        send(ScreenInput.Lift)
        assertEquals(
            listOf("mouse cancel 10,20 720x1600 b=0 held=2", "mouse up 10,20 720x1600 b=2 held=0", "back up"),
            wrote(),
        )
    }

    // What does not fit what is held ends clean.

    @Test fun aSecondDownForAFingerStartsOver() {
        send(touch(InputAction.DOWN), touch(InputAction.DOWN))
        assertEquals(
            listOf(
                "finger 0 down 10,20 720x1600 b=0 held=0",
                "finger 0 cancel 10,20 720x1600 b=0 held=0",
                "finger 0 up 10,20 720x1600 b=0 held=0",
                "finger 0 down 10,20 720x1600 b=0 held=0",
            ),
            wrote(),
        )
    }

    @Test fun aMouseThatHoldsSomethingElseThanWeDoStartsClean() {
        send(mouse(InputAction.DOWN, 1, 1))
        wrote()
        // Says that nothing is held after a right button that was never down.
        send(mouse(InputAction.UP, 2, 0))
        assertEquals(listOf("mouse cancel 10,20 720x1600 b=0 held=1", "mouse up 10,20 720x1600 b=1 held=0"), wrote())
        send(mouse(InputAction.DOWN, 1, 1))
        wrote()
        send(mouse(InputAction.MOVE, 0, 0))
        assertEquals(2, wrote().size)
        send(mouse(InputAction.HOVER, 0, 0))
        assertEquals(listOf("mouse hover 10,20 720x1600 b=0 held=0"), wrote())
        send(mouse(InputAction.DOWN, 1, 1))
        wrote()
        // Both held, says the PC: the left button's down was never seen.
        send(mouse(InputAction.DOWN, 4, 5 or 2))
        assertEquals(
            listOf(
                "mouse cancel 10,20 720x1600 b=0 held=1",
                "mouse up 10,20 720x1600 b=1 held=0",
                "mouse down 10,20 720x1600 b=4 held=4",
            ),
            wrote(),
        )
    }

    @Test fun aReleaseOfSomethingThatIsNotDownIsLeftOut() {
        send(touch(InputAction.UP), touch(InputAction.MOVE), key(29, down = false), mouse(InputAction.UP, 1, 0))
        send(ScreenInput.Back(false))
        assertEquals(emptyList<String>(), wrote())
    }

    // The server's formats.

    @Test fun keysPanelsAndTheDisplay() {
        writer.keyFrame()
        send(key(4), ScreenInput.Panel(InputPanel.NOTIFICATIONS), ScreenInput.Panel(InputPanel.ROTATE))
        send(ScreenInput.Screen(false))
        assertEquals(listOf("key frame", "key down 4", "notifications", "rotate", "display false"), wrote())
        writer.end()
        assertEquals(listOf("key up 4", "display true"), wrote())
    }

    @Test fun aTouchByteForByte() {
        send(touch(InputAction.DOWN, finger = 2))
        val expected = ByteArrayOutputStream().also {
            DataOutputStream(it).apply {
                writeByte(2); writeByte(0); writeLong(2)
                writeInt(10); writeInt(20); writeShort(720); writeShort(1600)
                writeShort(0xffff); writeInt(0); writeInt(0)
            }
        }.toByteArray()
        assertArrayEquals(expected, out.toByteArray())
    }

    @Test fun aWheelTurnIsASignedPartOfSixteen() {
        send(ScreenInput.Wheel(at(), -16f, 1f, 0u))
        assertEquals(listOf("scroll 10,20 720x1600 h=-32768 v=2048 held=0"), wrote())
    }

    // Text.

    @Test fun whatAKeyboardHasIsTypedInPieces() {
        send(ScreenInput.Text("a".repeat(301) + "\n"))
        assertEquals(listOf("text " + "a".repeat(300), "text a\n"), wrote())
    }

    @Test fun otherTextIsPastedAndTheClipboardPutBack() {
        replies.add(DeviceReply.Clipboard("before"))
        replies.add(DeviceReply.Ack(1))
        // The queue is emptied before the question, as with a late answer.
        val answers = replies.toList()
        replies.clear()
        val server = object : java.io.OutputStream() {
            override fun write(b: Int) = Unit
            override fun write(b: ByteArray) {
                out.write(b)
                if (b[0].toInt() == 9) replies.addAll(answers)
            }
        }
        val pasting = InputWriter(server, replies, { now }, { slept.add(it); now += it })
        pasting.apply(inputLine(ScreenInput.Text("é"))!!)
        assertEquals(listOf("get clipboard 0", "set clipboard 1 paste=true é"), wrote())
        // A second paste waits for the first one's key, and does not read its own text as old.
        pasting.apply(inputLine(ScreenInput.Text("ü"))!!)
        assertEquals(listOf(PASTE_GAP_MS), slept)
        assertEquals(listOf("set clipboard 2 paste=true ü"), wrote())
        now += RESTORE_MS
        pasting.tick()
        assertEquals(listOf("set clipboard 0 paste=false before"), wrote())
        pasting.end()
        assertEquals(emptyList<String>(), wrote())
    }

    @Test fun aClipboardThatCannotBeReadKeepsThePastedText() {
        val server = object : java.io.OutputStream() {
            override fun write(b: Int) = Unit
            override fun write(b: ByteArray) {
                out.write(b)
                if (b[0].toInt() == 9) replies.add(DeviceReply.Ack(1))
            }
        }
        val pasting = InputWriter(server, replies, { now }, { slept.add(it); now += it })
        pasting.apply(inputLine(ScreenInput.Text("é"))!!)
        wrote()
        now += RESTORE_MS
        pasting.tick()
        pasting.end()
        assertTrue(wrote().isEmpty())
    }

    @Test fun aFlexDisplayIsResizedAndTheMirrorIsNot() {
        send(ScreenInput.Resize(800u, 4096u))
        assertTrue(wrote().isEmpty())
        val flex = InputWriter(out, replies, { now }, { slept.add(it) }, flex = true)
        fun toFlex(vararg inputs: ScreenInput) = inputs.forEach { flex.apply(inputLine(it)!!) }
        toFlex(ScreenInput.Resize(800u, 4096u))
        assertEquals(listOf("resize 800x4096"), wrote())
        // The phone's own screen may be turned off for a Flex; panels and phone keys may not.
        toFlex(ScreenInput.Screen(false), ScreenInput.Panel(InputPanel.NOTIFICATIONS), key(26))
        assertEquals(listOf("display false"), wrote())
        toFlex(ScreenInput.Back(true))
        flex.end()
        assertEquals(listOf("key down 4", "key up 4", "display true"), wrote())
    }

    @Test fun aScreenOffStartIsSentAtTheStartAndPutBackAtTheEnd() {
        val off = InputWriter(out, replies, { now }, { slept.add(it) })
        off.begin(true)
        assertEquals(listOf("display false"), wrote())
        off.end()
        assertEquals(listOf("display true"), wrote())
        // A screen already turned on by the PC is not turned off again at the end.
        val on = InputWriter(out, replies, { now }, { slept.add(it) })
        on.begin(true)
        wrote()
        on.apply(inputLine(ScreenInput.Screen(true))!!)
        assertEquals(listOf("display true"), wrote())
        on.end()
        assertEquals(emptyList<String>(), wrote())
    }

    @Test fun everyClipboardTextThePcWritesIsReported() {
        val wroteTexts = mutableListOf<String>()
        val server = object : java.io.OutputStream() {
            override fun write(b: Int) = Unit
            override fun write(b: ByteArray) {
                out.write(b)
                if (b[0].toInt() == 8) replies.add(DeviceReply.Clipboard("before"))
                if (b[0].toInt() == 9) replies.add(DeviceReply.Ack(1))
            }
        }
        val pasting = InputWriter(
            server, replies, { now }, { slept.add(it); now += it },
            wroteClipboard = { wroteTexts.add(it) },
        )
        pasting.apply(inputLine(ScreenInput.Text("é"))!!)
        wrote()
        now += RESTORE_MS
        pasting.tick()
        wrote()
        assertEquals(listOf("é", "before"), wroteTexts)
    }

    @Test fun aDeadServerWhileTheScreenIsDarkWakesItAndClearsTheMark() {
        var broken = false
        val server = object : java.io.OutputStream() {
            override fun write(b: Int) {
                if (broken) throw java.io.IOException("dead")
            }
            override fun write(b: ByteArray, off: Int, len: Int) {
                if (broken) throw java.io.IOException("dead")
            }
        }
        val dark = mutableListOf<Boolean>()
        var woke = 0
        val off = InputWriter(
            server, replies, { now }, { slept.add(it); now += it },
            onDark = { dark.add(it) },
            wake = { woke++ },
        )
        off.begin(true)
        assertEquals(listOf(true), dark)
        broken = true
        off.end()
        assertEquals(1, woke)
        assertEquals(listOf(true, false), dark)
    }

    @Test fun whatTheServerAnswersIsRead() {
        val bytes = ByteArrayOutputStream().also {
            DataOutputStream(it).apply {
                writeByte(0); writeInt(2); writeBytes("ok")
                writeByte(1); writeLong(7)
            }
        }.toByteArray()
        val from = DataInputStream(bytes.inputStream())
        assertEquals(DeviceReply.Clipboard("ok"), from.readDeviceReply())
        assertEquals(DeviceReply.Ack(7), from.readDeviceReply())
        assertEquals(null, from.readDeviceReply())
    }
}
