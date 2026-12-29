package dev.anyleap.companion.data

import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.FilterInputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.Collections
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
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
import org.junit.Test
import uniffi.anyleap_proto.ScreenWant
import uniffi.anyleap_proto.TransferAnswer

private const val CONFIG = 1L shl 62
private const val KEY = 1L shl 61

private fun packet(flags: Long, payload: ByteArray, size: Int = payload.size): ByteArray {
    val out = ByteArrayOutputStream()
    DataOutputStream(out).apply {
        writeLong(flags)
        writeInt(size)
        write(payload)
    }
    return out.toByteArray()
}

/** Gives one byte a read, as a slow connection may. */
private fun inPieces(bytes: ByteArray) = DataInputStream(object : FilterInputStream(ByteArrayInputStream(bytes)) {
    override fun read(b: ByteArray, off: Int, len: Int) = super.read(b, off, minOf(len, 1))
})

class MirrorWordsTest {
    private val want = MirrorWant(1600, 60, 8_000_000)

    @Test fun theLineIsReadBack() {
        assertEquals("MIRROR 1600 60 8000000 h264 main", want.words())
        assertEquals(want, MirrorWant.parse(want.words()))
        assertNotNull(MirrorWant.parse("MIRROR 640 1 500000 h264 main"))
        assertNotNull(MirrorWant.parse("MIRROR 1920 60 20000000 h264 main"))
        val full = MirrorWant(
            1600, 60, 8_000_000,
            sound = true, stayAwake = true, showTouches = true, screenOff = true, control = true,
        )
        assertEquals("MIRROR 1600 60 8000000 h264 main sound awake touches screen_off control", full.words())
        assertEquals(full, MirrorWant.parse(full.words()))
        // Every flag stands alone, and older lines without any still parse as off.
        val sound = MirrorWant.parse("MIRROR 1600 60 8000000 h264 main sound")!!
        assertEquals(true, sound.sound)
        val awake = MirrorWant.parse("MIRROR 1600 60 8000000 h264 main awake")!!
        assertEquals(true, awake.stayAwake)
        val touches = MirrorWant.parse("MIRROR 1600 60 8000000 h264 main touches")!!
        assertEquals(true, touches.showTouches)
        val screenOff = MirrorWant.parse("MIRROR 1600 60 8000000 h264 main screen_off")!!
        assertEquals(true, screenOff.screenOff)
        val control = MirrorWant.parse("MIRROR 1600 60 8000000 h264 main control")!!
        assertEquals(true, control.control)
        val old = MirrorWant.parse("MIRROR 1600 60 8000000 h264 main")!!
        assertEquals(MirrorWant(1600, 60, 8_000_000), old)
    }

    @Test fun nothingElseIsTaken() {
        for (line in listOf(
            "MIRROR 639 60 8000000 h264 main",
            "MIRROR 1921 60 8000000 h264 main",
            "MIRROR 1600 0 8000000 h264 main",
            "MIRROR 1600 61 8000000 h264 main",
            "MIRROR 1600 60 499999 h264 main",
            "MIRROR 1600 60 20000001 h264 main",
            "MIRROR 99999999999999999999 60 8000000 h264 main",
            "MIRROR +1600 60 8000000 h264 main",
            "MIRROR -1 60 8000000 h264 main",
            "MIRROR 1600 60 8000000 h265 main",
            "MIRROR 1600 60 8000000 h264 new_display=1920x1080",
            "MIRROR 1600 60 8000000 h264 main max_size=9",
            "MIRROR 1600 60 8000000 h264 main sound sound",
            "MIRROR 1600 60 8000000 h264 main awake awake",
            "MIRROR 1600 60 8000000 h264 main control 1",
            "MIRROR 1600 60 8000000 h264 main touch",
            "MIRROR 1600 60 8000000;reboot h264 main",
            "MIRROR 1600  8000000 h264 main",
            "MIRROR",
            "",
        )) {
            assertNull(line, MirrorWant.parse(line))
        }
    }

    @Test fun theServerGetsFixedWordsAndNumbers() {
        val command = serverCommand(want, "5.0.1", 0x1a)
        assertEquals(listOf("app_process", "/", "--nice-name=anyleap_mirror", SERVER_CLASS, "5.0.1", "scid=0000001a"), command.take(6))
        for (word in listOf("max_size=1600", "max_fps=60", "video_bit_rate=8000000", "audio=false", "power_on=false", "clipboard_autosync=false", "cleanup=false", "send_stream_meta=true")) {
            assertTrue(word, word in command)
        }
        assertTrue(command.none { it.startsWith("stay_awake") || it.startsWith("show_touches") })
    }

    @Test fun theSettingsPassSafeFixedServerFlagsOnlyWhenAsked() {
        val command = serverCommand(
            MirrorWant(1600, 60, 8_000_000, stayAwake = true, showTouches = true, control = true),
            "5.0.1", 1,
        )
        for (word in listOf("stay_awake=true", "show_touches=true", "clipboard_autosync=true")) {
            assertTrue(word, word in command)
        }
        // Nothing beyond the fixed list: no turn_screen_off server flag and no made-up words.
        assertTrue(command.none { it.startsWith("turn_screen_off") })
        val viewOnly = serverCommand(MirrorWant(1600, 60, 8_000_000), "5.0.1", 1)
        assertTrue("clipboard_autosync=false" in viewOnly)
        assertTrue(viewOnly.none { it.startsWith("stay_awake") || it.startsWith("show_touches") })
    }

    /** The PC runs the version that `scripts/fetch-binaries.ps1` fetches: the phone gets the same. */
    @Test fun theVersionIsTheOneThePcFetches() {
        var dir: File? = File("").absoluteFile
        while (dir != null && !File(dir, "scripts/fetch-binaries.ps1").isFile) dir = dir.parentFile
        val pc = Regex("\\\$Version = \"([^\"]+)\"").find(File(dir, "scripts/fetch-binaries.ps1").readText())!!.groupValues[1]
        val build = File(dir, "android-companion/app/build.gradle.kts").readText()
        assertEquals(pc, Regex("mirrorServerVersion = \"([^\"]+)\"").find(build)!!.groupValues[1])
    }
}

class ServerPacketTest {
    @Test fun packetsInPiecesAreReadWhole() {
        val input = inPieces(packet(CONFIG, byteArrayOf(1, 2)) + packet(KEY or 7_000L, byteArrayOf(3)))
        val config = input.readServerPacket()!!
        assertTrue(config.config && !config.key)
        assertArrayEquals(byteArrayOf(1, 2), config.payload)
        val key = input.readServerPacket()!!
        assertTrue(key.key && !key.config)
        assertEquals(7_000L, key.ptsUs)
        assertNull(input.readServerPacket())
    }

    @Test fun absurdSizesAndForeignPacketsAreRefused() {
        for (bad in listOf(
            packet(0, byteArrayOf(), size = MAX_PACKET + 1),
            packet(0, byteArrayOf(), size = -1),
            packet(Long.MIN_VALUE, byteArrayOf()),
            // Cut off inside.
            packet(0, byteArrayOf(1), size = 9),
            byteArrayOf(0, 0, 0),
        )) {
            assertThrows(IOException::class.java) { inPieces(bad).readServerPacket() }
        }
    }
}

class MirrorNotesTest {
    @Test fun aClipboardNoteBetweenPicturesIsReadAndThePicturesContinue() {
        val bytes = clipboardNote("made up é") + packet(KEY or 7_000L, byteArrayOf(1, 2))
        val notes = mutableListOf<String>()
        val input = inPieces(bytes)
        input.readMirrorFrame { notes.add(it) }
        val packet = input.readMirrorFrame { notes.add(it) }!!
        assertTrue(packet.key)
        assertEquals(7_000L, packet.ptsUs)
        assertArrayEquals(byteArrayOf(1, 2), packet.payload)
        assertNull(input.readMirrorFrame { notes.add(it) })
        assertEquals(listOf("made up é"), notes)
    }

    @Test fun anOversizeOrUnknownNoteEndsTheStream() {
        fun note(kind: Long, size: Int) = ByteArrayOutputStream().also {
            DataOutputStream(it).apply {
                writeLong(Long.MIN_VALUE or kind)
                writeInt(size)
                write(ByteArray(MAX_CLIPBOARD_NOTE + 1))
            }
        }.toByteArray()
        for (bad in listOf(
            note(2L, 1), // unknown kind
            note(NOTE_CLIPBOARD, MAX_CLIPBOARD_NOTE + 1), // over the cap
            byteArrayOf(0x80.toByte(), 0, 0, 0, 0), // cut off in the header
        )) {
            assertThrows(IOException::class.java) {
                DataInputStream(ByteArrayInputStream(bad)).readMirrorFrame { }
            }
        }
    }
}

class MirrorClipboardRuleTest {
    @Test fun onlyTheOwningPcOfAControlledRunningSessionGetsClipboardUpdates() {
        assertTrue(clipboardForwardAllowed(true, true, "a", "a", true))
        assertFalse(clipboardForwardAllowed(false, true, "a", "a", true))
        assertFalse(clipboardForwardAllowed(true, false, "a", "a", true))
        assertFalse(clipboardForwardAllowed(true, true, null, "a", true))
        assertFalse(clipboardForwardAllowed(true, true, "a", "b", true))
        assertFalse(clipboardForwardAllowed(true, true, "a", "a", false))
        assertFalse(clipboardForwardAllowed(true, true, "a", null, true))
    }
}

class MirrorSessionTest {
    private var now = 0L
    private val session = Session<ScreenAsk> { now }
    private val ask = ScreenAsk(ScreenWant(1600u, 60u, 8_000_000u), helper = true)

    private fun asked(pc: String, request: ULong, retry: Boolean = false) =
        session.on(SessionEvent.Asked(pc, request, ask, 1, canAsk = true, retry = retry))

    private fun refusal(pc: String, ready: Boolean = true, retry: Boolean = false, projected: Boolean = false) =
        mirrorRefusal(ready, retry, session.state, pc, projected, session.refuses(pc))

    /** The connection is closed at once, which lets the screen go off; the session waits a minute. */
    @Test fun aBrokenLinkClosesTheStreamAndEndsAfterAMinute() {
        asked("a", 1uL)
        val open = session.on(SessionEvent.Tapped("a", 1)).filterIsInstance<SessionEffect.Open<ScreenAsk>>().single()
        session.on(SessionEvent.Opened(open.gen))
        assertEquals(
            listOf(SessionEffect.Close, SessionEffect.Wait(open.gen, SESSION_WAIT_MS)),
            session.on(SessionEvent.Broke(open.gen)),
        )
        assertEquals(listOf(SessionEffect.Close), session.on(SessionEvent.WaitOver(open.gen)))
        assertEquals(SessionState.Idle, session.state)
    }

    @Test fun aSecondPcIsBusy() {
        asked("a", 1uL)
        session.on(SessionEvent.Tapped("a", 1))
        assertEquals(listOf(SessionEffect.Answer(2uL, TransferAnswer.Busy)), asked("b", 2uL))
    }

    @Test fun withoutAHelperThePcIsSentAndroidsWay() {
        assertEquals(TransferAnswer.Gone, refusal("a", ready = false))
        assertNull(refusal("a"))
    }

    @Test fun aRetryNeverBeginsAQuestion() {
        assertEquals(TransferAnswer.Failed, refusal("a", retry = true))
        assertEquals(TransferAnswer.Failed, refusal("a", ready = false, retry = true))
    }

    @Test fun aRetryDuringTheWaitWaitsForTheHelper() {
        asked("a", 1uL)
        val open = session.on(SessionEvent.Tapped("a", 1)).filterIsInstance<SessionEffect.Open<ScreenAsk>>().single()
        session.on(SessionEvent.Opened(open.gen))
        session.on(SessionEvent.Broke(open.gen))
        assertEquals(TransferAnswer.Gone, refusal("a", ready = false, retry = true))
        assertNull(refusal("a", retry = true))
    }

    @Test fun aStoppedPcIsToldSoOnItsRetry() {
        asked("a", 1uL)
        session.on(SessionEvent.Tapped("a", 1))
        session.on(SessionEvent.Stop)
        // The session answers it: `NotAllowed`.
        assertNull(refusal("a", retry = true))
        assertEquals(listOf(SessionEffect.Answer(2uL, TransferAnswer.NotAllowed)), asked("a", 2uL, retry = true))
    }

    @Test fun aSessionWithAndroidsConsentGoesOnThatWay() {
        asked("a", 1uL)
        session.on(SessionEvent.Tapped("a", 1))
        assertEquals(TransferAnswer.Gone, refusal("a", projected = true))
        assertNull(refusal("b", projected = true))
    }
}

/** A pipe's write end that keeps what it was given. */
private class Kept : OutputStream() {
    private val out = ByteArrayOutputStream()
    val closed = CountDownLatch(1)

    override fun write(b: Int) = synchronized(out) { out.write(b) }
    override fun write(b: ByteArray, off: Int, len: Int) = synchronized(out) { out.write(b, off, len) }
    override fun close() = closed.countDown()

    fun bytes() = synchronized(out) { out.toByteArray() }
}

class MirrorFeedTest {
    private val listener = ServerSocket(0, 4, InetAddress.getByName("127.0.0.1"))
    private val pipe = Kept()
    private val awake = Collections.synchronizedList(mutableListOf<Boolean>())
    private val opened = CountDownLatch(1)
    private val ends = LinkedBlockingQueue<Boolean>()

    @After fun close() = listener.close()

    /** The Companion's end and the helper's end of one connection. */
    private fun connection(): Pair<Socket, Socket> {
        val app = Socket("127.0.0.1", listener.localPort)
        return app to listener.accept().apply { soTimeout = 3000 }
    }

    private fun feed(open: () -> Socket?) =
        MirrorFeed(open, PacketWriter(pipe, { }), { awake.add(it) }, { opened.countDown() }, { ends.add(it) })

    private fun ended() = ends.poll(3, TimeUnit.SECONDS)

    private fun InputStream.line(): String = generateSequence { read().takeIf { it >= 0 && it != '\n'.code } }
        .map { it.toChar() }.joinToString("")

    @Test fun packetsReachThePipeAndTheHelpersEndReleasesTheScreen() {
        val (app, helper) = connection()
        feed { app }.start()
        assertTrue(opened.await(3, TimeUnit.SECONDS))
        assertEquals(listOf(true), awake.toList())
        val sent = packet(KEY or 1_000L, byteArrayOf(9, 9))
        // In two pieces.
        helper.getOutputStream().write(sent, 0, 5)
        helper.getOutputStream().flush()
        helper.getOutputStream().write(sent, 5, sent.size - 5)
        val deadline = System.nanoTime() + 3_000_000_000
        while (pipe.bytes().size < sent.size && System.nanoTime() < deadline) Thread.sleep(10)
        assertArrayEquals(sent, pipe.bytes())
        helper.close()
        assertEquals(true, ended())
        assertEquals(listOf(true, false), awake.toList())
        assertTrue(pipe.closed.await(3, TimeUnit.SECONDS))
    }

    @Test fun closingItReleasesTheScreenAtOnceAndEndsTheServer() {
        val (app, helper) = connection()
        val feed = feed { app }
        feed.start()
        assertTrue(opened.await(3, TimeUnit.SECONDS))
        feed.keyFrame()
        assertEquals(KEY_LINE, helper.getInputStream().line())
        feed.close()
        feed.close()
        assertEquals(listOf(true, false), awake.toList())
        assertEquals(-1, helper.getInputStream().read())
        // Its own close is no end of the other side.
        assertNull(ends.poll(200, TimeUnit.MILLISECONDS))
    }

    @Test fun clipboardNotesReachTheCallbackBetweenPictures() {
        val (app, helper) = connection()
        val notes = Collections.synchronizedList(mutableListOf<String>())
        val feed = MirrorFeed(
            { app }, PacketWriter(pipe, { }), { awake.add(it) }, { opened.countDown() }, { ends.add(it) },
        ) { notes.add(it) }
        feed.start()
        assertTrue(opened.await(3, TimeUnit.SECONDS))
        val picture = packet(KEY or 2_000L, byteArrayOf(5, 6))
        helper.getOutputStream().write(clipboardNote("first é") + picture + clipboardNote("second"))
        helper.getOutputStream().flush()
        val deadline = System.nanoTime() + 3_000_000_000
        while (pipe.bytes().size < picture.size && System.nanoTime() < deadline) Thread.sleep(10)
        assertArrayEquals(picture, pipe.bytes())
        val until = System.nanoTime() + 3_000_000_000
        while (notes.size < 2 && System.nanoTime() < until) Thread.sleep(10)
        assertEquals(listOf("first é", "second"), notes.toList())
        helper.close()
        assertEquals(true, ended())
    }

    @Test fun linesReachTheHelperInTheOrderTheyWereSent() {
        val (app, helper) = connection()
        val feed = feed { app }
        feed.start()
        assertTrue(opened.await(3, TimeUnit.SECONDS))
        listOf("P n", "H", "L").forEach(feed::send)
        val from = helper.getInputStream()
        assertEquals(listOf("P n", "H", "L"), List(3) { from.line() })
        feed.close()
    }

    @Test fun anAbsurdSizeEndsItAndReleasesTheScreen() {
        val (app, helper) = connection()
        feed { app }.start()
        assertTrue(opened.await(3, TimeUnit.SECONDS))
        helper.getOutputStream().write(packet(0, byteArrayOf(), size = Int.MAX_VALUE))
        assertEquals(true, ended())
        assertEquals(listOf(true, false), awake.toList())
        assertEquals(0, pipe.bytes().size)
    }

    @Test fun aHelperThatSaysNoNeverHoldsTheScreen() {
        feed { null }.start()
        assertEquals(false, ended())
        assertEquals(listOf(false), awake.toList())
    }

    @Test fun closedWhileTheHelperStillStartsTheConnectionIsDropped() {
        val (app, helper) = connection()
        val answer = CountDownLatch(1)
        val feed = feed { answer.await(3, TimeUnit.SECONDS); app }
        feed.start()
        feed.close()
        answer.countDown()
        assertEquals(-1, helper.getInputStream().read())
        assertEquals(listOf(false), awake.toList())
    }

    @Test fun theHelpersYesGivesAStreamAndItsNoDoesNot() {
        val token = ByteArray(32) { 5 }
        fun helper(answer: String?) = thread {
            val socket = listener.accept()
            val app = unhex(socket.getInputStream().line().split(' ')[1])!!
            val own = ByteArray(32) { 6 }
            val mac = proof(token, Role.Helper, listener.localPort, app, own).toHex()
            socket.writeLine("HELPER ${own.toHex()} $mac")
            socket.getInputStream().line()
            socket.writeLine("OK")
            socket.getInputStream().line()
            if (answer != null) socket.writeLine(answer) else socket.getInputStream().read()
        }
        val session = HelperSession(listener.localPort, token, signInMs = 2000)
        val want = MirrorWant(1600, 60, 8_000_000)
        helper("OK")
        assertNotNull(session.mirror(want))
        helper("NO")
        assertNull(session.mirror(want))
        // A helper that never answers is given up.
        helper(null)
        assertNull(session.mirror(want, answerMs = 300))
    }
}
