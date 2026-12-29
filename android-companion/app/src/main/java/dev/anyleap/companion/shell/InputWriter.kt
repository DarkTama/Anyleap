package dev.anyleap.companion.shell

import dev.anyleap.companion.data.MAX_FINGERS
import dev.anyleap.companion.data.inputFor
import dev.anyleap.companion.data.parseInput
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.IOException
import java.io.OutputStream
import java.util.concurrent.BlockingQueue
import java.util.concurrent.TimeUnit
import uniffi.anyleap_proto.InputAction
import uniffi.anyleap_proto.InputPanel
import uniffi.anyleap_proto.InputPoint
import uniffi.anyleap_proto.ScreenInput

/*
 * The mirror server's control connection, written and read by the helper (SPEC-45 §8). Big
 * endian. The server's own device only: no app start, no file, no device of its own.
 */

// What goes to the server.
private const val KEYCODE = 0
private const val TEXT = 1
private const val TOUCH = 2
private const val SCROLL = 3
private const val BACK_OR_SCREEN_ON = 4
private const val EXPAND_NOTIFICATIONS = 5
private const val GET_CLIPBOARD = 8
private const val SET_CLIPBOARD = 9
private const val DISPLAY_POWER = 10
private const val ROTATE = 11
/** Makes the encoder start over, with a key frame. */
private const val RESET_VIDEO = 17
/** Of the server's own display only (`flex_display`). */
private const val RESIZE_DISPLAY = 21

private const val DOWN = 0
private const val UP = 1
private const val MOVE = 2
private const val CANCEL = 3
private const val HOVER_MOVE = 7

/** The server's id of the mouse's pointer. */
private const val MOUSE = -1L
private const val FULL_PRESSURE = 1000
private const val MAX_KEYS = 32
/** The server takes no longer text in one message. */
private const val TEXT_PIECE = 300
/** Of the clipboard the server answers with. */
private const val MAX_CLIPBOARD = 1 shl 20

/** Nothing heard for this long while something is held: the PC's window hangs. */
const val QUIET_MS = 2_000L
/** The paste key is pressed by the server after it answers: the next one waits this long. */
const val PASTE_GAP_MS = 150L
/** From the last paste to the old clipboard. */
const val RESTORE_MS = 500L
private const val REPLY_MS = 1_000L

/** What the server says back on the control connection. */
sealed interface DeviceReply {
    data class Clipboard(val text: String) : DeviceReply
    data class Ack(val seq: Long) : DeviceReply
}

/** Null at the end, or at a kind that is not asked for. */
fun DataInputStream.readDeviceReply(): DeviceReply? = when (read()) {
    0 -> {
        val size = readInt()
        if (size < 0 || size > MAX_CLIPBOARD) throw IOException("clipboard size")
        DeviceReply.Clipboard(String(ByteArray(size).also { readFully(it) }))
    }
    1 -> DeviceReply.Ack(readLong())
    else -> null
}

/**
 * Turns the Companion's lines into the server's messages and keeps what they hold down, so that
 * nothing stays pressed however the session ends. [replies]: what the server said back. [now] in
 * milliseconds. [flex]: the server has a display of its own ([inputFor]).
 */
class InputWriter(
    private val out: OutputStream,
    private val replies: BlockingQueue<DeviceReply>,
    private val now: () -> Long,
    private val sleep: (Long) -> Unit = Thread::sleep,
    private val flex: Boolean = false,
    /** Every text this writer sets on the phone's clipboard (a paste or the put back). */
    private val wroteClipboard: (String) -> Unit = {},
    /** Whether this writer has the phone's physical display dark. */
    private val onDark: (Boolean) -> Unit = {},
    /** Turns the phone's display on when its server can no longer be told to. */
    private val wake: () -> Unit = {},
) {
    private val fingers = LinkedHashMap<Int, InputPoint>()
    private var buttons = 0
    private var mouseAt: InputPoint? = null
    private var back = false
    private val keys = LinkedHashSet<Int>()
    private var size: Pair<UInt, UInt>? = null
    private var heard = now()
    private var dark = false
    /** The clipboard as it was before the first paste that is not yet undone. */
    private var saved: String? = null
    private var pastedAt: Long? = null
    private var seq = 0L
    private var ended = false
    /** True while the old clipboard is read back for a paste; that reply is not a phone copy. */
    @Volatile
    var readingClipboard = false
        private set

    /** The size of the pictures, told before the first one of that size. */
    @Synchronized
    fun size(width: UInt, height: UInt) {
        if (ended) return
        val new = width to height
        if (size != null && size != new) {
            // The server takes no position of another size: what is down is lifted on the new one.
            fun InputPoint.moved() = InputPoint(minOf(x, width - 1u), minOf(y, height - 1u), width, height)
            fingers.entries.forEach { it.setValue(it.value.moved()) }
            mouseAt = mouseAt?.moved()
            lift()
        }
        size = new
    }

    /** One line of the Companion. Anything that is none is left out. */
    @Synchronized
    fun apply(line: String) {
        if (ended) return
        // Checked here too: this is where the server's bytes are written.
        val input = inputFor(flex, parseInput(line) ?: return) ?: return
        heard = now()
        val at = when (input) {
            is ScreenInput.Touch -> input.at
            is ScreenInput.Mouse -> input.at
            is ScreenInput.Wheel -> input.at
            else -> null
        }
        // Made on the picture before a turn: it would land somewhere else.
        if (at != null && size != null && at.w to at.h != size) return
        when (input) {
            is ScreenInput.Touch -> touch(input)
            is ScreenInput.Mouse -> mouse(input)
            is ScreenInput.Wheel -> {
                if (input.buttons.toInt() != buttons) lift()
                scroll(input)
            }
            is ScreenInput.Back -> if (input.down != back) {
                back = input.down
                send(BACK_OR_SCREEN_ON) { writeByte(if (input.down) DOWN else UP) }
            }
            is ScreenInput.Key -> key(input)
            is ScreenInput.Text -> text(input.text)
            is ScreenInput.Panel ->
                send(if (input.what == InputPanel.NOTIFICATIONS) EXPAND_NOTIFICATIONS else ROTATE)
            is ScreenInput.Screen -> {
                display(input.on)
                val off = !input.on
                if (dark != off) {
                    dark = off
                    onDark(off)
                }
            }
            is ScreenInput.Resize -> send(RESIZE_DISPLAY) {
                writeShort(input.width.toInt())
                writeShort(input.height.toInt())
            }
            ScreenInput.Lift -> lift()
            ScreenInput.Held, ScreenInput.Other -> Unit
        }
    }

    /** Starts with the phone's screen dark when asked (SPEC-45); put back by [end]. */
    @Synchronized
    fun begin(screenOff: Boolean) {
        if (ended || !screenOff || dark) return
        dark = true
        onDark(true)
        display(false)
    }

    /** To be called several times a second. */
    @Synchronized
    fun tick() {
        if (ended) return
        if (held() && now() - heard >= QUIET_MS) lift()
        if (now() - (pastedAt ?: return) >= RESTORE_MS) restore()
    }

    @Synchronized
    fun keyFrame() {
        if (!ended) send(RESET_VIDEO)
    }

    /** Lets go of everything and puts back what was changed. Nothing is written afterwards. */
    @Synchronized
    fun end() {
        if (ended) return
        ended = true
        readingClipboard = false
        val wasDark = dark
        try {
            lift()
            if (saved != null) pause()
            restore()
            if (dark) {
                display(true)
                dark = false
                onDark(false)
            }
        } catch (e: IOException) {
            // The server is gone, and what it held with it. A display it left dark is woken
            // by the helper itself, without the server.
            if (wasDark) {
                dark = false
                onDark(false)
                wake()
            }
        }
    }

    private fun held() = fingers.isNotEmpty() || buttons != 0 || back || keys.isNotEmpty()

    private fun touch(input: ScreenInput.Touch) {
        val finger = input.finger.toInt()
        val pressure = input.pressure.toInt()
        when (input.action) {
            InputAction.DOWN -> {
                if (finger in fingers) lift()
                if (fingers.size + (if (buttons != 0) 1 else 0) >= MAX_FINGERS) return
                fingers[finger] = input.at
                pointer(DOWN, finger.toLong(), input.at, pressure)
            }
            InputAction.MOVE -> if (finger in fingers) {
                fingers[finger] = input.at
                pointer(MOVE, finger.toLong(), input.at, pressure)
            }
            InputAction.UP -> if (fingers.remove(finger) != null) pointer(UP, finger.toLong(), input.at, 0)
            InputAction.HOVER -> Unit
        }
    }

    /** [input] says what is held after it. A PC that holds something else than we do starts clean. */
    private fun mouse(input: ScreenInput.Mouse) {
        val button = input.button.toInt()
        val after = input.buttons.toInt()
        when (input.action) {
            InputAction.DOWN -> {
                if (buttons and button != 0 || after != buttons or button) lift()
                buttons = buttons or button
                mouseAt = input.at
                pointer(DOWN, MOUSE, input.at, FULL_PRESSURE, button, buttons)
            }
            InputAction.UP -> if (buttons and button != 0 && after == buttons and button.inv()) {
                buttons = after
                pointer(UP, MOUSE, input.at, 0, button, buttons)
            } else {
                lift()
            }
            InputAction.MOVE, InputAction.HOVER -> {
                if (after != buttons) return lift()
                mouseAt = input.at
                val down = buttons != 0
                pointer(if (down) MOVE else HOVER_MOVE, MOUSE, input.at, if (down) FULL_PRESSURE else 0, 0, buttons)
            }
        }
    }

    private fun key(input: ScreenInput.Key) {
        val code = input.code.toInt()
        if (input.down) {
            if (code !in keys && keys.size >= MAX_KEYS) return
            keys.add(code)
        } else if (!keys.remove(code)) {
            return
        }
        keycode(if (input.down) DOWN else UP, code, input.repeat.toInt(), input.meta.toInt())
    }

    private fun lift() {
        fingers.forEach { (finger, at) ->
            pointer(CANCEL, finger.toLong(), at, 0)
            pointer(UP, finger.toLong(), at, 0)
        }
        fingers.clear()
        mouseAt?.let { at ->
            for (button in intArrayOf(4, 2, 1)) {
                if (buttons and button == 0) continue
                pointer(CANCEL, MOUSE, at, 0, 0, buttons)
                buttons = buttons and button.inv()
                pointer(UP, MOUSE, at, 0, button, buttons)
            }
        }
        buttons = 0
        if (back) {
            back = false
            send(BACK_OR_SCREEN_ON) { writeByte(UP) }
        }
        keys.forEach { keycode(UP, it, 0, 0) }
        keys.clear()
    }

    /** What the server can type is typed; the rest is pasted, and the clipboard put back later. */
    private fun text(text: String) {
        if (text.all { it in ' '..'~' || it == '\t' || it == '\n' }) {
            text.chunked(TEXT_PIECE).forEach { piece -> send(TEXT) { bytes(piece) } }
            return
        }
        pause()
        val first = saved == null
        if (first) {
            replies.clear()
            readingClipboard = true
            send(GET_CLIPBOARD) { writeByte(0) }
        }
        val id = ++seq
        clipboard(id, true, text)
        if (first) {
            saved = before(id)
            readingClipboard = false
        }
        pastedAt = now()
    }

    private fun pause() {
        val wait = (pastedAt ?: return) + PASTE_GAP_MS - now()
        if (wait > 0) sleep(wait)
    }

    /** What the server told before it acknowledged [id] is what the clipboard held; null: unread. */
    private fun before(id: Long): String? {
        var old: String? = null
        while (true) {
            when (val reply = replies.poll(REPLY_MS, TimeUnit.MILLISECONDS) ?: return old) {
                is DeviceReply.Clipboard -> old = reply.text
                is DeviceReply.Ack -> if (reply.seq == id) return old
            }
        }
    }

    private fun restore() {
        saved?.let { clipboard(0, false, it) }
        saved = null
        pastedAt = null
    }

    private fun clipboard(id: Long, paste: Boolean, text: String) {
        wroteClipboard(text)
        send(SET_CLIPBOARD) {
            writeLong(id)
            writeBoolean(paste)
            bytes(text)
        }
    }

    private fun display(on: Boolean) = send(DISPLAY_POWER) { writeBoolean(on) }

    private fun keycode(action: Int, code: Int, repeat: Int, meta: Int) = send(KEYCODE) {
        writeByte(action)
        writeInt(code)
        writeInt(repeat)
        writeInt(meta)
    }

    private fun pointer(action: Int, id: Long, at: InputPoint, pressure: Int, button: Int = 0, held: Int = 0) =
        send(TOUCH) {
            writeByte(action)
            writeLong(id)
            position(at)
            // Sixteen bits behind the point; the highest value is one.
            writeShort(if (pressure >= FULL_PRESSURE) 0xffff else pressure * 0x10000 / FULL_PRESSURE)
            writeInt(button)
            writeInt(held)
        }

    private fun scroll(input: ScreenInput.Wheel) = send(SCROLL) {
        position(input.at)
        // In sixteenths of the server's range, a signed fraction.
        fun part(v: Float) = (v / 16f * 0x8000).toInt().coerceIn(-0x8000, 0x7fff)
        writeShort(part(input.dx))
        writeShort(part(input.dy))
        writeInt(input.buttons.toInt())
    }

    private fun DataOutputStream.position(at: InputPoint) {
        writeInt(at.x.toInt())
        writeInt(at.y.toInt())
        writeShort(at.w.toInt())
        writeShort(at.h.toInt())
    }

    private fun DataOutputStream.bytes(text: String) {
        val utf8 = text.toByteArray()
        writeInt(utf8.size)
        write(utf8)
    }

    /** One message in one write. */
    private fun send(type: Int, body: DataOutputStream.() -> Unit = {}) {
        val message = ByteArrayOutputStream()
        DataOutputStream(message).apply {
            writeByte(type)
            body()
        }
        out.write(message.toByteArray())
        out.flush()
    }
}
