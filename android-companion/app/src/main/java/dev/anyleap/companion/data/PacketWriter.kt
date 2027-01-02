package dev.anyleap.companion.data

import java.io.DataOutputStream
import java.io.IOException
import java.io.OutputStream
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock
import kotlin.concurrent.thread

/**
 * Writes video packets `[pts_flags u64 BE][size u32 BE][payload]` into the pipe on a thread of
 * its own, so that a write that blocks never holds up the camera, and closing it never waits.
 * [finish] closes the pipe between two packets, which the PC takes as a clean end. What does not fit
 * the queue is dropped up to the next key frame. [onBroken] is called once when a write fails.
 */
class PacketWriter(
    private val out: OutputStream,
    private val onBroken: () -> Unit,
    private val limit: Int = 8 shl 20,
) {
    private class Packet(val flags: Long, val payload: ByteArray)

    private val lock = ReentrantLock()
    private val changed = lock.newCondition()
    private val queue = ArrayDeque<Packet>()
    private var queued = 0
    private var dropping = false
    private var done = false
    private var torn = false

    init {
        thread(isDaemon = true, name = "camera-pipe") { run() }
    }

    /** False: it did not fit and was dropped, so only a key frame goes on. */
    fun offer(config: Boolean, key: Boolean, ptsUs: Long, payload: ByteArray): Boolean {
        lock.withLock {
            if (done) return true
            if (!config) {
                if (dropping && !key) return false
                dropping = queued + payload.size > limit
                if (dropping) return false
            }
            val flags = (if (config) CONFIG else 0L) or (if (key) KEY else 0L) or (ptsUs and PTS)
            queue.addLast(Packet(flags, payload))
            queued += payload.size
            changed.signal()
            return true
        }
    }

    /** No packet after the one being written; then the pipe is closed. Returns at once. */
    fun finish() = lock.withLock {
        done = true
        queue.clear()
        changed.signal()
    }

    /**
     * As [finish], but inside a packet: the PC then sees a broken stream, not an end, and asks
     * again.
     */
    fun abort() = lock.withLock {
        torn = true
        finish()
    }

    private fun next(): Packet? = lock.withLock {
        while (queue.isEmpty() && !done) changed.await()
        queue.removeFirstOrNull()?.also { queued -= it.payload.size }
    }

    private fun run() {
        try {
            val data = DataOutputStream(out)
            while (true) {
                val p = next() ?: break
                data.writeLong(p.flags)
                data.writeInt(p.payload.size)
                data.write(p.payload)
                data.flush()
            }
            if (lock.withLock { torn }) {
                data.write(0)
                data.flush()
            }
        } catch (e: IOException) {
            val report = lock.withLock { !done.also { done = true; queue.clear() } }
            if (report) onBroken()
        } finally {
            runCatching { out.close() }
        }
    }

    private companion object {
        const val CONFIG = 1L shl 62
        const val KEY = 1L shl 61
        const val PTS = KEY - 1
    }
}
