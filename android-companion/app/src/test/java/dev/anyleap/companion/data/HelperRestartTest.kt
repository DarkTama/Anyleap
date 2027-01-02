package dev.anyleap.companion.data

import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import uniffi.anyleap_proto.AdbException

private const val DAY = 24 * 60 * 60 * 1_000L

/** `restart()`, **Turn off** after a return was needed, and the daily use of the key (SPEC-45 §4.2). */
class HelperRestartTest {
    @get:Rule
    val folder = TemporaryFolder()

    private val wrapper = object : KeyWrapper {
        override fun wrap(plain: ByteArray) = ByteArray(plain.size) { (plain[it].toInt() xor 0x5a).toByte() }
        override fun unwrap(blob: ByteArray) = wrap(blob)
    }

    private var now = 1_000_000L
    private var wall = 10 * DAY
    /** Runs where the set-up reads the clock. */
    private var onClock: () -> Unit = {}
    private var onState: (HelperState) -> Unit = {}
    private val own = OwnAdb()
    private val phone = FakePhone()
    private val states = mutableListOf<HelperState>()
    private val files by lazy { HelperFiles(folder.root, wrapper) }
    private val helper by lazy {
        HelperSetup(
            true, true, files, phone, newKey = { byteArrayOf(1, 2, 3) },
            onState = {
                states.add(it)
                onState(it)
            },
            clock = {
                onClock()
                now
            },
            wall = { wall }, own = own,
        )
    }

    /** A phone after a restart: nothing runs, Wireless debugging is off, the network is known. */
    private inner class FakePhone : HelperPhone {
        val writes = mutableListOf<Boolean>()
        val calls = mutableListOf<String>()
        var wifiOn = false
        var usb = true
        var developer = true
        var right = true
        var onWifi = true
        var net: String? = "home"
        var apk = "apk1"
        var sticks = true
        /** A write of 0 that changes nothing. */
        var keepsOn = false
        var connect: Int? = 2222
        /** Ports found only after Wireless debugging was switched off and on. */
        var needsToggle = false
        var startError: Exception? = null
        var refreshError: Exception? = null
        var answer: String? = "PONG"
        var quitAnswer: String? = "exit=0"
        /** Ports of helpers that run. */
        val alive = mutableSetOf<Int>()
        var startPort = 3333
        var during: (String) -> Unit = {}
        /** Runs where the network is read. */
        var onNetwork: () -> Unit = {}
        /** How long each call takes on the virtual clock. */
        var askMs = 0L
        var writeMs = 0L
        var connectMs = 0L
        var startMs = 0L

        private fun step(name: String) {
            calls.add(name)
            during(name)
        }

        override fun canNotify() = true
        override fun wifiDebugging() = wifiOn
        override fun usbDebugging() = usb
        override fun developerOptions() = developer
        override fun rightHeld() = right
        override fun wifi() = onWifi
        override fun network(): String? {
            onNetwork()
            return net.takeIf { onWifi }
        }
        override fun apk() = apk
        override fun pairingPort(tried: Set<Int>) = 1111.takeIf { it !in tried }

        override fun setWifiDebugging(on: Boolean): Boolean {
            writes.add(on)
            now += writeMs
            if (!on && keepsOn) return false
            wifiOn = on && sticks
            step("write $on")
            return on == (on && sticks)
        }

        override fun connectPort(cancelled: () -> Boolean): Int? {
            var left = connectMs
            while (left > 0 && !cancelled()) {
                now += 100
                left -= 100
            }
            step("connect")
            if (!wifiOn || cancelled() || needsToggle && writes.takeLast(2) != listOf(false, true)) return null
            return connect
        }

        override fun pair(port: Int, code: String, key: ByteArray) = step("pair")

        override fun start(port: Int, key: ByteArray, token: String, limitMs: Long): Int {
            now += minOf(startMs, limitMs)
            step("start")
            startError?.let { throw it }
            if (startMs > limitMs) throw AdbException.Timeout()
            alive.clear() // a helper that starts ends the older ones
            alive.add(startPort)
            return startPort
        }

        override fun refreshKey(port: Int, key: ByteArray) {
            step("refresh $port")
            refreshError?.let { throw it }
        }

        override fun ask(port: Int, token: ByteArray, word: HelperWord): String? {
            now += askMs
            step("ask $port $word")
            if (port !in alive) return null
            return when (word) {
                HelperWord.Ping -> answer
                HelperWord.Grant -> "exit=0".also { right = true }
                else -> quitAnswer?.also {
                    if (it == "exit=0") {
                        right = false
                        alive.remove(port)
                        wifiOn = word == HelperWord.QuitWifiOn
                    }
                }
            }
        }
    }

    /** As left by a set-up, before the phone restarted. */
    private val stored = HelperRecord(
        wifiWasOn = false, port = 9999, token = ByteArray(32), apk = "apk1", known = setOf("home"), keyUsedAtMs = 9 * DAY,
    )

    private fun setUpBefore(record: HelperRecord = stored) {
        files.key { byteArrayOf(1, 2, 3) }
        files.save(record)
    }

    private fun record() = files.load()!!

    @Test
    fun after_a_restart_the_helper_is_started_and_wireless_debugging_put_back() {
        setUpBefore()
        assertTrue(helper.restart(asked = false))
        assertEquals(HelperState.Ready, helper.state.value)
        assertEquals(listOf(true, false), phone.writes)
        assertEquals(3333, record().port)
        assertEquals("apk1", record().apk)
        assertEquals(wall, record().keyUsedAtMs)
        assertEquals(listOf(HelperState.Working(Step.Returning), HelperState.Ready), states)
    }

    @Test
    fun a_helper_that_answers_is_left_as_it_is() {
        setUpBefore()
        phone.alive.add(9999)
        assertTrue(helper.restart(asked = false))
        assertEquals(listOf("ask 9999 Ping"), phone.calls)
        assertEquals(HelperState.Ready, helper.state.value)
    }

    @Test
    fun a_helper_of_the_package_before_the_update_does_not_count() {
        setUpBefore()
        phone.alive.add(9999)
        phone.apk = "apk2"
        helper.check()
        assertEquals(HelperState.Stopped, helper.state.value)
        assertTrue(helper.restart(asked = false))
        assertTrue("start" in phone.calls)
        assertEquals("apk2", record().apk)
        assertEquals(setOf(3333), phone.alive)
    }

    @Test
    fun the_right_is_granted_when_it_is_missing() {
        setUpBefore()
        phone.right = false
        phone.wifiOn = true
        assertTrue(helper.restart(asked = false))
        assertTrue("ask 3333 Grant" in phone.calls)
        assertTrue(phone.right)
        assertTrue(phone.writes.isEmpty())
    }

    @Test
    fun without_usb_debugging_wireless_debugging_stays_on() {
        setUpBefore()
        phone.usb = false
        assertTrue(helper.restart(asked = false))
        assertEquals(listOf(true), phone.writes)
        assertTrue(phone.wifiOn)
    }

    @Test
    fun without_usb_debugging_a_start_that_failed_still_puts_it_back() {
        setUpBefore()
        phone.usb = false
        phone.startError = AdbException.HelperDidNotStart()
        assertFalse(helper.restart(asked = false))
        assertEquals(listOf(true, false), phone.writes)
        assertEquals(HelperState.Failed(Reason.HelperDidNotStart, returning = true), helper.state.value)
    }

    private fun held(hold: Hold, asked: Boolean = false, record: HelperRecord = stored, arrange: FakePhone.() -> Unit = {}) {
        setUpBefore(record)
        phone.arrange()
        assertFalse(helper.restart(asked))
        assertEquals(HelperState.Held(hold), helper.state.value)
        assertEquals("a write in $hold", emptyList<Boolean>(), phone.writes)
        assertTrue("a start in $hold", "start" !in phone.calls && "connect" !in phone.calls)
    }

    @Test
    fun never_when_start_by_itself_is_off() = held(Hold.SwitchedOff, record = stored.copy(startByItself = false))

    @Test
    fun never_when_developer_options_are_off() = held(Hold.DeveloperOptionsOff) { developer = false }

    @Test
    fun never_after_the_user_turned_wireless_debugging_off() =
        held(Hold.UserTurnedOff, record = stored.copy(userTurnedOff = true))

    @Test
    fun never_without_wifi() = held(Hold.NoWifi) { onWifi = false }

    @Test
    fun never_on_a_network_it_has_not_worked_on() = held(Hold.UnknownNetwork) { net = "guest" }

    @Test
    fun never_without_the_right() = held(Hold.NoRight) { right = false }

    @Test
    fun never_with_a_key_the_phone_refused() = held(Hold.SetUpAgain, record = stored.copy(keyRefused = true))

    @Test
    fun never_in_developer_options_off_or_without_wifi_even_when_asked() {
        held(Hold.DeveloperOptionsOff, asked = true) { developer = false }
        held(Hold.NoWifi, asked = true) {
            developer = true
            onWifi = false
        }
    }

    @Test
    fun never_without_a_record() {
        assertFalse(helper.restart(asked = true))
        setUpBefore(HelperRecord(wifiWasOn = false, known = setOf("home")))
        assertFalse(helper.restart(asked = true))
        assertTrue(phone.calls.isEmpty())
        assertEquals(HelperState.Off, helper.state.value)
    }

    @Test
    fun asked_it_starts_although_switched_off_turned_off_by_hand_or_on_a_new_network() {
        setUpBefore(stored.copy(startByItself = false, userTurnedOff = true))
        phone.net = "guest"
        assertTrue(helper.restart(asked = true))
        assertEquals(setOf("home", "guest"), record().known)
        assertFalse(record().userTurnedOff)
        assertFalse(record().startByItself)
    }

    @Test
    fun a_write_that_does_not_stick_is_not_tried_on_that_network_again() {
        setUpBefore()
        phone.sticks = false
        assertFalse(helper.restart(asked = false))
        assertEquals(HelperState.Held(Hold.UnknownNetwork), helper.state.value)
        assertEquals(emptySet<String>(), record().known)
        assertFalse(helper.restart(asked = false))
        assertEquals(listOf(true), phone.writes)
    }

    @Test
    fun only_the_newest_sixteen_networks_are_kept() {
        setUpBefore(stored.copy(known = (1..16).map { "net$it" }.toSet()))
        phone.net = "guest"
        assertTrue(helper.restart(asked = true))
        assertEquals(((2..16).map { "net$it" } + "guest").toList(), record().known.toList())
    }

    @Test
    fun ports_that_do_not_answer_are_toggled_once_per_network_arrival() {
        setUpBefore()
        phone.wifiOn = true
        phone.connect = null
        assertFalse(helper.restart(asked = false))
        assertEquals(listOf(false, true), phone.writes)
        assertEquals(HelperState.Failed(Reason.NoConnectPort, returning = true), helper.state.value)
        assertFalse(helper.restart(asked = false))
        assertEquals(listOf(false, true), phone.writes)
        helper.networkArrived()
        phone.connect = 2222
        phone.writes.clear()
        phone.needsToggle = true
        assertTrue(helper.restart(asked = false))
        assertEquals(listOf(false, true), phone.writes)
        assertTrue(phone.wifiOn)
    }

    @Test
    fun a_key_the_phone_refuses_is_not_tried_again_until_a_new_set_up() {
        setUpBefore()
        phone.startError = AdbException.NotPaired()
        assertFalse(helper.restart(asked = false))
        assertEquals(HelperState.Held(Hold.SetUpAgain), helper.state.value)
        assertTrue(record().keyRefused)
        assertEquals(listOf(true, false), phone.writes)
        phone.calls.clear()
        assertFalse(helper.restart(asked = false))
        assertTrue(phone.calls.none { it == "start" })

        phone.startError = null
        files.save(record().copy(userTurnedOff = true))
        phone.wifiOn = true // by the user, for the pairing
        helper.begin()
        helper.code("123456")
        assertEquals(HelperState.Ready, helper.state.value)
        assertFalse(record().keyRefused)
        assertFalse(record().userTurnedOff)
        assertEquals(setOf("home"), record().known)
        assertEquals("apk1", record().apk)
        assertEquals(wall, record().keyUsedAtMs)
    }

    /** The return runs on its own thread and stops inside the call [at]. */
    private fun stopped(at: String, run: () -> Unit): Pair<Thread, CountDownLatch> {
        val reached = CountDownLatch(1)
        val go = CountDownLatch(1)
        phone.during = {
            if (it == at) {
                phone.during = {}
                reached.countDown()
                go.await(5, TimeUnit.SECONDS)
            }
        }
        val running = thread { run() }
        assertTrue(reached.await(5, TimeUnit.SECONDS))
        return running to go
    }

    private fun waitFor(state: HelperState) {
        val end = System.nanoTime() + 5_000_000_000L
        while (helper.state.value != state && System.nanoTime() < end) Thread.sleep(2)
        assertEquals(state, helper.state.value)
    }

    @Test
    fun turn_off_during_each_step_leaves_nothing_running_and_the_setting_as_before() {
        for (step in listOf("ask 9999 Ping", "write true", "connect", "start", "ask 3333 Ping", "write false")) {
            setUpBefore()
            phone.apply { wifiOn = false; right = true; alive.clear(); writes.clear(); calls.clear() }
            val (running, go) = stopped(step) { helper.restart(asked = false) }
            val off = thread { helper.turnOff() }
            waitFor(HelperState.Working(Step.TurningOff))
            go.countDown()
            running.join(5000)
            off.join(5000)
            assertEquals("$step: ${phone.calls}", emptySet<Int>(), phone.alive)
            assertFalse("$step left it on", phone.wifiOn)
            assertNull(step, files.load())
            assertEquals(step, HelperState.Off, helper.state.value)
        }
    }

    @Test
    fun a_return_that_was_ended_goes_no_further() {
        setUpBefore()
        val (running, go) = stopped("write true") { helper.restart(asked = false) }
        val begun = thread { helper.begin() }
        waitFor(HelperState.WaitingForCode)
        go.countDown()
        running.join(5000)
        begun.join(5000)
        assertEquals(listOf("ask 9999 Ping", "write true", "write false"), phone.calls)
    }

    @Test
    fun never_switched_on_again_when_the_user_switches_it_off_during_a_return() {
        setUpBefore()
        phone.during = { if (it == "connect") phone.wifiOn = false }
        assertFalse(helper.restart(asked = false))
        assertEquals(listOf(true), phone.writes)
        assertFalse(phone.wifiOn)
    }

    @Test
    fun an_unattended_return_does_not_take_back_what_the_user_said_meanwhile() {
        setUpBefore()
        phone.during = {
            if (it == "start") {
                now += 11_000
                phone.wifiOn = false
                helper.wifiDebuggingChanged()
                now += VERDICT_MS
                helper.judge()
            }
        }
        helper.restart(asked = false)
        assertTrue(record().userTurnedOff)
    }

    @Test
    fun a_second_return_does_nothing() {
        setUpBefore()
        val (running, go) = stopped("start") { helper.restart(asked = false) }
        assertFalse(helper.restart(asked = false))
        assertFalse(helper.restart(asked = true))
        go.countDown()
        running.join(5000)
        assertEquals(1, phone.calls.count { it == "start" })
    }

    @Test
    fun a_new_set_up_is_taken_in_the_middle_of_a_return() {
        setUpBefore()
        val (running, go) = stopped("start") { helper.restart(asked = false) }
        helper.begin()
        assertEquals(HelperState.WaitingForCode, helper.state.value)
        go.countDown()
        running.join(5000)
        assertEquals(HelperState.WaitingForCode, helper.state.value)
        assertFalse(phone.wifiOn)
        assertEquals("the helper it started can be reached", 3333, record().port)
    }

    @Test
    fun never_while_a_set_up_waits_for_its_code_or_shortly_after_a_wrong_one() {
        setUpBefore()
        helper.begin()
        assertFalse(helper.restart(asked = false))
        helper.code("12")
        assertFalse(helper.restart(asked = false))
        assertTrue(phone.calls.isEmpty() && phone.writes.isEmpty())
        assertEquals(HelperState.Failed(Reason.WrongCode), helper.state.value)
        now += 10 * 60_000
        assertTrue(helper.restart(asked = false))
    }

    @Test
    fun never_while_a_change_of_the_setting_is_still_being_judged() {
        setUpBefore()
        helper.wifiDebuggingChanged()
        assertFalse(helper.restart(asked = false))
        assertTrue(phone.writes.isEmpty())
        now += VERDICT_MS
        helper.judge()
        assertTrue(record().userTurnedOff)
        assertFalse(helper.restart(asked = false))
        assertEquals(HelperState.Held(Hold.UserTurnedOff), helper.state.value)
        assertTrue(phone.writes.isEmpty())
        // Turning it on by hand takes that back.
        phone.wifiOn = true
        helper.wifiDebuggingChanged()
        helper.judge()
        assertFalse(record().userTurnedOff)
    }

    @Test
    fun our_own_writes_are_not_taken_for_the_users() {
        setUpBefore()
        phone.during = { if (it.startsWith("write")) helper.wifiDebuggingChanged() }
        assertTrue(helper.restart(asked = false))
        now += VERDICT_MS
        helper.judge()
        assertFalse(record().userTurnedOff)
        assertEquals(setOf("home"), record().known)
    }

    @Test
    fun a_network_android_refuses_later_leaves_the_known_ones() {
        setUpBefore()
        phone.usb = false
        assertTrue(helper.restart(asked = false))
        phone.wifiOn = false // Android, a moment after our write
        now += 2_000
        helper.wifiDebuggingChanged()
        now += VERDICT_MS
        helper.judge()
        assertEquals(emptySet<String>(), record().known)
        assertFalse(record().userTurnedOff)
    }

    @Test
    fun the_switch_is_stored_and_a_set_up_turns_it_on() {
        setUpBefore()
        assertEquals(true, helper.startByItself())
        helper.setStartByItself(false)
        assertFalse(record().startByItself)
        assertEquals(false, helper.startByItself())
        phone.wifiOn = true
        helper.begin()
        helper.code("123456")
        assertTrue(record().startByItself)
    }

    @Test
    fun a_visit_of_our_own_is_claimed_and_veiled_from_the_pcs() {
        setUpBefore()
        val seen = mutableListOf<Pair<Boolean, Boolean>>()
        phone.during = { seen.add((own.claimedUntil(now) > now) to own.veil.value) }
        assertTrue(helper.restart(asked = false))
        // From our write to the write back.
        assertEquals(listOf("ask 9999 Ping", "write true", "connect", "start"), phone.calls.take(4))
        assertEquals("write false", phone.calls.last())
        assertTrue(seen.drop(1).all { it == true to true })
        assertFalse(own.veil.value)
    }

    @Test
    fun a_connection_while_the_user_has_it_on_is_not_veiled() {
        setUpBefore()
        phone.wifiOn = true
        var veiled = false
        phone.during = { veiled = veiled || own.veil.value }
        assertTrue(helper.restart(asked = false))
        assertFalse(veiled)
    }

    // Nothing writes 1 unless the facts at that moment allow it

    private fun deadAdbd(record: HelperRecord = stored, arrange: FakePhone.() -> Unit = {}) {
        setUpBefore(record)
        phone.wifiOn = true
        phone.connect = null
        phone.arrange()
    }

    @Test
    fun no_off_and_on_on_an_unknown_network() {
        deadAdbd { net = "guest" }
        assertFalse(helper.restart(asked = false))
        assertEquals(emptyList<Boolean>(), phone.writes)
    }

    @Test
    fun a_return_ended_between_off_and_on_goes_no_further_and_leaves_it_as_found() {
        deadAdbd()
        val (running, go) = stopped("write false") { helper.restart(asked = false) }
        val begun = thread { helper.begin() }
        waitFor(HelperState.WaitingForCode)
        go.countDown()
        running.join(5000)
        begun.join(5000)
        assertTrue(phone.wifiOn)
        assertEquals(1, phone.calls.count { it == "connect" })
    }

    @Test
    fun a_refused_one_after_off_and_on_is_a_refusal_like_any_other() {
        deadAdbd { sticks = false }
        assertFalse(helper.restart(asked = false))
        assertEquals(HelperState.Held(Hold.UnknownNetwork), helper.state.value)
        assertEquals(emptySet<String>(), record().known)
        assertEquals(1, phone.calls.count { it == "connect" })
    }

    @Test
    fun switched_off_between_the_check_and_the_return_it_stays_off() {
        setUpBefore()
        phone.wifiOn = true
        onState = { if (it == HelperState.Working(Step.Returning)) phone.wifiOn = false }
        assertFalse(helper.restart(asked = false))
        assertEquals(emptyList<Boolean>(), phone.writes)
    }

    @Test
    fun switched_off_during_the_ping_and_not_judged_yet_it_stays_off() {
        setUpBefore()
        phone.wifiOn = true
        phone.during = {
            if (it == "ask 9999 Ping") {
                phone.wifiOn = false
                helper.wifiDebuggingChanged()
            }
        }
        assertFalse(helper.restart(asked = false))
        assertEquals(emptyList<Boolean>(), phone.writes)
        assertEquals(HelperState.Held(Hold.UserTurnedOff), helper.state.value)
    }

    @Test
    fun a_set_up_begun_right_before_the_first_write_keeps_it_from_being_written() {
        setUpBefore()
        // While returning, the network is read for the visit and then right before it switches on.
        var reads = 0
        phone.onNetwork = {
            if (helper.state.value == HelperState.Working(Step.Returning) && ++reads == 2) helper.begin()
        }
        assertFalse(helper.restart(asked = false))
        assertEquals(HelperState.WaitingForCode, helper.state.value)
        assertEquals(emptyList<Boolean>(), phone.writes)
    }

    @Test
    fun our_own_off_is_not_undone_on_another_network() {
        deadAdbd()
        phone.during = { if (it == "write false") phone.net = "guest" }
        assertFalse(helper.restart(asked = false))
        assertEquals(listOf(false), phone.writes)
        assertEquals(HelperState.Held(Hold.UnknownNetwork), helper.state.value)
    }

    @Test
    fun switched_off_between_the_check_and_the_daily_use_it_stays_off() {
        setUpBefore(fresh().copy(startByItself = false))
        phone.wifiOn = true
        onClock = { phone.wifiOn = false }
        helper.refreshKey()
        assertEquals(emptyList<Boolean>(), phone.writes)
    }

    @Test
    fun the_switch_turned_off_during_the_ping_is_obeyed() {
        setUpBefore()
        phone.during = { if (it == "ask 9999 Ping") helper.setStartByItself(false) }
        assertFalse(helper.restart(asked = false))
        assertEquals(HelperState.Held(Hold.SwitchedOff), helper.state.value)
        assertEquals(emptyList<Boolean>(), phone.writes)
    }

    @Test
    fun the_switch_ends_an_unattended_return_and_not_an_asked_one() {
        setUpBefore()
        phone.during = { if (it == "connect") helper.setStartByItself(false) }
        assertFalse(helper.restart(asked = false))
        assertTrue("start" !in phone.calls)
        assertFalse(phone.wifiOn)
        assertTrue(helper.restart(asked = true))
    }

    @Test
    fun a_refusal_on_the_daily_use_forgets_the_network_without_the_observer() {
        setUpBefore(fresh())
        phone.sticks = false
        helper.refreshKey()
        assertEquals(emptySet<String>(), record().known)
    }

    @Test
    fun a_write_that_changed_nothing_leaves_the_next_switching_the_users() {
        setUpBefore()
        phone.keepsOn = true
        phone.during = { if (it == "start") now += 11_000 } // our 1 is long ago then
        assertTrue(helper.restart(asked = false))
        phone.wifiOn = false // by hand, within the ten seconds
        now += 1_000
        assertTrue(helper.wifiDebuggingChanged())
        now += VERDICT_MS
        helper.judge()
        assertTrue(record().userTurnedOff)
    }

    @Test
    fun a_set_up_begun_during_the_ping_is_not_overwritten() {
        setUpBefore()
        phone.during = { if (it == "ask 9999 Ping") helper.begin() }
        assertFalse(helper.restart(asked = false))
        assertEquals(HelperState.WaitingForCode, helper.state.value)
        assertEquals(emptyList<Boolean>(), phone.writes)
    }

    @Test
    fun a_set_up_begun_during_the_daily_use_ends_it() {
        setUpBefore(fresh())
        phone.during = { if (it == "connect") helper.begin() }
        helper.refreshKey()
        assertEquals(HelperState.WaitingForCode, helper.state.value)
        assertTrue(phone.calls.none { it.startsWith("refresh") })
        assertEquals("put back at the tap, and never written again", listOf(true, false), phone.writes)
    }

    @Test
    fun superseded_during_the_start_without_usb_debugging_the_setting_is_as_found() {
        setUpBefore()
        phone.usb = false
        phone.during = { if (it == "start") helper.begin() }
        assertFalse(helper.restart(asked = false))
        assertFalse(phone.wifiOn)
        assertEquals(HelperState.WaitingForCode, helper.state.value)
        assertEquals(3333, record().port)
    }

    @Test
    fun turn_off_with_a_dead_adbd_tries_off_and_on_once() {
        deadAdbd {
            needsToggle = true
            connect = 2222
        }
        helper.turnOff()
        assertEquals(HelperState.Off, helper.state.value)
        assertEquals(listOf(false, true), phone.writes)
        assertFalse(phone.wifiOn)
    }

    @Test
    fun the_quit_of_turn_off_is_not_taken_for_the_users_hand() {
        setUpBefore()
        phone.wifiOn = true
        phone.alive.add(9999)
        helper.turnOff()
        assertFalse(phone.wifiOn)
        assertFalse(helper.wifiDebuggingChanged())
    }

    @Test
    fun a_start_that_was_never_confirmed_and_cannot_be_ended_is_not_off() {
        val unconfirmed = stored.copy(port = null, token = null)
        val timeout: FakePhone.() -> Unit = { right = false; startError = AdbException.Timeout() }
        assertEquals(HelperState.Failed(Reason.NotTurnedOff), turnOffOf(unconfirmed, timeout))
        assertEquals(
            HelperState.Failed(Reason.NotTurnedOffStillOn),
            turnOffOf(unconfirmed) { timeout(); wifiOn = true },
        )
        assertTrue("still on" in helperText(HelperState.Failed(Reason.NotTurnedOffStillOn)))
    }

    @Test
    fun turn_off_does_not_switch_on_what_the_user_switched_off() {
        val record = stored.copy(wifiWasOn = true, userTurnedOff = true)
        assertEquals(HelperState.Off, turnOffOf(record) { alive.add(9999) })
        assertEquals("ask 9999 QuitWifiOff", phone.calls.last())
        assertEquals(HelperState.Failed(Reason.NotTurnedOff), turnOffOf(record) { alive.clear(); right = true })
        assertEquals(emptyList<Boolean>(), phone.writes)
        assertFalse(phone.wifiOn)
    }

    // What the page shows where nothing returns the helper

    @Test
    fun without_a_keeper_the_hold_is_said_and_a_switch_that_is_not_heard_is_not_shown() {
        setUpBefore(stored.copy(startByItself = false))
        helper.check()
        assertEquals(HelperState.Stopped, helper.state.value)
        assertNull(helper.startSwitch())
        helper.listening = true
        helper.check()
        assertEquals(HelperState.Held(Hold.SwitchedOff), helper.state.value)
        assertEquals(false, helper.startSwitch())
        phone.developer = false
        helper.listening = false
        helper.check()
        assertEquals(HelperState.Held(Hold.DeveloperOptionsOff), helper.state.value)
    }

    // Small ones

    @Test
    fun a_helper_found_dead_after_ready_asks_for_an_immediate_return() {
        assertEquals(Wake.Start, wakeForLookAgain(HelperState.Ready, HelperState.Stopped))
        assertNull(wakeForLookAgain(HelperState.Ready, HelperState.Ready))
        assertNull(wakeForLookAgain(HelperState.Stopped, HelperState.Ready))
        assertNull(wakeForLookAgain(HelperState.Ready, HelperState.Held(Hold.NoWifi)))
        assertNull(wakeForLookAgain(HelperState.Off, HelperState.Stopped))
    }

    @Test
    fun an_older_tap_stored_late_changes_nothing() {
        setUpBefore()
        val first = helper.tapped()
        val second = helper.tapped()
        helper.setStartByItself(false, second)
        helper.setStartByItself(true, first)
        assertFalse(record().startByItself)
    }

    @Test
    fun a_tap_while_offline_does_not_take_back_that_the_user_switched_it_off() {
        setUpBefore(stored.copy(userTurnedOff = true))
        phone.onWifi = false
        assertFalse(helper.restart(asked = true))
        assertTrue(record().userTurnedOff)
    }

    @Test
    fun a_refusal_on_wifi_without_a_router_is_not_said_to_be_no_wifi() {
        setUpBefore()
        phone.net = null
        phone.sticks = false
        assertFalse(helper.restart(asked = true))
        assertEquals(HelperState.Held(Hold.UnknownNetwork), helper.state.value)
    }

    @Test
    fun a_last_use_in_the_future_is_due() {
        setUpBefore(fresh().copy(keyUsedAtMs = wall + DAY))
        helper.refreshKey()
        assertTrue("refresh 2222" in phone.calls)
    }

    @Test
    fun a_record_of_an_older_format_or_cut_short_is_no_record() {
        setUpBefore()
        val sealed = folder.root.resolve("helper.sealed")
        val whole = sealed.readBytes()
        sealed.writeBytes(whole.copyOf(whole.size - 3))
        assertNull(files.load())
        sealed.writeBytes(wrapper.wrap(wrapper.unwrap(whole).also { it[0] = 1 }))
        assertNull(files.load())
    }

    // Turn off

    private fun turnOffOf(record: HelperRecord = stored, arrange: FakePhone.() -> Unit = {}): HelperState {
        setUpBefore(record)
        phone.arrange()
        helper.turnOff()
        assertNull(files.load())
        return helper.state.value
    }

    @Test
    fun turn_off_reaches_an_older_helper_when_the_stored_one_is_dead() {
        assertEquals(HelperState.Off, turnOffOf { alive.add(4444) })
        assertEquals(emptySet<Int>(), phone.alive)
        assertEquals("ask 3333 QuitWifiOff", phone.calls.last())
        assertFalse(phone.wifiOn)
    }

    @Test
    fun turn_off_without_wifi_says_it_did_not_finish() {
        assertEquals(HelperState.Failed(Reason.NotTurnedOff), turnOffOf { onWifi = false })
        assertTrue(phone.writes.isEmpty())
    }

    @Test
    fun turn_off_reaches_a_helper_whose_start_was_not_confirmed() {
        assertEquals(HelperState.Off, turnOffOf(stored.copy(port = null, token = null)))
        assertTrue("start" in phone.calls)
    }

    @Test
    fun turn_off_with_a_key_that_is_refused_puts_the_setting_back_and_says_so() {
        assertEquals(HelperState.Failed(Reason.NotTurnedOff), turnOffOf { startError = AdbException.NotPaired() })
        assertFalse(phone.wifiOn)
    }

    @Test
    fun turn_off_after_a_pairing_that_never_worked_says_that_wireless_debugging_is_still_on() {
        val never = HelperRecord(wifiWasOn = false)
        assertEquals(HelperState.LeftOn, turnOffOf(never) { wifiOn = true; right = false })
        assertTrue(phone.calls.isEmpty() && phone.writes.isEmpty())
        assertTrue("still on" in helperText(HelperState.LeftOn))
    }

    @Test
    fun turn_off_after_a_failed_set_up_without_the_right_says_how_to_switch_wireless_debugging_off() {
        val leftOn = turnOffOf(HelperRecord(wifiWasOn = false)) { wifiOn = true; right = false }
        assertEquals(HelperState.LeftOn, leftOn)
        for (text in listOf(helperText(leftOn), helperPage(leftOn, true, true).status)) {
            assertTrue(text, "cannot switch it off automatically" in text)
            assertTrue(text, "Android settings" in text)
        }
        val unconfirmed = stored.copy(port = null, token = null)
        val stuck = turnOffOf(unconfirmed) {
            right = false
            wifiOn = true
            startError = AdbException.Timeout()
        }
        assertEquals(HelperState.Failed(Reason.NotTurnedOffStillOn), stuck)
        assertTrue("cannot switch it off automatically" in helperText(stuck))
        assertTrue("Android settings" in helperText(stuck))
    }

    @Test
    fun the_switch_has_no_value_before_a_helper_was_started() {
        assertNull(helper.startByItself())
        setUpBefore(HelperRecord(wifiWasOn = false))
        assertNull(helper.startByItself())
    }

    @Test
    fun it_stops_saying_that_it_is_still_on_once_the_user_switched_it_off() {
        turnOffOf(HelperRecord(wifiWasOn = false)) { wifiOn = true; right = false }
        helper.check()
        assertEquals(HelperState.LeftOn, helper.state.value)
        phone.wifiOn = false
        helper.check()
        assertEquals(HelperState.Off, helper.state.value)
    }

    @Test
    fun turn_off_says_nothing_of_it_when_it_was_on_before_or_is_off() {
        assertEquals(HelperState.Off, turnOffOf(HelperRecord(wifiWasOn = true)) { wifiOn = true; right = false })
        assertEquals(HelperState.Off, turnOffOf(HelperRecord(wifiWasOn = false)) { wifiOn = false })
    }

    @Test
    fun turn_off_takes_at_most_25_seconds() {
        val began = now
        assertEquals(
            HelperState.Failed(Reason.NotTurnedOff),
            turnOffOf {
                askMs = 13_000
                writeMs = 1_500
                connectMs = 8_000
                startMs = 20_000
            },
        )
        assertTrue("${now - began} ms", now - began <= 25_000)

        // The port is found at once and only the start hangs.
        val again = now
        phone.connectMs = 0
        turnOffOf { startMs = 20_000 }
        assertTrue("start" in phone.calls)
        assertTrue("${now - again} ms", now - again <= 25_000)
    }

    // The daily use of the key

    private fun fresh() = stored.copy(keyUsedAtMs = wall - DAY)

    private fun alive() {
        setUpBefore(fresh())
        phone.alive.add(9999)
        helper.check()
        phone.calls.clear()
    }

    @Test
    fun the_key_is_used_once_a_day_and_the_setting_put_back() {
        alive()
        helper.refreshKey()
        helper.refreshKey()
        assertEquals(listOf("write true", "connect", "refresh 2222", "write false"), phone.calls)
        assertEquals(wall, record().keyUsedAtMs)
        wall += DAY - 1
        now += DAY - 1
        helper.refreshKey()
        assertEquals(4, phone.calls.size)
        wall += 1
        now += 1
        helper.refreshKey()
        assertEquals(8, phone.calls.size)
        assertEquals(HelperState.Ready, helper.state.value)
    }

    @Test
    fun a_key_used_within_the_day_is_left_alone_also_by_a_new_process() {
        setUpBefore(fresh().copy(keyUsedAtMs = wall - DAY + 1))
        helper.refreshKey()
        assertTrue(phone.calls.isEmpty() && phone.writes.isEmpty())
    }

    @Test
    fun a_day_that_failed_is_not_tried_after_each_wake() {
        alive()
        phone.refreshError = AdbException.Io()
        repeat(3) { helper.refreshKey() }
        assertEquals(1, phone.calls.count { it.startsWith("refresh") })
    }

    @Test
    fun never_a_write_for_the_daily_use_where_a_return_would_not_write() {
        val cases = listOf<Pair<HelperRecord, FakePhone.() -> Unit>>(
            fresh().copy(startByItself = false) to {},
            fresh().copy(userTurnedOff = true) to {},
            fresh().copy(keyRefused = true) to {},
            fresh() to { developer = false },
            fresh() to { onWifi = false },
            fresh() to { net = "guest" },
            fresh() to { right = false },
        )
        for ((record, arrange) in cases) {
            setUpBefore(record)
            phone.apply { developer = true; onWifi = true; net = "home"; right = true }
            phone.arrange()
            helper.refreshKey()
            assertEquals(emptyList<String>(), phone.calls)
        }
    }

    @Test
    fun with_wireless_debugging_on_the_key_is_used_without_a_write() {
        setUpBefore(fresh().copy(startByItself = false))
        phone.wifiOn = true
        helper.refreshKey()
        assertEquals(listOf("connect", "refresh 2222"), phone.calls)
    }

    @Test
    fun with_wireless_debugging_on_the_key_is_not_used_where_it_cannot_work() {
        val cases = listOf<Pair<HelperRecord, FakePhone.() -> Unit>>(
            fresh().copy(keyRefused = true) to {},
            fresh() to { developer = false },
            fresh() to { onWifi = false },
        )
        for ((record, arrange) in cases) {
            setUpBefore(record)
            phone.apply { wifiOn = true; developer = true; onWifi = true }
            phone.arrange()
            helper.refreshKey()
            assertEquals(emptyList<String>(), phone.calls)
        }
    }

    @Test
    fun refreshing_with_wireless_debugging_on_uses_no_refused_key_and_no_wifi_less_one() {
        val cases = listOf<Pair<HelperRecord, FakePhone.() -> Unit>>(
            fresh().copy(keyRefused = true) to {},
            fresh() to { onWifi = false },
        )
        for ((record, arrange) in cases) {
            setUpBefore(record)
            phone.apply { wifiOn = true; developer = true; onWifi = true; right = true; net = "home" }
            phone.arrange()
            helper.refreshKey()
            assertEquals(emptyList<String>(), phone.calls)
            assertTrue(phone.writes.isEmpty())
        }
    }

    @Test
    fun a_key_refused_on_the_daily_use_is_said() {
        setUpBefore(fresh())
        phone.refreshError = AdbException.NotPaired()
        helper.refreshKey()
        assertTrue(record().keyRefused)
        assertEquals(HelperState.Held(Hold.SetUpAgain), helper.state.value)
        assertFalse(phone.wifiOn)
    }
}
