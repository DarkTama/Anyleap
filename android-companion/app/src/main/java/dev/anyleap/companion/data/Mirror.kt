package dev.anyleap.companion.data

import java.io.BufferedInputStream
import java.io.DataInputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.Socket
import java.nio.ByteBuffer
import java.util.concurrent.LinkedBlockingQueue
import kotlin.concurrent.thread
import uniffi.anyleap_proto.DirectTarget
import uniffi.anyleap_proto.ScreenWant
import uniffi.anyleap_proto.TransferAnswer

/*
 * The screen through the phone helper (SPEC-45 §8). After the sign-in of `HelperProof.kt` the
 * Companion sends one line, `MIRROR <max_side> <fps> <bit_rate> h264 main`; `main` names the
 * display. Fixed words after it ask for more: `sound`, `awake` (stay awake), `touches` (show
 * touches), `screen_off` (start with the phone's screen dark) and `control` (this PC may
 * control the phone; clipboard updates and input are allowed). The helper answers `OK` and then
 * passes the mirror server's pictures on, or answers `NO`. Between pictures the helper may send
 * a clipboard note (SPEC-45). While they come the Companion may send the line `KEY` for a key
 * frame and the input lines of `Input.kt`. Closing the connection ends the server.
 */

const val MIRROR_WORD = "MIRROR"
/** The helper word that passes the running mirror's sound on a connection of its own (SPEC-50). */
const val MIRROR_AUDIO_WORD = "MIRROR_AUDIO"
/** The helper word that starts an audio-only mirror server and passes its sound (SPEC-50). */
const val SOUND_WORD = "SOUND"
/** How the core is answered for a mirror that takes input (`CONTROL_MIME` in `video.rs`). */
const val CONTROL_MIME = "video/h264;control"
const val KEY_LINE = "KEY"
/** Of one packet's payload, as on the PC (`video.rs`). */
const val MAX_PACKET = 4 shl 20
/** Lines that wait for the helper; more, and it takes none: the session ends. */
private const val WAITING_LINES = 512
/** Ends the thread that writes them. No line has a newline of its own. */
private const val NO_MORE = "\n"
const val SERVER_CLASS = "com.genymobile.scrcpy.Server"
/** The process name of a running mirror server: what a later helper looks for. */
const val SERVER_PROCESS = "anyleap_mirror"

private const val CONFIG_FLAG = 1L shl 62
private const val KEY_FLAG = 1L shl 61
private const val PTS_MASK = KEY_FLAG - 1

/** What the mirror server is started with: checked numbers and fixed words, nothing else. */
data class MirrorWant(
    val maxSide: Int,
    val fps: Int,
    val bitRate: Int,
    val sound: Boolean = false,
    val stayAwake: Boolean = false,
    val showTouches: Boolean = false,
    val screenOff: Boolean = false,
    val control: Boolean = false,
) {
    fun words() = buildString {
        append("$MIRROR_WORD $maxSide $fps $bitRate h264 main")
        if (sound) append(" sound")
        if (stayAwake) append(" awake")
        if (showTouches) append(" touches")
        if (screenOff) append(" screen_off")
        if (control) append(" control")
    }

    companion object {
        private val FLAGS = mapOf("sound" to 0, "awake" to 1, "touches" to 2, "screen_off" to 3, "control" to 4)

        /** Null for anything but the line of [words] with numbers within the limits and known flags. */
        fun parse(line: String): MirrorWant? {
            val words = line.split(' ')
            if (words.size < 6) return null
            if (words[0] != MIRROR_WORD || words[4] != "h264" || words[5] != "main") return null
            val flags = BooleanArray(5)
            for (i in 6 until words.size) {
                val bit = FLAGS[words[i]] ?: return null
                if (flags[bit]) return null
                flags[bit] = true
            }
            fun number(text: String, range: IntRange) =
                text.takeIf { it.isNotEmpty() && it.all { c -> c in '0'..'9' } }?.toIntOrNull()?.takeIf { it in range }
            return MirrorWant(
                number(words[1], 640..1920) ?: return null,
                number(words[2], 1..60) ?: return null,
                number(words[3], 500_000..20_000_000) ?: return null,
                flags[0],
                flags[1],
                flags[2],
                flags[3],
                flags[4],
            )
        }
    }
}

/**
 * The command that starts the mirror server of [version] on the main display: an argument list, no
 * shell line. It listens on a socket named after [scid]; its `CLASSPATH` is the server's file.
 * Only fixed flags are passed: showing touches and staying awake from the settings, and the
 * clipboard listener when this PC may control the phone (SPEC-45).
 */
fun serverCommand(want: MirrorWant, version: String, scid: Int): List<String> = serverList(
    version, scid, "error",
    listOfNotNull(
        "max_size=${want.maxSide}",
        "max_fps=${want.fps}",
        "video_bit_rate=${want.bitRate}",
        "show_touches=true".takeIf { want.showTouches },
        "stay_awake=true".takeIf { want.stayAwake },
    ),
    audio = want.sound,
    clipboard = want.control,
)

/** The audio-only mirror server (SPEC-50): raw PCM, 48 kHz stereo, output capture, no video. */
fun soundCommand(version: String, scid: Int): List<String> = listOf(
    "app_process", "/", "--nice-name=$SERVER_PROCESS", SERVER_CLASS, version,
    "scid=%08x".format(scid), "log_level=error", "tunnel_forward=true",
    "video=false", "audio=true", "audio_codec=raw", "audio_source=output", "control=false",
    "send_dummy_byte=true", "send_device_meta=false", "send_stream_meta=true", "send_frame_meta=true",
    "cleanup=false", "power_on=false", "clipboard_autosync=false",
)

/** The server's arguments, with [own] as what the two kinds of server do not share. */
fun serverList(
    version: String,
    scid: Int,
    logLevel: String,
    own: List<String>,
    audio: Boolean = false,
    clipboard: Boolean = false,
): List<String> = listOf(
    "app_process", "/", "--nice-name=$SERVER_PROCESS", SERVER_CLASS, version,
    "scid=%08x".format(scid), "log_level=$logLevel", "tunnel_forward=true",
    if (audio) "audio=true" else "audio=false", "control=true",
    "video_codec=h264", "video_codec_options=i-frame-interval=1",
) + (if (audio) listOf("audio_codec=raw", "audio_source=output") else emptyList()) + own + listOf(
    "send_dummy_byte=true", "send_device_meta=false", "send_stream_meta=true", "send_frame_meta=true",
    // No second process to clean up after it and no waking of the screen.
    "cleanup=false", "power_on=false",
    "clipboard_autosync=${if (clipboard) "true" else "false"}",
)

class ServerPacket(val config: Boolean, val key: Boolean, val ptsUs: Long, val payload: ByteArray)

/** One packet of the server, or null at an end between two. Anything else throws. */
fun DataInputStream.readServerPacket(): ServerPacket? {
    val first = read()
    if (first < 0) return null
    var flags = first.toLong()
    repeat(7) { flags = flags shl 8 or readUnsignedByte().toLong() }
    // The highest bit marks a packet of a session, which was not asked for.
    if (flags < 0) throw IOException("session packet")
    val size = readInt()
    if (size < 0 || size > MAX_PACKET) throw IOException("packet size")
    val payload = ByteArray(size)
    readFully(payload)
    return ServerPacket(flags and CONFIG_FLAG != 0L, flags and KEY_FLAG != 0L, flags and PTS_MASK, payload)
}

/** A note on the helper's stream that is no picture: the phone's clipboard text (SPEC-45). */
const val NOTE_CLIPBOARD = 1L
/** The longest clipboard note; one above it is dropped and never sent. */
const val MAX_CLIPBOARD_NOTE = 64 * 1024

/** One clipboard note of the helper's stream: `[u64 BE: top bit | kind][u32 len][UTF-8]`. */
fun clipboardNote(text: String): ByteArray {
    val bytes = text.toByteArray()
    val out = java.io.ByteArrayOutputStream()
    java.io.DataOutputStream(out).apply {
        writeLong(Long.MIN_VALUE or NOTE_CLIPBOARD)
        writeInt(bytes.size)
        write(bytes)
    }
    return out.toByteArray()
}

/**
 * One frame of the helper's stream: a picture packet, or a clipboard note given to [clipboard].
 * Null at the end between two frames. A broken or unknown frame throws.
 */
fun DataInputStream.readMirrorFrame(clipboard: (String) -> Unit): ServerPacket? {
    while (true) {
        val first = read()
        if (first < 0) return null
        var flags = first.toLong()
        repeat(7) { flags = flags shl 8 or readUnsignedByte().toLong() }
        if (flags < 0) {
            val kind = flags and Long.MAX_VALUE
            if (kind != NOTE_CLIPBOARD) throw IOException("note kind")
            val size = readInt()
            if (size < 0 || size > MAX_CLIPBOARD_NOTE) throw IOException("note size")
            val bytes = ByteArray(size)
            readFully(bytes)
            clipboard(String(bytes, Charsets.UTF_8))
            continue
        }
        val size = readInt()
        if (size < 0 || size > MAX_PACKET) throw IOException("packet size")
        val payload = ByteArray(size)
        readFully(payload)
        return ServerPacket(flags and CONFIG_FLAG != 0L, flags and KEY_FLAG != 0L, flags and PTS_MASK, payload)
    }
}

/**
 * Passes the server's pictures on from [input] to [out], until [input] ends. The server also names
 * the codec and, before the pictures of each size, that size: [size] hears it, the rest is taken
 * out, so that [out] gets the packets of [readServerPacket] and nothing else.
 */
fun passVideo(input: InputStream, out: OutputStream, size: (width: Int, height: Int) -> Unit) {
    val data = DataInputStream(BufferedInputStream(input))
    // The codec: there is only one.
    data.readInt()
    while (true) {
        val first = data.read()
        if (first < 0) return
        val start = ByteArray(4).also {
            it[0] = first.toByte()
            data.readFully(it, 1, 3)
        }
        // The highest bit marks the size of the pictures that follow.
        if (first and 0x80 != 0) {
            val width = data.readInt()
            size(width, data.readInt())
            continue
        }
        val rest = ByteArray(8).also { data.readFully(it) }
        val length = ByteBuffer.wrap(rest, 4, 4).int
        if (length < 0 || length > MAX_PACKET) throw IOException("packet size")
        val packet = ByteArray(12 + length)
        start.copyInto(packet)
        rest.copyInto(packet, 4)
        data.readFully(packet, 12, length)
        out.write(packet)
        out.flush()
    }
}

/** What a PC asked the screen for, and by which way it is shown. `sound`: sound asked too. */
data class ScreenAsk(
    val want: ScreenWant,
    val helper: Boolean,
    val control: Boolean = false,
    val sound: Boolean = false,
    val stayAwake: Boolean = false,
    val showTouches: Boolean = false,
    val screenOff: Boolean = false,
    /** The single-use direct media target of this request, when the PC offered one (SPEC-52). */
    val direct: DirectTarget? = null,
)

/**
 * Whether a clipboard update seen on a running mirror or Flex may go to [pcId] (SPEC-45): only
 * the owning PC of a session that may control the phone (and still may right now).
 */
fun clipboardForwardAllowed(
    control: Boolean,
    running: Boolean,
    owner: String?,
    pcId: String?,
    mayControl: Boolean,
): Boolean = control && running && owner != null && owner == pcId && mayControl

/**
 * Whether [pcId] may attach sound to a running helper mirror (SPEC-50): only the exact owning
 * PC of an active mirror session, and only when that session was started with sound.
 */
fun soundAttachAllowed(ownerPc: String?, pcId: String, sound: Boolean, active: Boolean): Boolean =
    sound && active && ownerPc == pcId

/**
 * The answer to `FromPc.Mirror` that needs no session, or null when the session takes it.
 * [ready]: the helper answered at the last look. [projected]: a consent of Android's is held.
 * [refused]: this PC was stopped here and may only ask anew by its user.
 */
fun mirrorRefusal(
    ready: Boolean,
    retry: Boolean,
    state: SessionState<*>,
    pcId: String,
    projected: Boolean,
    refused: Boolean,
): TransferAnswer? = when {
    // A retry never begins a question: the session it belongs to is gone.
    retry && state == SessionState.Idle && !refused -> TransferAnswer.Failed
    !ready -> TransferAnswer.Gone
    // The PC holds a session with Android's consent: it goes on that way.
    projected && state.owner == pcId -> TransferAnswer.Gone
    else -> null
}

/** The PC of the session or question, if there is one. */
val SessionState<*>.owner: String?
    get() = when (this) {
        SessionState.Idle -> null
        is SessionState.Asking<*> -> pcId
        is SessionState.Running -> pcId
        is SessionState.Waiting -> pcId
    }

/**
 * Carries the server's packets from the helper's connection into the pipe of one stream. [awake]
 * holds the screen on while pictures are being sent: true once the helper said yes, false on every
 * end.
 */
class MirrorFeed(
    /** Blocks until the helper says yes; null: it did not. */
    private val open: () -> Socket?,
    private val writer: PacketWriter,
    private val awake: (Boolean) -> Unit,
    private val onOpened: () -> Unit,
    /** The other side ended it, not [close]. [opened]: after the helper had said yes. */
    private val onEnd: (opened: Boolean) -> Unit,
    /** A first attempt at the PC's direct TLS channel (SPEC-52); null falls back to [open]. */
    private val openDirect: (() -> Socket?)? = null,
    /** The phone's clipboard text, forwarded only with the permission in the mirror's session. */
    private val clipboard: (String) -> Unit = {},
) {
    @Volatile
    var isDirect: Boolean = false
        private set
    private var socket: Socket? = null
    private var closed = false
    /** Written by a thread of their own: nobody waits for the helper to take one. */
    private val lines = LinkedBlockingQueue<String>(WAITING_LINES)

    fun start() {
        thread(isDaemon = true, name = "mirror-feed") { run() }
    }

    private fun run() {
        var opened = false
        try {
            val direct = openDirect?.invoke()
            isDirect = direct != null
            val connected = direct ?: open() ?: return
            synchronized(this) {
                if (closed) return connected.close()
                socket = connected
                awake(true)
            }
            thread(isDaemon = true, name = "mirror-lines") { write(connected) }
            opened = true
            onOpened()
            val input = DataInputStream(BufferedInputStream(connected.getInputStream()))
            while (true) {
                val packet = input.readMirrorFrame(clipboard) ?: break
                if (!writer.offer(packet.config, packet.key, packet.ptsUs, packet.payload)) keyFrame()
            }
        } catch (e: IOException) {
            // An end like any other.
        } finally {
            val byItself = synchronized(this) { !closed }
            close()
            if (byItself) onEnd(opened)
        }
    }

    private fun write(to: Socket) {
        try {
            while (true) {
                val line = lines.take()
                if (line == NO_MORE) return
                to.writeLine(line)
            }
        } catch (e: IOException) {
            // The reader ends with the connection.
            runCatching { to.close() }
        }
    }

    fun keyFrame() {
        lines.offer(KEY_LINE)
    }

    /**
     * One line of input to the helper, in the order of the calls. A helper that takes none for so
     * long that they pile up ends the session, which lets go of everything.
     */
    fun send(line: String) {
        synchronized(this) {
            if (!lines.offer(line)) runCatching { socket?.close() }
        }
    }

    /** Ends it and releases the screen. Returns at once; any thread, any number of times. */
    fun close() {
        synchronized(this) {
            if (closed) return
            closed = true
            runCatching { socket?.close() }
            // What was not written yet is for nobody: the helper lifts all when the connection ends.
            lines.clear()
            lines.offer(NO_MORE)
            awake(false)
        }
        writer.finish()
    }
}
