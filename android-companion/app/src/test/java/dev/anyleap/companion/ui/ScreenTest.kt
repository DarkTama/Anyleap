package dev.anyleap.companion.ui

import org.junit.Assert.assertEquals
import org.junit.Test

class ScreenTest {
    @Test
    fun an_empty_home_moves_to_pairing_and_pairing_stays_put_when_the_pc_is_stored() {
        val pairing = settle(Screen.Home, hasPcs = false)
        assertEquals(Screen.Pair, pairing)
        // The PC is stored while the pairing call is still running: the screen must not change.
        assertEquals(Screen.Pair, settle(pairing, hasPcs = true))
        assertEquals(Screen.Home, settle(Screen.Home, hasPcs = true))
        assertEquals(Screen.Onboarding, settle(Screen.Onboarding, hasPcs = false))
    }

    @Test
    fun money_opens_without_a_pc_and_stays_when_the_last_pc_goes() {
        assertEquals(Screen.Money, settle(Screen.Money, hasPcs = false))
        assertEquals(Screen.MoneySources, settle(Screen.MoneySources, hasPcs = false))
        assertEquals(Screen.Money, settle(Screen.Money, hasPcs = true))
        // Back is Home, and Home with no PC is pairing.
        assertEquals(Screen.Pair, settle(Screen.Home, hasPcs = false))
    }

    @Test
    fun settings_and_what_it_opens_need_no_pc() {
        for (screen in listOf(Screen.Settings, Screen.Apps, Screen.Photos, Screen.AnyFlex, Screen.Helper)) {
            assertEquals(screen, settle(screen, hasPcs = false))
        }
    }

    @Test
    fun a_page_about_a_pc_that_is_gone_goes_home() {
        for (screen in listOf(Screen.Pc, Screen.Paired)) {
            assertEquals(Screen.Home, settle(screen, hasPcs = true, pcKnown = false))
            assertEquals(Screen.Pair, settle(screen, hasPcs = false, pcKnown = false))
            assertEquals(screen, settle(screen, hasPcs = true, pcKnown = true))
        }
    }
}
