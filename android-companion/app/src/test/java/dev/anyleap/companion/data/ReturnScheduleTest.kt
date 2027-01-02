package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

private const val MIN = 60_000L

class ReturnScheduleTest {
    private var now = 1_000_000L
    private var paired = true
    private val schedule = ReturnSchedule { paired }

    /** Runs the clock to [until] and returns when a try was taken, each ending as [outcome]. */
    private fun tries(until: Long, outcome: Outcome = Outcome.Ready): List<Long> {
        val taken = mutableListOf<Long>()
        while (true) {
            val due = schedule.dueAtMs ?: break
            if (due > until) break
            now = maxOf(now, due)
            if (!schedule.take(now)) break
            taken.add(now)
            schedule.done(outcome, now)
        }
        now = until
        return taken
    }

    @Test
    fun a_burst_of_wakes_gives_one_try_after_a_second() {
        val began = now
        for (wake in listOf(Wake.Start, Wake.Network, Wake.Setting, Wake.ScreenOn, Wake.Setting)) {
            schedule.wake(wake, now)
            now += 100
        }
        assertEquals(listOf(began + 1_000), tries(now + 10 * MIN))
    }

    @Test
    fun while_ready_it_looks_every_fifteen_minutes() {
        schedule.wake(Wake.Start, now)
        val first = now + 1_000
        assertEquals(listOf(first, first + 15 * MIN, first + 30 * MIN), tries(first + 44 * MIN))
    }

    @Test
    fun eight_hours_asleep_give_one_try() {
        schedule.wake(Wake.Start, now)
        tries(now + 1_000)
        schedule.screenOff(now)
        now += 8 * 60 * MIN
        schedule.wake(Wake.ScreenOn, now)
        assertEquals(1, tries(now + MIN).size)
    }

    @Test
    fun failures_are_followed_by_growing_pauses() {
        schedule.wake(Wake.Start, now)
        val taken = tries(now + 40 * MIN, Outcome.Failed)
        val gaps = taken.zipWithNext { a, b -> b - a }
        assertEquals(listOf(2L, 4, 8, 16, 32, 64, 128, 256, 512, 600, 600).map { it * 1_000 }, gaps.take(11))
    }

    private fun failedFourTimes() {
        schedule.wake(Wake.Start, now)
        repeat(4) {
            now = schedule.dueAtMs!!
            schedule.take(now)
            schedule.done(Outcome.Failed, now)
        }
    }

    @Test
    fun an_ordinary_wake_does_not_shorten_a_pause() {
        failedFourTimes()
        val due = schedule.dueAtMs
        for (wake in listOf(Wake.Setting, Wake.ScreenOn, Wake.Judged, Wake.Ready)) schedule.wake(wake, now)
        assertEquals(due, schedule.dueAtMs)
    }

    @Test
    fun switching_wireless_debugging_on_by_hand_ends_a_pause() {
        failedFourTimes()
        schedule.wake(Wake.SwitchedOn, now)
        assertEquals(now + 1_000, schedule.dueAtMs)
    }

    @Test
    fun another_network_a_long_dark_screen_or_a_tap_start_the_pauses_anew() {
        val resets = listOf<() -> Unit>(
            { schedule.wake(Wake.Network, now) },
            { schedule.wake(Wake.Tap, now) },
            {
                schedule.screenOff(now)
                now += 10 * MIN + 1
                schedule.wake(Wake.ScreenOn, now)
            },
        )
        for (reset in resets) {
            failedFourTimes()
            reset()
            assertEquals(now + 1_000, schedule.dueAtMs)
            schedule.take(schedule.dueAtMs!!)
            schedule.done(Outcome.Failed, now)
            assertEquals(now + 2_000, schedule.dueAtMs)
            schedule.done(Outcome.Ready, now)
        }
    }

    @Test
    fun a_wake_during_a_try_is_not_lost() {
        schedule.wake(Wake.Start, now)
        now += 1_000
        schedule.take(now)
        schedule.wake(Wake.Network, now)
        schedule.done(Outcome.Idle, now + 500)
        assertEquals(now + 1_000, schedule.dueAtMs)
    }

    @Test
    fun held_it_looks_again_only_after_a_day() {
        schedule.wake(Wake.Start, now)
        now += 1_000
        schedule.take(now)
        schedule.done(Outcome.Idle, now)
        assertEquals(now + 24 * 60 * MIN, schedule.dueAtMs)
    }

    @Test
    fun with_no_pc_paired_nothing_is_tried() {
        paired = false
        schedule.wake(Wake.Start, now)
        assertNull(schedule.dueAtMs)
        assertEquals(emptyList<Long>(), tries(now + 60 * MIN))
        paired = true
        schedule.wake(Wake.Start, now)
        paired = false
        assertEquals(emptyList<Long>(), tries(now + MIN))
    }
}
