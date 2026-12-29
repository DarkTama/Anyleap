package dev.anyleap.companion.shell

import dev.anyleap.companion.data.KEY_LINE
import dev.anyleap.companion.data.MAX_INPUT_LINE
import dev.anyleap.companion.data.MirrorWant
import dev.anyleap.companion.data.passVideo
import dev.anyleap.companion.data.randomBytes
import dev.anyleap.companion.data.serverCommand
import dev.anyleap.companion.data.toHex
import dev.anyleap.companion.data.writeLine
import java.io.BufferedInputStream
import java.io.DataInputStream
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.Socket
import java.nio.ByteBuffer
import java.security.MessageDigest
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

/** From the start of the server to its first byte. */
const val MIRROR_START_MS = 5_000L
/** The server's file in the package. */
const val SERVER_ASSET = "mirror-server.bin"
private const val FILE_PREFIX = "anyleap-mirror-"
private const val FILE_SUFFIX = ".jar"
private const val LOOK_MS = 50L
private const val KEY_EVERY_NS = 1_000_000_000L
/** How often what is held is looked at. */
private const val TICK_MS = 100L
/** For the last releases, and then for the server to end by itself. */
private const val LIFT_WAIT_MS = 200L
private const val EXIT_WAIT_MS = 500L
/** Answers of the server that nobody waits for any more are dropped. */
private const val REPLIES = 16

/** One connection to the server. */
class MirrorLink(
    val input: InputStream,
    val output: OutputStream,
    /** Of one read; 0: none. */
    val timeout: (ms: Int) -> Unit,
    /** Ends this side's sending, so that the server reads the end. */
    val closeOutput: () -> Unit,
    /** Also ends a read that waits. */
    val close: () -> Unit,
)

/** What the helper's mirror needs of the phone. */
interface MirrorPlatform {
    /** The server's file as the package holds it. */
    fun serverBytes(): ByteArray
    /** A new file that only its owner, `shell`, reads. Fails when it exists. */
    fun create(file: File, bytes: ByteArray)
    fun start(command: List<String>, classpath: File): java.lang.Process
    /** A connection to the server's socket [name], held by `shell`; null: nothing listens yet. */
    fun connect(name: String): MirrorLink?
}

/**
 * The mirror server, run for one connection of the Companion at a time (SPEC-45 §8). Its file is
 * written, checked against [hash], started, and deleted once the server answers. The protocol of
 * the connection is in `data/Mirror.kt`. [log] takes words only.
 */
class MirrorHost(
    private val dir: File,
    private val hash: String,
    private val version: String,
    private val platform: MirrorPlatform,
    private val startMs: Long = MIRROR_START_MS,
    private val log: (String) -> Unit = {},
) {
    private var current: Run? = null
    private var closed = false

    /** Serves [app] until either side ends. Blocks. A new one ends the one before. */
    fun serve(app: Socket, want: MirrorWant) {
        val run = Run(app)
        synchronized(this) {
            if (closed) return app.writeLine("NO")
            current?.end()
            current = run
        }
        try {
            run.serve(want)
        } finally {
            run.end()
            synchronized(this) { if (current === run) current = null }
        }
    }

    /** Ends the running server and starts no other. */
    fun close() {
        synchronized(this) {
            closed = true
            current?.end()
        }
    }

    /** Deletes the server files a crash left. */
    fun sweep() {
        dir.listFiles().orEmpty()
            .filter { it.name.startsWith(FILE_PREFIX) && it.name.endsWith(FILE_SUFFIX) }
            .forEach { it.delete() }
    }

    private inner class Run(private val app: Socket) {
        private var ended = false
        private var file: File? = null
        private var process: java.lang.Process? = null
        private var video: MirrorLink? = null
        private var control: MirrorLink? = null
        private var writer: InputWriter? = null

        fun serve(want: MirrorWant) {
            var said = false
            try {
                val jar = File(dir, FILE_PREFIX + randomBytes(4).toHex() + FILE_SUFFIX)
                val bytes = platform.serverBytes()
                platform.create(jar, bytes)
                keep({ jar.delete() }) { file = jar }
                if (MessageDigest.getInstance("SHA-256").digest(jar.readBytes()).toHex() != hash) {
                    throw IOException("hash")
                }
                // 31 bits: the server reads it as a signed number.
                val scid = ByteBuffer.wrap(randomBytes(4)).int and Int.MAX_VALUE
                val started = platform.start(serverCommand(want, version, scid), jar)
                keep({ started.destroyForcibly() }) { process = started }
                val name = "scrcpy_%08x".format(scid)
                val deadline = System.nanoTime() + startMs * 1_000_000
                val picture = connect(name, deadline)
                keep(picture.close) { video = picture }
                // The first byte says that the server is at work.
                picture.timeout(((deadline - System.nanoTime()) / 1_000_000).toInt().coerceAtLeast(1))
                if (picture.input.read() < 0) throw IOException("server gone")
                val keys = connect(name, deadline)
                keep(keys.close) { control = keys }
                jar.delete()
                app.writeLine("OK")
                said = true
                app.soTimeout = 0
                picture.timeout(0)
                val replies = LinkedBlockingQueue<DeviceReply>(REPLIES)
                val input = InputWriter(keys.output, replies, { System.nanoTime() / 1_000_000 })
                keep(input::end) { writer = input }
                thread(isDaemon = true, name = "mirror-replies") { fromServer(keys.input, replies) }
                thread(isDaemon = true, name = "mirror-tick") { tick(input) }
                thread(isDaemon = true, name = "mirror-app") { fromApp(input) }
                passVideo(picture.input, app.getOutputStream()) { w, h -> input.size(w.toUInt(), h.toUInt()) }
                log("mirror server ended")
            } catch (e: Exception) {
                log("mirror ${if (said) "ended" else "refused"} ${e.javaClass.simpleName}")
                if (!said) runCatching { app.writeLine("NO") }
            }
        }

        /** Keeps what [end] has to end; when that has been, ends it now and gives up. */
        private fun keep(end: () -> Unit, take: () -> Unit) {
            synchronized(this) {
                if (!ended) return take()
            }
            runCatching(end)
            throw IOException("ended")
        }

        private fun connect(name: String, deadline: Long): MirrorLink {
            while (true) {
                platform.connect(name)?.let { return it }
                if (process?.isAlive != true || System.nanoTime() >= deadline) throw IOException("no server")
                Thread.sleep(LOOK_MS)
            }
        }

        private fun fromServer(from: InputStream, replies: LinkedBlockingQueue<DeviceReply>) {
            try {
                val input = DataInputStream(BufferedInputStream(from))
                while (true) {
                    val reply = input.readDeviceReply() ?: break
                    if (!replies.offer(reply)) {
                        replies.poll()
                        replies.offer(reply)
                    }
                }
            } catch (e: IOException) {
                // The connection is gone; the pictures end with it.
            }
        }

        private fun tick(input: InputWriter) {
            try {
                while (!synchronized(this) { ended }) {
                    input.tick()
                    Thread.sleep(TICK_MS)
                }
            } catch (e: IOException) {
                end()
            }
        }

        /**
         * The Companion's lines while pictures go: `KEY`, at most once a second, and input. A
         * line that is too long is left out whole, not cut into another one.
         */
        private fun fromApp(server: InputWriter) {
            var asked = System.nanoTime() - KEY_EVERY_NS
            try {
                val input = BufferedInputStream(app.getInputStream())
                val line = StringBuilder()
                var tooLong = false
                while (true) {
                    val c = input.read()
                    if (c < 0) break
                    if (c != '\n'.code) {
                        if (line.length < MAX_INPUT_LINE) line.append(c.toChar()) else tooLong = true
                        continue
                    }
                    val said = line.toString()
                    if (tooLong) {
                        tooLong = false
                    } else if (said != KEY_LINE) {
                        server.apply(said)
                    } else if (System.nanoTime() - asked >= KEY_EVERY_NS) {
                        asked = System.nanoTime()
                        server.keyFrame()
                    }
                    line.clear()
                }
            } catch (e: IOException) {
                // The connection is gone, like an end.
            }
            end()
        }

        fun end() {
            synchronized(this) {
                if (ended) return
                ended = true
                // Before the server goes: what is held is let go and what was changed is put
                // back. A server that takes nothing is not waited for.
                writer?.let { input ->
                    thread(isDaemon = true, name = "mirror-lift") { input.end() }.join(LIFT_WAIT_MS)
                    control?.let { runCatching(it.closeOutput) }
                    process?.waitFor(EXIT_WAIT_MS, TimeUnit.MILLISECONDS)
                }
                process?.destroyForcibly()
                control?.let { runCatching(it.close) }
                video?.let { runCatching(it.close) }
                runCatching { app.close() }
                file?.delete()
            }
        }
    }
}
