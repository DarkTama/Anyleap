package dev.anyleap.companion.data

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/**
 * [seen] when it may be shown: null while the Companion's own visit must not show, and while it is
 * not yet what is stored [now] (the observer is late).
 */
fun <T> unveiled(veiled: Boolean, seen: T, now: () -> T): T? = seen.takeIf { !veiled && it == now() }

/** How long after it closed a connection of the Companion's own still counts. */
private const val LINGER_MS = 5_000L

/**
 * The Companion's own connections to `adbd` (SPEC-45): they raise the same system notice as a
 * stranger's, so [ForeignWatch] has to know them.
 */
class OwnAdb {
    private var open = 0
    private var closedAt: Long? = null
    private val veiled = MutableStateFlow(false)
    /** While true, what debugging looks like is only the Companion's own doing: PCs are not told. */
    val veil: StateFlow<Boolean> = veiled

    /** Called inside [during], before the Companion turns Wireless debugging on for itself. */
    @Synchronized
    fun turnedOn() {
        veiled.value = open > 0
    }

    fun <T> during(clock: () -> Long, block: () -> T): T {
        synchronized(this) { open++ }
        try {
            return block()
        } finally {
            synchronized(this) {
                if (--open == 0) veiled.value = false
                closedAt = clock()
            }
        }
    }

    /** Until when the debugging connection counts as the Companion's; far in the past without one. */
    @Synchronized
    fun claimedUntil(nowMs: Long): Long = if (open > 0) nowMs + LINGER_MS else closedAt?.plus(LINGER_MS) ?: Long.MIN_VALUE

    companion object {
        val shared = OwnAdb()
    }
}
