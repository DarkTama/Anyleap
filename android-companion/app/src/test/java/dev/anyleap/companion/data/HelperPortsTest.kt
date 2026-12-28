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
    private val executor = Executors.newSingleThreadScheduledExecutor()
    private val found = LinkedBlockingQueue<Int>()
    private val search = PortSearch({ it in alive }, executor, retryMs = 20) { found.add(it) }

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
