package dev.anyleap.companion.ui.money

import dev.anyleap.companion.ui.Screen
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class MoneyLockModelTest {
    @Test
    fun an_off_lock_never_asks() {
        assertEquals(LockDecision.Open, lockDecision(enabled = false, deviceSecure = true, unlocked = false))
        assertEquals(LockDecision.Open, lockDecision(enabled = false, deviceSecure = false, unlocked = false))
    }

    @Test
    fun an_on_lock_asks_until_it_was_opened_in_this_visit() {
        assertEquals(LockDecision.Ask, lockDecision(enabled = true, deviceSecure = true, unlocked = false))
        assertEquals(LockDecision.Open, lockDecision(enabled = true, deviceSecure = true, unlocked = true))
    }

    @Test
    fun when_the_phones_screen_lock_is_gone_money_opens_and_says_what_to_do() {
        assertEquals(LockDecision.OpenLockBroken, lockDecision(enabled = true, deviceSecure = false, unlocked = false))
        assertTrue(LOCK_BROKEN_TEXT.contains("screen lock"))
        assertTrue(LOCK_BROKEN_TEXT.contains("turn off"))
    }

    @Test
    fun going_to_the_background_locks_but_a_rotation_does_not() {
        val s = LockSession()
        s.granted()
        s.stopped(changingConfiguration = true)
        assertTrue(s.unlocked)
        s.stopped(changingConfiguration = false)
        assertFalse(s.unlocked)
    }

    @Test
    fun the_screens_can_watch_the_session_and_turning_the_lock_on_from_inside_does_not_ask_again() {
        val s = LockSession()
        assertFalse(s.unlockedFlow.value)
        s.granted()
        assertTrue(s.unlockedFlow.value)
        // The switch was turned on after a prompt that passed: Money stays open.
        assertEquals(LockDecision.Open, lockDecision(enabled = true, deviceSecure = true, unlocked = s.unlockedFlow.value))
        s.stopped(changingConfiguration = false)
        assertFalse(s.unlockedFlow.value)
    }

    @Test
    fun a_stop_during_a_prompt_that_then_ends_without_a_pass_locks_again() {
        val s = LockSession()
        s.granted()
        s.promptShown()
        // Home pressed while the "turn off" prompt is up; the platform cancels it.
        s.stopped(changingConfiguration = false)
        s.promptEnded()
        assertFalse(s.unlocked)
    }

    @Test
    fun a_stop_during_a_prompt_that_passes_stays_open_until_the_next_stop() {
        val s = LockSession()
        s.promptShown()
        s.stopped(changingConfiguration = false)
        s.granted()
        assertTrue(s.unlocked)
    }

    @Test
    fun a_new_process_starts_locked() {
        assertFalse(LockSession().unlocked)
    }

    @Test
    fun the_prompt_in_front_does_not_relock_what_it_is_about_to_open() {
        val s = LockSession()
        s.promptShown()
        // The credential screen can push this app to the background while it is up.
        s.stopped(changingConfiguration = false)
        s.granted()
        assertTrue(s.unlocked)
        s.stopped(changingConfiguration = false)
        assertFalse(s.unlocked)
    }

    @Test
    fun a_cancelled_prompt_stays_locked_and_can_be_asked_again() {
        val s = LockSession()
        s.promptShown()
        s.promptEnded()
        assertFalse(s.unlocked)
        assertFalse(s.prompting)
    }

    @Test
    fun the_switch_needs_a_screen_lock_and_says_why_when_it_has_none() {
        assertEquals(null, lockSwitchHint(deviceSecure = true))
        assertTrue(lockSwitchHint(deviceSecure = false)!!.contains("screen lock"))
        assertTrue(canTurnOn(deviceSecure = true))
        assertFalse(canTurnOn(deviceSecure = false))
    }

    @Test
    fun turning_it_off_asks_unless_the_phone_has_no_lock_to_ask_with() {
        assertTrue(mustAskToTurnOff(deviceSecure = true))
        assertFalse(mustAskToTurnOff(deviceSecure = false))
    }

    @Test
    fun the_window_is_secure_on_money_screens_only_and_only_with_the_lock_on() {
        assertTrue(wantsSecureWindow(lockOn = true, screen = Screen.Money))
        assertTrue(wantsSecureWindow(lockOn = true, screen = Screen.MoneySources))
        assertFalse(wantsSecureWindow(lockOn = true, screen = Screen.Home))
        assertFalse(wantsSecureWindow(lockOn = true, screen = Screen.Pair))
        assertFalse(wantsSecureWindow(lockOn = false, screen = Screen.Money))
    }

    @Test
    fun the_authenticators_differ_by_api_level() {
        assertEquals(PromptStyle.DeviceCredentialFlag, promptStyle(29))
        assertEquals(PromptStyle.Authenticators, promptStyle(30))
        assertEquals(PromptStyle.Authenticators, promptStyle(36))
    }
}
