package dev.anyleap.companion.ui

import dev.anyleap.companion.data.PairedPc
import dev.anyleap.companion.data.linkSummary
import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.anyleap_proto.LinkState

class NotificationTextTest {
    private fun pc(id: String, name: String) = PairedPc(id, name, listOf("h"), 4181, "f", null, 0)
    private val pcs = listOf(pc("a", "Desk-Tama"), pc("b", "Laptop-Tama"))

    @Test
    fun names_the_online_pcs() {
        assertEquals("Waiting for your PCs", linkSummary(pcs, mapOf("a" to LinkState.Connecting)))
        assertEquals("Connected to Laptop-Tama", linkSummary(pcs, mapOf("b" to LinkState.Online)))
        assertEquals(
            "Connected to Desk-Tama, Laptop-Tama",
            linkSummary(pcs, mapOf("b" to LinkState.Online, "a" to LinkState.Online)),
        )
    }
}
