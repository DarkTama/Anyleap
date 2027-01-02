package dev.anyleap.companion.data

import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.IOException
import java.io.OutputStream
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** A pipe's write end. Nothing is read until [read] is counted down. */
private class Sink(blocked: Boolean = false, private val broken: Boolean = false) : OutputStream() {
    val read = CountDownLatch(if (blocked) 1 else 0)
    val closed = CountDownLatch(1)
    val entered = CountDownLatch(1)
    private val out = ByteArrayOutputStream()

    override fun write(b: Int) = write(byteArrayOf(b.toByte()), 0, 1)

    override fun write(b: ByteArray, off: Int, len: Int) {
        entered.countDown()
        if (!read.await(3, TimeUnit.SECONDS)) throw AssertionError("a blocked write was never released")
        // As a real pipe: nothing goes into a closed one.
        if (closed.count == 0L) throw IOException("closed")
        if (broken) throw IOException("broken pipe")
        synchronized(out) { out.write(b, off, len) }
    }

    override fun close() = closed.countDown()

    fun size() = synchronized(out) { out.size() }

    /** The packets written, as (flags and pts, payload size). Fails on a cut one. */
    fun packets(): List<Pair<ULong, Int>> {
        val bytes = synchronized(out) { out.toByteArray() }
        val input = DataInputStream(bytes.inputStream())
        val got = mutableListOf<Pair<ULong, Int>>()
        while (input.available() > 0) {
            val head = input.readLong().toULong()
            val size = input.readInt()
            input.readFully(ByteArray(size))
            got += head to size
        }
        return got
    }
}

private val CONFIG = 1UL shl 62
private val KEY = 1UL shl 61

class PacketWriterTest {
    private fun await(latch: CountDownLatch) = assertTrue(latch.await(5, TimeUnit.SECONDS))

    private fun awaitPackets(sink: Sink, n: Int) {
        val until = System.nanoTime() + 5_000_000_000
        while (sink.packets().size < n) {
            assertTrue("no packet $n", System.nanoTime() < until)
            Thread.sleep(5)
        }
    }

    @Test fun packetsCarryTheirFlagsAndFinishClosesBetweenTwo() {
        val sink = Sink()
        val w = PacketWriter(sink, onBroken = {})
        w.offer(config = true, key = false, ptsUs = 0, payload = ByteArray(3))
        w.offer(config = false, key = true, ptsUs = 5, payload = ByteArray(4))
        w.offer(config = false, key = false, ptsUs = 6, payload = ByteArray(2))
        awaitPackets(sink, 3)
        w.finish()
        await(sink.closed)
        assertEquals(listOf(CONFIG to 3, (KEY or 5UL) to 4, 6UL to 2), sink.packets())
    }

    @Test fun aReaderThatDoesNotReadHoldsUpNeitherTheCameraNorTheClosing() {
        val sink = Sink(blocked = true)
        val w = PacketWriter(sink, onBroken = {}, limit = 100)
        val start = System.nanoTime()
        w.offer(false, true, 1, ByteArray(10))
        await(sink.entered)
        repeat(1000) { w.offer(false, false, 2L + it, ByteArray(10)) }
        w.finish()
        assertTrue(System.nanoTime() - start < 2_000_000_000)
        // Once somebody reads: the packet under way is completed, then the end.
        sink.read.countDown()
        await(sink.closed)
        assertEquals(listOf((KEY or 1UL) to 10), sink.packets())
    }

    @Test fun whatDoesNotFitIsDroppedUpToTheNextKeyFrame() {
        val sink = Sink(blocked = true)
        val w = PacketWriter(sink, onBroken = {}, limit = 25)
        w.offer(false, true, 1, ByteArray(10))
        await(sink.entered)
        w.offer(false, false, 2, ByteArray(10))
        w.offer(false, false, 3, ByteArray(10))
        w.offer(false, false, 4, ByteArray(20))
        sink.read.countDown()
        awaitPackets(sink, 3)
        w.offer(false, false, 5, ByteArray(1))
        w.offer(false, true, 6, ByteArray(1))
        awaitPackets(sink, 4)
        assertEquals(listOf(KEY or 1UL, 2UL, 3UL, KEY or 6UL), sink.packets().map { it.first })
        w.finish()
    }

    @Test fun abortClosesInsideAPacketSoThatThePcSeesABrokenStream() {
        val sink = Sink()
        val w = PacketWriter(sink, onBroken = {})
        w.offer(false, true, 1, ByteArray(10))
        awaitPackets(sink, 1)
        w.abort()
        await(sink.closed)
        // One whole packet, then the start of a head that never ends.
        assertTrue(sink.size() > 22 && sink.size() < 22 + 12)
    }

    @Test fun aBrokenPipeIsReportedOnceAndClosed() {
        val sink = Sink(broken = true)
        val reported = CountDownLatch(2)
        val w = PacketWriter(sink, onBroken = { reported.countDown() })
        w.offer(false, true, 1, ByteArray(1))
        w.offer(false, false, 2, ByteArray(1))
        await(sink.closed)
        Thread.sleep(50)
        assertEquals(1, reported.count)
    }
}
