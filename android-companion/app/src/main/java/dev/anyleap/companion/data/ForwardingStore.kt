package dev.anyleap.companion.data

import java.io.File
import java.io.IOException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONArray
import org.json.JSONException

/**
 * The apps the user turned off, in `blocked.json`. Every app is forwarded until it is in here,
 * and one that was never seen is forwarded too. A file that exists but cannot be read means the
 * choices are not known: nothing is forwarded then, until the user resets them.
 */
class ForwardingStore(private val file: File) {
    private val state = MutableStateFlow(read())

    /** The blocked packages; null when the file cannot be read. */
    val blocked: StateFlow<Set<String>?> = state

    fun isForwarded(packageName: String): Boolean = state.value?.contains(packageName) == false

    @Synchronized
    fun set(packageName: String, forwarded: Boolean) {
        val now = state.value ?: return
        save(if (forwarded) now - packageName else now + packageName)
    }

    /** Back to forwarding everything, also when the file was unreadable. */
    @Synchronized
    fun reset() = save(emptySet())

    // ponytail: a failed write leaves the choice as it was; callers that must know compare isForwarded.
    private fun save(blocked: Set<String>) {
        try {
            file.writeAtomically(JSONArray(blocked.sorted()).toString().toByteArray())
        } catch (e: IOException) {
            return
        }
        state.value = blocked
    }

    private fun read(): Set<String>? {
        if (!file.exists()) return emptySet()
        return try {
            val json = JSONArray(file.readText())
            // Not `getString`: some JSON libraries turn a number into text.
            List(json.length()) { json.opt(it) as? String ?: throw JSONException("not a package name") }.toSet()
        } catch (e: JSONException) {
            null
        } catch (e: IOException) {
            null
        }
    }
}

/** The ongoing notification's text: the link summary, unless nothing is being sent. */
fun ongoingText(linkText: String, unreadable: Boolean): String =
    if (unreadable) "Nothing is sent. Open AnyLeap to fix it." else linkText
