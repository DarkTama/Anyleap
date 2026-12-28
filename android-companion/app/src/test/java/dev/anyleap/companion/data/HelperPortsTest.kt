package dev.anyleap.companion.data

import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class HelperPortsTest {
    private val alive = ConcurrentHashMap.newKeySet<Int>()
    private val asked = ConcurrentHashMap.newKeySet<Int>()
    private val executor = Executors.newSingleThreadScheduledExecutor()
    private val found = LinkedBlockingQueue<Int>()
    private val search = PortSearch({ asked.add(it); it in alive }, executor, retryMs = 20) { found.add(it) }

    @After
    fun close() {
        executor.shutdownNow()
    }

    private fun next(ms: Long = 2000) = found.poll(ms, TimeUnit.MILLISECONDS)

    @Test
    fun a_dead_port_listed_first_is_passed_over() {
        alive.add(2)
        search.offer(1)
        search.offer(2)
        assertEquals(2, next())
    }

    @Test
    fun with_only_dead_ports_it_keeps_looking_until_one_answers() {
        search.offer(1)
        assertNull(next(200))
        alive.add(1)
        assertEquals(1, next())
        // Found once, then it stops asking.
        assertNull(next(200))
    }

    @Test
    fun after_stop_the_old_ports_are_forgotten_and_a_changed_port_is_found() {
        search.offer(1)
        search.stop()
        alive.add(1)
        assertNull(next(200))
        alive.add(3)
        search.offer(3)
        assertEquals(3, next())
    }

    @Test
    fun a_lost_port_is_not_asked_any_more() {
        search.offer(1)
        assertNull(next(100))
        search.lose(1)
        Thread.sleep(60)
        asked.clear()
        assertNull(next(100))
        assertTrue(asked.isEmpty())
    }

    @Test
    fun only_the_newest_ports_are_kept() {
        for (port in 1..20) search.offer(port)
        Thread.sleep(100)
        asked.clear()
        assertNull(next(100))
        assertEquals((13..20).toSet(), asked.toSet())
    }

    @Test
    fun it_asks_less_often_while_nothing_answers() {
        val delays = LinkedBlockingQueue<Long>()
        val instant = object : java.util.concurrent.ScheduledThreadPoolExecutor(1) {
            override fun schedule(command: Runnable, delay: Long, unit: TimeUnit): java.util.concurrent.ScheduledFuture<*> {
                delays.add(delay)
                return super.schedule(command, 1, TimeUnit.MILLISECONDS)
            }
        }
        val slow = PortSearch({ false }, instant, retryMs = 5_000, maxRetryMs = 60_000) {}
        slow.offer(1)
        val seen = List(8) { delays.poll(2, TimeUnit.SECONDS) }
        slow.stop()
        instant.shutdownNow()
        assertEquals(listOf(0L, 5_000L, 10_000L, 20_000L, 40_000L, 60_000L, 60_000L, 60_000L), seen)
    }

    @Test
    fun the_loopback_search_stops_when_cancelled_and_after_its_time() {
        ServerSocket(0, 1, InetAddress.getByName("127.0.0.1")).use { server ->
            val port = server.localPort
            val range = port..port
            assertNull(searchLoopback(range, cancelled = { true }) { true })
            var now = 0L
            assertNull(searchLoopback(range, limitMs = 10, clock = { now.also { now += 20_000_000 } }) { true })
        }
    }

    @Test
    fun a_port_with_only_a_closed_connection_left_is_free() {
        val address = InetAddress.getByName("127.0.0.1")
        val server = ServerSocket(0, 1, address)
        val port = server.localPort
        val client = java.net.Socket(address, port)
        // The server side closes first, so its end stays in TIME_WAIT.
        server.accept().close()
        client.close()
        server.close()
        assertFalse(portInUse(port))
    }

    @Test
    fun a_port_somebody_listens_on_is_in_use() {
        val server = ServerSocket(0, 1, InetAddress.getByName("127.0.0.1"))
        assertTrue(portInUse(server.localPort))
        val port = server.localPort
        server.close()
        assertFalse(portInUse(port))
    }

    @Test
    fun the_loopback_search_finds_the_listener_that_answers() {
        ServerSocket(0, 1, InetAddress.getByName("127.0.0.1")).use { server ->
            val port = server.localPort
            val range = (port - 3)..(port + 3)
            assertEquals(port, searchLoopback(range) { it == port })
            assertNull(searchLoopback(range) { false })
        }
    }

    @Test
    fun a_slow_read_of_the_setting_counts_as_not_seen() {
        assertTrue(within(1_000) { true })
        assertFalse(within(1_000) { false })
        val before = System.nanoTime()
        assertFalse(within(200) { Thread.sleep(5_000); true })
        assertTrue(System.nanoTime() - before < 1_000_000_000L)
        assertFalse(within(1_000) { error("provider gone") })
    }
}
