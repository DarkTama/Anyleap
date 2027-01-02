package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.FlexHomeWant
import uniffi.anyleap_proto.FlexWant
import uniffi.anyleap_proto.InputPanel
import uniffi.anyleap_proto.MirrorCodec
import uniffi.anyleap_proto.ScreenInput
import uniffi.anyleap_proto.TransferAnswer

internal fun flexWant(
    width: Int = 1280,
    height: Int = 720,
    density: Int = 0,
    fps: Int = 60,
    bitRate: Int = 8_000_000,
    home: FlexHomeWant = FlexHomeWant.ANYFLEX,
    taskbar: Boolean = true,
    keepOn: Boolean = true,
    restore: Boolean = true,
    screenOff: Boolean = false,
) = FlexWant(
    width.toUInt(), height.toUInt(), density.toUInt(), fps.toUInt(), bitRate.toUInt(),
    MirrorCodec.H264, home, taskbar, keepOn, restore, screenOff,
)

class FlexWordsTest {
    private fun read(want: FlexWant) = FlexAsk.parse(FlexAsk(7u, want).words())

    @Test
    fun the_line_of_a_flex_reads_back() {
        val ask = FlexAsk(7u, flexWant(home = FlexHomeWant.PHONE, keepOn = false))
        assertEquals("FLEX 7 1280 720 0 60 8000000 h264 phone 1 0 1", ask.words())
        assertEquals(ask, FlexAsk.parse(ask.words()))
        assertEquals(UInt.MAX_VALUE, FlexAsk.parse(FlexAsk(UInt.MAX_VALUE, flexWant()).words())?.session)
        // A Flex with the phone's screen dark says so with one fixed word at the end.
        val dark = FlexAsk(7u, flexWant(screenOff = true))
        assertEquals("FLEX 7 1280 720 0 60 8000000 h264 anyflex 1 1 1 screen_off", dark.words())
        assertEquals(dark, FlexAsk.parse(dark.words()))
        // A line without it still reads as screen on.
        val light = FlexAsk.parse("FLEX 7 1280 720 0 60 8000000 h264 anyflex 1 1 1")!!
        assertFalse(light.want.screenOff)
        for (bad in listOf(
            "FLEX 7 1280 720 0 60 8000000 h264 anyflex 1 1 1 screen_off 1",
            "FLEX 7 1280 720 0 60 8000000 h264 anyflex 1 1 1 screen",
        )) assertNull(bad, FlexAsk.parse(bad))
    }

    @Test
    fun every_number_is_held_to_its_limits() {
        fun limit(low: Int, high: Int, want: (Int) -> FlexWant) {
            assertNull("${low - 1}", read(want(low - 1)))
            assertNotNull("$low", read(want(low)))
            assertNotNull("$high", read(want(high)))
            assertNull("${high + 1}", read(want(high + 1)))
        }
        limit(320, 4096) { flexWant(width = it) }
        limit(320, 4096) { flexWant(height = it) }
        limit(72, 640) { flexWant(density = it) }
        limit(1, 60) { flexWant(fps = it) }
        limit(500_000, 20_000_000) { flexWant(bitRate = it) }
    }

    @Test
    fun anything_else_is_no_flex() {
        val good = "FLEX 7 1280 720 0 60 8000000 h264 phone 1 0 1"
        for (line in listOf(
            "",
            good.replace("FLEX 7", "FLEX 0"),
            good.replace("FLEX 7", "FLEX 4294967296"),
            good.replace("h264", "h265"),
            good.replace("phone", "other"),
            good.replace("1280", "+1280"),
            good.replace("1 0 1", "1 2 1"),
            "$good 5",
            good.replace("FLEX", "MIRROR"),
        )) assertNull(line, FlexAsk.parse(line))
    }

    @Test
    fun a_command_names_a_session_and_a_component_and_nothing_a_shell_reads() {
        for (command in listOf(FlexCommand.Home(7u), FlexCommand.App(7u, "a.b/a.b.Main\$One", true))) {
            assertEquals(command, FlexCommand.parse(command.words()))
        }
        for (line in listOf(
            "FLEXDO 0 HOME",
            "FLEXDO 7 HOME 3",
            "FLEXDO 7 SHELL id",
            "FLEXDO 7 APP a.b 0",
            "FLEXDO 7 APP a.b/.Main;id 0",
            "FLEXDO 7 APP a.b/`id` 0",
            "FLEXDO 7 APP \$(id)/.Main 0",
            "FLEXDO 7 APP a.b/.Main&id 0",
            "FLEXDO 7 APP -a.b/.Main 0",
            "FLEXDO 7 APP a.b/../x/y 0",
            "FLEXDO 7 APP a.b/.Main 2",
            "FLEXDO 7 APP a.b/.Main 0 --display 0",
        )) assertNull(line, FlexCommand.parse(line))
    }

    @Test
    fun an_app_that_the_launcher_does_not_list_is_not_opened() {
        val listed = listOf("app.example.chat" to "app.example.chat/app.example.chat.Main")
        assertEquals(
            FlexCommand.App(7u, "app.example.chat/app.example.chat.Main", true),
            flexAppCommand(7u, "app.example.chat", listed) { true },
        )
        for (other in listOf("app.example.cha", "app.example.chat2", "app.example.chat/.Main", "")) {
            assertNull(flexAppCommand(7u, other, listed) { true })
        }
        assertNull(flexAppCommand(7u, "app.example.chat", emptyList()) { true })
    }
}

class FlexServerTest {
    @Test
    fun the_server_gets_a_display_of_its_own_and_says_which() {
        val command = flexServerCommand(flexWant(density = 240), "5.0.1", 10)
        assertEquals(listOf("app_process", "/", "--nice-name=anyleap_mirror"), command.take(3))
        assertTrue(
            command.containsAll(
                listOf(
                    "log_level=info", "new_display=1280x720/240", "flex_display=true",
                    "vd_system_decorations=false", "keep_active=true", "cleanup=false", "power_on=false",
                    // A Flex may always control the phone, so its clipboard changes may come to the PC.
                    "clipboard_autosync=true",
                ),
            ),
        )
        assertFalse(command.any { it.startsWith("max_size") || it.startsWith("display_id") })
    }

    @Test
    fun the_phones_home_keeps_its_bars_unless_the_taskbar_is_off() {
        fun words(want: FlexWant) = flexServerCommand(want, "5.0.1", 1)
        val phone = words(flexWant(home = FlexHomeWant.PHONE, keepOn = false))
        assertFalse("vd_system_decorations=false" in phone)
        assertFalse("keep_active=true" in phone)
        assertTrue("new_display=1280x720" in phone)
        assertTrue("vd_system_decorations=false" in words(flexWant(home = FlexHomeWant.PHONE, taskbar = false)))
    }

    @Test
    fun the_display_is_read_from_the_servers_line_and_is_never_the_phones() {
        assertEquals(12, newDisplayId("[server] INFO: New display: 1280x720/160 (id=12)"))
        assertNull(newDisplayId("[server] INFO: New display: 1280x720/160 (id=0)"))
        assertNull(newDisplayId("[server] INFO: Device: something (id=3)"))
    }
}

private fun activities(vararg tasks: String) = """
Display #0 (activities from top to bottom):
  * Task{1 #5 type=standard}
    * Hist #0: ActivityRecord{1a u0 $FLEX_HOME_ACTIVITY t5}
Display #12 (activities from top to bottom):
${tasks.joinToString("\n") { "    * Hist #0: ActivityRecord{2b u0 $it}" }}
ActivityTaskSupervisor state:
""".trimIndent()

class FlexHomePlanTest {
    @Test
    fun home_shows_the_anyflex_of_this_display_and_never_a_second_one() {
        assertEquals(HomeAction.Focus(9), planHome(activities("$FLEX_HOME_ACTIVITY t9"), 12))
        // The one of another display, or one that is finishing, is none.
        assertEquals(HomeAction.Start, planHome(activities("a.b/.Main t9"), 12))
        assertEquals(HomeAction.Start, planHome(activities("$FLEX_HOME_ACTIVITY t9 f"), 12))
        assertEquals(HomeAction.Key, planHome(activities(), 13))
        assertEquals(listOf("input", "-d", "12", "keyevent", "3"), homeCommand(HomeAction.Key, 12))
        assertEquals(listOf("am", "task", "focus", "9"), homeCommand(HomeAction.Focus(9), 12))
        assertTrue(homeCommand(HomeAction.Start, 12).containsAll(listOf("--display", "12", FLEX_HOME_ACTIVITY)))
    }

    @Test
    fun the_home_package_and_a_refused_start_are_read() {
        assertEquals("a.launcher", homePackage("priority=0\na.launcher/.Home\n"))
        assertNull(homePackage("No activity found"))
        assertNull(homePackage("android/com.android.internal.app.ResolverActivity"))
        assertTrue(amFailed(0, "Error: Activity class does not exist."))
        assertTrue(amFailed(1, ""))
        assertFalse(amFailed(0, "Starting: Intent { cmp=a.b/.Main }"))
    }
}

class FlexPowerTest {
    @Test
    fun awake_and_unlocked_is_the_only_active_phone() {
        assertEquals(PhonePower.Active, phonePower("mWakefulness=Awake", ""))
        assertEquals(PhonePower.Asleep, phonePower("mWakefulness=Dozing", ""))
        assertEquals(PhonePower.Asleep, phonePower("Display Power: state=OFF", ""))
        assertEquals(PhonePower.Locked, phonePower("mWakefulness=Awake", "  mDreamingLockscreen=true"))
        assertEquals(PhonePower.Unknown, phonePower("", ""))
    }

    @Test
    fun the_live_line_of_the_servers_display_says_whether_it_is_on() {
        val dump = """
            mBaseDisplayInfo=DisplayInfo{"scrcpy", displayId 12, real 720 x 1280, state ON}
            mOverrideDisplayInfo=DisplayInfo{"scrcpy", displayId 12, real 720 x 1280, state OFF}
        """.trimIndent()
        assertEquals(false, virtualDisplayOn(dump, 12))
        assertNull(virtualDisplayOn(dump, 1))
    }
}

class FlexWatchTest {
    private var now = 0L
    private val watch = FlexWatch { now }

    private fun read(on: Boolean?, power: PhonePower = PhonePower.Active): FlexWatch.Step {
        now += FLEX_LOOK_MS
        return watch.read(power, on)
    }

    private fun dark(times: Int) = List(times) { read(false) }

    @Test
    fun a_display_that_stays_dark_gets_one_new_server_per_wake() {
        now = FLEX_SERVER_APART_MS
        assertEquals(FlexWatch.Step.Nothing, read(false))
        assertEquals(FlexWatch.Step.Server, read(false))
        assertEquals(List(5) { FlexWatch.Step.Nothing }, dark(5))
        read(null, PhonePower.Asleep)
        assertEquals(FlexWatch.Step.Video, read(false))
        assertEquals(FlexWatch.Step.Server, read(false))
    }

    @Test
    fun a_phone_unlocked_again_and_again_gets_no_new_server_within_ten_seconds() {
        now = FLEX_SERVER_APART_MS
        dark(2)
        val served = now
        var again = 0
        // Locks and unlocks, faster than a person does.
        while (now - served < FLEX_SERVER_APART_MS - 100) {
            now += 100
            watch.read(PhonePower.Locked, null)
            if (watch.read(PhonePower.Active, false) == FlexWatch.Step.Server) again++
            if (watch.read(PhonePower.Active, false) == FlexWatch.Step.Server) again++
        }
        assertEquals(0, again)
    }

    @Test
    fun a_locked_phone_and_an_unreadable_display_change_nothing() {
        now = FLEX_SERVER_APART_MS
        assertEquals(List(3) { FlexWatch.Step.Nothing }, List(3) { read(null, PhonePower.Locked) })
        assertEquals(FlexWatch.Step.Video, read(true))
        assertEquals(FlexWatch.Step.Nothing, read(false))
        assertEquals(FlexWatch.Step.Nothing, read(null))
        assertEquals(FlexWatch.Step.Nothing, read(false))
        assertEquals(FlexWatch.Step.Server, read(false))
    }
}

class FlexSessionTest {
    private var now = 0L
    private val session = Session<FlexAsk>({ now })
    private val ask = FlexAsk(7u, flexWant())

    /** As the Companion asks for a PC that may control the phone: nothing is asked of the user. */
    private fun asked(pcId: String, retry: Boolean = false) =
        session.on(SessionEvent.Asked(pcId, 1uL, ask, 0, canAsk = true, retry, allowed = true))

    private fun answer(why: TransferAnswer): List<SessionEffect<FlexAsk>> = listOf(SessionEffect.Answer(1uL, why))

    private fun refusal(allowed: Boolean = true, pcId: String = "one", named: UInt = 7u) =
        flexActRefusal(allowed, session.state, pcId, 7u, named)

    @Test
    fun a_command_needs_the_permission_each_time_and_the_session_of_its_own_pc() {
        assertEquals(TransferAnswer.NotAllowed, refusal(allowed = false))
        assertEquals(TransferAnswer.Gone, refusal())
        assertTrue(asked("one").single() is SessionEffect.Open<*>)
        assertNull(refusal())
        assertEquals(TransferAnswer.NotAllowed, refusal(allowed = false))
        assertEquals(TransferAnswer.Gone, refusal(named = 8u))
        assertEquals(TransferAnswer.Gone, refusal(pcId = "two"))
        // Switched off is a Stop: what the PC asks by itself afterwards is refused.
        session.on(SessionEvent.Stop)
        assertEquals(TransferAnswer.Gone, refusal())
        assertEquals(answer(TransferAnswer.NotAllowed), asked("one", retry = true))
    }

    @Test
    fun a_second_pc_is_busy_while_one_has_the_flex() {
        asked("one")
        assertEquals(answer(TransferAnswer.Busy), asked("two"))
        session.on(SessionEvent.Ended("two"))
        assertNull(refusal())
    }

    @Test
    fun what_the_helper_says_to_a_command_is_what_the_pc_hears() {
        assertEquals(TransferAnswer.Saved, flexDoAnswer("OK"))
        assertEquals(TransferAnswer.Gone, flexDoAnswer("GONE"))
        assertEquals(TransferAnswer.Failed, flexDoAnswer("NO"))
        assertEquals(TransferAnswer.Failed, flexDoAnswer(null))
    }
}

class FlexInputTest {
    private var now = 0L
    private val flex = InputGate({ now }, { true }, flex = true)
    private val mirror = InputGate({ now }, { true })

    @Test
    fun a_flex_gets_nothing_that_acts_on_the_phones_content_and_back_is_the_key() {
        for (input in listOf(
            ScreenInput.Panel(InputPanel.NOTIFICATIONS),
            ScreenInput.Key(true, 3u, 0u, 0u),
            ScreenInput.Key(true, 6u, 0u, 0u),
            ScreenInput.Key(true, 26u, 0u, 0u),
            ScreenInput.Key(true, 120u, 0u, 0u),
            ScreenInput.Key(true, 187u, 0u, 0u),
        )) assertNull(input.toString(), flex.line(input))
        // The phone's own panel may be turned off and on for a Flex (SPEC-45).
        assertEquals("S 0", flex.line(ScreenInput.Screen(false)))
        assertEquals("S 1", flex.line(ScreenInput.Screen(true)))
        assertEquals("K 1 4 0 0", flex.line(ScreenInput.Back(true)))
        assertEquals("K 0 4 0 0", flex.line(ScreenInput.Back(false)))
        assertEquals("K 1 24 0 0", flex.line(ScreenInput.Key(true, 24u, 0u, 0u)))
    }

    @Test
    fun only_a_flex_is_resized_within_its_limits_and_not_too_often() {
        assertNull(mirror.line(ScreenInput.Resize(800u, 600u)))
        assertNull(flex.line(ScreenInput.Resize(319u, 600u)))
        assertNull(flex.line(ScreenInput.Resize(600u, 4097u)))
        assertEquals("R 320 4096", flex.line(ScreenInput.Resize(320u, 4096u)))
        assertEquals(9, (1..20).count { flex.line(ScreenInput.Resize(800u, 600u)) != null })
        now = 1000
        assertNotNull(flex.line(ScreenInput.Resize(800u, 600u)))
        assertEquals(ScreenInput.Resize(800u, 600u), parseInput("R 800 600"))
    }
}
