package dev.anyleap.companion.platform

import android.app.NotificationManager.INTERRUPTION_FILTER_ALARMS
import android.app.NotificationManager.INTERRUPTION_FILTER_ALL
import android.app.NotificationManager.INTERRUPTION_FILTER_NONE
import android.app.NotificationManager.INTERRUPTION_FILTER_PRIORITY
import android.app.NotificationManager.INTERRUPTION_FILTER_UNKNOWN
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.ActionResult
import uniffi.anyleap_proto.DndWire

class DoNotDisturbTest {
    /** A phone whose filter only moves when [reacts] says the app's own switch counts. */
    private class Phone(var filter: Int, var access: Boolean = true, var reacts: Boolean = true) {
        val sets = mutableListOf<Int>()
        val asked = mutableListOf<String>()
        val dnd = DoNotDisturb(
            read = { filter },
            access = { access },
            set = { sets += it; if (reacts) filter = it },
            askUser = { asked += it },
            settle = { want -> filterMatches(filter, want) },
        )
    }

    @Test
    fun dndWire_follows_every_filter() {
        assertNull(dndWire(INTERRUPTION_FILTER_UNKNOWN, true))
        assertNull(dndWire(INTERRUPTION_FILTER_UNKNOWN, false))
        assertEquals(DndWire(on = false, canSet = true), dndWire(INTERRUPTION_FILTER_ALL, true))
        assertEquals(DndWire(on = true, canSet = true), dndWire(INTERRUPTION_FILTER_PRIORITY, true))
        assertEquals(DndWire(on = true, canSet = false), dndWire(INTERRUPTION_FILTER_NONE, false))
        assertEquals(DndWire(on = true, canSet = true), dndWire(INTERRUPTION_FILTER_ALARMS, true))
        assertEquals(DndWire(on = false, canSet = false), dndWire(INTERRUPTION_FILTER_ALL, false))
    }

    @Test
    fun an_unknown_filter_matches_neither_state() {
        assertFalse(filterMatches(INTERRUPTION_FILTER_UNKNOWN, true))
        assertFalse(filterMatches(INTERRUPTION_FILTER_UNKNOWN, false))
        assertTrue(filterMatches(INTERRUPTION_FILTER_ALARMS, true))
        assertTrue(filterMatches(INTERRUPTION_FILTER_ALL, false))
    }

    @Test
    fun without_access_nothing_is_set() = runBlocking {
        val phone = Phone(INTERRUPTION_FILTER_ALL, access = false)
        assertEquals(ActionResult.NOT_ALLOWED, phone.dnd.request("PC", true, true))
        assertTrue(phone.sets.isEmpty())
        assertTrue(phone.asked.isEmpty())
    }

    @Test
    fun already_in_the_wanted_state_is_done_without_a_set() = runBlocking {
        val on = Phone(INTERRUPTION_FILTER_ALARMS)
        assertEquals(ActionResult.OK, on.dnd.request("PC", true, false))
        val off = Phone(INTERRUPTION_FILTER_ALL)
        assertEquals(ActionResult.OK, off.dnd.request("PC", false, false))
        assertTrue(on.sets.isEmpty() && off.sets.isEmpty())
    }

    @Test
    fun turning_it_on_sets_priority() = runBlocking {
        val phone = Phone(INTERRUPTION_FILTER_ALL)
        assertEquals(ActionResult.OK, phone.dnd.request("PC", true, false))
        assertEquals(listOf(INTERRUPTION_FILTER_PRIORITY), phone.sets)
    }

    @Test
    fun turning_it_on_without_effect_fails_and_never_asks_the_user() = runBlocking {
        val phone = Phone(INTERRUPTION_FILTER_ALL, reacts = false)
        assertEquals(ActionResult.FAILED, phone.dnd.request("PC", true, true))
        assertTrue(phone.asked.isEmpty())
    }

    @Test
    fun turning_it_off_sets_all() = runBlocking {
        val phone = Phone(INTERRUPTION_FILTER_PRIORITY)
        assertEquals(ActionResult.OK, phone.dnd.request("PC", false, true))
        assertEquals(listOf(INTERRUPTION_FILTER_ALL), phone.sets)
        assertTrue(phone.asked.isEmpty())
    }

    @Test
    fun user_dnd_is_never_reported_as_ended() = runBlocking {
        // The user's own Do Not Disturb stays on after this app switches its own rule off.
        val phone = Phone(INTERRUPTION_FILTER_PRIORITY, reacts = false)
        assertEquals(ActionResult.NEEDS_USER, phone.dnd.request("My PC", false, true))
        assertEquals(listOf("My PC"), phone.asked)
        assertEquals(ActionResult.NEEDS_USER, phone.dnd.request("My PC", false, false))
    }

    @Test
    fun nothing_is_posted_unless_asked() = runBlocking {
        val phone = Phone(INTERRUPTION_FILTER_NONE, reacts = false)
        assertEquals(ActionResult.NEEDS_USER, phone.dnd.request("PC", false, false))
        assertTrue(phone.asked.isEmpty())
    }

    @Test
    fun any_exception_is_a_failure() = runBlocking {
        fun dnd(read: () -> Int = { INTERRUPTION_FILTER_ALL }, set: (Int) -> Unit = {}, ask: (String) -> Unit = {}) =
            DoNotDisturb(read, { true }, set, ask) { false }
        assertEquals(ActionResult.FAILED, dnd(read = { error("x") }).request("PC", true, true))
        assertEquals(ActionResult.FAILED, dnd(set = { throw SecurityException() }).request("PC", true, true))
        assertEquals(
            ActionResult.FAILED,
            dnd(read = { INTERRUPTION_FILTER_PRIORITY }, ask = { error("x") }).request("PC", false, true),
        )
        val access = DoNotDisturb({ INTERRUPTION_FILTER_ALL }, { throw SecurityException() }, {}, {}) { true }
        assertEquals(ActionResult.FAILED, access.request("PC", true, true))
    }

    @Test
    fun requests_run_one_at_a_time() = runBlocking {
        val running = AtomicInteger()
        val most = AtomicInteger()
        var filter = INTERRUPTION_FILTER_ALL
        val dnd = DoNotDisturb({ filter }, { true }, { filter = it }, {}) { want ->
            most.accumulateAndGet(running.incrementAndGet(), ::maxOf)
            delay(20)
            running.decrementAndGet()
            filterMatches(filter, want)
        }
        val results = listOf(true, false, true).map { async { dnd.request("PC", it, false) } }.awaitAll()
        assertEquals(1, most.get())
        assertTrue(results.all { it == ActionResult.OK })
    }

    @Test
    fun the_request_notice_goes_when_dnd_is_off() {
        assertTrue(requestNoticeObsolete(INTERRUPTION_FILTER_ALL))
        assertFalse(requestNoticeObsolete(INTERRUPTION_FILTER_PRIORITY))
        assertFalse(requestNoticeObsolete(INTERRUPTION_FILTER_NONE))
        assertFalse(requestNoticeObsolete(INTERRUPTION_FILTER_UNKNOWN))
    }

    @Test
    fun settling_waits_for_the_filter_and_gives_up() = runBlocking {
        var filter = INTERRUPTION_FILTER_ALL
        val late = async {
            delay(30)
            filter = INTERRUPTION_FILTER_PRIORITY
        }
        assertTrue(settleFilter({ filter }, true, timeoutMs = 1000, stepMs = 5))
        late.await()
        assertFalse(settleFilter({ INTERRUPTION_FILTER_PRIORITY }, false, timeoutMs = 40, stepMs = 5))
    }
}
