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
}
