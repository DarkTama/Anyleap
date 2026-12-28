package dev.anyleap.companion.data

import java.io.File
import java.security.KeyFactory
import java.security.interfaces.RSAPrivateCrtKey
import java.security.spec.PKCS8EncodedKeySpec
import java.security.spec.RSAPublicKeySpec
import java.security.interfaces.RSAPublicKey
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import uniffi.anyleap_proto.AdbException

private const val CODE = "123456"

class HelperSetupTest {
    @get:Rule
    val folder = TemporaryFolder()

    /** Not encryption: it only has to make the plain bytes unreadable in the file. */
    private val wrapper = object : KeyWrapper {
        override fun wrap(plain: ByteArray) = ByteArray(plain.size) { (plain[it].toInt() xor 0x5a).toByte() }
        override fun unwrap(blob: ByteArray) = wrap(blob)
    }

    private inner class Phone : HelperPhone {
        val calls = mutableListOf<String>()
        var notify = true
        var wifi = false
        var right = false
        var pairingPort: Int? = 1111
        var connectPort: Int? = 2222
        var pairError: Exception? = null
        var startError: Exception? = null
        var answer: String? = "PONG"
        var quitAnswer: String? = "exit=0"
        var token: String? = null
        var startGate: CountDownLatch? = null
        val starting = CountDownLatch(1)
        var pairGate: CountDownLatch? = null
        val pairing = CountDownLatch(1)

        override fun canNotify() = notify
        override fun wifiDebugging() = wifi
        override fun rightHeld() = right
        override fun pairingPort() = pairingPort
        override fun connectPort() = connectPort

        override fun pair(port: Int, code: String, key: ByteArray) {
            calls.add("pair $port $code")
            pairing.countDown()
            pairGate?.await(5, TimeUnit.SECONDS)
            pairError?.let { throw it }
        }

        override fun start(port: Int, key: ByteArray, token: String): Int {
            calls.add("start $port")
            this.token = token
            starting.countDown()
            startGate?.await(5, TimeUnit.SECONDS)
            startError?.let { throw it }
            return 3333
        }

        override fun ask(port: Int, token: ByteArray, word: HelperWord): String? {
            calls.add("ask $port $word")
            return when (word) {
                HelperWord.Ping -> answer
                HelperWord.Grant -> "exit=0".also { right = true }
                else -> quitAnswer?.also { if (it == "exit=0") right = false }
            }
        }
    }

    private val phone = Phone()
    private val states = mutableListOf<HelperState>()
    private val files by lazy { HelperFiles(folder.root, wrapper) }

    private fun setup(enabled: Boolean = true, supported: Boolean = true) =
        HelperSetup(enabled, supported, files, phone, newKey = { byteArrayOf(1, 2, 3) }, onState = { states.add(it) })

    private fun ready() = setup().also {
        it.begin()
        it.code(CODE)
        assertEquals(HelperState.Ready, it.state.value)
        phone.calls.clear()
    }

    private fun written() = folder.root.list().orEmpty().toList()

    @Test
    fun the_whole_way_ends_ready_with_port_and_token_stored() {
        phone.wifi = true
        val setup = setup()
        setup.begin()
        assertEquals(HelperState.WaitingForCode, setup.state.value)
        setup.code(CODE)
        assertEquals(HelperState.Ready, setup.state.value)
        assertEquals(listOf("pair 1111 123456", "start 2222", "ask 3333 Ping", "ask 3333 Grant"), phone.calls)
        assertEquals(
            listOf(
                HelperState.WaitingForCode, HelperState.Working(Step.Pairing), HelperState.Working(Step.Finding),
                HelperState.Working(Step.Starting), HelperState.Ready,
            ),
            states,
        )
        val record = files.load()!!
        assertEquals(true, record.wifiWasOn)
        assertEquals(3333, record.port)
        assertEquals(phone.token, record.token!!.toHex())
        assertEquals(64, phone.token!!.length)
        for (file in folder.root.listFiles()!!) assertTrue(!file.readBytes().toList().containsSlice(record.token!!.toList()))
    }

    private fun List<Byte>.containsSlice(part: List<Byte>) = windowed(part.size).any { it == part }

    @Test
    fun files_without_a_helper_that_answers_are_not_ready() {
        files.save(HelperRecord(false, 3333, ByteArray(32)))
        phone.answer = null
        val setup = setup()
        assertEquals(HelperState.Off, setup.state.value)
        setup.check()
        assertEquals(HelperState.Off, setup.state.value)
        assertEquals(listOf("ask 3333 Ping"), phone.calls)
    }

    @Test
    fun a_helper_that_answers_at_the_start_of_the_app_is_ready_and_is_asked_anew() {
        files.save(HelperRecord(false, 3333, ByteArray(32)))
        val setup = setup()
        setup.check()
        assertEquals(HelperState.Ready, setup.state.value)
        phone.answer = null
        setup.check()
        assertEquals(HelperState.Off, setup.state.value)
    }

    @Test
    fun nothing_stored_asks_nobody() {
        setup().check()
        assertTrue(phone.calls.isEmpty())
    }

    @Test
    fun without_the_build_flag_nothing_runs_and_nothing_is_written() {
        files.save(HelperRecord(false, 3333, ByteArray(32)))
        val before = written()
        val setup = setup(enabled = false)
        setup.check()
        setup.begin()
        setup.code(CODE)
        setup.turnOff()
        assertTrue(phone.calls.isEmpty())
        assertTrue(states.isEmpty())
        assertEquals(before, written())
    }

    @Test
    fun android_10_is_said_and_nothing_runs() {
        val setup = setup(supported = false)
        assertEquals(HelperState.Unsupported, setup.state.value)
        setup.begin()
        setup.code(CODE)
        setup.turnOff()
        assertEquals(HelperState.Unsupported, setup.state.value)
        assertTrue(phone.calls.isEmpty())
    }

    @Test
    fun without_notifications_there_is_no_way_to_type_the_code() {
        phone.notify = false
        val setup = setup()
        setup.begin()
        assertEquals(HelperState.Failed(Reason.NotifyBlocked), setup.state.value)
    }

    @Test
    fun each_failure_has_its_own_state_and_text() {
        val cases = listOf<Pair<Reason, Phone.() -> Unit>>(
            Reason.NoPairingPort to { pairingPort = null },
            Reason.WrongCode to { pairError = AdbException.WrongCode() },
            Reason.NotAdbd to { pairError = AdbException.NotAdbd() },
            Reason.Timeout to { pairError = AdbException.Timeout() },
            Reason.Io to { pairError = AdbException.Io() },
            Reason.Io to { pairError = IllegalStateException("key store") },
            Reason.NoConnectPort to { connectPort = null },
            Reason.NotPaired to { startError = AdbException.NotPaired() },
            Reason.NotShell to { startError = AdbException.NotShell() },
            Reason.HelperDidNotStart to { startError = AdbException.HelperDidNotStart() },
            Reason.HelperDidNotStart to { answer = null },
        )
        for ((reason, arrange) in cases) {
            phone.apply { pairingPort = 1111; connectPort = 2222; pairError = null; startError = null; answer = "PONG" }
            phone.arrange()
            val setup = setup()
            setup.begin()
            setup.code(CODE)
            assertEquals(HelperState.Failed(reason), setup.state.value)
            setup.turnOff()
        }
        val all = Reason.entries.map { helperText(HelperState.Failed(it)) } +
            listOf(HelperState.Unsupported, HelperState.Off, HelperState.WaitingForCode, HelperState.Ready).map { helperText(it) } +
            Step.entries.map { helperText(HelperState.Working(it)) }
        assertTrue(all.none { it.isBlank() })
        assertEquals(all.size, all.toSet().size)
    }

    @Test
    fun a_code_typed_with_spaces_is_taken() {
        val setup = setup()
        setup.begin()
        setup.code(" 123 456 ")
        assertEquals("pair 1111 123456", phone.calls.first())
    }

    @Test
    fun anything_but_six_digits_reaches_nothing_and_can_be_typed_again() {
        val setup = setup()
        setup.begin()
        for (text in listOf("12345", "1234567", "12345a", "", "١٢٣٤٥٦")) {
            setup.code(text)
            assertEquals(HelperState.Failed(Reason.WrongCode), setup.state.value)
        }
        assertTrue(phone.calls.isEmpty())
        setup.code(CODE)
        assertEquals(HelperState.Ready, setup.state.value)
    }

    @Test
    fun a_second_code_while_the_first_is_working_is_dropped() {
        phone.pairGate = CountDownLatch(1)
        val setup = setup()
        setup.begin()
        val first = thread { setup.code(CODE) }
        assertTrue(phone.pairing.await(5, TimeUnit.SECONDS))
        setup.code("654321")
        setup.begin()
        phone.pairGate!!.countDown()
        first.join(5000)
        assertEquals(HelperState.Ready, setup.state.value)
        assertEquals(1, phone.calls.count { it.startsWith("pair") })
    }

    @Test
    fun a_code_after_the_dialog_was_closed_finds_no_port() {
        phone.pairingPort = null
        val setup = setup()
        setup.begin()
        setup.code(CODE)
        assertEquals(HelperState.Failed(Reason.NoPairingPort), setup.state.value)
        assertTrue(phone.calls.isEmpty())
    }

    @Test
    fun a_code_that_arrives_in_a_new_process_still_counts() {
        setup().begin()
        val after = setup()
        after.code(CODE)
        assertEquals(HelperState.Ready, after.state.value)
    }

    @Test
    fun a_code_without_a_set_up_or_late_is_dropped() {
        val setup = setup()
        setup.code(CODE)
        setup.begin()
        setup.turnOff()
        setup.code(CODE)
        assertTrue(phone.calls.isEmpty())
        assertEquals(HelperState.Off, setup.state.value)
    }

    @Test
    fun wireless_debugging_of_the_first_begin_is_kept_over_a_retry() {
        phone.pairError = AdbException.WrongCode()
        val setup = setup()
        setup.begin()
        setup.code(CODE)
        phone.wifi = true // the user turned it on for the pairing
        phone.pairError = null
        setup.begin()
        setup.code(CODE)
        phone.calls.clear()
        setup.turnOff()
        assertEquals(listOf("ask 3333 QuitWifiOff"), phone.calls)
    }

    @Test
    fun turn_off_when_ready_quits_the_helper_and_deletes_everything() {
        phone.wifi = true
        val setup = ready()
        files.key { byteArrayOf(9) }
        setup.turnOff()
        assertEquals(listOf("ask 3333 QuitWifiOn"), phone.calls)
        assertEquals(HelperState.Off, setup.state.value)
        assertNull(files.load())
        assertEquals(emptyList<String>(), written())
    }

    @Test
    fun turn_off_in_off_waiting_and_failed_leaves_nothing() {
        val off = setup()
        off.turnOff()
        assertEquals(HelperState.Off, off.state.value)
        off.begin()
        off.turnOff()
        assertEquals(HelperState.Off, off.state.value)
        phone.pairError = AdbException.WrongCode()
        off.begin()
        off.code(CODE)
        off.turnOff()
        assertEquals(HelperState.Off, off.state.value)
        assertEquals(emptyList<String>(), written())
        assertTrue(phone.calls.none { it.startsWith("ask") })
    }

    @Test
    fun a_helper_that_does_not_answer_is_said_and_not_shown_as_done() {
        for (answer in listOf(null, "exit=255")) {
            val setup = ready()
            phone.quitAnswer = answer
            setup.turnOff()
            assertEquals(HelperState.Failed(Reason.NotTurnedOff), setup.state.value)
            assertNull(files.load())
            phone.quitAnswer = "exit=0"
        }
        assertTrue("pm revoke" in helperText(HelperState.Failed(Reason.NotTurnedOff)))
    }

    @Test
    fun a_right_still_held_with_nothing_stored_is_not_shown_as_off() {
        phone.right = true
        val setup = setup()
        setup.turnOff()
        assertEquals(HelperState.Failed(Reason.NotTurnedOff), setup.state.value)
    }

    @Test
    fun turn_off_while_pairing_stops_before_the_start() {
        phone.pairGate = CountDownLatch(1)
        val setup = setup()
        setup.begin()
        val run = thread { setup.code(CODE) }
        assertTrue(phone.pairing.await(5, TimeUnit.SECONDS))
        setup.turnOff()
        phone.pairGate!!.countDown()
        run.join(5000)
        assertEquals(HelperState.Off, setup.state.value)
        assertTrue(phone.calls.none { it.startsWith("start") })
        assertEquals(emptyList<String>(), written())
    }

    @Test
    fun a_helper_that_starts_after_turn_off_is_told_to_quit_and_never_stored() {
        phone.wifi = true
        phone.startGate = CountDownLatch(1)
        val setup = setup()
        setup.begin()
        val run = thread { setup.code(CODE) }
        assertTrue(phone.starting.await(5, TimeUnit.SECONDS))
        setup.turnOff()
        assertEquals(HelperState.Off, setup.state.value)
        phone.startGate!!.countDown()
        run.join(5000)
        assertEquals("ask 3333 QuitWifiOn", phone.calls.last())
        assertEquals(HelperState.Off, setup.state.value)
        assertNull(files.load())
    }

    @Test
    fun a_late_helper_that_does_not_quit_is_said() {
        phone.startGate = CountDownLatch(1)
        phone.quitAnswer = null
        val setup = setup()
        setup.begin()
        val run = thread { setup.code(CODE) }
        assertTrue(phone.starting.await(5, TimeUnit.SECONDS))
        setup.turnOff()
        phone.startGate!!.countDown()
        run.join(5000)
        assertEquals(HelperState.Failed(Reason.NotTurnedOff), setup.state.value)
    }

    @Test
    fun the_key_is_made_once_and_is_not_readable_in_the_file() {
        var made = 0
        val generate = { made++; byteArrayOf(10, 20, 30, 40) }
        assertArrayEquals(byteArrayOf(10, 20, 30, 40), files.key(generate))
        assertArrayEquals(byteArrayOf(10, 20, 30, 40), HelperFiles(folder.root, wrapper).key(generate))
        assertEquals(1, made)
        val stored = folder.root.listFiles()!!.single().readBytes()
        assertTrue(!stored.toList().containsSlice(listOf<Byte>(10, 20, 30, 40)))
        files.clear()
        assertEquals(emptyList<String>(), written())
    }

    @Test
    fun the_key_is_rsa_2048_and_its_public_half_is_written_in_adbs_form() {
        val pkcs8 = newAdbKey()
        val factory = KeyFactory.getInstance("RSA")
        val private = factory.generatePrivate(PKCS8EncodedKeySpec(pkcs8)) as RSAPrivateCrtKey
        assertEquals(2048, private.modulus.bitLength())
        val public = factory.generatePublic(RSAPublicKeySpec(private.modulus, private.publicExponent)) as RSAPublicKey
        assertEquals(adbPublicKey(public), adbPublicKeyOf(pkcs8))
        assertNotNull(pkcs8)
    }
}
