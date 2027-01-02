package dev.anyleap.companion.data

import java.io.IOException
import java.io.InputStream
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.net.SocketTimeoutException
import java.nio.ByteBuffer
import java.security.MessageDigest
import java.security.SecureRandom
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/*
 * The sign-in of the Companion at its helper (SPEC-45 §4.3), over loopback, one line each:
 *   app    HELLO <app nonce>
 *   helper HELPER <helper nonce> <helper's proof>
 *   app    APP <app's proof>
 *   helper OK
 *   app    <word>
 *   helper <answer>
 * Each side proves that it knows the token over both fresh nonces; the token is never sent.
 */

/** Of the whole sign-in, not of one read. */
const val SIGN_IN_MS = 3_000L
const val MAX_LINE = 200
/** Of an authenticated command line after sign-in (`DIRECT_MIRROR` / `DIRECT_FLEX` carry 64-hex
 * fingerprint and token plus the mirror/Flex arguments, ~260 bytes). */
const val MAX_COMMAND_LINE = 512
/** Of the answer to a Flex command, read only after both sides have proved themselves: 64 tasks
 * with names of 255 are less than 24 KiB. */
const val MAX_FLEX_REPLY = 32 * 1024

/** Of the answer to a word: the helper runs `pm` before it answers. */
private const val ANSWER_MS = 10_000L
private const val CONTEXT = "AnyLeap helper sign-in v1"
private const val NONCE_BYTES = 32

enum class Role { App, Helper }

/** All the helper can be asked. None takes an argument. */
enum class HelperWord { Ping, Grant, QuitWifiOn, QuitWifiOff }

fun proof(token: ByteArray, role: Role, port: Int, app: ByteArray, helper: ByteArray): ByteArray {
    val context = CONTEXT.toByteArray()
    val message = ByteBuffer.allocate(context.size + 1 + 4 + app.size + helper.size)
        .put(context).put(role.ordinal.toByte()).putInt(port).put(app).put(helper)
    return Mac.getInstance("HmacSHA256").run {
        init(SecretKeySpec(token, "HmacSHA256"))
        doFinal(message.array())
    }
}

fun randomBytes(size: Int = NONCE_BYTES): ByteArray = ByteArray(size).also { SecureRandom().nextBytes(it) }

fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it) }

/** [size] bytes from exactly twice as many hex digits, or null. */
fun unhex(text: String, size: Int = NONCE_BYTES): ByteArray? {
    if (text.length != size * 2) return null
    return ByteArray(size) { i ->
        val high = Character.digit(text[2 * i], 16)
        val low = Character.digit(text[2 * i + 1], 16)
        if (high < 0 || low < 0) return null
        (high * 16 + low).toByte()
    }
}

/** A deadline on the monotonic clock, [ms] from now. */
fun deadlineIn(ms: Long): Long = System.nanoTime() + ms * 1_000_000

/**
 * One line of at most [MAX_LINE] characters, read by [deadline]: a byte at a time, so that a
 * sender that drips cannot stretch the time.
 */
fun Socket.readLineBy(deadline: Long, input: InputStream = getInputStream(), max: Int = MAX_LINE): String {
    val line = StringBuilder()
    while (true) {
        val left = (deadline - System.nanoTime()) / 1_000_000
        if (left <= 0) throw SocketTimeoutException()
        soTimeout = left.toInt()
        val c = input.read()
        if (c < 0) throw IOException("closed")
        if (c == '\n'.code) return line.toString()
        if (line.length >= max) throw IOException("line too long")
        line.append(c.toChar())
    }
}

fun Socket.writeLine(line: String) {
    getOutputStream().apply {
        write("$line\n".toByteArray())
        flush()
    }
}

/** The app's side. One connection for one word. */
class HelperSession(private val port: Int, private val token: ByteArray, private val signInMs: Long = SIGN_IN_MS) {
    /**
     * The answer, or null when there is none: nothing listens, or what listens cannot prove that it
     * knows the token. Such a listener gets a random number and nothing else.
     */
    fun ask(word: HelperWord): String? = signedIn()?.use { socket ->
        try {
            socket.writeLine(word.name)
            socket.readLineBy(deadlineIn(ANSWER_MS))
        } catch (e: IOException) {
            null
        }
    }

    /**
     * The mirror server's packets on a connection of their own, or null. Closing it ends the
     * server.
     */
    fun mirror(want: MirrorWant, answerMs: Long = ANSWER_MS): Socket? = stream(want.words(), answerMs)

    /** The same for the Flex of [ask]. */
    fun flex(ask: FlexAsk, answerMs: Long = ANSWER_MS): Socket? = stream(ask.words(), answerMs)

    /** The running mirror's sound (SPEC-50), or null. Closing it ends the sound forwarder. */
    fun mirrorAudio(answerMs: Long = ANSWER_MS): Socket? = stream(MIRROR_AUDIO_WORD, answerMs)

    /** An audio-only server's sound (SPEC-50), or null. Closing it ends that server. */
    fun sound(answerMs: Long = ANSWER_MS): Socket? = stream(SOUND_WORD, answerMs)

    /** An audio-only server's sound directly on the PC's TLS connection (SPEC-52), or null. */
    fun directSound(endpoint: DirectEndpoint, answerMs: Long = ANSWER_MS): Socket? =
        stream(endpoint.line(DIRECT_SOUND_WORD), answerMs)

    /** The running mirror's sound directly on the PC's TLS connection (SPEC-52), or null. */
    fun directMirrorAudio(endpoint: DirectEndpoint, answerMs: Long = ANSWER_MS): Socket? =
        stream(endpoint.line(DIRECT_MIRROR_AUDIO_WORD), answerMs)

    /** The mirror server's pictures directly on the PC's TLS connection (SPEC-52), or null. */
    fun directMirror(endpoint: DirectEndpoint, want: MirrorWant, answerMs: Long = ANSWER_MS): Socket? =
        stream(endpoint.line(DIRECT_MIRROR_WORD, want.words()), answerMs)

    /** The same for the Flex of [ask] (SPEC-52). */
    fun directFlex(endpoint: DirectEndpoint, ask: FlexAsk, answerMs: Long = ANSWER_MS): Socket? =
        stream(endpoint.line(DIRECT_FLEX_WORD, ask.words()), answerMs)

    /** What the helper says to a command for its Flex: a word, a line of JSON, or null. */
    fun flexDo(command: FlexCommand, answerMs: Long = ANSWER_MS): String? = signedIn()?.use { socket ->
        try {
            socket.writeLine(command.words())
            socket.readLineBy(deadlineIn(answerMs), max = MAX_FLEX_REPLY)
        } catch (e: IOException) {
            null
        }
    }

    private fun stream(line: String, answerMs: Long): Socket? {
        val socket = signedIn() ?: return null
        try {
            socket.writeLine(line)
            if (socket.readLineBy(deadlineIn(answerMs)) == "OK") {
                // A still screen sends nothing for as long as it is still.
                socket.soTimeout = 0
                return socket
            }
        } catch (e: IOException) {
            // No stream.
        }
        runCatching { socket.close() }
        return null
    }

    /** A connection to what proved that it is the helper, or null. */
    private fun signedIn(): Socket? {
        val socket = Socket()
        val signed = try {
            val deadline = deadlineIn(signInMs)
            socket.connect(InetSocketAddress(InetAddress.getByName("127.0.0.1"), port), signInMs.toInt())
            val app = randomBytes()
            socket.writeLine("HELLO ${app.toHex()}")
            val reply = socket.readLineBy(deadline).split(' ')
            val helper = reply.getOrNull(1)?.let { unhex(it) }
            val theirs = reply.getOrNull(2)?.let { unhex(it) }
            if (reply.size != 3 || reply[0] != "HELPER" || helper == null || theirs == null ||
                !MessageDigest.isEqual(theirs, proof(token, Role.Helper, port, app, helper))
            ) {
                false
            } else {
                socket.writeLine("APP ${proof(token, Role.App, port, app, helper).toHex()}")
                socket.readLineBy(deadline) == "OK"
            }
        } catch (e: IOException) {
            false
        }
        if (signed) return socket
        runCatching { socket.close() }
        return null
    }
}
