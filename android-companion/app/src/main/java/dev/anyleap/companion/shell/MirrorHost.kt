package dev.anyleap.companion.shell

import dev.anyleap.companion.data.ClipboardPolicy
import dev.anyleap.companion.data.DIRECT_FAIL
import dev.anyleap.companion.data.DirectEndpoint
import dev.anyleap.companion.data.FLEX_LOOK_MS
import dev.anyleap.companion.data.FlexAsk
import dev.anyleap.companion.data.FlexCommand
import dev.anyleap.companion.data.FlexWatch
import dev.anyleap.companion.data.HomeAction
import dev.anyleap.companion.data.InputGate
import dev.anyleap.companion.data.KEY_LINE
import dev.anyleap.companion.data.MAX_DIRECT_INPUT
import dev.anyleap.companion.data.MAX_INPUT_LINE
import dev.anyleap.companion.data.MirrorWant
import dev.anyleap.companion.data.PhonePower
import dev.anyleap.companion.data.amFailed
import dev.anyleap.companion.data.clipboardNote
import dev.anyleap.companion.data.flexServerCommand
import dev.anyleap.companion.data.homeCommand
import dev.anyleap.companion.data.homePackage
import dev.anyleap.companion.data.newDisplayId
import dev.anyleap.companion.data.parseDirectInput
import dev.anyleap.companion.data.passVideo
import dev.anyleap.companion.data.phonePower
import dev.anyleap.companion.data.planHome
import dev.anyleap.companion.data.randomBytes
import dev.anyleap.companion.data.serverCommand
import dev.anyleap.companion.data.soundCommand
import dev.anyleap.companion.data.startAppCommand
import dev.anyleap.companion.data.startHomeCommand
import dev.anyleap.companion.data.toHex
import dev.anyleap.companion.data.virtualDisplayOn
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
import java.util.concurrent.BlockingQueue
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread
import uniffi.anyleap_proto.FlexHomeWant

/** From the start of the server to its first byte, and to the line about its display. */
const val MIRROR_START_MS = 5_000L
/** The server's file in the package. */
const val SERVER_ASSET = "mirror-server.bin"
private const val FILE_PREFIX = "anyleap-mirror-"
private const val FILE_SUFFIX = ".jar"
private const val LOOK_MS = 50L
/** Of one command of the phone; the app waits 10 s for the helper's answer. */
const val COMMAND_MS = 8_000L
private const val KEY_EVERY_NS = 1_000_000_000L
/** How often what is held is looked at. */
private const val TICK_MS = 100L
/** For the last releases, and then for the server to end by itself. */
private const val LIFT_WAIT_MS = 200L
private const val EXIT_WAIT_MS = 500L
/** Answers of the server that nobody waits for any more are dropped. */
private const val REPLIES = 16
/** How long a settings read or put back may take. */
private const val SETTINGS_MS = 2_000L
/** The file that keeps what must be put back when the helper dies before its session ends. */
const val RESTORE_FILE = "anyleap-restore.txt"
private const val RESTORE_SHOW_TOUCHES = "show_touches"
private const val RESTORE_STAY_ON = "stay_on="
private const val RESTORE_DARK = "dark"
/** KEYCODE_WAKEUP, for a physical display that is still dark. */
private const val WAKE_KEYCODE = "224"

/** What a session changed on the phone and could not put back before it ended. */
data class PendingRestore(
    val showTouches: Boolean = false,
    val stayOn: Int? = null,
    val dark: Boolean = false,
) {
    val isEmpty: Boolean get() = !showTouches && stayOn == null && !dark

    fun text(): String = buildString {
        if (showTouches) append(RESTORE_SHOW_TOUCHES).append('\n')
        stayOn?.let { append(RESTORE_STAY_ON).append(it).append('\n') }
        if (dark) append(RESTORE_DARK).append('\n')
    }

    companion object {
        fun parse(text: String): PendingRestore {
            var show = false
            var stay: Int? = null
            var dark = false
            for (line in text.lineSequence()) {
                when (line.trim()) {
                    RESTORE_SHOW_TOUCHES -> show = true
                    RESTORE_DARK -> dark = true
                    else -> if (line.trim().startsWith(RESTORE_STAY_ON)) {
                        stay = line.trim().removePrefix(RESTORE_STAY_ON).toIntOrNull()?.takeIf { it >= 0 }
                    }
                }
            }
            return PendingRestore(show, stay, dark)
        }
    }
}

/**
 * Puts back what [RESTORE_FILE] in [dir] says a helper that died before its session ended
 * changed, and deletes the file.
 */
fun sweepRestore(dir: File, platform: MirrorPlatform, log: (String) -> Unit = {}) {
    val file = File(dir, RESTORE_FILE)
    val text = runCatching { if (file.exists()) file.readText() else null }.getOrNull() ?: return
    val pending = PendingRestore.parse(text)
    if (pending.showTouches) {
        val exit = platform.run(listOf("settings", "put", "system", "show_touches", "0"), SETTINGS_MS).exit
        log("show touches restore exit=$exit")
    }
    pending.stayOn?.let { value ->
        val exit = platform.run(
            listOf("settings", "put", "global", "stay_on_while_plugged_in", "$value"), SETTINGS_MS,
        ).exit
        log("stay awake restore exit=$exit")
    }
    if (pending.dark) {
        val exit = platform.run(listOf("input", "keyevent", WAKE_KEYCODE), SETTINGS_MS).exit
        log("display restore exit=$exit")
    }
    runCatching { file.delete() }
}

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

/** What a command of the phone said. [exit] -1: not run, or not in time. */
class CommandResult(val exit: Int, val output: String)

/** What the helper's mirror and Flex need of the phone. */
interface MirrorPlatform {
    /** The server's file as the package holds it. */
    fun serverBytes(): ByteArray
    /** A new file that only its owner, `shell`, reads. Fails when it exists. */
    fun create(file: File, bytes: ByteArray)
    /** Writes [bytes] to [file] for its owner only, atomically through a temporary file. */
    fun write(file: File, bytes: ByteArray)
    /** [talks]: what it prints is read, to the end. */
    fun start(command: List<String>, classpath: File, talks: Boolean): java.lang.Process
    /** A connection to the server's socket [name], held by `shell`; null: nothing listens yet. */
    fun connect(name: String): MirrorLink?
    /** Runs [command] as an argument list, no shell, for at most [ms]. */
    fun run(command: List<String>, ms: Long = COMMAND_MS): CommandResult
    /** A file of the kernel's, read without a process; null: gone or not readable. */
    fun read(path: String): String?
}

/**
 * The mirror server, run for one connection of the Companion at a time (SPEC-45 §8), and the same
 * server with a display of its own for a Flex, one beside it. Its file is written, checked against
 * [hash], started, and deleted once the server answers. The protocol of a connection is in
 * `data/Mirror.kt` and `data/Flex.kt`. [log] takes words and result codes only: nothing that the
 * server or a command prints.
 */
class MirrorHost(
    private val dir: File,
    private val hash: String,
    private val version: String,
    private val platform: MirrorPlatform,
    private val startMs: Long = MIRROR_START_MS,
    private val log: (String) -> Unit = {},
    /** For the watch over a Flex, in milliseconds, and how often it looks. */
    private val now: () -> Long = { System.nanoTime() / 1_000_000 },
    private val lookMs: Long = FLEX_LOOK_MS,
    /** The helper's own process, which is AnyLeap's cost too; 0: not known. */
    private val selfPid: Int = 0,
) {
    private var mirrorRun: Run? = null
    private var flexRun: Run? = null
    private var soundRun: SoundRun? = null
    private var closed = false

    /** What the sessions changed and still have to put back; also in [RESTORE_FILE]. */
    private val restoreLock = Any()
    private var pendingShowTouches = false
    private var pendingStayOn: Int? = null
    private val pendingDark = mutableSetOf<Any>()

    private fun persistRestore(change: () -> Unit) {
        synchronized(restoreLock) {
            change()
            val state = PendingRestore(pendingShowTouches, pendingStayOn, pendingDark.isNotEmpty())
            val file = File(dir, RESTORE_FILE)
            runCatching {
                if (state.isEmpty) {
                    if (file.exists()) file.delete()
                } else {
                    platform.write(file, state.text().toByteArray())
                }
            }.onFailure { log("restore note failed ${it.javaClass.simpleName}") }
        }
    }

    private fun markShowTouches(on: Boolean) {
        persistRestore { pendingShowTouches = on }
    }

    private fun markStayOn(value: Int?) {
        persistRestore { pendingStayOn = value }
    }

    private fun markDark(owner: Any, on: Boolean) {
        persistRestore {
            if (on) pendingDark.add(owner) else pendingDark.remove(owner)
        }
    }

    /** A physical display that a dead server left dark is woken without it. */
    private fun wakeDisplay() {
        thread(isDaemon = true, name = "mirror-wake") {
            val exit = platform.run(listOf("input", "keyevent", WAKE_KEYCODE), SETTINGS_MS).exit
            log("display restore exit=$exit")
        }
    }

    /** One audio-only server, tracked so that another or [close] ends it. */
    private class SoundRun {
        @Volatile var file: File? = null
        @Volatile var process: java.lang.Process? = null
        @Volatile var audio: MirrorLink? = null
        @Volatile var ended = false

        fun end() {
            ended = true
            runCatching { audio?.close() }
            runCatching { process?.destroyForcibly() }
            runCatching { file?.delete() }
        }
    }

    private fun keepSound(run: SoundRun, take: () -> Unit): Boolean = synchronized(this) {
        if (closed || run.ended) {
            false
        } else {
            take()
            true
        }
    }

    /** The phone's launcher is still to be put back after a Flex. */
    @Volatile
    var restorePending = false
        private set
    private val restoring = Any()
    private var waiting = false

    /** Serves [app] until either side ends. Blocks. A new one ends the one before. */
    fun serve(app: Socket, want: MirrorWant) =
        hold(Run(app, null, want.sound, want, { serverCommand(want, version, it) }))

    /** The same for a Flex. A mirror that runs beside it goes on. */
    fun serveFlex(app: Socket, ask: FlexAsk) =
        hold(Run(app, ask, false, null, { flexServerCommand(ask.want, version, it) }))

    /** Serves a mirror whose pictures go directly to the PC's TLS connection (SPEC-52). */
    fun serveDirect(app: Socket, want: MirrorWant, endpoint: DirectEndpoint) =
        hold(Run(app, null, want.sound, want, { serverCommand(want, version, it) }, endpoint))

    /** The same for a Flex (SPEC-52). */
    fun serveDirectFlex(app: Socket, ask: FlexAsk, endpoint: DirectEndpoint) =
        hold(Run(app, ask, false, null, { flexServerCommand(ask.want, version, it) }, endpoint))

    /** An audio-only server for one PC (SPEC-50). Blocks until either side ends. */
    fun serveSound(app: Socket) = serveSound(app, null)

    /** The same with the sound sent directly on the PC's TLS connection (SPEC-52). */
    fun serveDirectSound(app: Socket, endpoint: DirectEndpoint) = serveSound(app, endpoint)

    private fun serveSound(app: Socket, direct: DirectEndpoint?) {
        var said = false
        val run = SoundRun()
        var tls: DirectTls? = null
        if (direct != null) {
            val connected = DirectTls.connect(direct)
            if (connected == null) {
                log("direct connect failed")
                runCatching { app.writeLine(DIRECT_FAIL) }
                return
            }
            tls = connected
        }
        synchronized(this) {
            if (closed) {
                runCatching { app.writeLine("NO") }
                runCatching { tls?.close() }
                return
            }
            soundRun?.end()
            soundRun = run
        }
        try {
            val deadline = System.nanoTime() + startMs * 1_000_000
            fun left() = ((deadline - System.nanoTime()) / 1_000_000).coerceAtLeast(1)
            val jar = writeServer()
            if (!keepSound(run) { run.file = jar }) {
                runCatching { jar.delete() }
                throw IOException("ended")
            }
            val scid = newScid()
            val started = platform.start(soundCommand(version, scid), jar, false)
            if (!keepSound(run) { run.process = started }) {
                runCatching { started.destroyForcibly() }
                throw IOException("ended")
            }
            val name = "scrcpy_%08x".format(scid)
            val sound = connectWhile(name, started, deadline) { run.ended }
            if (!keepSound(run) { run.audio = sound }) {
                runCatching { sound.close() }
                throw IOException("ended")
            }
            // The first byte says that the server is at work.
            sound.timeout(left().toInt())
            if (sound.input.read() < 0) throw IOException("server gone")
            // A quiet pause must not end the stream once the server is at work.
            sound.timeout(0)
            app.soTimeout = 0
            jar.delete()
            run.file = null
            app.writeLine("OK")
            said = true
            val tlsNow = tls
            val out = tlsNow?.output ?: app.getOutputStream()
            if (tlsNow != null) {
                val connected = tlsNow
                // Companion closes app (Stop) or its permission is revoked: stop now.
                thread(isDaemon = true, name = "direct-sound-watch") {
                    try {
                        val input = app.getInputStream()
                        while (input.read() >= 0) { /* nothing is sent this way */ }
                    } catch (e: IOException) {
                        // Closed.
                    }
                    runCatching { connected.close() }
                    run.end()
                }
                // PC closes TLS (Stop): end the server and let Companion see the connection go.
                thread(isDaemon = true, name = "direct-sound-tls") {
                    try {
                        val input = connected.input
                        while (input.read() >= 0) { /* PC sends nothing on this stream */ }
                    } catch (e: IOException) {
                        // Closed.
                    }
                    run.end()
                }
            }
            val buffer = ByteArray(16 * 1024)
            while (!run.ended) {
                val n = sound.input.read(buffer)
                if (n < 0) break
                out.write(buffer, 0, n)
                out.flush()
            }
            log(if (tlsNow != null) "direct sound ended" else "sound server ended")
        } catch (e: Exception) {
            log("sound ${if (said) "ended" else "refused"} ${e.javaClass.simpleName}")
            if (!said) runCatching { app.writeLine("NO") }
        } finally {
            synchronized(this) { if (soundRun === run) soundRun = null }
            run.end()
            runCatching { tls?.close() }
        }
    }

    /**
     * The running mirror's sound on the PC's direct TLS connection (SPEC-52). Connects first so
     * that a failed direct attempt lets Companion fall back to the loopback audio path.
     */
    fun serveDirectMirrorAudio(app: Socket, endpoint: DirectEndpoint) {
        val tls = DirectTls.connect(endpoint)
        if (tls == null) {
            log("direct connect failed")
            runCatching { app.writeLine(DIRECT_FAIL) }
            return
        }
        val run = synchronized(this) { mirrorRun }
        val audio = run?.claimAudio()
        if (run == null || audio == null) {
            runCatching { tls.close() }
            reject(app)
            return
        }
        var said = false
        try {
            app.writeLine("OK")
            said = true
            app.soTimeout = 0
            thread(isDaemon = true, name = "direct-audio-watch") {
                try {
                    val input = app.getInputStream()
                    while (input.read() >= 0) { /* nothing is sent this way */ }
                } catch (e: IOException) {
                    // Closed.
                }
                runCatching { tls.close() }
            }
            val out = tls.output
            val input = audio.input
            val buffer = ByteArray(16 * 1024)
            while (true) {
                val n = input.read(buffer)
                if (n < 0) break
                out.write(buffer, 0, n)
                out.flush()
            }
            log("direct audio ended")
        } catch (e: IOException) {
            // An end like any other.
            log("direct audio ${if (said) "ended" else "refused"} ${e.javaClass.simpleName}")
        } finally {
            run.audioEnded()
            runCatching { tls.close() }
        }
    }

    /** Writes the server file and checks it against the fixed hash. */
    private fun writeServer(): File {
        val jar = File(dir, FILE_PREFIX + randomBytes(4).toHex() + FILE_SUFFIX)
        platform.create(jar, platform.serverBytes())
        if (MessageDigest.getInstance("SHA-256").digest(jar.readBytes()).toHex() != hash) {
            jar.delete()
            throw IOException("hash")
        }
        return jar
    }

    private fun newScid(): Int = ByteBuffer.wrap(randomBytes(4)).int and Int.MAX_VALUE

    private fun connectWhile(
        name: String,
        process: java.lang.Process,
        deadline: Long,
        ended: () -> Boolean = { false },
    ): MirrorLink {
        while (true) {
            if (ended()) throw IOException("ended")
            platform.connect(name)?.let { return it }
            if (!process.isAlive || System.nanoTime() >= deadline) throw IOException("no server")
            Thread.sleep(LOOK_MS)
        }
    }

    /**
     * Passes the running mirror's sound to [to], a connection of its own from the app (SPEC-50):
     * only when that mirror was started with sound. Writes `OK` and blocks until the audio ends.
     */
    fun attachAudio(to: Socket): Boolean {
        val run = synchronized(this) { mirrorRun } ?: return reject(to)
        val audio = run.claimAudio() ?: return reject(to)
        return try {
            to.writeLine("OK")
            to.soTimeout = 0
            val out = to.getOutputStream()
            val input = audio.input
            val buffer = ByteArray(16 * 1024)
            while (true) {
                val n = input.read(buffer)
                if (n < 0) break
                out.write(buffer, 0, n)
                out.flush()
            }
            true
        } catch (e: IOException) {
            true
        } finally {
            run.audioEnded()
        }
    }

    private fun reject(to: Socket): Boolean {
        runCatching { to.writeLine("NO") }
        return false
    }

    private fun hold(run: Run) {
        synchronized(this) {
            if (closed) return run.app.writeLine("NO")
            if (run.flex == null) {
                mirrorRun?.end()
                mirrorRun = run
            } else {
                // The one that takes its place puts the launcher back at its own end.
                flexRun?.let {
                    it.replaced = true
                    it.end()
                }
                flexRun = run
            }
        }
        try {
            run.serve()
        } finally {
            run.end()
            synchronized(this) {
                if (mirrorRun === run) mirrorRun = null
                if (flexRun === run) flexRun = null
            }
            restoreLauncher()
        }
    }

    /** Ends the running servers and starts no other. */
    fun close() {
        synchronized(this) {
            closed = true
            mirrorRun?.end()
            flexRun?.end()
            soundRun?.end()
            soundRun = null
        }
        // Now, or not at all: the helper goes. A locked phone keeps its launcher as it is.
        restore()
    }

    /** Deletes the server files a crash left. */
    fun sweep() {
        dir.listFiles().orEmpty()
            .filter { it.name.startsWith(FILE_PREFIX) && it.name.endsWith(FILE_SUFFIX) }
            .forEach { it.delete() }
    }

    /**
     * A command of the Companion for its Flex. Home and Open app: `OK`, `GONE` or `NO`. The
     * taskbar's and the load panel's ([FlexApps]): a line of JSON, `GONE` or `BUSY`.
     */
    fun command(command: FlexCommand): String {
        val run = synchronized(this) { flexRun } ?: return "GONE"
        val ask = run.flex
        val display = run.display
        if (ask == null || ask.session != command.session || display == 0) return "GONE"
        val result = when (command) {
            is FlexCommand.Tasks -> return run.apps.tasks(display)
            is FlexCommand.Switch -> return run.apps.switch(display, command.task)
            is FlexCommand.Close -> return run.apps.close(display, command.task)
            is FlexCommand.AllApps -> return run.apps.allApps(display, ask.want.home == FlexHomeWant.ANYFLEX)
            is FlexCommand.Load -> return run.apps.load(display, command.memory)
            is FlexCommand.Home -> {
                val action = if (ask.want.home == FlexHomeWant.ANYFLEX) {
                    planHome(platform.run(listOf("dumpsys", "activity", "activities")).output, display)
                } else {
                    HomeAction.Key
                }
                platform.run(homeCommand(action, display))
            }
            is FlexCommand.App -> {
                val first = platform.run(startAppCommand(command.component, display, command.fill))
                // A refused windowing mode falls back to the plain start, once.
                if (command.fill && amFailed(first.exit, first.output)) {
                    platform.run(startAppCommand(command.component, display, false))
                } else {
                    first
                }
            }
        }
        val done = !amFailed(result.exit, result.output)
        log("flex command ${if (done) "done" else "failed exit=${result.exit}"}")
        return if (done) "OK" else "NO"
    }

    private fun power(): PhonePower = phonePower(
        platform.run(listOf("dumpsys", "power")).output,
        platform.run(listOf("dumpsys", "window", "policy")).output,
    )

    /** Puts the launcher back when it is due and the phone is awake and unlocked; else later. */
    private fun restoreLauncher() {
        if (restore()) return
        synchronized(restoring) {
            if (waiting) return
            waiting = true
        }
        thread(isDaemon = true, name = "flex-restore") {
            while (true) {
                Thread.sleep(lookMs)
                synchronized(restoring) {
                    if (restore()) {
                        waiting = false
                        return@thread
                    }
                }
            }
        }
    }

    /**
     * As after a Flex over `adb`: the phone's home is stopped and shown again. It wakes and unlocks
     * nothing. False: it is still due.
     */
    private fun restore(): Boolean = synchronized(restoring) { restoreNow() }

    private fun restoreNow(): Boolean {
        if (!restorePending) return true
        // A Flex is up again: after that one.
        if (synchronized(this) { flexRun?.ended == false }) return false
        if (power() != PhonePower.Active) return false
        val home = platform.run(
            listOf(
                "cmd", "package", "resolve-activity", "--brief",
                "-a", "android.intent.action.MAIN", "-c", "android.intent.category.HOME",
            ),
        )
        val name = homePackage(home.output)
        if (home.exit == 0 && name != null) {
            val stopped = platform.run(listOf("am", "force-stop", name)).exit
            val shown = platform.run(listOf("input", "-d", "0", "keyevent", "3")).exit
            log("launcher restore exit=$stopped,$shown")
        } else {
            log("launcher restore without a home")
        }
        restorePending = false
        return true
    }

    private inner class Run(
        val app: Socket,
        val flex: FlexAsk?,
        val wantsSound: Boolean,
        /** Null for a Flex. */
        private val mirror: MirrorWant?,
        private val arguments: (scid: Int) -> List<String>,
        /** Direct TLS endpoint of the PC, when its media goes there (SPEC-52). */
        private val direct: DirectEndpoint? = null,
    ) {
        /** Only a PC that may control this phone gets clipboard updates and input. */
        private val canControl = mirror?.control ?: true
        private val startDark = (mirror != null && mirror.control && mirror.screenOff) || (flex?.want?.screenOff == true)
        private val wantsStayAwake = mirror?.stayAwake == true
        private val wantsShowTouches = mirror?.showTouches == true
        private val clipboardPolicy = ClipboardPolicy(now)
        private val outLock = Any()
        @Volatile
        private var appReady = false
        private var restoreShowTouches = false
        private var restoreStayOn: Int? = null

        @Volatile
        var ended = false
            private set
        /** Another Flex takes its place. */
        var replaced = false
        /** The last list and the CPU baseline of this Flex, and of no other. */
        val apps = FlexApps(platform, now, selfPid) { !ended }
        /** The display of the running server; 0: none. */
        @Volatile
        var display = 0
            private set
        /** A display of this Flex was there. */
        private var shown = false
        /** The server is being replaced by a new one. */
        private var again = false
        private var file: File? = null
        private var process: java.lang.Process? = null
        private var video: MirrorLink? = null
        private var audio: MirrorLink? = null
        private var audioTaken = false
        private var control: MirrorLink? = null
        @Volatile
        private var writer: InputWriter? = null
        /** The PC's direct TLS connection, when this run uses one (SPEC-52). */
        @Volatile
        private var tls: DirectTls? = null
        /** The input gate of the direct TLS connection; null when this PC may not control. */
        private var directGate: InputGate? = null

        fun serve() {
            var said = false
            val out = guarded(app.getOutputStream())
            try {
                val directEndpoint = direct
                val directTls = if (directEndpoint != null) {
                    val connected = DirectTls.connect(directEndpoint)
                    if (connected == null) {
                        log("direct connect failed")
                        runCatching { app.writeLine(DIRECT_FAIL) }
                        return
                    }
                    tls = connected
                    connected
                } else {
                    null
                }
                val watch = flex?.let { FlexWatch(now) }
                while (true) {
                    val picture = startServer()
                    val input = writer ?: throw IOException("ended")
                    if (!said) {
                        app.writeLine("OK")
                        said = true
                        app.soTimeout = 0
                        appReady = true
                        if (directTls != null) {
                            directGate = if (canControl) {
                                InputGate(
                                    { System.nanoTime() / 1_000_000 },
                                    { !ended && canControl },
                                    flex = flex != null,
                                )
                            } else {
                                null
                            }
                            thread(isDaemon = true, name = "direct-input") { fromDirect(directTls) }
                        }
                        thread(isDaemon = true, name = "mirror-app") { fromApp() }
                        watch?.let { thread(isDaemon = true, name = "flex-watch") { look(it) } }
                    }
                    watch?.served()
                    startHome()
                    val videoOut = directTls?.output ?: out
                    try {
                        passVideo(picture.input, videoOut) { w, h -> input.size(w.toUInt(), h.toUInt()) }
                    } catch (e: IOException) {
                        if (!synchronized(this) { again }) throw e
                    }
                    val next = synchronized(this) {
                        val wanted = again && !ended
                        again = false
                        wanted
                    }
                    if (!next) break
                    log("flex server again")
                }
                log("mirror server ended")
            } catch (e: Exception) {
                log("mirror ${if (said) "ended" else "refused"} ${e.javaClass.simpleName}")
                if (!said) runCatching { app.writeLine("NO") }
            }
        }

        /**
         * Reads input and receipts of the PC from the direct TLS connection (SPEC-52). Any end
         * ends the server and closes the Companion's loopback connection.
         */
        private fun fromDirect(tls: DirectTls) {
            try {
                val input = DataInputStream(BufferedInputStream(tls.input))
                val gate = directGate
                while (!ended) {
                    val word = input.readLong()
                    if ((word and Long.MIN_VALUE) != 0L) {
                        val length = (word and 0x7FFF_FFFFL).toInt()
                        if (length < 0 || length > MAX_DIRECT_INPUT) break
                        val bytes = ByteArray(length)
                        input.readFully(bytes)
                        if (gate != null) {
                            val parsed = parseDirectInput(String(bytes, Charsets.UTF_8))
                            val line = gate.line(parsed) ?: continue
                            val server = writer
                            if (server != null) {
                                try {
                                    server.apply(line)
                                } catch (e: IOException) {
                                    if (writer === server) throw e
                                }
                            }
                        }
                    }
                    // Without the top bit it is a receipt (the pts of the last picture read).
                }
            } catch (e: IOException) {
                // An end like any other.
            }
            end()
        }

        /** Writes of pictures and clipboard notes to one stream, never between each other. */
        private fun guarded(out: OutputStream) = object : OutputStream() {
            override fun write(b: Int) = synchronized(outLock) { out.write(b) }
            override fun write(b: ByteArray, off: Int, len: Int) = synchronized(outLock) { out.write(b, off, len) }
            override fun flush() = synchronized(outLock) { out.flush() }
            override fun close() = synchronized(outLock) { out.close() }
        }

        private fun settingsGet(command: List<String>): String? {
            val result = platform.run(command, SETTINGS_MS)
            return if (result.exit == 0) result.output.trim() else null
        }

        /** Remembers what to put back when this session changed the phone's settings. */
        private fun applySettings() {
            if (wantsShowTouches) {
                val before = settingsGet(listOf("settings", "get", "system", "show_touches"))
                // A failed read says nothing about the user's setting: leave it alone.
                if (before != null && before != "1") {
                    restoreShowTouches = true
                    markShowTouches(true)
                }
            }
            if (wantsStayAwake) {
                val before = settingsGet(listOf("settings", "get", "global", "stay_on_while_plugged_in"))
                if (before != null) {
                    // Stock Android answers "null" when Stay awake was never enabled: that is 0.
                    val value = if (before == "null") 0 else before.toIntOrNull()
                    // The server sets AC|USB|WIRELESS while it runs.
                    if (value != null && value != 7) {
                        restoreStayOn = value
                        markStayOn(value)
                    }
                }
            }
        }

        /** Puts back show touches and stay awake when this session changed them. */
        private fun restoreSettings() {
            if (restoreShowTouches) {
                restoreShowTouches = false
                val exit = platform.run(listOf("settings", "put", "system", "show_touches", "0"), SETTINGS_MS).exit
                log("show touches restore exit=$exit")
                if (exit == 0) markShowTouches(false)
            }
            restoreStayOn?.let { before ->
                restoreStayOn = null
                val exit = platform.run(
                    listOf("settings", "put", "global", "stay_on_while_plugged_in", "$before"), SETTINGS_MS,
                ).exit
                log("stay awake restore exit=$exit")
                if (exit == 0) markStayOn(null)
            }
        }

        /** Passes a phone clipboard update on to the PC as a note between pictures (SPEC-45). */
        private fun forwardClipboard(text: String) {
            if (!canControl || !appReady) return
            if (!clipboardPolicy.accept(text)) {
                log("clipboard skipped")
                return
            }
            try {
                synchronized(outLock) {
                    val out = app.getOutputStream()
                    out.write(clipboardNote(text))
                    out.flush()
                }
                log("clipboard forwarded")
            } catch (e: IOException) {
                log("clipboard failed")
            }
        }

        /** Starts a server and both connections to it; the one for the pictures is returned. */
        private fun startServer(): MirrorLink {
            val jar = writeServer()
            keep({ jar.delete() }) { file = jar }
            applySettings()
            val scid = newScid()
            val started = platform.start(arguments(scid), jar, flex != null)
            keep({ started.destroyForcibly() }) { process = started }
            val printed = flex?.let { displayOf(started) }
            val name = "scrcpy_%08x".format(scid)
            val deadline = System.nanoTime() + startMs * 1_000_000
            fun left() = ((deadline - System.nanoTime()) / 1_000_000).coerceAtLeast(1)
            val picture = connect(name, deadline)
            keep(picture.close) { video = picture }
            // The first byte says that the server is at work.
            picture.timeout(left().toInt())
            if (picture.input.read() < 0) throw IOException("server gone")
            // The audio connection comes between the picture and the control one.
            if (wantsSound) {
                val sound = connect(name, deadline)
                keep(sound.close) { audio = sound }
            }
            val keys = connect(name, deadline)
            keep(keys.close) { control = keys }
            // It makes its display once both are connected, and then says which one it is.
            if (printed != null) {
                val id = printed.poll(left(), TimeUnit.MILLISECONDS) ?: 0
                if (id == 0) throw IOException("no display")
                synchronized(this) {
                    display = id
                    shown = true
                }
            }
            jar.delete()
            picture.timeout(0)
            val replies = LinkedBlockingQueue<DeviceReply>(REPLIES)
            val dark = Any()
            val input = InputWriter(
                keys.output,
                replies,
                { System.nanoTime() / 1_000_000 },
                flex = flex != null,
                wroteClipboard = { text -> clipboardPolicy.written(text) },
                onDark = { on -> markDark(dark, on) },
                wake = { wakeDisplay() },
            )
            keep(input::end) { writer = input }
            thread(isDaemon = true, name = "mirror-replies") { fromServer(keys.input, replies) }
            thread(isDaemon = true, name = "mirror-tick") { tick(input) }
            if (startDark) input.begin(true)
            return picture
        }

        /** The display of the server's line about it, or 0 at the end; the rest is read away. */
        private fun displayOf(server: java.lang.Process): BlockingQueue<Int> {
            val found = LinkedBlockingQueue<Int>(1)
            thread(isDaemon = true, name = "flex-server-out") {
                runCatching {
                    server.inputStream.bufferedReader().forEachLine { line ->
                        newDisplayId(line)?.let { found.offer(it) }
                    }
                }
                found.offer(0)
            }
            return found
        }

        /** AnyFlex on a new display; without it the display shows what the phone puts there. */
        private fun startHome() {
            val id = display
            if (flex?.want?.home != FlexHomeWant.ANYFLEX || id == 0) return
            thread(isDaemon = true, name = "flex-home") {
                log("flex home exit=${platform.run(startHomeCommand(id)).exit}")
            }
        }

        /** While the Flex runs: what would leave its picture black ([FlexWatch]). */
        private fun look(watch: FlexWatch) {
            while (true) {
                Thread.sleep(lookMs)
                if (ended) return
                val id = display
                if (id == 0) continue
                val power = power()
                val on = if (power == PhonePower.Active) {
                    virtualDisplayOn(platform.run(listOf("dumpsys", "display")).output, id)
                } else {
                    null
                }
                when (watch.read(power, on)) {
                    FlexWatch.Step.Video -> runCatching { writer?.keyFrame() }
                    FlexWatch.Step.Server -> synchronized(this) {
                        if (!ended) {
                            again = true
                            stopServer()
                        }
                    }
                    FlexWatch.Step.Nothing -> Unit
                }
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
                    if (reply is DeviceReply.Clipboard && writer?.readingClipboard != true) {
                        forwardClipboard(reply.text)
                    }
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
                while (!ended && writer === input) {
                    input.tick()
                    Thread.sleep(TICK_MS)
                }
            } catch (e: IOException) {
                if (writer === input) end()
            }
        }

        /**
         * The Companion's lines while pictures go: `KEY`, at most once a second, and input. A
         * line that is too long is left out whole, not cut into another one.
         */
        private fun fromApp() {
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
                    line.clear()
                    if (tooLong) {
                        tooLong = false
                        continue
                    }
                    // Null between two servers: what comes then is for nobody.
                    val server = writer ?: continue
                    try {
                        if (said != KEY_LINE) {
                            // Only a PC that may control the phone has its input passed on;
                            // direct media (SPEC-52) sends its input on the TLS stream.
                            if (canControl && direct == null) server.apply(said)
                        } else if (System.nanoTime() - asked >= KEY_EVERY_NS) {
                            asked = System.nanoTime()
                            server.keyFrame()
                        }
                    } catch (e: IOException) {
                        // A server that is being replaced takes nothing; any other has ended.
                        if (writer === server) throw e
                    }
                }
            } catch (e: IOException) {
                // The connection is gone, like an end.
            }
            end()
        }

        /** The sound connection, for one attachment of a PC at a time. */
        fun claimAudio(): MirrorLink? = synchronized(this) {
            if (audioTaken || audio == null) null else {
                audioTaken = true
                audio
            }
        }

        fun audioEnded() = synchronized(this) { audioTaken = false }

        /** Ends the running server; the connection of the Companion stays. Holds the lock. */
        private fun stopServer() {
            // Before the server goes: what is held is let go and what was changed is put back. A
            // server that takes nothing is not waited for.
            writer?.let { input ->
                thread(isDaemon = true, name = "mirror-lift") { input.end() }.join(LIFT_WAIT_MS)
                control?.let { runCatching(it.closeOutput) }
                process?.waitFor(EXIT_WAIT_MS, TimeUnit.MILLISECONDS)
            }
            writer = null
            display = 0
            process?.destroyForcibly()
            control?.let { runCatching(it.close) }
            video?.let { runCatching(it.close) }
            audio?.let { runCatching(it.close) }
            audio = null
            audioTaken = false
            file?.delete()
            process = null
            control = null
            video = null
            file = null
            tls?.let { runCatching { it.close() } }
            tls = null
            directGate = null
            restoreSettings()
        }

        fun end() {
            synchronized(this) {
                if (ended) return
                stopServer()
                if (shown && !replaced && flex?.want?.restoreLauncher == true) restorePending = true
                ended = true
                runCatching { app.close() }
            }
        }
    }
}
