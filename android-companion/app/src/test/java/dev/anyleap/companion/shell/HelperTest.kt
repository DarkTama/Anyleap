package dev.anyleap.companion.shell

import dev.anyleap.companion.data.HelperSession
import dev.anyleap.companion.data.HelperWord
import dev.anyleap.companion.data.Role
import dev.anyleap.companion.data.proof
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.Collections
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

private const val SIGN_IN = 600L

class HelperTest {
    @get:Rule
    val folder = TemporaryFolder()

    private val token = ByteArray(32) { 7 }
    private var now = 0L
    private var present = true
    private var revokeResult = 0
    private val events: MutableList<String> = Collections.synchronizedList(mutableListOf())
    private val answerSeen = CountDownLatch(1)
    private val exited = CountDownLatch(1)

    private val actions = object : HelperActions {
        override fun grant() = 0.also { events.add("grant") }
        override fun revoke() = revokeResult.also { events.add("revoke") }
        override fun wifiDebugging(on: Boolean) {
            // The answer must already be with the app: with USB debugging off this write ends adbd.
            events.add(if (answerSeen.await(2, TimeUnit.SECONDS)) "write $on" else "write before answer")
        }
        override fun exit() {
            events.add("exit")
            exited.countDown()
        }
    }

    private val socket = ServerSocket(0, 16, InetAddress.getByName("127.0.0.1"))
    private val server = HelperServer(socket, token, actions, { now }, { present }, SIGN_IN)

    init {
        thread(isDaemon = true) { server.serve() }
    }

    @After
    fun close() = socket.close()

    private val port get() = socket.localPort
    private fun ask(word: HelperWord, with: ByteArray = token) =
        HelperSession(port, with, signInMs = 2000).ask(word)

    private fun still_answers() = assertEquals("PONG", ask(HelperWord.Ping))

    private fun hex(bytes: ByteArray) = bytes.joinToString("") { "%02x".format(it) }
    private fun unhex(text: String) = ByteArray(text.length / 2) { text.substring(it * 2, it * 2 + 2).toInt(16).toByte() }

    /** A hand-made client: says HELLO and returns the socket, the helper's nonce and its proof. */
    private inner class Raw {
        val socket = Socket("127.0.0.1", port).apply { soTimeout = 5000 }
        val lines = socket.inputStream.bufferedReader()
        val app = ByteArray(32) { 3 }

        fun send(line: String) {
            socket.outputStream.write("$line\n".toByteArray())
            socket.outputStream.flush()
        }

        fun hello(): Pair<ByteArray, String> {
            send("HELLO ${hex(app)}")
            val (word, nonce, mac) = lines.readLine().split(' ')
            assertEquals("HELPER", word)
            return unhex(nonce) to mac
        }

        /** The next line, or null when the helper closed the connection. */
        fun answer(): String? = runCatching { lines.readLine() }.getOrNull()
    }

    @Test
    fun a_good_sign_in_answers_ping_and_grant() {
        assertEquals("PONG", ask(HelperWord.Ping))
        assertEquals("exit=0", ask(HelperWord.Grant))
        assertEquals(listOf("grant"), events.toList())
    }

    @Test
    fun a_wrong_token_is_refused() {
        assertNull(ask(HelperWord.Grant, with = ByteArray(32)))
        val raw = Raw()
        val (nonce, _) = raw.hello()
        raw.send("APP ${hex(proof(ByteArray(32), Role.App, port, raw.app, nonce))}")
        assertNull(raw.answer())
        assertTrue(events.isEmpty())
        still_answers()
    }

    @Test
    fun a_repeated_proof_is_refused() {
        val first = Raw()
        val (nonce, _) = first.hello()
        val used = "APP ${hex(proof(token, Role.App, port, first.app, nonce))}"
        first.send(used)
        assertEquals("OK", first.answer())
        val second = Raw()
        second.hello()
        second.send(used)
        assertNull(second.answer())
        still_answers()
    }

    @Test
    fun the_helpers_own_proof_sent_back_is_refused() {
        val raw = Raw()
        val (_, mac) = raw.hello()
        raw.send("APP $mac")
        assertNull(raw.answer())
        still_answers()
    }

    @Test
    fun silence_is_cut_off() {
        val raw = Raw()
        val before = System.nanoTime()
        assertNull(raw.answer())
        assertTrue((System.nanoTime() - before) / 1_000_000 in SIGN_IN - 100..SIGN_IN + 1500)
        still_answers()
    }

    @Test
    fun a_slow_drip_is_cut_off_after_the_whole_sign_in_time() {
        val raw = Raw()
        val before = System.nanoTime()
        val closed = CountDownLatch(1)
        thread(isDaemon = true) {
            raw.answer()
            closed.countDown()
        }
        // One byte at a time, each well inside a per-read limit.
        for (c in "HELLO ${"00".repeat(32)}") {
            if (closed.await(100, TimeUnit.MILLISECONDS)) break
            runCatching { raw.socket.outputStream.write(c.code) }
        }
        assertTrue(closed.await(0, TimeUnit.MILLISECONDS))
        assertTrue((System.nanoTime() - before) / 1_000_000 < SIGN_IN + 1500)
        still_answers()
    }

    @Test
    fun only_eight_may_wait_at_once() {
        val waiting = List(8) { Raw().also { it.hello() } }
        val ninth = Raw()
        ninth.socket.soTimeout = (SIGN_IN / 2).toInt()
        // Closed at once, long before the sign-in time: end of stream or a reset, not a timeout.
        val result = runCatching { ninth.socket.inputStream.read() }
        assertFalse(result.exceptionOrNull() is java.net.SocketTimeoutException)
        assertTrue(result.getOrDefault(-1) == -1)
        waiting.forEach { assertNull(it.answer()) }
        still_answers()
    }

    @Test
    fun a_line_too_long_is_refused() {
        val raw = Raw()
        raw.send("HELLO ${"00".repeat(32)}" + " ".repeat(200))
        assertNull(raw.answer())
        still_answers()
    }

    @Test
    fun an_unknown_word_is_refused() {
        val raw = Raw()
        val (nonce, _) = raw.hello()
        raw.send("APP ${hex(proof(token, Role.App, port, raw.app, nonce))}")
        assertEquals("OK", raw.answer())
        raw.send("sh -c reboot")
        assertEquals("NO", raw.answer())
        assertTrue(events.isEmpty())
        still_answers()
    }

    @Test
    fun quit_revokes_answers_and_writes_last() {
        assertEquals("exit=0", ask(HelperWord.QuitWifiOn))
        answerSeen.countDown()
        assertTrue(exited.await(3, TimeUnit.SECONDS))
        assertEquals(listOf("revoke", "write true", "exit"), events.toList())
    }

    @Test
    fun quit_with_wireless_debugging_off_writes_off_and_nothing_grants_after_it() {
        assertEquals("exit=0", ask(HelperWord.QuitWifiOff))
        answerSeen.countDown()
        assertTrue(exited.await(3, TimeUnit.SECONDS))
        assertEquals("NO", ask(HelperWord.Grant))
        assertEquals(listOf("revoke", "write false", "exit"), events.toList())
    }

    @Test
    fun a_failing_revoke_is_answered_as_such() {
        revokeResult = 255
        assertEquals("exit=255", ask(HelperWord.QuitWifiOff))
        answerSeen.countDown()
        assertTrue(exited.await(3, TimeUnit.SECONDS))
        assertEquals(listOf("revoke", "write false", "exit"), events.toList())
    }

    @Test
    fun an_hour_without_a_good_sign_in_ends_it() {
        assertFalse(server.expired())
        now = IDLE_LIMIT_MS - 1
        assertFalse(server.expired())
        assertNotNull(ask(HelperWord.Ping))
        now = 2 * IDLE_LIMIT_MS - 2
        assertFalse(server.expired())
        // A refused sign-in does not count.
        ask(HelperWord.Ping, with = ByteArray(32))
        now = 2 * IDLE_LIMIT_MS - 1
        assertTrue(server.expired())
    }

    @Test
    fun a_removed_package_ends_it() {
        present = false
        assertTrue(server.expired())
    }

    @Test
    fun only_older_helpers_of_this_class_and_user_are_named() {
        val proc = folder.newFolder("proc")
        fun process(pid: String, vararg words: String) = File(proc, pid).apply { mkdirs() }
            .resolve("cmdline").writeText(words.joinToString("") { "$it\u0000" })
        val mine = arrayOf("app_process", "/system/bin", Helper::class.java.name)
        process("10", *mine)
        process("11", *mine) // this process
        process("12", *mine) // another user
        process("13", "app_process", "/system/bin", "dev.anyleap.companion.shell.EndDnd")
        process("14", "grep", Helper::class.java.name)
        process("15", *mine, "extra")
        File(proc, "16").mkdirs() // gone before it was read
        process("self", *mine)
        val uids = mapOf(10 to 2000, 11 to 2000, 12 to 10123, 13 to 2000, 14 to 2000, 15 to 2000)
        assertEquals(listOf(10), olderHelpers(proc, myPid = 11, myUid = 2000) { uids[it] })
    }

    /** The Rust side starts the class by name, and the older-helper search looks for it. */
    @Test
    fun the_class_the_rust_side_starts_is_this_one() {
        var dir: File? = File("").absoluteFile
        while (dir != null && !File(dir, "crates/anyleap-proto").isDirectory) dir = dir.parentFile
        val rust = File(dir, "crates/anyleap-proto/src/adb/client.rs").readText()
        val name = Regex("HELPER_CLASS: &str = \"([^\"]+)\"").find(rust)!!.groupValues[1]
        assertEquals(Helper::class.java.name, name)
    }

    @Test
    fun a_program_that_hangs_is_ended_and_counts_as_failed() {
        var ended = false
        val hangs = object : java.lang.Process() {
            override fun getOutputStream() = java.io.ByteArrayOutputStream()
            override fun getInputStream() = java.io.ByteArrayInputStream(ByteArray(0))
            override fun getErrorStream() = java.io.ByteArrayInputStream(ByteArray(0))
            override fun waitFor() = error("waited without a limit")
            override fun waitFor(timeout: Long, unit: java.util.concurrent.TimeUnit) = false
            override fun exitValue(): Int = error("still running")
            override fun destroy() { ended = true }
            override fun destroyForcibly(): java.lang.Process = also { ended = true }
        }
        assertEquals(-1, runCatching { exitCode(hangs, 10) }.getOrNull())
        assertTrue(ended)
    }
}
