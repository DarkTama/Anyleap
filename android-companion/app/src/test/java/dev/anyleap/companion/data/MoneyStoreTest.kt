package dev.anyleap.companion.data

import java.io.File
import java.security.ProviderException
import javax.crypto.AEADBadTagException
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import uniffi.anyleap_proto.MoneyException

class MoneyStoreTest {
    @get:Rule val tmp = TemporaryFolder()

    /** XOR stands in for AES. `broken` plays a Keystore that fails for the moment. */
    private class Wrapper : KeyWrapper {
        var broken: Exception? = null
        override fun wrap(plain: ByteArray): ByteArray {
            broken?.let { throw it }
            return byteArrayOf(7) + plain.map { (it.toInt() xor 0x5A).toByte() }
        }
        override fun unwrap(blob: ByteArray): ByteArray {
            broken?.let { throw it }
            if (blob.size < 3) throw IllegalArgumentException("short")
            if (blob[0] != 7.toByte()) throw AEADBadTagException()
            return blob.drop(1).map { (it.toInt() xor 0x5A).toByte() }.toByteArray()
        }
    }

    private val wrapper = Wrapper()
    private var clock = 1_000L
    private fun store() = MoneyStore(tmp.root, wrapper) { clock++ }
    private val file get() = File(tmp.root, "money.bin")
    private fun aside() = tmp.root.listFiles { f -> f.name.startsWith("money.bin.bad-") }!!.toList()

    /** A "book" is just its bytes here. */
    private val openAny: (ByteArray?) -> ByteArray = { it ?: "fresh".toByteArray() }

    @Test
    fun a_saved_book_is_sealed_and_comes_back() {
        val s = store()
        assertTrue(s.save("MONEY-BOOK".toByteArray()))
        assertFalse(String(file.readBytes(), Charsets.ISO_8859_1).contains("MONEY-BOOK"))
        val again = store()
        assertArrayEquals("MONEY-BOOK".toByteArray(), again.load(openAny))
        assertEquals(MoneyState.Ready(setAside = false), again.state.value)
    }

    @Test
    fun no_file_is_a_new_book() {
        val s = store()
        assertArrayEquals("fresh".toByteArray(), s.load(openAny))
        assertEquals(MoneyState.Ready(setAside = false), s.state.value)
        assertFalse(file.exists())
    }

    @Test
    fun an_unreadable_file_is_set_aside_and_kept() {
        file.writeBytes(wrapper.wrap("garbage".toByteArray()))
        val before = file.readBytes()
        val s = store()
        val opened = s.load { bytes -> if (bytes != null) throw MoneyException.Unreadable("Syntax") else "new".toByteArray() }
        assertArrayEquals("new".toByteArray(), opened)
        assertEquals(MoneyState.Ready(setAside = true), s.state.value)
        assertFalse(file.exists())
        assertEquals(1, aside().size)
        assertArrayEquals(before, aside().single().readBytes())
        // Another load, and another bad file, never removes the first one.
        file.writeBytes(wrapper.wrap("garbage2".toByteArray()))
        store().load { bytes -> if (bytes != null) throw MoneyException.Unreadable("x") else "new".toByteArray() }
        assertEquals(2, aside().size)
    }

    @Test
    fun a_file_that_cannot_be_decrypted_is_set_aside_too() {
        file.writeBytes(byteArrayOf(9, 9, 9, 9))
        val s = store()
        assertArrayEquals("fresh".toByteArray(), s.load(openAny))
        assertEquals(MoneyState.Ready(setAside = true), s.state.value)
        assertEquals(1, aside().size)
        assertArrayEquals(byteArrayOf(9, 9, 9, 9), aside().single().readBytes())
    }

    @Test
    fun a_file_too_short_to_be_sealed_is_set_aside_too() {
        file.writeBytes(byteArrayOf(7))
        val s = store()
        assertArrayEquals("fresh".toByteArray(), s.load(openAny))
        assertEquals(MoneyState.Ready(setAside = true), s.state.value)
        assertArrayEquals(byteArrayOf(7), aside().single().readBytes())
    }

    @Test
    fun the_set_aside_fact_survives_a_restart_before_the_new_books_first_save() {
        file.writeBytes(byteArrayOf(9, 9, 9, 9))
        store().load(openAny)
        assertFalse(file.exists())
        // A new process: no money.bin yet, but the file that was put aside is still there.
        val later = store()
        assertArrayEquals("fresh".toByteArray(), later.load(openAny))
        assertEquals(MoneyState.Ready(setAside = true), later.state.value)
        assertEquals(1, aside().size)
    }

    @Test
    fun a_keystore_failure_never_replaces_the_file() {
        assertTrue(store().save("MONEY-BOOK".toByteArray()))
        val before = file.readBytes()
        wrapper.broken = ProviderException("keystore busy")
        val s = store()
        assertNull(s.load(openAny))
        assertEquals(MoneyState.Unavailable, s.state.value)
        assertArrayEquals(before, file.readBytes())
        assertTrue(aside().isEmpty())
        // Writing fails the same way, and the file is still the old one.
        assertFalse(s.save("NEW".toByteArray()))
        assertArrayEquals(before, file.readBytes())
        // Later the Keystore is back: the old book opens.
        wrapper.broken = null
        assertArrayEquals("MONEY-BOOK".toByteArray(), s.load(openAny))
    }

    @Test
    fun a_disk_failure_for_the_moment_leaves_the_file_alone() {
        assertTrue(store().save("MONEY-BOOK".toByteArray()))
        val s = store()
        // A directory where the file is expected: reading it fails, it is not a missing file.
        val moved = File(tmp.root, "elsewhere").also { file.renameTo(it) }
        file.mkdir()
        assertNull(s.load(openAny))
        assertEquals(MoneyState.Unavailable, s.state.value)
        assertTrue(file.isDirectory)
        assertTrue(moved.isFile)
    }

    @Test
    fun a_newer_file_is_left_alone() {
        assertTrue(store().save("FROM-THE-FUTURE".toByteArray()))
        val before = file.readBytes()
        val s = store()
        assertNull(s.load { throw MoneyException.TooNew() })
        assertEquals(MoneyState.TooNew, s.state.value)
        assertFalse(s.save("OVERWRITE".toByteArray()))
        assertArrayEquals(before, file.readBytes())
        assertTrue(aside().isEmpty())
    }

    @Test
    fun an_unexpected_failure_while_opening_is_not_a_reason_to_start_over() {
        assertTrue(store().save("MONEY-BOOK".toByteArray()))
        val before = file.readBytes()
        val s = store()
        assertNull(s.load { throw IllegalStateException("native library missing") })
        assertEquals(MoneyState.Unavailable, s.state.value)
        assertArrayEquals(before, file.readBytes())
        assertTrue(aside().isEmpty())
    }

    @Test
    fun a_failed_write_keeps_the_old_file() {
        val s = store()
        assertTrue(s.save("OLD".toByteArray()))
        val before = file.readBytes()
        wrapper.broken = IllegalStateException("no key")
        assertFalse(s.save("NEW".toByteArray()))
        assertArrayEquals(before, file.readBytes())
    }

    @Test
    fun the_names_of_the_set_aside_files_are_listed_and_a_normal_file_is_not() {
        assertTrue(store().setAsideNames().isEmpty())
        assertTrue(store().save("MONEY-BOOK".toByteArray()))
        assertTrue(store().setAsideNames().isEmpty())
        file.writeBytes(byteArrayOf(1, 2, 3))
        store().load(openAny)
        val names = store().setAsideNames()
        assertEquals(1, names.size)
        assertTrue(names.single().startsWith("money.bin.bad-"))
        assertEquals(aside().map { it.name }, names)
    }
}
