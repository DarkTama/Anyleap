package dev.anyleap.companion.shell

import android.os.Process
import android.os.SystemClock
import android.system.Os
import android.system.OsConstants
import android.util.Log
import dev.anyleap.companion.data.HelperWord
import dev.anyleap.companion.data.Role
import dev.anyleap.companion.data.SIGN_IN_MS
import dev.anyleap.companion.data.deadlineIn
import dev.anyleap.companion.data.proof
import dev.anyleap.companion.data.randomBytes
import dev.anyleap.companion.data.readLineBy
import dev.anyleap.companion.data.toHex
import dev.anyleap.companion.data.unhex
import dev.anyleap.companion.data.writeLine
import java.io.File
import java.io.IOException
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.security.MessageDigest
import java.util.concurrent.Semaphore
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread
import kotlin.system.exitProcess

/** The helper ends this long after the last good sign-in. */
const val IDLE_LIMIT_MS = 3_600_000L
private const val LOOK_EVERY_MS = 30_000L
private const val MAX_WAITING = 8
/** Of one `pm` or `settings`; the app waits 10 s for its answer. */
private const val COMMAND_MS = 8_000L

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
) {
    @Volatile
    private var lastSignIn = clock()
    private val places = Semaphore(MAX_WAITING)

    /** Held while the right is given or taken: none is given once quitting has begun. */
    private val rights = Any()
    private var quitting = false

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

    /** The package was removed or updated, or the Companion has not signed in for an hour. */
    fun expired(): Boolean = !packagePresent() || clock() - lastSignIn >= IDLE_LIMIT_MS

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
        return socket.readLineBy(deadline)
    }

    private fun answer(socket: Socket, word: String) {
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
 * the helper is started with.
 */
fun olderHelpers(proc: File, myPid: Int, myUid: Int, uidOf: (Int) -> Int?): List<Int> {
    val command = listOf("app_process", "/system/bin", Helper::class.java.name)
    return proc.listFiles().orEmpty().mapNotNull { dir ->
        val pid = dir.name.toIntOrNull()?.takeIf { it != myPid } ?: return@mapNotNull null
        // A process may be gone, or not be readable.
        val words = runCatching { File(dir, "cmdline").readText().split('\u0000').dropLastWhile { it.isEmpty() } }.getOrNull()
        pid.takeIf { words == command && uidOf(pid) == myUid }
    }
}

/**
 * The program with `shell` rights (SPEC-45 §4.3). The Companion starts it over its own connection
 * to `adbd`: `CLASSPATH=<apk> setsid app_process /system/bin dev.anyleap.companion.shell.Helper`,
 * the token as the first line on standard input. It is not an app component, takes no arguments,
 * listens on loopback only and writes no file. Its log goes to logcat: words and result codes.
 */
object Helper {
    @JvmStatic
    fun main(args: Array<String>) {
        val token = System.`in`.bufferedReader().readLine()?.let { unhex(it) } ?: exitProcess(1)
        val apk = File(System.getenv("CLASSPATH") ?: exitProcess(1))
        olderHelpers(File("/proc"), Process.myPid(), Process.myUid()) { pid ->
            runCatching { Os.stat("/proc/$pid").st_uid }.getOrNull()
        }.forEach {
            Log.i(TAG, "ending an older helper")
            Process.killProcess(it)
        }
        val server = ServerSocket(0, MAX_WAITING, InetAddress.getByName("127.0.0.1"))
        val helper = HelperServer(server, token, DeviceActions, SystemClock::elapsedRealtime, apk::exists) { Log.i(TAG, it) }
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
        exitProcess(0)
    }
}

/** The exit code of [process], or -1 when it has not ended after [ms]; it is ended then. */
fun exitCode(process: java.lang.Process, ms: Long): Int {
    if (process.waitFor(ms, TimeUnit.MILLISECONDS)) return process.exitValue()
    process.destroyForcibly()
    return -1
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
