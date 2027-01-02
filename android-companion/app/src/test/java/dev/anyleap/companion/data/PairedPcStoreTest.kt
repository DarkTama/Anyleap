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

    @Test
    fun the_manage_right_is_off_unless_stored_and_survives_a_restart() {
        val file = File(tmp.root, "pcs.json")
        // A file from before the right existed.
        file.writeText("""[{"pcId":"aaaa","name":"Desk","hosts":["h"],"port":4181,"fingerprint":"f","pairedAtMs":1}]""")
        assertEquals(false, PairedPcStore(file).list().single().mayManage)
        assertEquals(false, PairedPcStore(file).list().single().mayPlaySound)
        val store = PairedPcStore(file)
        store.upsert(store.list().single().copy(mayManage = true, mayPlaySound = true))
        assertEquals(true, PairedPcStore(file).list().single().mayManage)
        assertEquals(true, PairedPcStore(file).list().single().mayPlaySound)
    }

    @Test
    fun the_control_right_is_off_in_an_older_file_and_survives_a_restart() {
        val file = File(tmp.root, "pcs.json")
        file.writeText("""[{"pcId":"aaaa","name":"Desk","hosts":["h"],"port":4181,"fingerprint":"f","pairedAtMs":1,"mayManage":true}]""")
        val store = PairedPcStore(file)
        assertEquals(false, store.list().single().mayControl)
        store.upsert(store.list().single().copy(mayControl = true))
        assertEquals(true, PairedPcStore(file).list().single().mayControl)
    }

    @Test
    fun pairing_again_starts_without_the_manage_right() {
        val store = PairedPcStore(File(tmp.root, "pcs.json"))
        store.upsert(desk.copy(mayManage = true))
        // What `Link.pair` stores for a PC that was paired before.
        store.upsert(PairedPc(desk.pcId, desk.name, desk.hosts, desk.port, desk.fingerprint, null, 300))
        assertEquals(false, store.list().single().mayManage)
    }

    @Test
    fun a_pc_from_before_the_choice_is_sent_everything_and_not_asked() {
        val file = File(tmp.root, "pcs.json")
        file.writeText("""[{"pcId":"aaaa","name":"Desk","hosts":["h"],"port":4181,"fingerprint":"f","pairedAtMs":1}]""")
        val pc = PairedPcStore(file).list().single()
        assertEquals(listOf(true, true, true, true), listOf(pc.sendNotifications, pc.sendMoney, pc.sendPhotos, pc.chosen))
        assertEquals(null, pc.earlier)
    }

    @Test
    fun what_a_pc_is_sent_survives_a_restart() {
        val file = File(tmp.root, "pcs.json")
        val pc = desk.copy(sendNotifications = false, sendMoney = false, sendPhotos = true, chosen = false, earlier = Choices(true, false, true))
        PairedPcStore(file).upsert(pc)
        assertEquals(listOf(pc), PairedPcStore(file).list())
    }
}
