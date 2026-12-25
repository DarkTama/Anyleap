package dev.anyleap.companion.data

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ForwardingStoreTest {
    @get:Rule val tmp = TemporaryFolder()

    private val file get() = File(tmp.root, "blocked.json")

    @Test
    fun every_app_is_forwarded_by_default() {
        val store = ForwardingStore(file)
        assertEquals(emptySet<String>(), store.blocked.value)
        assertTrue(store.isForwarded("any.app"))
    }

    @Test
    fun a_choice_persists_and_a_new_app_is_forwarded() {
        val store = ForwardingStore(file)
        store.set("game.app", false)
        store.set("mail.app", false)
        store.set("mail.app", true)
        val again = ForwardingStore(file)
        assertEquals(setOf("game.app"), again.blocked.value)
        assertFalse(again.isForwarded("game.app"))
        assertTrue(again.isForwarded("new.app"))
        assertEquals(listOf("blocked.json"), tmp.root.list()!!.toList())
    }

    @Test
    fun corrupt_file_forwards_nothing_and_says_so() {
        for (bad in listOf("{not json", "{\"a\":1}", "[1,2]", "")) {
            file.writeText(bad)
            val store = ForwardingStore(file)
            assertNull(bad, store.blocked.value)
            assertFalse(store.isForwarded("any.app"))
            // A choice cannot be stored over what could not be read.
            store.set("game.app", false)
            assertEquals(bad, file.readText())
            assertNull(store.blocked.value)
        }
    }

    @Test
    fun reset_forwards_everything_again() {
        file.writeText("{not json")
        val store = ForwardingStore(file)
        store.reset()
        assertEquals(emptySet<String>(), store.blocked.value)
        assertTrue(store.isForwarded("any.app"))
        assertEquals(emptySet<String>(), ForwardingStore(file).blocked.value)
        store.set("game.app", false)
        store.reset()
        assertTrue(store.isForwarded("game.app"))
    }

    @Test
    fun the_service_says_nothing_is_sent_while_the_choices_cannot_be_read() {
        assertEquals("Connected to Desk", ongoingText("Connected to Desk", unreadable = false))
        assertEquals("Nothing is sent. Open AnyLeap to fix it.", ongoingText("Connected to Desk", unreadable = true))
    }
}
