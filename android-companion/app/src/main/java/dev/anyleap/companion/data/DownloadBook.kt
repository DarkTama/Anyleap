package dev.anyleap.companion.data

/**
 * The downloads in progress, by request. A request that ended before its entry was made (the
 * PC gave up while the entry was still being created) is remembered, so the late entry is
 * refused and the caller deletes it: it is deleted in both orders.
 */
class Entries<T> {
    private val open = HashMap<Long, T>()
    private val gone = HashSet<Long>()

    /** `false` when the request is already gone: the caller must delete what it made. */
    @Synchronized
    fun add(request: Long, entry: T): Boolean {
        if (gone.remove(request)) return false
        open[request] = entry
        return true
    }

    @Synchronized
    fun end(request: Long): T? = open.remove(request)

    /** The entry if there is one; otherwise the request is remembered for a late [add]. */
    @Synchronized
    fun markGone(request: Long): T? = open.remove(request) ?: run {
        gone += request
        null
    }
}

/** What one batch of one PC has brought so far. */
data class Tally(val saved: Int, val failed: Int, val finished: Boolean)

/**
 * Counts per PC and batch: a PC numbers its batches from the start of its run, so two PCs, or
 * one PC after a restart, use the same numbers.
 */
class Tallies {
    private val counts = HashMap<Pair<String, Long>, IntArray>()

    @Synchronized
    fun add(pcId: String, batch: Long, count: Int, saved: Boolean): Tally {
        val key = pcId to batch
        val c = counts.getOrPut(key) { IntArray(2) }
        c[if (saved) 0 else 1]++
        val finished = c[0] + c[1] >= count
        if (finished) counts.remove(key)
        return Tally(c[0], c[1], finished)
    }
}

/** The notice of one batch of one PC: its own id, so two PCs never overwrite each other. */
fun noticeId(pcId: String, batch: Long): Int =
    2000 + Math.floorMod(pcId.hashCode().toLong() * 31 + batch, 1000L).toInt()

/** The Android version that tells an app who started it ([android.app.ComponentCaller] came with 15). */
fun callerCheckable(sdk: Int): Boolean = sdk >= 35
