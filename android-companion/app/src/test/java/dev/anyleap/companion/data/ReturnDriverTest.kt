package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ReturnDriverTest : Returns {
    private var now = 1_000_000L
    private var on = false
    private var ours = false
    private var works = true
    private var failing = false
    private val calls = mutableListOf<String>()
    private var during: () -> Unit = {}
    private val driver = ReturnDriver(this, { true }, { now })

    override fun wifiDebugging() = on
    override fun changed() = !ours
    override fun judge() {
        calls.add("judge")
    }

    override fun restart(): Boolean {
        calls.add("restart")
        during()
        return works
    }

    override fun failed() = failing
    override fun refreshKey() {
        calls.add("refresh")
    }

    /** Runs the clock to [until], with every try and judgement that falls due. */
    private fun run(until: Long) {
        while (true) {
            val due = driver.nextAtMs() ?: break
            if (due > until) break
            now = maxOf(now, due)
            if (driver.take()) driver.attempt()
        }
        now = until
    }

    private fun tries() = calls.count { it == "restart" }

    @Test
    fun a_start_gives_one_try_and_the_daily_use_after_it() {
        driver.wake(Wake.Start)
        run(now + 10_000)
        assertEquals(listOf("restart", "refresh"), calls)
    }

    @Test
    fun our_own_changes_and_our_own_ready_cause_no_further_try() {
        during = {
            ours = true
            assertNull(driver.settingChanged())
            driver.wake(Wake.Ready)
        }
        driver.wake(Wake.Start)
        run(now + 1_000)
        driver.wake(Wake.Ready)
        run(now + 60_000)
        assertEquals(1, tries())
        assertFalse("judge" in calls)
    }

    @Test
    fun a_helper_that_came_by_hand_is_looked_after() {
        driver.wake(Wake.Ready)
        run(now + 2_000)
        assertEquals(1, tries())
    }

    @Test
    fun the_users_switching_off_is_judged_after_a_moment_also_during_a_try() {
        during = {
            assertEquals(Wake.Setting, driver.settingChanged())
            calls.clear()
            now += VERDICT_MS + 100
            assertFalse("no second try beside the first", driver.take())
            assertEquals(listOf("judge"), calls)
        }
        driver.wake(Wake.Start)
        run(now + 1_000)
    }

    @Test
    fun switching_on_by_hand_ends_the_pause_after_failures() {
        works = false
        failing = true
        driver.wake(Wake.Start)
        run(now + 40_000)
        val before = tries()
        assertTrue(driver.nextAtMs()!! > now + 2_000)
        on = true
        driver.wake(driver.settingChanged()!!)
        run(now + 1_100)
        assertEquals(before + 1, tries())
    }

    @Test
    fun a_ready_helper_found_dead_is_tried_again_at_once_and_then_backs_off() {
        driver.wake(Wake.Start)
        run(now + 1_100)
        assertEquals(1, tries())
        // A Ready outcome waits 15 minutes before the next look.
        assertTrue(driver.nextAtMs()!! > now + 14 * 60_000)
        // A stream ending looks again: the dead helper is found and a try is due at once.
        driver.wake(Wake.Start)
        assertTrue(driver.nextAtMs()!! <= now + 1_000)
        works = false
        failing = true
        run(now + 1_100)
        assertEquals(2, tries())
        // The failure pause holds off a crash loop.
        assertTrue(driver.nextAtMs()!! > now + 1_000)
    }

    @Test
    fun after_a_failure_the_key_is_not_used() {
        works = false
        failing = true
        driver.wake(Wake.Start)
        run(now + 1_000)
        assertEquals(listOf("restart"), calls)
    }
}
