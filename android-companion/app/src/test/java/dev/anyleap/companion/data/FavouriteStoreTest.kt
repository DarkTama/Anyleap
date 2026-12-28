package dev.anyleap.companion.data

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class FavouriteStoreTest {
    @get:Rule val tmp = TemporaryFolder()

    private val file get() = File(tmp.root, "flex-favourites.json")

    @Test
    fun starts_empty_when_file_is_absent() {
        val store = FavouriteStore(file)
        assertEquals(emptyList<String>(), store.favourites.value)
    }

    @Test
    fun toggles_preserve_order_and_persist_atomically() {
        val store = FavouriteStore(file)
        store.toggle("a.cam/.Main")
        store.toggle("a.books/.Main")
        store.toggle("a.music/.Main")
        assertEquals(listOf("a.cam/.Main", "a.books/.Main", "a.music/.Main"), store.favourites.value)

        store.toggle("a.books/.Main")
        assertEquals(listOf("a.cam/.Main", "a.music/.Main"), store.favourites.value)

        val reloaded = FavouriteStore(file)
        assertEquals(listOf("a.cam/.Main", "a.music/.Main"), reloaded.favourites.value)
        assertEquals(listOf("flex-favourites.json"), tmp.root.list()!!.toList())
    }

    @Test
    fun damaged_file_counts_as_empty_and_can_be_written_again() {
        for (bad in listOf("{not json", "{\"a\":1}", "[1,2]", "[\"ok\",null]", "")) {
            file.writeText(bad)
            val store = FavouriteStore(file)
            assertEquals(bad, emptyList<String>(), store.favourites.value)
            store.toggle("a.cam/.Main")
            assertEquals(listOf("a.cam/.Main"), FavouriteStore(file).favourites.value)
        }
    }

    @Test
    fun duplicates_are_removed_keeping_first_position() {
        file.writeText("[\"a.cam/.Main\",\"a.books/.Main\",\"a.cam/.Main\"]")
        val store = FavouriteStore(file)
        assertEquals(listOf("a.cam/.Main", "a.books/.Main"), store.favourites.value)
    }

    @Test
    fun favourite_without_installed_app_is_kept() {
        val store = FavouriteStore(file)
        store.toggle("gone.app/.Main")
        store.toggle("a.cam/.Main")
        val visible = favouriteApps(listOf(FlexApp("a.cam/.Main", "Camera")), store.favourites.value)
        assertEquals(listOf("a.cam/.Main"), visible.map { it.component })
        assertEquals(listOf("gone.app/.Main", "a.cam/.Main"), store.favourites.value)
    }
}
