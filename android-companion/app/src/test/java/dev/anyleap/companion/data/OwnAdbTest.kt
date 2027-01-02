package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Test

/** The Companion's own connection to `adbd` raises the same notice as a stranger's. */
class OwnAdbTest {
    private val own = OwnAdb()
    private val watch = ForeignWatch(own)
    private var now = 0L
    private fun see(atMs: Long) = watch.update(notice = true, onlinePcs = 1, claimed = false, nowMs = atMs.also { now = it })

    @Test
    fun a_connection_that_is_open_is_never_foreign() {
        own.during({ now }) {
            assertEquals(DebugVerdict.Quiet, see(0))
            assertEquals(DebugVerdict.Quiet, see(10 * ADB_GRACE_MS))
        }
    }

    @Test
    fun it_counts_for_five_seconds_after_it_closed_and_then_the_grace_starts() {
        own.during({ now }) { see(0) }
        now = 0
        assertEquals(DebugVerdict.Quiet, see(5_000 + ADB_GRACE_MS - 1))
        assertEquals(DebugVerdict.Foreign, see(5_000 + ADB_GRACE_MS))
    }

    @Test
    fun a_connection_opened_and_closed_between_two_looks_counts() {
        see(0)
        now = 5_000
        own.during({ now }) { now = 6_000 }
        assertEquals(DebugVerdict.Quiet, see(ADB_GRACE_MS))
        // The monitor knows when to look again.
        assertEquals(11_000L, watch.unclaimedSinceMs)
    }

    @Test
    fun a_connection_that_failed_is_closed_too() {
        runCatching { own.during({ 1_000L }) { error("refused") } }
        assertEquals(6_000L, own.claimedUntil(100_000))
    }

    @Test
    fun a_warning_that_is_up_stays_the_same_one_when_the_companion_connects() {
        see(0)
        assertEquals(DebugVerdict.Foreign, see(ADB_GRACE_MS))
        own.during({ now }) {
            assertEquals(DebugVerdict.Foreign, see(ADB_GRACE_MS + 1_000))
        }
        assertEquals(0L, watch.unclaimedSinceMs)
    }

    @Test
    fun without_one_nothing_changes() {
        assertEquals(DebugVerdict.Quiet, see(1_000))
        assertEquals(DebugVerdict.Foreign, see(1_000 + ADB_GRACE_MS))
    }
}

class DebugStateForPcsTest {
    @Test
    fun the_last_state_stays_while_the_visit_is_our_own() {
        assertEquals(null, stateForPcs("wifi on", sent = "wifi off", veiled = true))
        assertEquals(null, stateForPcs("wifi on", sent = null, veiled = true))
        assertEquals("wifi on", stateForPcs("wifi on", sent = "wifi off", veiled = false))
        assertEquals(null, stateForPcs("wifi on", sent = "wifi on", veiled = false))
    }

    @Test
    fun nothing_is_shown_during_our_visit_nor_while_the_observer_is_late() {
        assertEquals(null, unveiled(veiled = true, seen = "on") { "on" })
        assertEquals(null, unveiled(veiled = false, seen = "on") { "off" })
        assertEquals("off", unveiled(veiled = false, seen = "off") { "off" })
    }

    @Test
    fun a_warning_is_never_raised_over_our_own_connection() {
        val own = OwnAdb()
        val watch = ForeignWatch(own)
        var now = 0L
        own.during({ now }) {
            repeat(60) {
                now += 1_000
                assertEquals(DebugVerdict.Quiet, watch.update(true, 1, false, now))
            }
        }
    }
}
