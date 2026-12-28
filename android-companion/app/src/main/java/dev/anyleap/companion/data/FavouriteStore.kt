package dev.anyleap.companion.data

import java.io.File
import java.io.IOException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONArray
import org.json.JSONException

/**
 * Favourite AnyFlex app components in order, stored in `flex-favourites.json`.
 * Shared by all AnyFlex activity instances through [CompanionApp].
 * A damaged or missing file counts as empty. Favourites whose app is uninstalled are kept.
 */
class FavouriteStore(private val file: File) {
    private val state = MutableStateFlow(read())

    val favourites: StateFlow<List<String>> = state

    @Synchronized
    fun toggle(component: String) {
        if (component.isBlank()) return
        val now = state.value
        val next = if (component in now) now - component else now + component
        save(next)
    }

    private fun save(next: List<String>) {
        try {
            file.writeAtomically(JSONArray(next).toString().toByteArray())
        } catch (_: IOException) {
            return
        }
        state.value = next
    }

    private fun read(): List<String> {
        if (!file.exists()) return emptyList()
        return try {
            val json = JSONArray(file.readText())
            List(json.length()) { json.opt(it) as? String ?: throw JSONException("not a component name") }
                .filter { it.isNotBlank() }
                .distinct()
        } catch (_: JSONException) {
            emptyList()
        } catch (_: IOException) {
            emptyList()
        }
    }
}
