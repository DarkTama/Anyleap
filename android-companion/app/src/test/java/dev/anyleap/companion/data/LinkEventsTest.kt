package dev.anyleap.companion.data

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import uniffi.anyleap_proto.LinkState
import uniffi.anyleap_proto.PcBeaconInfo

class LinkEventsTest {
    @get:Rule val tmp = TemporaryFolder()

    private val desk = PairedPc("aaaa", "Desk-Tama", listOf("192.168.1.20"), 4181, "fp-a", null, 1)
    private val laptop = PairedPc("bbbb", "Laptop-Tama", listOf("192.168.1.34"), 4181, "fp-b", null, 2)

    private fun store() = PairedPcStore(File(tmp.root, "pcs.json")).apply { upsert(desk); upsert(laptop) }

    @Test
    fun a_pc_that_removed_this_phone_is_deleted_and_named_once() {
        val store = store()
        assertEquals("Desk-Tama", store.record("aaaa", LinkState.Removed, LinkState.Online, 50))
        assertEquals(listOf(laptop), store.list())
        assertNull(store.record("aaaa", LinkState.Removed, LinkState.Removed, 60))
    }

    @Test
    fun last_seen_follows_the_time_the_pc_was_online() {
        val store = store()
        fun seen() = store.list().first().lastSeenMs
        store.record("aaaa", LinkState.Connecting, null, 10)
        store.record("aaaa", LinkState.Offline("x"), LinkState.Connecting, 20)
        assertNull(seen())
        store.record("aaaa", LinkState.Online, LinkState.Connecting, 30)
        assertEquals(30L, seen())
        store.record("aaaa", LinkState.Offline("lost"), LinkState.Online, 90)
        assertEquals(90L, seen())
        assertEquals(90L, PairedPcStore(File(tmp.root, "pcs.json")).list().first().lastSeenMs)
    }

    @Test
    fun a_matching_beacon_replaces_the_stored_address() {
        val store = store()
        store.rediscovered(
            listOf(
                PcBeaconInfo("aaaa", "Desk-Tama", "10.0.0.9", 5000u, "fp-a"),
                // Same id, other certificate: an impostor must not move a paired PC.
                PcBeaconInfo("bbbb", "Laptop-Tama", "10.0.0.66", 4181u, "other"),
            ),
        )
        assertEquals(listOf(desk.copy(hosts = listOf("10.0.0.9"), port = 5000, lastAddress = "10.0.0.9"), laptop), store.list())
    }
}
