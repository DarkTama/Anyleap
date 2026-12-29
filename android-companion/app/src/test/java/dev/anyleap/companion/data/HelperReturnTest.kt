package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.assertNull
import org.junit.Test

class HelperReturnTest {
    /** Nothing holds: set up, on a known Wi-Fi, Wireless debugging off. */
    private val free = ReturnFacts(
        record = true, rightHeld = true, startByItself = true, developerOptions = true, userTurnedOff = false,
        wifi = true, wifiDebugging = false, network = "home", known = setOf("home"), pairedKeyRefused = false,
    )

    private val each = mapOf(
        Hold.NotSetUp to free.copy(record = false),
        Hold.SwitchedOff to free.copy(startByItself = false),
        Hold.DeveloperOptionsOff to free.copy(developerOptions = false),
        Hold.UserTurnedOff to free.copy(userTurnedOff = true),
        Hold.NoWifi to free.copy(wifi = false),
        Hold.UnknownNetwork to free.copy(network = "guest"),
        Hold.NoRight to free.copy(rightHeld = false),
        Hold.SetUpAgain to free.copy(pairedKeyRefused = true),
    )

    @Test
    fun nothing_holds_a_phone_that_is_ready_to_return() = assertNull(holdOf(free))

    @Test
    fun each_hold_holds_alone() {
        assertEquals(Hold.entries.toSet(), each.keys)
        each.forEach { (hold, facts) -> assertEquals(hold, holdOf(facts)) }
    }

    @Test
    fun the_first_of_the_order_is_said() {
        var facts = free.copy(
            record = false, startByItself = false, developerOptions = false, userTurnedOff = true, wifi = false,
            network = null, rightHeld = false, pairedKeyRefused = true,
        )
        val repairs: List<(ReturnFacts) -> ReturnFacts> = listOf(
            { it.copy(record = true) },
            { it.copy(startByItself = true) },
            { it.copy(developerOptions = true) },
            { it.copy(userTurnedOff = false) },
            { it.copy(wifi = true) },
            { it.copy(network = "home") },
            { it.copy(rightHeld = true) },
            { it.copy(pairedKeyRefused = false) },
        )
        for ((hold, repair) in Hold.entries.zip(repairs)) {
            assertEquals(hold, holdOf(facts))
            facts = repair(facts)
        }
        assertNull(holdOf(facts))
    }

    @Test
    fun with_wireless_debugging_on_neither_the_right_nor_a_known_network_is_needed() {
        assertNull(holdOf(free.copy(wifiDebugging = true, rightHeld = false, network = "guest")))
        assertNull(holdOf(free.copy(wifiDebugging = true, network = null)))
    }

    @Test
    fun a_network_that_cannot_be_told_is_unknown() {
        assertEquals(Hold.UnknownNetwork, holdOf(free.copy(network = null)))
    }

    @Test
    fun the_pauses_double_from_two_seconds_to_ten_minutes() {
        assertEquals(
            listOf(2_000L, 4_000L, 8_000L, 16_000L, 32_000L, 64_000L, 128_000L, 256_000L, 512_000L, 600_000L),
            (1..10).map { pauseMs(it) },
        )
        assertEquals(600_000L, pauseMs(100))
        assertEquals(600_000L, pauseMs(Int.MAX_VALUE))
    }

    @Test
    fun a_network_is_told_by_router_range_and_domain_in_any_order() {
        val id = networkId(listOf("192.168.1.1", "10.0.0.1"), listOf("192.168.1.0/24", "10.0.0.0/8"), "lan")!!
        assertEquals(64, id.length)
        assertEquals(id, networkId(listOf("10.0.0.1", "192.168.1.1"), listOf("10.0.0.0/8", "192.168.1.0/24"), "lan"))
        val home = networkId(listOf("192.168.1.1"), listOf("192.168.1.0/24"), null)
        assertNotEquals(home, networkId(listOf("192.168.1.1"), listOf("192.168.0.0/16"), null))
        assertNotEquals(home, networkId(listOf("192.168.1.1"), listOf("192.168.1.0/24"), "cafe"))
        // A value of one list is not taken for one of the other.
        assertNotEquals(
            networkId(listOf("1.1.1.1", "2.2.2.2"), emptyList(), null),
            networkId(listOf("1.1.1.1"), listOf("2.2.2.2"), null),
        )
    }

    @Test
    fun without_an_ipv4_router_there_is_no_network_to_know() {
        assertNull(networkId(emptyList(), listOf("192.168.1.0/24"), "lan"))
        assertNull(networkId(listOf("fe80::1"), emptyList(), null))
        assertNotNull(networkId(listOf("fe80::1", "192.168.1.1"), emptyList(), null))
    }

    private val watch = WifiDebuggingWatch()

    @Test
    fun switching_off_on_a_network_that_stays_is_the_users_hand_after_three_seconds() {
        watch.changed(false, "home", 100_000)
        assertNull(watch.verdict("home", 102_999))
        assertEquals(Verdict.UserTurnedOff, watch.verdict("home", 103_000))
        // Said once.
        assertNull(watch.verdict("home", 104_000))
    }

    @Test
    fun wifi_gone_before_the_setting_is_not_the_users_hand() {
        watch.changed(false, null, 100_000)
        assertNull(watch.verdict("home", 103_000))
        assertNull(watch.verdict(null, 110_000))
    }

    @Test
    fun wifi_gone_with_the_setting_is_not_the_users_hand() {
        watch.changed(false, "home", 100_000)
        watch.lost()
        // Back within the three seconds, as the same network.
        assertNull(watch.verdict("home", 103_000))
    }

    @Test
    fun wifi_gone_or_another_one_after_the_setting_is_not_the_users_hand() {
        for (after in listOf(null, "cafe")) {
            watch.changed(false, "home", 100_000)
            assertNull(watch.verdict(after, 103_000))
            // Judged: it does not come back.
            assertNull(watch.verdict("home", 104_000))
        }
    }

    @Test
    fun switched_off_right_after_our_write_is_the_networks_refusal() {
        watch.ours(true, 100_000)
        watch.changed(true, "guest", 100_100)
        watch.changed(false, "guest", 101_000)
        assertEquals(Verdict.NetworkRefused, watch.verdict("guest", 104_000))
    }

    @Test
    fun a_refusal_is_told_even_when_our_write_was_never_seen() {
        watch.ours(true, 100_000)
        watch.changed(false, "guest", 100_100)
        assertEquals(Verdict.NetworkRefused, watch.verdict("guest", 104_000))
    }

    @Test
    fun switched_off_long_after_our_write_is_the_users_hand() {
        watch.ours(true, 100_000)
        watch.changed(true, "home", 100_100)
        watch.changed(false, "home", 110_000)
        assertEquals(Verdict.UserTurnedOff, watch.verdict("home", 113_000))
    }

    @Test
    fun our_own_write_back_is_no_verdict_and_the_users_one_after_it_is() {
        watch.ours(true, 100_000)
        watch.changed(true, "home", 100_100)
        watch.ours(false, 102_000)
        watch.changed(false, "home", 102_100)
        assertNull(watch.verdict("home", 106_000))
        assertEquals(Verdict.UserTurnedOn, watch.changed(true, "home", 200_000).let { watch.verdict("home", 200_000) })
        watch.changed(false, "home", 201_000)
        assertEquals(Verdict.UserTurnedOff, watch.verdict("home", 204_000))
    }

    @Test
    fun a_write_of_ours_read_twice_is_still_ours() {
        watch.ours(true, 100_000)
        assertFalse(watch.changed(true, "home", 100_100))
        assertFalse(watch.changed(true, "home", 100_200))
        assertNull(watch.verdict("home", 104_000))
    }

    @Test
    fun a_forgotten_write_leaves_the_next_change_the_users() {
        watch.ours(false, 100_000)
        watch.forget()
        assertTrue(watch.changed(false, "home", 101_000))
        assertEquals(Verdict.UserTurnedOff, watch.verdict("home", 104_000))
    }

    @Test
    fun a_network_of_a_vpn_is_not_the_wifi() {
        assertTrue(isOwnWifi(wifi = true, notVpn = true))
        assertFalse(isOwnWifi(wifi = true, notVpn = false))
        assertFalse(isOwnWifi(wifi = false, notVpn = true))
    }

    @Test
    fun our_own_write_of_one_is_no_verdict() {
        watch.ours(true, 100_000)
        watch.changed(true, "home", 100_100)
        assertNull(watch.verdict("home", 104_000))
    }
}
