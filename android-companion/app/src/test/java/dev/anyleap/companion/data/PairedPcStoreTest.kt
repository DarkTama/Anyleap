package dev.anyleap.companion.data

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class PairedPcStoreTest {
    @get:Rule val tmp = TemporaryFolder()

    private val desk = PairedPc("aaaa", "Desk", listOf("192.168.1.20", "10.0.0.2"), 4181, "f".repeat(64), "192.168.1.20", 100)
    private val laptop = PairedPc("bbbb", "Laptop", listOf("192.168.1.34"), 4181, "e".repeat(64), null, 200)

    @Test
    fun store_round_trip_and_atomic_replace() {
        val file = File(tmp.root, "pcs.json")
        val store = PairedPcStore(file)
        store.upsert(desk)
        store.upsert(laptop)
        store.upsert(desk.copy(name = "Desk 2"))
        assertEquals(listOf(desk.copy(name = "Desk 2"), laptop), PairedPcStore(file).list())
        assertEquals(store.list(), store.changes.value)
        store.remove("aaaa")
        assertEquals(listOf(laptop), PairedPcStore(file).list())
        assertEquals(listOf("pcs.json"), tmp.root.list()!!.toList())
    }

    @Test
    fun corrupt_store_reads_empty() {
        val file = File(tmp.root, "pcs.json")
        for (bad in listOf("{not json", "[{\"pcId\":\"x\"}]", "")) {
            file.writeText(bad)
            assertEquals(emptyList<PairedPc>(), PairedPcStore(file).list())
        }
    }
}
