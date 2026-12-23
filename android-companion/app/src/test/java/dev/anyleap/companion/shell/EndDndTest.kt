package dev.anyleap.companion.shell

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class EndDndTest {
    /** Android 16 hands the rules over in a list wrapper whose entries carry an id. */
    private class Entry(@Suppress("unused") val mId: String)
    private class Slice(private val entries: List<Any?>) {
        @Suppress("unused") fun getList(): List<Any?> = entries
    }

    @Test
    fun ids_come_from_a_map_on_android_14_and_15() {
        assertEquals(listOf("a", "b"), ruleIds(linkedMapOf("a" to Any(), "b" to Any())))
    }

    @Test
    fun ids_come_from_the_list_wrapper_on_android_16() {
        assertEquals(listOf("x", "y"), ruleIds(Slice(listOf(Entry("x"), Entry("y")))))
        assertEquals(emptyList<String>(), ruleIds(Slice(emptyList())))
    }

    @Test
    fun anything_unexpected_is_a_failure() {
        for (odd in listOf<Any?>(null, "text", 5, Slice(listOf(Any())), Slice(listOf(null)), mapOf(1 to Any()))) {
            val failed = runCatching { ruleIds(odd) }.isFailure
            assertTrue("$odd", failed)
        }
    }

    @Test
    fun only_rules_that_are_on_are_ended() {
        val ended = mutableListOf<String>()
        val answer = endActive(listOf("on1", "off", "on2"), state = { if (it.startsWith("on")) 1 else 0 }, end = { ended += it })
        assertEquals("ended=2", answer)
        assertEquals(listOf("on1", "on2"), ended)
    }

    @Test
    fun nothing_active_ends_nothing() {
        val ended = mutableListOf<String>()
        assertEquals("ended=0", endActive(listOf("a", "b"), { 0 }, { ended += it }))
        assertEquals("ended=0", endActive(emptyList(), { 1 }, { ended += it }))
        assertTrue(ended.isEmpty())
    }

    @Test
    fun a_failure_prints_the_exception_class_and_nothing_else() {
        assertEquals("failed=IllegalStateException", answerOf { error("secret rule name") })
        assertEquals("failed=SecurityException", answerOf { throw SecurityException("secret") })
        // The class behind a reflective call, not the wrapper.
        assertEquals(
            "failed=SecurityException",
            answerOf { throw java.lang.reflect.InvocationTargetException(SecurityException("x")) },
        )
        assertEquals("ended=0", answerOf { "ended=0" })
    }

    private class OldRule(private val active: Boolean) {
        @Suppress("unused") fun isAutomaticActive() = active
    }

    /** Android 14 and lower: no rule map and no rule state, only the list of rules. */
    private class OldManager(private val rules: List<Any>) {
        val filters = mutableListOf<Pair<String, Int>>()
        @Suppress("unused") fun getZenRules(): List<Any> = rules
        @Suppress("unused") fun setInterruptionFilter(pkg: String, filter: Int) { filters += pkg to filter }
    }

    private class NewManager {
        @Suppress("unused") fun getAutomaticZenRules(): Map<String, Any> = linkedMapOf("on" to Any(), "off" to Any())
        @Suppress("unused") fun getAutomaticZenRuleState(id: String): Int = if (id == "on") 1 else 0
    }

    @Test
    fun an_old_system_ends_running_rules_by_turning_do_not_disturb_off() {
        val manager = OldManager(listOf(OldRule(true), OldRule(false), OldRule(true)))
        assertEquals("ended=2", endRunning(manager) { error("not on an old system: $it") })
        // 1 is INTERRUPTION_FILTER_ALL, sent once: it snoozes every rule that is running.
        assertEquals(listOf("com.android.shell" to 1), manager.filters)
    }

    @Test
    fun an_old_system_with_nothing_running_is_left_alone() {
        val manager = OldManager(listOf(OldRule(false)))
        assertEquals("ended=0", endRunning(manager) { error("no") })
        assertTrue(manager.filters.isEmpty())
    }

    @Test
    fun a_new_system_ends_each_running_rule_by_id() {
        val ended = mutableListOf<String>()
        assertEquals("ended=1", endRunning(NewManager()) { ended += it })
        assertEquals(listOf("on"), ended)
    }
}
