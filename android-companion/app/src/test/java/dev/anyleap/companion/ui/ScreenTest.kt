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
    fun the_app_screen_goes_back_to_pairing_when_the_last_pc_is_gone() {
        assertEquals(Screen.Pair, settle(Screen.Apps, hasPcs = false))
        assertEquals(Screen.Apps, settle(Screen.Apps, hasPcs = true))
    }

    @Test
    fun money_opens_without_a_pc_and_stays_when_the_last_pc_goes() {
        assertEquals(Screen.Money, settle(Screen.Money, hasPcs = false))
        assertEquals(Screen.MoneySources, settle(Screen.MoneySources, hasPcs = false))
        assertEquals(Screen.Money, settle(Screen.Money, hasPcs = true))
        // Back is Home, and Home with no PC is pairing.
        assertEquals(Screen.Pair, settle(Screen.Home, hasPcs = false))
    }
}
