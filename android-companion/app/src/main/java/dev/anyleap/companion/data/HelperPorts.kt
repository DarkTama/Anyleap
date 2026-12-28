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

/**
 * The first of the offered ports that answers. The network's list may hold dead ports, so each is
 * asked, again every [retryMs] until one answers or [stop] is called. Then they are forgotten.
 */
class PortSearch(
    private val answers: (Int) -> Boolean,
    private val executor: ScheduledExecutorService,
    private val retryMs: Long,
    private val onPort: (Int) -> Unit,
) {
    private val ports = LinkedHashSet<Int>()
    /** Counts the ends of a search: what an older one finds is dropped. */
    private var search = 0
    private var next: ScheduledFuture<*>? = null

    @Synchronized
    fun offer(port: Int) {
        ports.add(port)
        lookIn(0)
    }

    @Synchronized
    fun stop() {
        search++
        ports.clear()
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
                if (asked.isNotEmpty()) lookIn(if (ports.size > asked.size) 0 else retryMs)
                return
            }
            stop()
        }
        // Outside the lock: the caller has its own.
        onPort(found!!)
    }
}

/** Whether somebody holds [port] on loopback. Nothing is sent to it. */
fun portInUse(port: Int): Boolean = try {
    ServerSocket().use {
        it.reuseAddress = false
        it.bind(InetSocketAddress(InetAddress.getByName("127.0.0.1"), port))
    }
    false
} catch (e: IOException) {
    true
}

/** For when the network's list gives nothing: every used port of [ports] is asked. */
fun searchLoopback(ports: IntRange, answers: (Int) -> Boolean): Int? =
    ports.asSequence().filter(::portInUse).firstOrNull(answers)

/** [read], or false when it fails or takes longer than [ms]. */
fun within(ms: Long, read: () -> Boolean): Boolean {
    val result = ArrayBlockingQueue<Boolean>(1)
    thread(isDaemon = true) { result.offer(runCatching(read).getOrDefault(false)) }
    return result.poll(ms, TimeUnit.MILLISECONDS) ?: false
}
