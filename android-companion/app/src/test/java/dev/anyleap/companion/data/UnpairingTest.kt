package dev.anyleap.companion.data

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import uniffi.anyleap_proto.LinkState

class UnpairingTest {
    @get:Rule val tmp = TemporaryFolder()
    private val desk = PairedPc("aaaa", "Desk-Tama", listOf("h"), 4181, "fp", null, 1)
    private val paired by lazy { PairedPcStore(File(tmp.root, "pcs.json")).apply { upsert(desk) } }
    private val pending by lazy { PairedPcStore(File(tmp.root, "unpairs.json")) }

    @Test
    fun a_pc_that_could_not_be_told_is_remembered() {
        forget(paired, pending, "aaaa", told = false, nowMs = 500)
        assertEquals(emptyList<PairedPc>(), paired.list())
        assertEquals(listOf(desk.copy(pairedAtMs = 500)), PairedPcStore(File(tmp.root, "unpairs.json")).list())
    }

    @Test
    fun a_pc_that_was_told_is_just_gone() {
        forget(paired, pending, "aaaa", told = true, nowMs = 500)
        assertEquals(emptyList<PairedPc>(), paired.list())
        assertEquals(emptyList<PairedPc>(), pending.list())
    }

    @Test
    fun delivery_ends_the_pending_entry_without_a_notice() {
        forget(paired, pending, "aaaa", told = false, nowMs = 500)
        assertNull(paired.record("aaaa", LinkState.Removed, null, 600, pending))
        assertEquals(emptyList<PairedPc>(), pending.list())
    }

    @Test
    fun it_is_given_up_after_30_days() {
        forget(paired, pending, "aaaa", told = false, nowMs = 1_000)
        pending.expireUnpairs(1_000 + UNPAIR_KEPT_MS - 1)
        assertEquals(1, pending.list().size)
        pending.expireUnpairs(1_000 + UNPAIR_KEPT_MS)
        assertEquals(emptyList<PairedPc>(), pending.list())
    }

    @Test
    fun home_names_each_pending_removal() {
        assertEquals("Removing Desk-Tama — waiting for it to come online", pendingRemovalText("Desk-Tama"))
    }

    @Test
    fun the_notification_says_why_it_is_still_there() {
        assertEquals("Removing Desk-Tama when it comes online", linkText(emptyList(), emptyMap(), emptyMap(), listOf(desk)))
        assertEquals("Waiting for your PCs", linkText(listOf(desk), emptyMap(), emptyMap(), listOf(desk)))
    }
}
