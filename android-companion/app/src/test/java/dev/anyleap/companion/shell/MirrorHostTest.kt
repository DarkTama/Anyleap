package dev.anyleap.companion.shell

import dev.anyleap.companion.data.HelperSession
import dev.anyleap.companion.data.HelperWord
import dev.anyleap.companion.data.KEY_LINE
import dev.anyleap.companion.data.MAX_CLIPBOARD_NOTE
import dev.anyleap.companion.data.MAX_INPUT_LINE
import dev.anyleap.companion.data.MirrorWant
import dev.anyleap.companion.data.NOTE_CLIPBOARD
import dev.anyleap.companion.data.SERVER_PROCESS
import dev.anyleap.companion.data.toHex
import dev.anyleap.companion.data.writeLine
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketTimeoutException
import java.security.MessageDigest
import java.util.Collections
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

private const val START = 1_000L

internal class FakeProcess(private val printed: String = "") : java.lang.Process() {
    val dead = CountDownLatch(1)

    override fun destroy() = dead.countDown()
    override fun destroyForcibly(): java.lang.Process = apply { destroy() }
    override fun isAlive() = dead.count > 0
    override fun getOutputStream(): OutputStream = ByteArrayOutputStream()
    override fun getInputStream(): InputStream = ByteArrayInputStream(printed.toByteArray())
    override fun getErrorStream(): InputStream = ByteArrayInputStream(ByteArray(0))
    override fun waitFor(): Int = 0.also { dead.await() }
    override fun exitValue(): Int = if (isAlive()) throw IllegalThreadStateException() else 0

    fun ended() = dead.await(3, TimeUnit.SECONDS)
}

/** The server's socket is one on loopback. */
internal class FakePhone : MirrorPlatform {
    val listener = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1")).apply { soTimeout = 3000 }
    val bytes = "server".toByteArray()
    @Volatile var listening = true
    @Volatile var process: FakeProcess? = null
    val starting = CountDownLatch(1)
    var mayStart = CountDownLatch(0)
    val commands: MutableList<List<String>> = Collections.synchronizedList(mutableListOf())
    /** What a server with a display of its own prints. */
    @Volatile var printed = "[server] INFO: New display: 1280x720/160 (id=12)\n"
    /** The commands of the phone that were run, and what they answer. */
    val ran: MutableList<String> = Collections.synchronizedList(mutableListOf())
    @Volatile var answer: (String) -> CommandResult = { CommandResult(0, "") }
    /** The kernel's files, and those that were read. */
    val files: MutableMap<String, String> = java.util.concurrent.ConcurrentHashMap()
    val read: MutableList<String> = Collections.synchronizedList(mutableListOf())

    override fun serverBytes() = bytes

    override fun create(file: File, bytes: ByteArray) {
        if (!file.createNewFile()) throw IOException("exists")
        file.writeBytes(bytes)
    }

    override fun write(file: File, bytes: ByteArray) {
        file.writeBytes(bytes)
    }

    override fun read(path: String): String? {
        read.add(path)
        return files[path]
    }

    override fun run(command: List<String>, ms: Long): CommandResult {
        val line = command.joinToString(" ")
        ran.add(line)
        return answer(line)
    }

    override fun start(command: List<String>, classpath: File, talks: Boolean): java.lang.Process {
        starting.countDown()
        mayStart.await(3, TimeUnit.SECONDS)
        commands.add(command)
        return FakeProcess(if (talks) printed else "").also { process = it }
    }

    override fun connect(name: String): MirrorLink? {
        if (!listening) return null
        val socket = Socket("127.0.0.1", listener.localPort)
        val halfClose = { socket.shutdownOutput() }
        return MirrorLink(socket.getInputStream(), socket.getOutputStream(), { socket.soTimeout = it }, halfClose) {
            socket.close()
        }
    }

    fun accept(): Socket = listener.accept().apply { soTimeout = 3000 }
}

class MirrorHostTest {
    @get:Rule
    val folder = TemporaryFolder()

    private val phone = FakePhone()
    private val hash = MessageDigest.getInstance("SHA-256").digest(phone.bytes).toHex()
    private val want = MirrorWant(1600, 60, 8_000_000)
    private val listener = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))

    @After
    fun close() {
        listener.close()
        phone.listener.close()
    }

    private fun host(expected: String = hash) = MirrorHost(folder.root, expected, "5.0.1", phone, START)

    private fun files() = folder.root.list().orEmpty().toList()

    /** Asks [host] for the screen: the Companion's end of the connection, and the serving thread. */
    private fun ask(host: MirrorHost, want: MirrorWant = this.want): Pair<Socket, Thread> {
        val app = Socket("127.0.0.1", listener.localPort).apply { soTimeout = 3000 }
        val helper = listener.accept()
        return app to thread(isDaemon = true) { helper.use { host.serve(it, want) } }
    }

    private fun InputStream.line(): String {
        val line = StringBuilder()
        while (true) {
            val c = read()
            if (c < 0 || c == '\n'.code) return line.toString()
            line.append(c.toChar())
        }
    }

    /** A server that is at work: its picture and control connections, after `OK`. */
    private fun started(host: MirrorHost, want: MirrorWant = this.want): Triple<Socket, Socket, Socket> {
        val (app, _) = ask(host, want)
        val video = phone.accept()
        video.getOutputStream().write(0)
        val control = phone.accept()
        assertEquals("OK", app.getInputStream().line())
        return Triple(app, video, control)
    }

    private fun Thread.done() = assertFalse(apply { join(3000) }.isAlive)

    /** The codec, the size of the pictures, and one picture, as the server sends them. */
    private val stream = ByteArrayOutputStream().also {
        DataOutputStream(it).apply {
            writeBytes("h264")
            writeInt(Int.MIN_VALUE)
            writeInt(720)
            writeInt(1600)
            writeLong(5)
            writeInt(3)
            write(byteArrayOf(1, 2, 3))
        }
    }.toByteArray()

    @Test
    fun what_the_server_sends_in_pieces_reaches_the_app_without_codec_and_size_and_its_file_is_gone() {
        val host = host()
        val (app, video, _) = started(host)
        assertEquals(emptyList<String>(), files())
        for (b in stream) {
            video.getOutputStream().write(b.toInt())
            video.getOutputStream().flush()
        }
        // The picture's header and bytes, and nothing of what came before them.
        val got = ByteArray(15)
        DataInputStream(app.getInputStream()).readFully(got)
        assertArrayEquals(stream.copyOfRange(stream.size - 15, stream.size), got)
        app.close()
    }

    /** One message of the server's side: its kind and its action. */
    private fun DataInputStream.message(): Pair<Int, Int> {
        val type = read()
        val action = read()
        readFully(ByteArray(if (type == 2) 30 else 12))
        return type to action
    }

    /** Puts a finger and a key down at a server of [started]. */
    private fun press(started: Triple<Socket, Socket, Socket>): DataInputStream {
        val (app, video, control) = started
        video.getOutputStream().write(stream)
        // Its picture is here, so its size is known.
        DataInputStream(app.getInputStream()).readFully(ByteArray(15))
        app.writeLine("T 0 d 10 20 720 1600 1000")
        app.writeLine("K 1 29 0 0")
        val server = DataInputStream(control.getInputStream())
        assertEquals(2 to 0, server.message())
        assertEquals(0 to 0, server.message())
        return server
    }

    /** Cancelled and lifted, the key let go, then the end of what the helper says. */
    private fun assertLifted(server: DataInputStream) {
        assertEquals(2 to 3, server.message())
        assertEquals(2 to 1, server.message())
        assertEquals(0 to 1, server.message())
        assertEquals(-1, server.read())
    }

    // The Companion closes its connection on a broken link, a closed window, Stop, the
    // permission going off and unpairing.
    @Test
    fun what_is_held_is_lifted_when_the_app_goes() {
        val parts = started(host(), want.copy(control = true))
        val server = press(parts)
        parts.first.close()
        assertLifted(server)
        assertTrue(phone.process!!.ended())
    }

    @Test
    fun what_is_held_is_lifted_when_the_helper_is_turned_off() {
        val host = host()
        val server = press(started(host, want.copy(control = true)))
        host.close()
        assertLifted(server)
    }

    @Test
    fun what_is_held_is_lifted_when_a_new_request_takes_over() {
        val host = host()
        val server = press(started(host, want.copy(control = true)))
        val (second, _, _) = started(host)
        assertLifted(server)
        second.close()
    }

    @Test
    fun a_line_that_is_too_long_is_left_out_whole() {
        val (app, _, control) = started(host(), want.copy(control = true))
        app.writeLine("P r" + " ".repeat(MAX_INPUT_LINE))
        app.writeLine("P n")
        assertEquals(5, control.getInputStream().read())
        app.close()
    }

    @Test
    fun a_wrong_hash_starts_nothing_and_leaves_no_file() {
        val (app, serving) = ask(host(expected = "00".repeat(32)))
        assertEquals("NO", app.getInputStream().line())
        serving.done()
        assertTrue(phone.commands.isEmpty())
        assertEquals(emptyList<String>(), files())
    }

    @Test
    fun a_server_that_never_listens_is_given_up() {
        phone.listening = false
        val (app, serving) = ask(host())
        assertEquals("NO", app.getInputStream().line())
        serving.done()
        assertTrue(phone.process!!.ended())
        assertEquals(emptyList<String>(), files())
    }

    @Test
    fun a_server_that_never_answers_is_given_up() {
        val (app, serving) = ask(host())
        phone.accept()
        assertEquals("NO", app.getInputStream().line())
        serving.done()
        assertTrue(phone.process!!.ended())
        assertEquals(emptyList<String>(), files())
    }

    @Test
    fun a_server_that_dies_ends_the_connection() {
        val host = host()
        val (app, video, _) = started(host)
        video.close()
        assertEquals(-1, app.getInputStream().read())
        assertTrue(phone.process!!.ended())
    }

    @Test
    fun a_closed_connection_ends_the_server() {
        val host = host()
        val (app, _, _) = started(host)
        app.close()
        assertTrue(phone.process!!.ended())
    }

    @Test
    fun stock_android_null_settings_are_put_back_on_exit() {
        phone.answer = { line ->
            when (line) {
                "settings get system show_touches" -> CommandResult(0, "null\n")
                "settings get global stay_on_while_plugged_in" -> CommandResult(0, "null\n")
                else -> CommandResult(0, "")
            }
        }
        val host = host()
        val want = MirrorWant(1600, 60, 8_000_000, stayAwake = true, showTouches = true)
        started(host, want)
        host.close()
        assertTrue("settings put system show_touches 0" in phone.ran)
        assertTrue("settings put global stay_on_while_plugged_in 0" in phone.ran)
    }

    @Test
    fun a_failed_settings_read_does_not_clobber_the_users_setting() {
        phone.answer = { line ->
            if (line.startsWith("settings get ")) CommandResult(1, "") else CommandResult(0, "")
        }
        val host = host()
        val want = MirrorWant(1600, 60, 8_000_000, stayAwake = true, showTouches = true)
        started(host, want)
        host.close()
        assertTrue(phone.ran.none { it.startsWith("settings put ") })
        assertFalse(File(folder.root, RESTORE_FILE).exists())
    }

    @Test
    fun pending_restore_is_kept_in_a_note_until_the_session_puts_it_back() {
        phone.answer = { line ->
            when (line) {
                "settings get system show_touches" -> CommandResult(0, "0\n")
                "settings get global stay_on_while_plugged_in" -> CommandResult(0, "null\n")
                else -> CommandResult(0, "")
            }
        }
        val host = host()
        val want = MirrorWant(
            1600, 60, 8_000_000,
            stayAwake = true, showTouches = true, screenOff = true, control = true,
        )
        started(host, want)
        val marker = File(folder.root, RESTORE_FILE)
        assertTrue(marker.exists())
        assertEquals(setOf("show_touches", "stay_on=0", "dark"), marker.readLines().toSet())
        host.close()
        assertFalse(marker.exists())
        assertTrue("settings put system show_touches 0" in phone.ran)
        assertTrue("settings put global stay_on_while_plugged_in 0" in phone.ran)
    }

    @Test
    fun a_note_left_by_a_dead_helper_is_swept_on_start() {
        sweepRestore(folder.root, phone)
        assertTrue(phone.ran.isEmpty())
        val marker = File(folder.root, RESTORE_FILE)
        marker.writeText("show_touches\nstay_on=0\ndark\n")
        sweepRestore(folder.root, phone)
        assertTrue("settings put system show_touches 0" in phone.ran)
        assertTrue("settings put global stay_on_while_plugged_in 0" in phone.ran)
        assertTrue("input keyevent 224" in phone.ran)
        assertFalse(marker.exists())
    }

    @Test
    fun a_key_frame_is_passed_on_at_most_once_a_second() {
        val (app, _, control) = started(host())
        repeat(3) { app.writeLine(KEY_LINE) }
        app.writeLine("something else")
        assertEquals(17, control.getInputStream().read())
        control.soTimeout = 300
        assertThrows(SocketTimeoutException::class.java) { control.getInputStream().read() }
        app.close()
    }

    @Test
    fun turn_off_during_the_start_leaves_no_server() {
        phone.mayStart = CountDownLatch(1)
        val host = host()
        val (app, serving) = ask(host)
        assertTrue(phone.starting.await(3, TimeUnit.SECONDS))
        host.close()
        phone.mayStart.countDown()
        serving.done()
        assertEquals(-1, app.getInputStream().read())
        assertTrue(phone.process!!.ended())
        assertEquals(emptyList<String>(), files())
        // And no other one starts.
        val (again, _) = ask(host)
        assertEquals("NO", again.getInputStream().line())
        assertEquals(1, phone.commands.size)
    }

    @Test
    fun a_new_request_ends_the_server_before() {
        val host = host()
        val (first, _, _) = started(host)
        val old = phone.process!!
        val (second, _, _) = started(host)
        assertTrue(old.ended())
        assertEquals(-1, first.getInputStream().read())
        second.close()
    }

    @Test
    fun mirror_settings_are_applied_and_put_back_when_the_session_ends() {
        phone.answer = { line ->
            when (line) {
                "settings get system show_touches" -> CommandResult(0, "0\n")
                "settings get global stay_on_while_plugged_in" -> CommandResult(0, "1\n")
                else -> CommandResult(0, "")
            }
        }
        val host = host()
        val want = MirrorWant(
            1600, 60, 8_000_000,
            stayAwake = true, showTouches = true, screenOff = true, control = true,
        )
        val (app, _, control) = started(host, want)
        val command = phone.commands.single()
        for (word in listOf("stay_awake=true", "show_touches=true", "clipboard_autosync=true")) {
            assertTrue(word, word in command)
        }
        val server = DataInputStream(control.getInputStream())
        assertEquals(10, server.read())
        assertEquals(false, server.readBoolean())
        host.close()
        assertEquals(-1, app.getInputStream().read())
        // The darkened screen is put back before the server goes.
        assertEquals(10, server.read())
        assertEquals(true, server.readBoolean())
        assertEquals(-1, server.read())
        assertTrue("settings put system show_touches 0" in phone.ran)
        assertTrue("settings put global stay_on_while_plugged_in 1" in phone.ran)
    }

    @Test
    fun show_touches_already_on_is_left_as_it_was() {
        phone.answer = { line ->
            if (line == "settings get system show_touches") CommandResult(0, "1\n") else CommandResult(0, "")
        }
        val host = host()
        started(host, MirrorWant(1600, 60, 8_000_000, showTouches = true))
        host.close()
        assertTrue(phone.ran.none { it.startsWith("settings put system show_touches") })
        // A session that asked for no settings reads and writes none.
        phone.ran.clear()
        phone.answer = { CommandResult(0, "") }
        val plain = host()
        started(plain)
        plain.close()
        assertTrue(phone.ran.none { it.startsWith("settings ") })
    }

    @Test
    fun a_clipboard_update_reaches_the_app_only_with_control_and_the_text_is_never_logged() {
        val logs = Collections.synchronizedList(mutableListOf<String>())
        val host = MirrorHost(folder.root, hash, "5.0.1", phone, START, { logs.add(it) })
        val (app, _, control) = started(host, MirrorWant(1600, 60, 8_000_000, control = true))
        val secret = "made-up secret text"
        DataOutputStream(control.getOutputStream()).apply {
            writeByte(0)
            val bytes = secret.toByteArray()
            writeInt(bytes.size)
            write(bytes)
            flush()
        }
        val from = DataInputStream(app.getInputStream())
        assertEquals(Long.MIN_VALUE or NOTE_CLIPBOARD, from.readLong())
        val size = from.readInt()
        val bytes = ByteArray(size).also { from.readFully(it) }
        assertEquals(secret, String(bytes))
        host.close()
        synchronized(logs) { assertTrue(logs.none { secret in it }) }
    }

    @Test
    fun a_view_only_mirror_gets_no_clipboard_updates_and_no_screen_off() {
        val host = host()
        val (app, _, control) = started(
            host,
            MirrorWant(1600, 60, 8_000_000, screenOff = true, control = false),
        )
        assertTrue("clipboard_autosync=false" in phone.commands.single())
        DataOutputStream(control.getOutputStream()).apply {
            writeByte(0)
            writeInt(1)
            write(byteArrayOf(65))
            flush()
        }
        app.soTimeout = 300
        assertThrows(SocketTimeoutException::class.java) { app.getInputStream().read() }
        // No display power message either.
        control.soTimeout = 300
        assertThrows(SocketTimeoutException::class.java) { control.getInputStream().read() }
        host.close()
    }

    @Test
    fun a_view_only_mirror_takes_no_input() {
        val host = host()
        val (app, video, control) = started(
            host,
            MirrorWant(1600, 60, 8_000_000, control = false),
        )
        video.getOutputStream().write(stream)
        DataInputStream(app.getInputStream()).readFully(ByteArray(15))
        app.writeLine("T 0 d 10 20 720 1600 1000")
        control.soTimeout = 300
        assertThrows(SocketTimeoutException::class.java) { control.getInputStream().read() }
        host.close()
        // A PC with control has its input passed on.
        val allowed = host()
        val (withInput, video2, control2) = started(
            allowed,
            MirrorWant(1600, 60, 8_000_000, control = true),
        )
        video2.getOutputStream().write(stream)
        DataInputStream(withInput.getInputStream()).readFully(ByteArray(15))
        withInput.writeLine("T 0 d 10 20 720 1600 1000")
        assertEquals(2, control2.getInputStream().read())
        allowed.close()
    }

    @Test
    fun an_oversize_clipboard_update_is_dropped_and_never_reaches_the_app() {
        val host = host()
        val (app, _, control) = started(host, MirrorWant(1600, 60, 8_000_000, control = true))
        DataOutputStream(control.getOutputStream()).apply {
            writeByte(0)
            writeInt(MAX_CLIPBOARD_NOTE + 1)
            write(ByteArray(MAX_CLIPBOARD_NOTE + 1))
            flush()
        }
        app.soTimeout = 400
        assertThrows(SocketTimeoutException::class.java) { app.getInputStream().read() }
        host.close()
    }

    private fun sound(host: MirrorHost): Pair<Socket, Thread> {
        val app = Socket("127.0.0.1", listener.localPort).apply { soTimeout = 3000 }
        val helper = listener.accept()
        return app to thread(isDaemon = true) { helper.use { host.serveSound(it) } }
    }

    @Test
    fun a_sound_server_is_stopped_when_the_helper_is_turned_off() {
        val host = host()
        val (app, serving) = sound(host)
        val audio = phone.accept()
        audio.getOutputStream().write(0)
        assertEquals("OK", app.getInputStream().line())
        val started = phone.process!!
        audio.getOutputStream().write(byteArrayOf(1, 2, 3))
        audio.getOutputStream().flush()
        val got = ByteArray(3).also { DataInputStream(app.getInputStream()).readFully(it) }
        assertArrayEquals(byteArrayOf(1, 2, 3), got)
        host.close()
        assertTrue(started.ended())
        serving.join(3000)
        assertFalse(serving.isAlive)
        app.close()
    }

    @Test
    fun a_new_sound_request_ends_the_sound_server_before() {
        val host = host()
        val (first, firstServing) = sound(host)
        val firstAudio = phone.accept()
        firstAudio.getOutputStream().write(0)
        assertEquals("OK", first.getInputStream().line())
        val firstProcess = phone.process!!
        val (second, secondServing) = sound(host)
        val secondAudio = phone.accept()
        secondAudio.getOutputStream().write(0)
        assertEquals("OK", second.getInputStream().line())
        assertTrue(firstProcess.ended())
        firstServing.join(3000)
        assertFalse(firstServing.isAlive)
        host.close()
        assertTrue(phone.process!!.ended())
        secondServing.join(3000)
        assertFalse(secondServing.isAlive)
        first.close()
        second.close()
    }

    @Test
    fun a_closed_helper_takes_no_sound_request() {
        val host = host()
        host.close()
        val (app, serving) = sound(host)
        assertEquals("NO", app.getInputStream().line())
        serving.join(3000)
        assertFalse(serving.isAlive)
        assertTrue(phone.commands.isEmpty())
        app.close()
    }

    @Test
    fun a_crash_leftover_is_deleted() {
        folder.newFile("anyleap-mirror-0a0b0c0d.jar")
        folder.newFile("other.jar")
        host().sweep()
        assertEquals(listOf("other.jar"), files())
    }

    // In the helper.

    private val token = ByteArray(32) { 7 }
    private var now = 0L
    private val events: MutableList<String> = Collections.synchronizedList(mutableListOf())
    private val actions = object : HelperActions {
        override fun grant() = 0
        override fun revoke() = 0.also { events.add("revoke, server alive=${phone.process?.isAlive()}") }
        override fun wifiDebugging(on: Boolean) = Unit
        override fun exit() = Unit
    }

    private fun helper(host: MirrorHost?): Pair<HelperServer, HelperSession> {
        val socket = ServerSocket(0, 16, InetAddress.getByName("127.0.0.1"))
        val server = HelperServer(socket, token, actions, { now }, { true }, mirror = host)
        thread(isDaemon = true) { server.serve() }
        return server to HelperSession(socket.localPort, token, signInMs = 2000)
    }

    /** Asks the helper and plays the server's part. */
    private fun shown(session: HelperSession): Socket {
        var app: Socket? = null
        val asking = thread { app = session.mirror(want) }
        phone.accept().getOutputStream().write(0)
        phone.accept()
        asking.join(3000)
        return app!!
    }

    @Test
    fun a_shown_screen_counts_as_use_and_turn_off_ends_it_first() {
        val (server, session) = helper(host())
        val app = shown(session)
        now = 2 * IDLE_LIMIT_MS
        assertFalse(server.expired())
        assertEquals("exit=0", session.ask(HelperWord.QuitWifiOff))
        assertEquals(-1, app.getInputStream().read())
        assertEquals(listOf("revoke, server alive=false"), events.toList())
    }

    @Test
    fun the_hour_counts_again_from_the_end_of_the_screen() {
        val (server, session) = helper(host())
        val app = shown(session)
        now = 2 * IDLE_LIMIT_MS
        app.close()
        assertTrue(phone.process!!.ended())
        val deadline = System.nanoTime() + 3_000_000_000
        while (server.showsScreen && System.nanoTime() < deadline) Thread.sleep(10)
        assertFalse(server.expired())
        now += IDLE_LIMIT_MS
        assertTrue(server.expired())
    }

    @Test
    fun a_helper_without_a_mirror_or_with_numbers_out_of_range_says_no() {
        assertNull(helper(null).second.mirror(want))
        assertNull(helper(host()).second.mirror(MirrorWant(4096, 60, 8_000_000)))
        assertTrue(phone.commands.isEmpty())
        assertNotNull(helper(host()).second.ask(HelperWord.Ping))
    }

    @Test
    fun an_older_mirror_server_is_found_like_an_older_helper() {
        val proc = folder.newFolder("proc")
        fun process(pid: String, vararg words: String) = File(proc, pid).apply { mkdirs() }
            .resolve("cmdline").writeText(words.joinToString("") { "$it\u0000" })
        process("10", SERVER_PROCESS)
        process("11", SERVER_PROCESS)
        process("12", "grep", SERVER_PROCESS)
        val uids = mapOf(10 to 2000, 11 to 10123, 12 to 2000)
        assertEquals(listOf(10), olderHelpers(proc, myPid = 1, myUid = 2000) { uids[it] })
    }
}
