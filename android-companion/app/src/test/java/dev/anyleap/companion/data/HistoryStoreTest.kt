package dev.anyleap.companion.data

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class HistoryStoreTest {
    @get:Rule val tmp = TemporaryFolder()
    private val file get() = File(tmp.root, "history.json")

    @Test
    fun each_pc_decides_until_chosen_and_the_choice_is_kept() {
        assertEquals(null, HistoryStore(file).days.value)
        for (days in listOf(30, 0, null)) {
            val store = HistoryStore(file)
            assertEquals(true, store.set(days))
            assertEquals(days, store.days.value)
            assertEquals(days, HistoryStore(file).days.value)
        }
        file.writeText("{broken")
        assertEquals(null, HistoryStore(file).days.value)
        file.writeText("""{"days":12,"last":"x"}""")
        assertEquals(null, HistoryStore(file).days.value)
    }

    @Test
    fun only_a_choice_that_deletes_asks_first() {
        val store = HistoryStore(file)
        // Nothing was saved on the phone's behalf yet: the first number deletes nothing.
        assertEquals(false, store.shortens(7))
        store.set(90)
        assertEquals(true, store.shortens(30))
        assertEquals(true, store.shortens(7))
        assertEquals(false, store.shortens(90))
        assertEquals(false, store.shortens(0))
        assertEquals(false, store.shortens(null))
        // Through "off" or "each PC decides" the entries stay, so 30 still deletes; also after a restart.
        store.set(0)
        store.set(null)
        assertEquals(true, HistoryStore(file).shortens(30))
        store.set(7)
        assertEquals(false, store.shortens(30))
    }

    @Test
    fun the_options_have_their_names() {
        assertEquals(
            listOf("Each PC decides", "Off", "7 days", "30 days", "90 days"),
            HISTORY_OPTIONS.map(::historyLabel),
        )
    }
}
