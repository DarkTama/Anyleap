package dev.anyleap.companion.data

/** Android's user id of `shell`, as Binder tells a caller's. */
const val SHELL_UID = 2000

/** How long a noted number counts. */
const val PROOF_MS = 10_000L

/**
 * What shows that the other side of the Companion's connection to `adbd` runs as `shell`
 * (SPEC-45 §4.3): the number made for that connection, handed back by a `content call` run over
 * it. Android tells who called, and no app can imitate `shell`'s user id. A number counts once,
 * and only for [PROOF_MS].
 */
class ShellProof(private val clock: () -> Long = { System.nanoTime() / 1_000_000 }) {
    private var noted: String? = null
    private var at = 0L

    /** A call of the provider: [uid] is the caller's as Android tells it. */
    @Synchronized
    fun note(uid: Int, number: String?) {
        if (uid != SHELL_UID || number == null) return
        noted = number
        at = clock()
    }

    @Synchronized
    fun seen(number: String): Boolean {
        if (noted != number) return false
        noted = null
        return clock() - at < PROOF_MS
    }

    companion object {
        val shared = ShellProof()
    }
}
