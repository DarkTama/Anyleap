package dev.anyleap.companion.data

import java.security.MessageDigest

/** A clipboard change the PC itself wrote (a paste or the old clipboard put back) is its echo
 * for this long (SPEC-45). */
const val CLIPBOARD_ECHO_MS = 5_000L

/**
 * What a phone clipboard change seen by the helper may pass on to the PC (SPEC-45): only when
 * control is allowed, never empty, never above [MAX_CLIPBOARD_NOTE] UTF-8 bytes, and never a
 * text the PC itself just wrote (pasted, or the clipboard put back) within [CLIPBOARD_ECHO_MS].
 * Keeps only hashes of written texts and logs nothing.
 */
class ClipboardPolicy(private val now: () -> Long) {
    private val written = ArrayDeque<Pair<String, Long>>()

    /** The PC wrote [text] to the phone's clipboard. */
    @Synchronized
    fun written(text: String) {
        val at = now()
        prune(at)
        val digest = digestOf(text.toByteArray())
        written.removeAll { it.first == digest }
        written.addLast(digest to at)
        // Bounded: only the last few writes can still be echoes.
        while (written.size > WRITTEN_KEPT) written.removeFirst()
    }

    /** Whether [text] may go to the PC as a clipboard update. */
    @Synchronized
    fun accept(text: String): Boolean {
        if (text.isEmpty()) return false
        val bytes = text.toByteArray()
        if (bytes.size > MAX_CLIPBOARD_NOTE) return false
        prune(now())
        val digest = digestOf(bytes)
        return written.none { it.first == digest }
    }

    @Synchronized
    fun clear() = written.clear()

    private fun prune(at: Long) {
        while (written.isNotEmpty() && at - written.first().second >= CLIPBOARD_ECHO_MS) {
            written.removeFirst()
        }
    }

    private fun digestOf(bytes: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

    private companion object {
        const val WRITTEN_KEPT = 8
    }
}
