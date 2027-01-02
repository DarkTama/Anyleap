package dev.anyleap.companion.data

import java.io.File
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import uniffi.anyleap_proto.AdbTransport

class DebugHintTest {
    @get:Rule val tmp = TemporaryFolder()
    private val pc = PairedPc("a", "Desk-Tama", listOf("h"), 4181, "f", null, 0)
    private val mirroring = pc.copy(usedWifiDebugging = true)

    @Test
    fun only_a_pc_that_used_wireless_debugging_is_told_it_is_off() {
        assertTrue(debuggingOffHint(mirroring, wifiEnabled = false, presence = null))
        assertFalse(debuggingOffHint(mirroring, wifiEnabled = true, presence = null))
        assertFalse(debuggingOffHint(pc, wifiEnabled = false, presence = null))
        // Over a cable the PC can mirror anyway.
        assertFalse(debuggingOffHint(mirroring, wifiEnabled = false, presence = AdbTransport.USB))
        // With the phone helper running, mirroring does not need wireless debugging.
        assertFalse(debuggingOffHint(mirroring, wifiEnabled = false, presence = null, helperReady = true))
    }

    @Test
    fun the_store_remembers_it() {
        val file = File(tmp.root, "pcs.json")
        PairedPcStore(file).upsert(mirroring)
        assertTrue(PairedPcStore(file).list().single().usedWifiDebugging)
    }
}
