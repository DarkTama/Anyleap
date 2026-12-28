package dev.anyleap.companion.data

import java.io.IOException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

/** More than this many listed ports: the oldest are dropped. */
private const val MAX_PORTS = 8

/**
 * The first of the offered ports that answers. The network's list may hold dead ports, so each is
 * asked, again after [retryMs], then after twice as long each time up to [maxRetryMs], until one
 * answers or [stop] is called. Then they are forgotten.
 */
class PortSearch(
    private val answers: (Int) -> Boolean,
    private val executor: ScheduledExecutorService,
    private val retryMs: Long,
    private val maxRetryMs: Long = retryMs,
    private val onPort: (Int) -> Unit,
) {
    private val ports = LinkedHashSet<Int>()
    /** Counts the ends of a search: what an older one finds is dropped. */
    private var search = 0
    private var next: ScheduledFuture<*>? = null
    private var waitMs = retryMs

    @Synchronized
    fun offer(port: Int) {
        // A port that is listed again changes nothing: the waiting goes on.
        if (!ports.add(port)) return
        if (ports.size > MAX_PORTS) ports.remove(ports.first())
        waitMs = retryMs
        lookIn(0)
    }

    /** The network no longer lists [port]. */
    @Synchronized
    fun lose(port: Int) {
        ports.remove(port)
        if (ports.isEmpty()) next?.cancel(false)
    }

    @Synchronized
    fun stop() {
        search++
        ports.clear()
        waitMs = retryMs
        next?.cancel(false)
    }

    @Synchronized
    private fun lookIn(ms: Long) {
        next?.cancel(false)
        next = executor.schedule(::look, ms, TimeUnit.MILLISECONDS)
    }

    private fun look() {
        val mine: Int
        val asked: List<Int>
        synchronized(this) {
            mine = search
            asked = ports.toList()
        }
        val found = asked.firstOrNull { runCatching { answers(it) }.getOrDefault(false) }
        synchronized(this) {
            if (mine != search) return
            if (found == null) {
                if (ports.any { it !in asked }) {
                    lookIn(0)
                } else if (ports.isNotEmpty()) {
                    lookIn(waitMs)
                    waitMs = minOf(waitMs * 2, maxRetryMs)
                }
                return
            }
            stop()
        }
        // Outside the lock: the caller has its own.
        onPort(found!!)
    }
}

/** Of a whole loopback search. */
const val SEARCH_LIMIT_MS = 10_000L

/** Whether somebody holds [port] on loopback. Nothing is sent to it. */
fun portInUse(port: Int): Boolean = try {
    ServerSocket().use {
        // Still refused while somebody listens; a closed connection waiting out its time is not one.
        it.reuseAddress = true
        it.bind(InetSocketAddress(InetAddress.getByName("127.0.0.1"), port))
    }
    false
} catch (e: IOException) {
    true
}

/**
 * For when the network's list gives nothing: every used port of [ports] is asked, until [limitMs]
 * have passed or [cancelled] says so. [clock] counts nanoseconds.
 */
fun searchLoopback(
    ports: IntRange,
    cancelled: () -> Boolean = { false },
    limitMs: Long = SEARCH_LIMIT_MS,
    clock: () -> Long = System::nanoTime,
    answers: (Int) -> Boolean,
): Int? {
    val end = clock() + limitMs * 1_000_000
    return ports.asSequence()
        .takeWhile { !cancelled() && clock() < end }
        .filter(::portInUse)
        .firstOrNull(answers)
}

/** [read], or false when it fails or takes longer than [ms]. */
fun within(ms: Long, read: () -> Boolean): Boolean {
    val result = ArrayBlockingQueue<Boolean>(1)
    thread(isDaemon = true) { result.offer(runCatching(read).getOrDefault(false)) }
    return result.poll(ms, TimeUnit.MILLISECONDS) ?: false
}
