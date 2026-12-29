package dev.anyleap.companion.shell

import dev.anyleap.companion.data.FLEX_HOME_ACTIVITY
import dev.anyleap.companion.data.FLEX_SERVER_APART_MS
import dev.anyleap.companion.data.FlexAsk
import dev.anyleap.companion.data.FlexCommand
import dev.anyleap.companion.data.HelperSession
import dev.anyleap.companion.data.MirrorWant
import dev.anyleap.companion.data.flexWant
import dev.anyleap.companion.data.toHex
import dev.anyleap.companion.data.writeLine
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.InputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.security.MessageDigest
import java.util.Collections
import java.util.concurrent.atomic.AtomicLong
import kotlin.concurrent.thread
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import uniffi.anyleap_proto.FlexHomeWant

private const val START = 1_000L
/** The watch's look: short, its times are the fake clock's. */
private const val LOOK = 10L

private const val HOME_ASK =
    "cmd package resolve-activity --brief -a android.intent.action.MAIN -c android.intent.category.HOME"
private val PUT_BACK = listOf("am force-stop a.launcher", "input -d 0 keyevent 3")

class FlexHostTest {
    @get:Rule
    val folder = TemporaryFolder()

    private val phone = FakePhone()
    private val hash = MessageDigest.getInstance("SHA-256").digest(phone.bytes).toHex()
    private val listener = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
    private val clock = AtomicLong()
    private val logged: MutableList<String> = Collections.synchronizedList(mutableListOf())
    private val host by lazy {
        MirrorHost(folder.root, hash, "5.0.1", phone, START, { logged.add(it) }, clock::get, LOOK)
    }

    @Volatile private var awake = true
    @Volatile private var locked = false
    @Volatile private var lit = true

    init {
        phone.answer = { line ->
            when (line) {
                "dumpsys power" -> CommandResult(0, "mWakefulness=" + if (awake) "Awake" else "Asleep")
                "dumpsys window policy" -> CommandResult(0, "mDreamingLockscreen=$locked")
                "dumpsys display" -> CommandResult(
                    0,
                    "mOverrideDisplayInfo=DisplayInfo{\"scrcpy\", displayId 12, state ${if (lit) "ON" else "OFF"}}",
                )
                HOME_ASK -> CommandResult(0, "a.launcher/.Home")
                else -> CommandResult(0, "")
            }
        }
    }

    @After
    fun close() {
        host.close()
        listener.close()
        phone.listener.close()
    }

    private fun InputStream.line(): String {
        val line = StringBuilder()
        while (true) {
            val c = read()
            if (c < 0 || c == '\n'.code) return line.toString()
            line.append(c.toChar())
        }
    }

    private fun until(condition: () -> Boolean): Boolean {
        val deadline = System.nanoTime() + 3_000_000_000
        while (!condition()) {
            if (System.nanoTime() > deadline) return false
            Thread.sleep(5)
        }
        return true
    }

    private fun ran(line: String) = synchronized(phone.ran) { phone.ran.count { it == line } }

    private fun putBack() = synchronized(phone.ran) {
        phone.ran.filter { it.startsWith("am force-stop") || it.startsWith("input -d 0") }
    }

    private fun connection(serve: (Socket) -> Unit): Socket {
        val app = Socket("127.0.0.1", listener.localPort).apply { soTimeout = 3000 }
        val helper = listener.accept()
        thread(isDaemon = true) { helper.use(serve) }
        return app
    }

    /** The server's two connections: pictures and control. */
    private fun server(): Pair<Socket, Socket> {
        val video = phone.accept()
        video.getOutputStream().write(0)
        return video to phone.accept()
    }

    private fun flex(ask: FlexAsk = FlexAsk(7u, flexWant())): Triple<Socket, Socket, Socket> {
        val app = connection { host.serveFlex(it, ask) }
        val (video, control) = server()
        assertEquals("OK", app.getInputStream().line())
        return Triple(app, video, control)
    }

    private val anyflexStart = "am start --display 12 -f 0x18000000 -n $FLEX_HOME_ACTIVITY"

    @Test
    fun it_starts_a_server_with_a_display_and_anyflex_on_it() {
        flex()
        assertTrue("flex_display=true" in phone.commands.single())
        assertTrue(until { ran(anyflexStart) == 1 })
        // Nothing of what the server printed is kept.
        assertTrue(logged.none { "New display" in it || "1280" in it })
    }

    @Test
    fun the_phones_home_starts_nothing_of_ours() {
        flex(FlexAsk(7u, flexWant(home = FlexHomeWant.PHONE)))
        assertEquals("OK", host.command(FlexCommand.Home(7u)))
        assertEquals(1, ran("input -d 12 keyevent 3"))
        assertEquals(0, ran(anyflexStart))
    }

    @Test
    fun a_server_that_names_no_display_or_the_phones_own_is_given_up() {
        for (printed in listOf("", "[server] INFO: New display: 1280x720/160 (id=0)\n")) {
            phone.printed = printed
            val app = connection { host.serveFlex(it, FlexAsk(7u, flexWant())) }
            server()
            assertEquals("NO", app.getInputStream().line())
            assertTrue(phone.process!!.ended())
        }
        // No display was there, so no launcher to put back.
        assertEquals(emptyList<String>(), phone.ran.toList())
    }

    @Test
    fun a_flex_turns_the_phones_own_screen_off_and_puts_it_back() {
        val (app, _, control) = flex(FlexAsk(7u, flexWant(screenOff = true)))
        val server = DataInputStream(control.getInputStream())
        // Started dark by the setting.
        assertEquals(10, server.read())
        assertEquals(false, server.readBoolean())
        // The bar's button turns it on and off again.
        app.writeLine("S 1")
        assertEquals(10, server.read())
        assertEquals(true, server.readBoolean())
        app.writeLine("S 0")
        assertEquals(10, server.read())
        assertEquals(false, server.readBoolean())
        // Every end puts the display back before the server goes.
        app.close()
        assertEquals(10, server.read())
        assertEquals(true, server.readBoolean())
        assertEquals(-1, server.read())
    }

    @Test
    fun a_command_is_for_the_session_of_the_flex_and_goes_to_its_display() {
        assertEquals("GONE", host.command(FlexCommand.Home(7u)))
        flex()
        assertEquals("GONE", host.command(FlexCommand.App(8u, "a.b/.Main", false)))
        assertEquals("OK", host.command(FlexCommand.App(7u, "a.b/.Main", false)))
        assertEquals(1, ran("am start --display 12 -n a.b/.Main"))
        assertTrue(phone.ran.none { "--display 0" in it })
    }

    @Test
    fun a_refused_windowing_mode_starts_plainly_once_and_a_refused_start_is_no() {
        flex()
        val before = phone.answer
        phone.answer = { if ("--windowingMode 6" in it) CommandResult(0, "Error: no") else before(it) }
        assertEquals("OK", host.command(FlexCommand.App(7u, "a.b/.Main", true)))
        assertEquals(1, ran("am start --display 12 -n a.b/.Main"))
        phone.answer = { if (it.startsWith("am start")) CommandResult(1, "") else before(it) }
        assertEquals("NO", host.command(FlexCommand.App(7u, "a.b/.Main", false)))
    }

    @Test
    fun the_launcher_is_put_back_when_the_app_goes() {
        val (app, _, _) = flex()
        app.close()
        assertTrue(until { putBack() == PUT_BACK })
    }

    @Test
    fun the_launcher_is_put_back_when_the_server_dies() {
        val (app, video, _) = flex()
        video.close()
        assertEquals(-1, app.getInputStream().read())
        assertTrue(until { putBack() == PUT_BACK })
    }

    @Test
    fun turn_off_ends_the_server_and_puts_the_launcher_back_before_it_returns() {
        flex()
        host.close()
        assertEquals(PUT_BACK, putBack())
        assertTrue(phone.process!!.ended())
    }

    @Test
    fun a_locked_phone_is_neither_woken_nor_unlocked_and_gets_its_launcher_later() {
        val (app, _, _) = flex()
        locked = true
        app.close()
        assertTrue(until { host.restorePending })
        assertTrue(until { ran("dumpsys window policy") >= 3 })
        assertEquals(emptyList<String>(), putBack())
        assertTrue(phone.ran.none { "keyevent 26" in it || "keyevent 224" in it || "dismiss" in it })
        locked = false
        assertTrue(until { putBack() == PUT_BACK && !host.restorePending })
    }

    @Test
    fun without_the_setting_the_launcher_stays_as_it_is() {
        flex(FlexAsk(7u, flexWant(restore = false)))
        host.close()
        assertEquals(emptyList<String>(), putBack())
    }

    @Test
    fun a_new_flex_takes_the_place_of_the_one_before_and_leaves_the_mirror() {
        val mirror = connection { host.serve(it, MirrorWant(1600, 60, 8_000_000)) }
        server()
        assertEquals("OK", mirror.getInputStream().line())
        val mirrorServer = phone.process!!
        val (first, _, _) = flex()
        val firstServer = phone.process!!
        flex(FlexAsk(9u, flexWant()))
        assertTrue(firstServer.ended())
        assertEquals(-1, first.getInputStream().read())
        assertTrue(mirrorServer.isAlive)
        // The one that runs puts the launcher back at its own end.
        assertEquals(emptyList<String>(), putBack())
        assertEquals("GONE", host.command(FlexCommand.Home(7u)))
    }

    /** The codec, a size and one picture of three bytes. */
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
    fun a_display_that_stays_dark_gets_a_new_server_on_the_same_connection() {
        val (app, video, control) = flex()
        val old = phone.process!!
        video.getOutputStream().write(stream)
        val pictures = DataInputStream(app.getInputStream())
        pictures.readFully(ByteArray(15))
        app.writeLine("K 1 29 0 0")
        val oldControl = DataInputStream(control.getInputStream())
        assertEquals(0, oldControl.read())
        assertEquals(0, oldControl.read())
        oldControl.readFully(ByteArray(12))
        clock.set(FLEX_SERVER_APART_MS)
        lit = false
        // What is held is lifted before the old server goes.
        assertEquals(0, oldControl.read())
        assertEquals(1, oldControl.read())
        val (again, _) = server()
        assertTrue(old.ended())
        lit = true
        again.getOutputStream().write(stream)
        val next = ByteArray(15).also { pictures.readFully(it) }
        assertArrayEquals(stream.copyOfRange(stream.size - 15, stream.size), next)
        // AnyFlex again and nothing else; no second OK was written before these pictures.
        assertTrue(until { ran(anyflexStart) == 2 })
        assertEquals(2, synchronized(phone.ran) { phone.ran.count { it.startsWith("am start") } })
        assertEquals(emptyList<String>(), putBack())
    }

    // Through the helper's own connections.

    private val token = ByteArray(32) { 7 }
    private val rights = object : HelperActions {
        override fun grant() = 0
        override fun revoke() = 0
        override fun wifiDebugging(on: Boolean) = Unit
        override fun exit() = Unit
    }

    private fun helper(mirror: MirrorHost?): Pair<HelperServer, HelperSession> {
        val socket = ServerSocket(0, 16, InetAddress.getByName("127.0.0.1"))
        val server = HelperServer(socket, token, rights, { clock.get() }, { true }, mirror = mirror)
        thread(isDaemon = true) { server.serve() }
        return server to HelperSession(socket.localPort, token, signInMs = 2000)
    }

    @Test
    fun a_flex_and_its_commands_go_through_the_helper_and_the_flex_counts_as_use() {
        val (server, session) = helper(host)
        var app: Socket? = null
        val asking = thread { app = session.flex(FlexAsk(7u, flexWant())) }
        server()
        asking.join(3000)
        assertTrue(app != null)
        assertEquals("OK", session.flexDo(FlexCommand.Home(7u)))
        assertEquals("GONE", session.flexDo(FlexCommand.Home(8u)))
        clock.set(2 * IDLE_LIMIT_MS)
        assertFalse(server.expired())
        app?.close()
    }

    @Test
    fun a_launcher_still_to_be_put_back_keeps_the_helper() {
        val (server, _) = helper(host)
        val (app, _, _) = flex()
        locked = true
        app.close()
        assertTrue(until { host.restorePending })
        clock.set(2 * IDLE_LIMIT_MS)
        assertFalse(server.expired())
        locked = false
        assertTrue(until { server.expired() })
    }

    @Test
    fun without_a_host_the_helper_says_no() {
        val session = helper(null).second
        assertEquals("NO", session.flexDo(FlexCommand.Home(7u)))
        assertNull(session.flex(FlexAsk(7u, flexWant())))
    }

    @Test
    fun a_list_that_hangs_holds_up_neither_input_nor_another_session() {
        val (app, _, control) = flex()
        val release = java.util.concurrent.CountDownLatch(1)
        val before = phone.answer
        phone.answer = {
            if (it == "dumpsys activity activities") release.await(3, java.util.concurrent.TimeUnit.SECONDS)
            before(it)
        }
        var said = ""
        val listing = thread { said = host.command(FlexCommand.Tasks(7u)) }
        assertTrue(until { ran("dumpsys activity activities") >= 1 })
        app.writeLine(dev.anyleap.companion.data.KEY_LINE)
        assertEquals(17, control.getInputStream().read())
        assertEquals("GONE", host.command(FlexCommand.Tasks(8u)))
        release.countDown()
        listing.join(3_000)
        assertEquals("""{"error":"unavailable"}""", said)
    }

    @Test
    fun a_locked_phone_gets_no_new_server() {
        flex()
        clock.set(FLEX_SERVER_APART_MS)
        locked = true
        lit = false
        assertTrue(until { ran("dumpsys window policy") >= 4 })
        assertEquals(1, phone.commands.size)
    }
}
