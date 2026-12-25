package dev.anyleap.companion.data

import java.io.File
import java.io.IOException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONException
import org.json.JSONObject

/** The choices for the history on PCs; null is "each PC decides", 0 is off. */
val HISTORY_OPTIONS: List<Int?> = listOf(null, 0, 7, 30, 90)

fun historyLabel(days: Int?): String = when (days) {
    null -> "Each PC decides"
    0 -> "Off"
    else -> "$days days"
}

/**
 * How long PCs keep notification history, one setting for all of them, in `history.json`. A file
 * that cannot be read leaves it to each PC.
 */
class HistoryStore(private val file: File) {
    /** [last]: the last number of days chosen. PCs keep expiring by it through "off" and "each PC decides". */
    private class Values(val days: Int?, val last: Int?)

    private var values = read()
    private val state = MutableStateFlow(values.days)
    val days: StateFlow<Int?> = state

    /** False when it could not be stored; nothing changes then. */
    @Synchronized
    fun set(days: Int?): Boolean {
        val next = Values(days, days?.takeIf { it > 0 } ?: values.last)
        try {
            file.writeAtomically(JSONObject().put("days", next.days).put("last", next.last).toString().toByteArray())
        } catch (e: IOException) {
            return false
        }
        values = next
        state.value = days
        return true
    }

    /** Whether choosing [next] makes PCs delete notifications they saved for this phone. */
    @Synchronized
    fun shortens(next: Int?): Boolean {
        val last = values.last ?: return false
        return next != null && next > 0 && next < last
    }

    private fun read(): Values {
        if (!file.exists()) return Values(null, null)
        return try {
            val json = JSONObject(file.readText())
            fun days(key: String) = (json.opt(key) as? Int)?.takeIf { it in HISTORY_OPTIONS }
            Values(days("days"), days("last")?.takeIf { it > 0 })
        } catch (e: JSONException) {
            Values(null, null)
        } catch (e: IOException) {
            Values(null, null)
        }
    }
}
