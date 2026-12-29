package dev.anyleap.companion.data

import java.io.BufferedInputStream
import java.io.DataInputStream
import java.io.IOException
import java.net.Socket
import kotlin.concurrent.thread
import uniffi.anyleap_proto.ScreenWant
import uniffi.anyleap_proto.TransferAnswer

/*
 * The screen through the phone helper (SPEC-45 §8). After the sign-in of `HelperProof.kt` the
 * Companion sends one line, `MIRROR <max_side> <fps> <bit_rate> h264 main`; `main` names the
 * display. The helper answers `OK` and then passes the mirror server's packets on unchanged, or
 * answers `NO`. While they come the Companion may send the line `KEY` for a key frame. Closing the
 * connection ends the server.
 */

const val MIRROR_WORD = "MIRROR"
const val KEY_LINE = "KEY"
/** Of one packet's payload, as on the PC (`video.rs`). */
const val MAX_PACKET = 4 shl 20
const val SERVER_CLASS = "com.genymobile.scrcpy.Server"
/** The process name of a running mirror server: what a later helper looks for. */
const val SERVER_PROCESS = "anyleap_mirror"

private const val CONFIG_FLAG = 1L shl 62
private const val KEY_FLAG = 1L shl 61
private const val PTS_MASK = KEY_FLAG - 1

/** What the mirror server is started with: checked numbers, nothing else. */
data class MirrorWant(val maxSide: Int, val fps: Int, val bitRate: Int) {
    fun words() = "$MIRROR_WORD $maxSide $fps $bitRate h264 main"

    companion object {
        /** Null for anything but exactly the line of [words] with numbers within the limits. */
        fun parse(line: String): MirrorWant? {
            val words = line.split(' ')
            if (words.size != 6 || words[0] != MIRROR_WORD || words[4] != "h264" || words[5] != "main") return null
            fun number(text: String, range: IntRange) =
                text.takeIf { it.isNotEmpty() && it.all { c -> c in '0'..'9' } }?.toIntOrNull()?.takeIf { it in range }
            return MirrorWant(
                number(words[1], 640..1920) ?: return null,
                number(words[2], 1..60) ?: return null,
                number(words[3], 500_000..20_000_000) ?: return null,
            )
        }
    }
}

/**
 * The command that starts the mirror server of [version] on the main display: an argument list, no
 * shell line. It listens on a socket named after [scid]; its `CLASSPATH` is the server's file.
 */
fun serverCommand(want: MirrorWant, version: String, scid: Int): List<String> = listOf(
    "app_process", "/", "--nice-name=$SERVER_PROCESS", SERVER_CLASS, version,
    "scid=%08x".format(scid), "log_level=error", "tunnel_forward=true", "audio=false", "control=true",
    "video_codec=h264", "video_codec_options=i-frame-interval=1",
    "max_size=${want.maxSide}", "max_fps=${want.fps}", "video_bit_rate=${want.bitRate}",
    "send_dummy_byte=true", "send_device_meta=false", "send_stream_meta=false", "send_frame_meta=true",
    // No second process to clean up after it, no waking of the screen, nothing of the clipboard.
    "cleanup=false", "power_on=false", "clipboard_autosync=false",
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

/** What a PC asked the screen for, and by which way it is shown. */
data class ScreenAsk(val want: ScreenWant, val helper: Boolean)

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
) {
    private var socket: Socket? = null
    private var closed = false

    fun start() {
        thread(isDaemon = true, name = "mirror-feed") { run() }
    }

    private fun run() {
        var opened = false
        try {
            val connected = open() ?: return
            synchronized(this) {
                if (closed) return connected.close()
                socket = connected
                awake(true)
            }
            opened = true
            onOpened()
            val input = DataInputStream(BufferedInputStream(connected.getInputStream()))
            while (true) {
                val packet = input.readServerPacket() ?: break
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

    fun keyFrame() {
        synchronized(this) { runCatching { socket?.writeLine(KEY_LINE) } }
    }

    /** Ends it and releases the screen. Returns at once; any thread, any number of times. */
    fun close() {
        synchronized(this) {
            if (closed) return
            closed = true
            runCatching { socket?.close() }
            awake(false)
        }
        writer.finish()
    }
}
