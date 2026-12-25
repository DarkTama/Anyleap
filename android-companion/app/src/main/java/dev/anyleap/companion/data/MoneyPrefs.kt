package dev.anyleap.companion.data

import java.io.File
import java.io.IOException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

/**
 * What only this phone decides about its Money screen, in `money-ui.json`: whether Money asks for
 * the screen lock, and which set-aside files the user has read about. Not part of the Money
 * settings the PCs see, so no PC can change either. A file that cannot be read gives the defaults:
 * the lock is off, as it is on a new install.
 */
class MoneyPrefs(private val file: File) {
    private class Values(val lock: Boolean, val dismissed: Set<String>)

    private val values = read()
    private val mutableLock = MutableStateFlow(values.lock)
    private val mutableDismissed = MutableStateFlow(values.dismissed)

    val lockOn: StateFlow<Boolean> = mutableLock

    /** The names of set-aside files that were announced and dismissed. The files themselves stay. */
    val dismissedSetAside: StateFlow<Set<String>> = mutableDismissed

    /** False when it could not be stored; nothing changes then. */
    @Synchronized
    fun setLock(on: Boolean): Boolean = write(on, mutableDismissed.value).also { if (it) mutableLock.value = on }

    @Synchronized
    fun dismissSetAside(names: List<String>): Boolean {
        val next = mutableDismissed.value + names
        return write(mutableLock.value, next).also { if (it) mutableDismissed.value = next }
    }

    private fun write(lock: Boolean, dismissed: Set<String>): Boolean = try {
        val json = JSONObject().put("lock", lock).put("dismissed", JSONArray(dismissed.sorted()))
        file.writeAtomically(json.toString().toByteArray())
        true
    } catch (e: IOException) {
        false
    }

    private fun read(): Values {
        if (!file.exists()) return Values(false, emptySet())
        return try {
            val json = JSONObject(file.readText())
            val names = json.optJSONArray("dismissed")
            Values(json.optBoolean("lock", false), names?.let { a -> List(a.length()) { a.optString(it) }.toSet() }.orEmpty())
        } catch (e: JSONException) {
            Values(false, emptySet())
        } catch (e: IOException) {
            Values(false, emptySet())
        }
    }
}
