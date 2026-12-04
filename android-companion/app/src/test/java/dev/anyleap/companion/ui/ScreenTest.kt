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
}
