package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class HelperPageTest {
    private fun page(state: HelperState, leftover: Boolean = true, canNotify: Boolean = true) =
        helperPage(state, leftover, canNotify)

    private fun actions(page: HelperPage) = page.action to page.other

    private fun failed(reason: Reason) = HelperState.Failed(reason)

    @Test
    fun every_state_and_reason_has_its_own_text() {
        val pages = Reason.entries.map { page(failed(it)) } + Step.entries.map { page(HelperState.Working(it)) } +
            listOf(HelperState.Unsupported, HelperState.WaitingForCode, HelperState.Ready).map { page(it) } +
            page(HelperState.Off, leftover = false) + page(HelperState.Off, leftover = true)
        assertTrue(pages.all { it.status.isNotBlank() })
        assertEquals(pages.size, pages.map { it.status }.toSet().size)
    }

    @Test
    fun each_state_has_one_next_action() {
        assertEquals(null to null, actions(page(HelperState.Unsupported)))
        assertEquals(HelperAction.SetUp to null, actions(page(HelperState.Off, leftover = false)))
        assertEquals(HelperAction.SetUpAgain to HelperAction.TurnOff, actions(page(HelperState.Off, leftover = true)))
        assertEquals(HelperAction.DeveloperOptions to HelperAction.TurnOff, actions(page(HelperState.WaitingForCode)))
        for (step in listOf(Step.Pairing, Step.Finding, Step.Starting)) {
            assertEquals(HelperAction.TurnOff to null, actions(page(HelperState.Working(step))))
        }
        assertEquals(null to null, actions(page(HelperState.Working(Step.TurningOff))))
        assertEquals(HelperAction.TurnOff to null, actions(page(HelperState.Ready)))
        assertEquals(HelperAction.OpenSettings to HelperAction.SetUp, actions(page(HelperState.LeftOn, leftover = false)))
    }

    @Test
    fun each_hold_has_its_text_and_its_one_next_action() {
        val table = mapOf(
            Hold.NotSetUp to ("Not running: it is not set up." to HelperAction.SetUpAgain),
            Hold.SwitchedOff to ("Not running. It does not start by itself." to HelperAction.StartNow),
            Hold.DeveloperOptionsOff to ("Not running: Developer options are off." to HelperAction.OpenSettings),
            Hold.UserTurnedOff to ("Not running: you turned Wireless debugging off." to HelperAction.StartNow),
            Hold.NoWifi to ("Not running: this phone is not on Wi-Fi." to null),
            Hold.UnknownNetwork to
                ("Not running: it has not been used on this Wi-Fi yet. Android may ask." to HelperAction.StartNow),
            Hold.NoRight to
                ("Not running: AnyLeap may not turn Wireless debugging on. Turn it on." to HelperAction.OpenSettings),
            Hold.SetUpAgain to ("This phone no longer accepts the key. Set up again." to HelperAction.SetUpAgain),
        )
        assertEquals(Hold.entries.toSet(), table.keys)
        for ((hold, expected) in table) {
            val page = page(HelperState.Held(hold))
            assertEquals(expected.first, page.status)
            assertEquals(expected.second, page.action)
            assertEquals("Turn off stays reachable in $hold", HelperAction.TurnOff, page.other)
        }
    }

    @Test
    fun a_return_that_failed_is_tried_again_without_a_new_set_up() {
        for (reason in Reason.entries) {
            val page = page(HelperState.Failed(reason, returning = true))
            assertEquals(HelperAction.StartNow to HelperAction.TurnOff, actions(page))
        }
    }

    @Test
    fun a_return_that_failed_does_not_ask_for_a_new_pairing_beside_start_now() {
        for (reason in Reason.entries) {
            assertFalse("$reason", "Pair again" in page(HelperState.Failed(reason, returning = true)).status)
        }
    }

    @Test
    fun not_running_without_a_hold_offers_start_now() {
        assertEquals(HelperAction.StartNow to HelperAction.TurnOff, actions(page(HelperState.Stopped)))
    }

    @Test
    fun the_switch_is_shown_only_for_a_set_up_that_is_there() {
        assertEquals(null, page(HelperState.Ready).startByItself)
        assertEquals(true, helperPage(HelperState.Ready, true, true, startByItself = true).startByItself)
        assertEquals(false, helperPage(HelperState.Held(Hold.SwitchedOff), true, true, startByItself = false).startByItself)
        assertEquals(null, helperPage(HelperState.Off, false, true, startByItself = true).startByItself)
    }

    @Test
    fun without_usb_debugging_it_says_that_wireless_debugging_stays_on() {
        val line = "USB debugging is off, so Wireless debugging stays on while the helper runs."
        assertEquals(line, helperPage(HelperState.Ready, true, true, usbDebugging = false).note)
        assertEquals(null, helperPage(HelperState.Ready, true, true, usbDebugging = true).note)
        assertEquals(null, helperPage(HelperState.Off, false, true, usbDebugging = false).note)
    }

    @Test
    fun each_failure_has_its_next_action() {
        for (reason in Reason.entries - Reason.NotifyBlocked - Reason.NotTurnedOff - Reason.NotTurnedOffStillOn) {
            assertEquals(HelperAction.TryAgain to HelperAction.TurnOff, actions(page(failed(reason))))
        }
        assertEquals(HelperAction.SetUpAgain to HelperAction.TurnOff, actions(page(failed(Reason.NotTurnedOff), leftover = false)))
    }

    @Test
    fun blocked_notifications_are_asked_for_until_they_are_allowed() {
        val blocked = failed(Reason.NotifyBlocked)
        assertEquals(HelperAction.AllowNotifications to null, actions(page(blocked, leftover = false, canNotify = false)))
        assertEquals(HelperAction.AllowNotifications to HelperAction.TurnOff, actions(page(blocked, canNotify = false)))
        assertEquals(HelperAction.SetUp to null, actions(page(blocked, leftover = false, canNotify = true)))
    }

    @Test
    fun nothing_promises_what_this_version_cannot_do() {
        assertTrue("cannot show or control" in page(HelperState.Ready).status)
        // It returns by itself now: the page no longer says that a restart ends it.
        assertTrue("restart" !in page(HelperState.Ready).status && "an hour" !in page(HelperState.Ready).status)
    }

    @Test
    fun only_a_set_up_by_hand_and_turn_off_use_the_notification() {
        val shown = listOf(HelperState.WaitingForCode, failed(Reason.WrongCode), failed(Reason.NotTurnedOff)) +
            (Step.entries - Step.Returning).map { HelperState.Working(it) }
        val silent = listOf(
            HelperState.Off, HelperState.Ready, HelperState.Unsupported, HelperState.LeftOn,
            HelperState.Working(Step.Returning), HelperState.Failed(Reason.Io, returning = true),
        ) + Hold.entries.map { HelperState.Held(it) }
        assertTrue(shown.all { showsNotice(it) })
        assertTrue(silent.none { showsNotice(it) })
    }

    @Test
    fun not_turned_off_says_how_to_finish_without_a_computer() {
        assertTrue("set up again, then tap Turn off" in page(failed(Reason.NotTurnedOff)).status)
    }
}
