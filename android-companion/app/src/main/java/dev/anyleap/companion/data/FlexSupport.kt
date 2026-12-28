package dev.anyleap.companion.data

import java.io.File
import java.io.IOException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anyleap_proto.FlexWire

/**
 * Whether this phone can do Flex (SPEC-47 §4). [hasFeature] is Android's word on apps on a second
 * display; [worked] is the system version AnyFlex was last seen working on.
 */
fun flexSupport(hasFeature: Boolean, worked: String?, fingerprint: String): FlexWire = when {
    !hasFeature -> FlexWire.UNSUPPORTED
    worked == fingerprint -> FlexWire.WORKS
    else -> FlexWire.SUPPORTED
}

fun flexLine(flex: FlexWire): String = when (flex) {
    FlexWire.WORKS -> "Flex works on this phone"
    FlexWire.SUPPORTED -> "Flex should work on this phone"
    FlexWire.UNSUPPORTED -> "This phone does not allow apps on a second screen, which Flex needs"
}

/**
 * The system version AnyFlex was last seen working on, in `flex-worked`. It stays on this phone:
 * never sent, never logged. Reads and writes a file, so use it off the main thread.
 */
class FlexNote(private val file: File) {
    private val mutableWorked = MutableStateFlow(
        try {
            file.takeIf { it.exists() }?.readText()
        } catch (e: IOException) {
            null
        },
    )
    val worked: StateFlow<String?> = mutableWorked

    /** Writes once per system version; a failed write is tried again the next time. */
    @Synchronized
    fun note(fingerprint: String) {
        if (mutableWorked.value == fingerprint) return
        try {
            file.writeAtomically(fingerprint.toByteArray())
            mutableWorked.value = fingerprint
        } catch (e: IOException) {
            // Not kept: the phone reads as "should work" until a later start.
        }
    }
}
