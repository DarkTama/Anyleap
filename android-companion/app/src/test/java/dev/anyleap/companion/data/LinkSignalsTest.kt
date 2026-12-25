package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.AdbTransport
import uniffi.anyleap_proto.LinkState

class LinkSignalsTest {
    @Test
    fun anything_but_online_voids_what_a_pc_said() {
        val said = LinkSignals()
            .rtt("a", 12).presence("a", AdbTransport.WIFI).watch("a", true)
            .rtt("b", 80).watch("b", true)
        assertEquals(said, said.state("a", LinkState.Online))
        val after = said.state("a", LinkState.Offline("lost"))
        assertEquals(mapOf("b" to 80), after.rttMs)
        assertTrue(after.presence.isEmpty())
        assertEquals(setOf("b"), after.watching)
        assertFalse(after.state("b", LinkState.Connecting).anyWatching)
    }

    @Test
    fun presence_and_watch_can_be_withdrawn() {
        val said = LinkSignals().presence("a", AdbTransport.USB).watch("a", true)
        assertTrue(said.presence("a", null).presence.isEmpty())
        assertFalse(said.watch("a", false).anyWatching)
    }

    @Test
    fun latency_bands_follow_the_mockup() {
        assertEquals(Latency.Good, latencyBand(0))
        assertEquals(Latency.Good, latencyBand(49))
        assertEquals(Latency.Fair, latencyBand(50))
        assertEquals(Latency.Fair, latencyBand(150))
        assertEquals(Latency.Poor, latencyBand(151))
    }

    @Test
    fun the_notification_names_who_else_uses_debugging() {
        val desk = PairedPc("a", "Desk-Tama", listOf("h"), 4181, "f", null, 0)
        val online = mapOf<String, LinkState>("a" to LinkState.Online)
        assertEquals("Connected to Desk-Tama", linkText(listOf(desk), online, emptyMap()))
        assertEquals(
            "Connected to Desk-Tama · Desk-Tama also over Wireless debugging",
            linkText(listOf(desk), online, mapOf("a" to AdbTransport.WIFI)),
        )
        assertEquals(
            "Connected to Desk-Tama · Desk-Tama also over USB debugging",
            linkText(listOf(desk), online, mapOf("a" to AdbTransport.USB)),
        )
    }
}
