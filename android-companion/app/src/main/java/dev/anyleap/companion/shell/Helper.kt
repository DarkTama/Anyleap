package dev.anyleap.companion.shell

import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.os.Process
import android.os.SystemClock
import android.system.Os
import android.system.OsConstants
import android.util.Log
import dev.anyleap.companion.BuildConfig
import dev.anyleap.companion.data.DIRECT_FLEX_WORD
import dev.anyleap.companion.data.DIRECT_MIRROR_AUDIO_WORD
import dev.anyleap.companion.data.DIRECT_MIRROR_WORD
import dev.anyleap.companion.data.DIRECT_SOUND_WORD
import dev.anyleap.companion.data.FLEXDO_WORD
import dev.anyleap.companion.data.FLEX_WORD
import dev.anyleap.companion.data.FlexAsk
import dev.anyleap.companion.data.FlexCommand
import dev.anyleap.companion.data.HelperWord
import dev.anyleap.companion.data.MAX_COMMAND_LINE
import dev.anyleap.companion.data.MIRROR_AUDIO_WORD
import dev.anyleap.companion.data.MIRROR_WORD
import dev.anyleap.companion.data.MirrorWant
import dev.anyleap.companion.data.SOUND_WORD
import dev.anyleap.companion.data.Role
import dev.anyleap.companion.data.SERVER_PROCESS
import dev.anyleap.companion.data.SHELL_UID
import dev.anyleap.companion.data.SIGN_IN_MS
import dev.anyleap.companion.data.deadlineIn
import dev.anyleap.companion.data.parseDirectCommand
import dev.anyleap.companion.data.proof
import dev.anyleap.companion.data.randomBytes
import dev.anyleap.companion.data.readLineBy
import dev.anyleap.companion.data.toHex
import dev.anyleap.companion.data.unhex
import dev.anyleap.companion.data.writeLine
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.security.MessageDigest
import java.util.concurrent.Semaphore
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.zip.ZipFile
import kotlin.concurrent.thread
import kotlin.system.exitProcess

/** The helper ends this long after the last good sign-in. */
const val IDLE_LIMIT_MS = 3_600_000L
private const val LOOK_EVERY_MS = 30_000L
private const val MAX_WAITING = 8
/** Of what one command prints and is kept; `dumpsys` of the activities is the longest. */
private const val MAX_OUTPUT = 4 shl 20

private const val PACKAGE = "dev.anyleap.companion"
private const val RIGHT = "android.permission.WRITE_SECURE_SETTINGS"
private const val TAG = "AnyLeapHelper"

/** What the helper does with its rights. The results are exit codes. */
interface HelperActions {
    fun grant(): Int
    fun revoke(): Int
    fun wifiDebugging(on: Boolean)
    fun exit()
}

/**
 * The helper's loop (the protocol is in `data/HelperProof.kt`). At most [MAX_WAITING] connections
 * may be signing in, and each has [signInMs] for the whole of it. [log] takes words and result
 * codes only.
 */
class HelperServer(
    private val server: ServerSocket,
    private val token: ByteArray,
    private val actions: HelperActions,
    private val clock: () -> Long,
    private val packagePresent: () -> Boolean,
    private val signInMs: Long = SIGN_IN_MS,
    private val log: (String) -> Unit = {},
    /** Null: no screen is shown and there is no Flex. */
    private val mirror: MirrorHost? = null,
) {
    @Volatile
    private var lastSignIn = clock()
    private val places = Semaphore(MAX_WAITING)

    /** Held while the right is given or taken: none is given once quitting has begun. */
    private val rights = Any()
    private var quitting = false

    /** Connections that show the screen, one still starting included. */
    private val screens = AtomicInteger()
    val showsScreen: Boolean get() = screens.get() > 0

    /** Accepts until the socket is closed. */
    fun serve() {
        while (true) {
            val socket = try {
                server.accept()
            } catch (e: IOException) {
                return
            }
            if (!places.tryAcquire()) {
                runCatching { socket.close() }
                continue
            }
            thread { handle(socket) }
        }
    }

    /**
     * The package was removed or updated, or the Companion has not signed in for an hour. A screen
     * or a Flex that is shown counts as use, and so does a launcher that is still to be put back.
     */
    fun expired(): Boolean = !packagePresent() ||
        !showsScreen && mirror?.restorePending != true && clock() - lastSignIn >= IDLE_LIMIT_MS

    private fun handle(socket: Socket) {
        var waiting = true
        try {
            socket.use {
                val word = signIn(socket)
                places.release()
                waiting = false
                answer(socket, word)
            }
        } catch (e: Exception) {
            log("refused ${e.javaClass.simpleName}")
        } finally {
            if (waiting) places.release()
        }
    }

    /** The word of a peer that proved it knows the token; anything else throws. */
    private fun signIn(socket: Socket): String {
        val deadline = deadlineIn(signInMs)
        val hello = socket.readLineBy(deadline).split(' ')
        val app = hello.getOrNull(1)?.let { unhex(it) }
        if (hello.size != 2 || hello[0] != "HELLO" || app == null) throw IOException("hello")
        val own = randomBytes()
        val port = server.localPort
        socket.writeLine("HELPER ${own.toHex()} ${proof(token, Role.Helper, port, app, own).toHex()}")
        val reply = socket.readLineBy(deadline).split(' ')
        val theirs = reply.getOrNull(1)?.let { unhex(it) }
        if (reply.size != 2 || reply[0] != "APP" || theirs == null ||
            !MessageDigest.isEqual(theirs, proof(token, Role.App, port, app, own))
        ) {
            throw IOException("proof")
        }
        lastSignIn = clock()
        socket.writeLine("OK")
        return socket.readLineBy(deadline, max = MAX_COMMAND_LINE)
    }

    /** The screen or a Flex, for as long as the connection lasts. */
    private fun show(serve: () -> Unit) {
        screens.incrementAndGet()
        try {
            serve()
        } finally {
            // Before the count goes down: the hour starts where the screen ends.
            lastSignIn = clock()
            screens.decrementAndGet()
        }
    }

    private fun answer(socket: Socket, word: String) {
        when (word.substringBefore(' ')) {
            MIRROR_WORD -> {
                val want = MirrorWant.parse(word)
                if (want == null || mirror == null) return socket.writeLine("NO")
                return show { mirror.serve(socket, want) }
            }
            FLEX_WORD -> {
                val ask = FlexAsk.parse(word)
                if (ask == null || mirror == null) return socket.writeLine("NO")
                return show { mirror.serveFlex(socket, ask) }
            }
            FLEXDO_WORD -> {
                val command = FlexCommand.parse(word)
                return socket.writeLine(if (command == null || mirror == null) "NO" else mirror.command(command))
            }
            SOUND_WORD -> {
                if (mirror == null) return socket.writeLine("NO")
                return show { mirror.serveSound(socket) }
            }
            MIRROR_AUDIO_WORD -> {
                if (mirror == null) return socket.writeLine("NO")
                mirror.attachAudio(socket)
                return
            }
            DIRECT_SOUND_WORD -> {
                val command = parseDirectCommand(word, DIRECT_SOUND_WORD)?.takeIf { it.rest.isEmpty() }
                if (command == null || mirror == null) return socket.writeLine("NO")
                return show { mirror.serveDirectSound(socket, command.endpoint) }
            }
            DIRECT_MIRROR_AUDIO_WORD -> {
                val command = parseDirectCommand(word, DIRECT_MIRROR_AUDIO_WORD)?.takeIf { it.rest.isEmpty() }
                if (command == null || mirror == null) return socket.writeLine("NO")
                mirror.serveDirectMirrorAudio(socket, command.endpoint)
                return
            }
            DIRECT_MIRROR_WORD -> {
                val command = parseDirectCommand(word, DIRECT_MIRROR_WORD)
                val want = command?.let { MirrorWant.parse(it.rest) }
                if (command == null || want == null || mirror == null) return socket.writeLine("NO")
                return show { mirror.serveDirect(socket, want, command.endpoint) }
            }
            DIRECT_FLEX_WORD -> {
                val command = parseDirectCommand(word, DIRECT_FLEX_WORD)
                val ask = command?.let { FlexAsk.parse(it.rest) }
                if (command == null || ask == null || mirror == null) return socket.writeLine("NO")
                return show { mirror.serveDirectFlex(socket, ask, command.endpoint) }
            }
        }
        when (HelperWord.entries.find { it.name == word }) {
            HelperWord.Ping -> socket.writeLine("PONG")
            HelperWord.Grant -> synchronized(rights) {
                if (quitting) {
                    socket.writeLine("NO")
                } else {
                    val result = actions.grant()
                    log("grant exit=$result")
                    socket.writeLine("exit=$result")
                }
            }
            HelperWord.QuitWifiOn -> quit(socket, wifiOn = true)
            HelperWord.QuitWifiOff -> quit(socket, wifiOn = false)
            null -> {
                log("unknown word")
                socket.writeLine("NO")
            }
        }
    }

    /**
     * In this order: take the right back, answer, close, and only then write Wireless Debugging.
     * With USB debugging off that last write ends `adbd`, and the helper with it.
     */
    private fun quit(socket: Socket, wifiOn: Boolean) {
        // The screen goes first, also one that is still starting.
        mirror?.close()
        val result = synchronized(rights) {
            quitting = true
            actions.revoke()
        }
        log("revoke exit=$result")
        runCatching {
            socket.writeLine("exit=$result")
            socket.close()
        }
        actions.wifiDebugging(wifiOn)
        actions.exit()
    }
}

/**
 * The processes of [myUid] under [proc], other than [myPid], whose command line is exactly the one
 * the helper is started with, or the name of its mirror server.
 */
fun olderHelpers(proc: File, myPid: Int, myUid: Int, uidOf: (Int) -> Int?): List<Int> {
    val command = listOf("app_process", "/system/bin", Helper::class.java.name)
    return proc.listFiles().orEmpty().mapNotNull { dir ->
        val pid = dir.name.toIntOrNull()?.takeIf { it != myPid } ?: return@mapNotNull null
        // A process may be gone, or not be readable.
        val words = runCatching { File(dir, "cmdline").readText().split('\u0000').dropLastWhile { it.isEmpty() } }.getOrNull()
        pid.takeIf { (words == command || words == listOf(SERVER_PROCESS)) && uidOf(pid) == myUid }
    }
}

/**
 * The program with `shell` rights (SPEC-45 §4.3). The Companion starts it over its own connection
 * to `adbd`: `CLASSPATH=<apk> setsid app_process /system/bin dev.anyleap.companion.shell.Helper`,
 * the token as the first line on standard input. It is not an app component, takes no arguments
 * and listens on loopback only. The one file it writes is the mirror server's (`MirrorHost.kt`).
 * Its log goes to logcat: words and result codes.
 */
object Helper {
    @JvmStatic
    fun main(args: Array<String>) {
        if (!BuildConfig.HELPER) exitProcess(1)
        val token = System.`in`.bufferedReader().readLine()?.let { unhex(it) } ?: exitProcess(1)
        val apk = File(System.getenv("CLASSPATH") ?: exitProcess(1))
        olderHelpers(File("/proc"), Process.myPid(), Process.myUid()) { pid ->
            runCatching { Os.stat("/proc/$pid").st_uid }.getOrNull()
        }.forEach {
            Log.i(TAG, "ending an older helper")
            Process.killProcess(it)
        }
        val server = ServerSocket(0, MAX_WAITING, InetAddress.getByName("127.0.0.1"))
        val log: (String) -> Unit = { Log.i(TAG, it) }
        val dir = File("/data/local/tmp")
        val device = DeviceMirror(apk)
        val mirror = MirrorHost(
            dir, BuildConfig.MIRROR_SERVER_SHA256, BuildConfig.MIRROR_SERVER_VERSION,
            device, log = log, selfPid = Process.myPid(),
        )
        mirror.sweep()
        sweepRestore(dir, device, log)
        val helper = HelperServer(
            server, token, DeviceActions, SystemClock::elapsedRealtime, apk::exists, log = log, mirror = mirror,
        )
        println("ready ${server.localPort}")
        System.out.flush()
        // Let go of the adb stream, so that the helper does not depend on it.
        val nowhere = Os.open("/dev/null", OsConstants.O_RDWR, 0)
        for (stream in 0..2) Os.dup2(nowhere, stream)
        Os.close(nowhere)
        Log.i(TAG, "listening")
        thread(isDaemon = true) { helper.serve() }
        while (!helper.expired()) Thread.sleep(LOOK_EVERY_MS)
        Log.i(TAG, "ending, unused or package gone")
        mirror.close()
        exitProcess(0)
    }
}

/** The exit code of [process], or -1 when it has not ended after [ms]; it is ended then. */
fun exitCode(process: java.lang.Process, ms: Long): Int {
    if (process.waitFor(ms, TimeUnit.MILLISECONDS)) return process.exitValue()
    process.destroyForcibly()
    return -1
}

/** The first [max] bytes as text; the rest is read away, so that nothing blocks on it. */
fun InputStream.readCapped(max: Int): String {
    val kept = java.io.ByteArrayOutputStream()
    val piece = ByteArray(8192)
    while (true) {
        val read = read(piece)
        if (read < 0) return kept.toString("UTF-8")
        kept.write(piece, 0, minOf(read, max - kept.size()))
    }
}

private object DeviceActions : HelperActions {
    override fun grant() = run("pm", "grant", PACKAGE, RIGHT)
    override fun revoke() = run("pm", "revoke", PACKAGE, RIGHT)
    override fun wifiDebugging(on: Boolean) {
        val result = run("settings", "put", "global", "adb_wifi_enabled", if (on) "1" else "0")
        Log.i(TAG, "wireless debugging exit=$result")
    }
    override fun exit() = exitProcess(0)

    private fun run(vararg command: String): Int = runCatching {
        // Nothing is read, so nothing can block the wait.
        val process = ProcessBuilder(*command).redirectErrorStream(true).redirectOutput(File("/dev/null")).start()
        exitCode(process, COMMAND_MS)
    }.getOrDefault(-1)
}

private class DeviceMirror(private val apk: File) : MirrorPlatform {
    override fun serverBytes(): ByteArray = ZipFile(apk).use { zip ->
        val entry = zip.getEntry("assets/$SERVER_ASSET") ?: throw IOException("no server")
        zip.getInputStream(entry).use { it.readBytes() }
    }

    override fun create(file: File, bytes: ByteArray) {
        val flags = OsConstants.O_WRONLY or OsConstants.O_CREAT or OsConstants.O_EXCL
        val fd = Os.open(file.path, flags, OsConstants.S_IRUSR or OsConstants.S_IWUSR)
        try {
            FileOutputStream(fd).use { it.write(bytes) }
        } finally {
            // The stream does not own the descriptor.
            runCatching { Os.close(fd) }
        }
    }

    override fun write(file: File, bytes: ByteArray) {
        val tmp = File(file.parentFile, "${file.name}.tmp")
        runCatching { tmp.delete() }
        val flags = OsConstants.O_WRONLY or OsConstants.O_CREAT or OsConstants.O_TRUNC
        val fd = Os.open(tmp.path, flags, OsConstants.S_IRUSR or OsConstants.S_IWUSR)
        try {
            FileOutputStream(fd).use { it.write(bytes) }
        } finally {
            runCatching { Os.close(fd) }
        }
        if (!tmp.renameTo(file)) {
            // A rename that cannot replace an older file on some filesystems.
            runCatching { file.delete() }
            if (!tmp.renameTo(file)) {
                runCatching { tmp.delete() }
                throw IOException("rename")
            }
        }
    }

    override fun start(command: List<String>, classpath: File, talks: Boolean): java.lang.Process =
        ProcessBuilder(command).redirectErrorStream(true)
            .apply {
                if (!talks) redirectOutput(File("/dev/null"))
                environment()["CLASSPATH"] = classpath.path
            }
            .start()

    override fun read(path: String): String? = runCatching { File(path).readText() }.getOrNull()

    override fun run(command: List<String>, ms: Long): CommandResult = runCatching {
        val until = System.nanoTime() + ms * 1_000_000
        val process = ProcessBuilder(command).redirectErrorStream(true).start()
        var output = ""
        val reader = thread(isDaemon = true) {
            output = runCatching { process.inputStream.readCapped(MAX_OUTPUT) }.getOrDefault("")
        }
        val exit = exitCode(process, ms)
        // Never 0, which would wait for ever.
        reader.join(((until - System.nanoTime()) / 1_000_000).coerceAtLeast(100))
        CommandResult(exit, output)
    }.getOrDefault(CommandResult(-1, ""))

    override fun connect(name: String): MirrorLink? {
        val socket = LocalSocket()
        try {
            socket.connect(LocalSocketAddress(name, LocalSocketAddress.Namespace.ABSTRACT))
        } catch (e: IOException) {
            socket.close()
            return null
        }
        if (socket.peerCredentials.uid != SHELL_UID) {
            socket.close()
            throw IOException("not the server")
        }
        val halfClose = { socket.shutdownOutput() }
        return MirrorLink(socket.inputStream, socket.outputStream, { socket.soTimeout = it }, halfClose) {
            // Closing alone does not end a read that waits.
            runCatching { socket.shutdownInput() }
            runCatching { socket.shutdownOutput() }
            socket.close()
        }
    }
}
